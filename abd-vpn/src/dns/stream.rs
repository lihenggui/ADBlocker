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

//! Plain DNS carried by an app's own TCP connection after VPN admission,
//! address filtering and the ordinary proxy-aware dial.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use abd_engine::dns::{self, DnsOutcome, DnsTransport, Lookup, Question};
use abd_engine::filter::AddressDecision;
use abd_engine::mitm::{Ctx, Origin};
use abd_engine::relay;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;

use super::{BLOCKED_TTL, PROXIED_RESOLVER_TIME, TCP_LIFETIME};

const FIRST_FRAME: Duration = Duration::from_secs(2);
const DRAIN: Duration = Duration::from_secs(5);

pub(crate) fn stream(
    ctx: Arc<Ctx>,
    origin: Origin,
    package: Arc<str>,
    app: TcpStream,
    server: TcpStream,
) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        converse(&ctx, origin, &package, app, server)
            .await
            .map_err(Into::into)
    })
}

async fn converse(
    ctx: &Arc<Ctx>,
    origin: Origin,
    package: &str,
    mut app: TcpStream,
    mut server: TcpStream,
) -> io::Result<()> {
    // A server-first protocol or a partial first frame could be something
    // else using this port. Never discard bytes consumed while classifying.
    let mut prefix = Vec::new();
    let mut preview = [0];
    let first = tokio::select! {
        result = server.peek(&mut preview) => {
            result?;
            false
        }
        result = classify(&mut app, &mut prefix) => result?,
    };
    if !first || !active(ctx, origin, package) || Question::parse(&prefix[2..], false).is_none() {
        timeout(PROXIED_RESOLVER_TIME, server.write_all(&prefix)).await??;
        relay::join(app, server, DRAIN).await;
        return Ok(());
    }
    let mut message = prefix.split_off(2);
    loop {
        if ctx.refuse_blocked_address(origin) {
            return Ok(());
        }
        let inspect = active(ctx, origin, package).then_some(package);
        let reply = timeout(
            PROXIED_RESOLVER_TIME,
            answer(ctx, origin, &mut server, &message, inspect),
        )
        .await??;
        timeout(PROXIED_RESOLVER_TIME, dns::write_frame(&mut app, &reply)).await??;
        message = timeout(TCP_LIFETIME, dns::read_frame(&mut app)).await??;
    }
}

fn active(ctx: &Ctx, origin: Origin, package: &str) -> bool {
    let selected = ctx
        .selection
        .apps
        .read()
        .unwrap()
        .get(&origin.uid())
        .is_some_and(|name| name.as_ref() == package);
    selected && ctx.address_decision(origin) == AddressDecision::NoMatch
}

async fn classify(app: &mut TcpStream, prefix: &mut Vec<u8>) -> io::Result<bool> {
    // An app may preconnect well before the first lookup. Only start
    // the partial-frame deadline once a byte has arrived.
    let mut preview = [0];
    if timeout(TCP_LIFETIME, app.peek(&mut preview)).await?? == 0 {
        return Ok(false);
    }
    Ok(matches!(
        timeout(FIRST_FRAME, read_first(app, prefix)).await,
        Ok(Ok(()))
    ))
}

async fn read_first(app: &mut TcpStream, bytes: &mut Vec<u8>) -> io::Result<()> {
    // Keep the partial prefix on cancellation. Do not read ahead
    // into a pipelined second question.
    (&mut *app).take(2).read_to_end(bytes).await?;
    if bytes.len() != 2 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let n = usize::from(u16::from_be_bytes([bytes[0], bytes[1]]));
    if n < dns::HEADER {
        return Err(io::ErrorKind::InvalidData.into());
    }
    app.take(n as u64).read_to_end(bytes).await?;
    if bytes.len() != n + 2 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

async fn answer(
    ctx: &Arc<Ctx>,
    origin: Origin,
    server: &mut TcpStream,
    request: &[u8],
    inspect: Option<&str>,
) -> io::Result<Vec<u8>> {
    let uid = origin.uid();
    let question = inspect.and_then(|_| Question::parse(request, false));
    let Some(question) = question else {
        dns::write_frame(server, request).await?;
        return dns::read_frame(server).await;
    };
    let lookup = Lookup::start(Some(ctx), uid, request, DnsTransport::Tcp);
    if let Some(reply) = dns::blocked_answer(ctx, uid, &question, BLOCKED_TTL) {
        lookup.finish(DnsOutcome::Blocked, &reply);
        return Ok(reply);
    }
    dns::write_frame(server, request).await?;
    let reply = dns::read_frame(server).await?;
    if !question.matches(&reply) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if inspect.is_some_and(|name| active(ctx, origin, name))
        && let Some(block) = dns::filter_reply(ctx, uid, &question, &reply, BLOCKED_TTL)
    {
        lookup.finish(DnsOutcome::AliasBlocked, &block);
        return Ok(block);
    }
    lookup.finish(DnsOutcome::Reply, &reply);
    Ok(reply)
}
