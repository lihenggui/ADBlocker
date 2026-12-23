// Copyright (C) 2026 Mercury Li
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License version 3 as
// published by the Free Software Foundation.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.

//! UDP lookups for a resolver selected by the app. No system resolver,
//! encrypted upstream or alternate destination may replace that server.

use std::net::SocketAddr;
use std::sync::Arc;

use abd_engine::dns::{self, DnsOutcome, DnsTransport, Lookup, Question};
use abd_engine::filter::AddressDecision;
use abd_engine::limits::Limits;
use abd_engine::mitm::{Ctx, Origin};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::timeout;

use super::{
    BLOCKED_TTL, IPV4_UDP_HEADERS, IPV6_UDP_HEADERS, MAX_PENDING, PROXIED_RESOLVER_TIME,
    RESOLVER_TIME, upstream,
};
use crate::datagram::{self, Datagram};
use crate::platform::{Protect, platform_call};
use crate::proxy;
use crate::udp::{Admission, Policy};

struct Direct {
    policy: Policy,
    protect: Protect,
    slots: Arc<Limits>,
    replies: mpsc::Sender<Vec<u8>>,
    ordinary: mpsc::Sender<Vec<u8>>,
    mtu: usize,
}

pub(crate) async fn relay(
    mut queries: mpsc::Receiver<Vec<u8>>,
    replies: mpsc::Sender<Vec<u8>>,
    ordinary: mpsc::Sender<Vec<u8>>,
    policy: Policy,
    protect: Protect,
    mtu: usize,
) {
    let direct = Arc::new(Direct {
        policy,
        protect,
        slots: Limits::with_capacity(MAX_PENDING),
        replies,
        ordinary,
        mtu,
    });
    let mut pending = JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = pending.join_next(), if !pending.is_empty() => {}
            packet = queries.recv(), if pending.len() < MAX_PENDING => {
                let Some(packet) = packet else { return };
                let direct = direct.clone();
                pending.spawn(async move { direct.handle(packet).await; });
            }
        }
    }
}

impl Direct {
    async fn handle(&self, packet: Vec<u8>) {
        let Some(datagram) = datagram::parse(&packet) else {
            return;
        };
        let Some(admission) = self.admission(datagram.app, datagram.server).await else {
            return;
        };
        let Some(_slot) = self.slots.take(admission.uid) else {
            return;
        };
        let Some(ctx) = self.policy.ctx.as_ref() else {
            return;
        };
        let Some(origin) = Origin::of(datagram.server, 0, Some(admission.uid)) else {
            return;
        };
        if admission.filter && ctx.refuse_blocked_address(origin) {
            return;
        }
        // Paused traffic and other protocols keep the ordinary UDP relay's
        // socket and proxy behavior, without inspecting paused payloads.
        let question = admission
            .filter
            .then(|| Question::parse(datagram.payload, false))
            .flatten();
        let Some(question) = question else {
            // An overloaded ordinary UDP relay drops packets at its queue bound.
            let _ = self.ordinary.try_send(packet);
            return;
        };
        if let Some(reply) = self.answer(ctx, admission, &datagram, &question).await
            && (self.policy.current)(admission)
            && let Some(packet) = datagram::packet(datagram.server, datagram.app, &reply, self.mtu)
        {
            // A full tunnel queue drops the packet rather than retaining a socket.
            let _ = self.replies.try_send(packet);
        }
    }

    /// Waits for a slot, as each query has a task of its own.
    async fn admission(&self, app: SocketAddr, server: SocketAddr) -> Option<Admission> {
        static LOOKUPS: Semaphore = Semaphore::const_new(4);
        let lookup = self.policy.lookup.clone();
        platform_call(&LOOKUPS, move || lookup(app, server))
            .await
            .filter(|&admission| (self.policy.current)(admission))
    }

    async fn answer(
        &self,
        ctx: &Arc<Ctx>,
        admission: Admission,
        d: &Datagram<'_>,
        question: &Question<'_>,
    ) -> Option<Vec<u8>> {
        let uid = admission.uid;
        let inspect = match self.policy.address_decision(admission, d.server) {
            AddressDecision::Block => return None,
            AddressDecision::NoMatch => true,
            AddressDecision::Pass => false,
        };
        let lookup = Lookup::start(inspect.then_some(ctx), uid, d.payload, DnsTransport::Udp);
        if inspect && let Some(block) = dns::blocked_answer(ctx, uid, question, BLOCKED_TTL) {
            lookup.finish(DnsOutcome::Blocked, &block);
            return Some(block);
        }
        let answer = self.forward(d.server, d.payload, question).await?;
        if !(self.policy.current)(admission) {
            return None;
        }
        if inspect && let Some(block) = dns::filter_reply(ctx, uid, question, &answer, BLOCKED_TTL)
        {
            lookup.finish(DnsOutcome::AliasBlocked, &block);
            return Some(block);
        }
        let answer = self.fit(d, question, answer);
        lookup.finish(DnsOutcome::Reply, &answer);
        Some(answer)
    }

    fn fit(&self, d: &Datagram<'_>, question: &Question<'_>, answer: Vec<u8>) -> Vec<u8> {
        let headers = if d.app.is_ipv4() {
            IPV4_UDP_HEADERS
        } else {
            IPV6_UDP_HEADERS
        };
        let max = self
            .mtu
            .saturating_sub(headers)
            .min(dns::edns_udp_size(d.payload));
        if answer.len() > max {
            question.local_answer(BLOCKED_TTL, true)
        } else {
            answer
        }
    }

    async fn forward(
        &self,
        server: SocketAddr,
        request: &[u8],
        question: &Question<'_>,
    ) -> Option<Vec<u8>> {
        if let Some(cfg) = self
            .policy
            .proxy_config()
            .filter(|cfg| cfg.is_enabled() && !cfg.should_bypass(server.ip()))
        {
            let direct = self.policy.direct_connect.as_ref()?;
            // Use the same proxy snapshot for both the bypass decision and
            // connection. Never fall back to direct DNS after a proxy failure.
            return timeout(PROXIED_RESOLVER_TIME, async {
                let mut stream = proxy::connect_tcp(direct, &cfg, server).await.ok()?;
                dns::write_frame(&mut stream, request).await.ok()?;
                let reply = dns::read_frame(&mut stream).await.ok()?;
                question.matches(&reply).then_some(reply)
            })
            .await
            .ok()
            .flatten();
        }
        timeout(RESOLVER_TIME, async {
            let socket = upstream::open_socket(server, self.protect.clone())
                .await
                .ok()?;
            socket.send(request).await.ok()?;
            let mut response = vec![0; u16::MAX as usize];
            // The socket accepts only this server. A different transaction
            // still cannot become the answer to the pending question.
            for _ in 0..8 {
                let n = socket.recv(&mut response).await.ok()?;
                if question.matches(&response[..n]) {
                    response.truncate(n);
                    return Some(response);
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
    }
}

#[cfg(test)]
mod tests;
