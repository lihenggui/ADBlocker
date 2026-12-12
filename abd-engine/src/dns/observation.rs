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

//! One optional event for the app-facing lookup, including a local refusal
//! or an unanswered exchange. Never retain resolver addresses or raw errors.

use super::{Ctx, DnsOutcome, DnsTransport, Question, TC};
use crate::live::Audience;
use crate::protocol_types::DnsEvent;
use std::sync::Arc;
use std::time::Instant;

pub struct Lookup(Option<Pending>);

struct Pending {
    ctx: Arc<Ctx>,
    uid: u32,
    app: Arc<str>,
    audience: Audience,
    host: String,
    transport: DnsTransport,
    kind: u16,
    started: Instant,
}

impl Lookup {
    pub fn start(ctx: Option<&Arc<Ctx>>, uid: u32, query: &[u8], transport: DnsTransport) -> Self {
        Self(ctx.and_then(|ctx| {
            let app = ctx.package(uid)?;
            let audience = ctx.services.live.audience(&app)?;
            let question = Question::parse(query, false)?;
            Some(Pending {
                ctx: ctx.clone(),
                uid,
                app,
                audience,
                host: question.host()?,
                transport,
                kind: question.kind(),
                started: Instant::now(),
            })
        }))
    }

    pub fn finish(mut self, outcome: DnsOutcome, answer: &[u8]) {
        let flags = answer
            .get(2..4)
            .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]));
        let outcome = if outcome == DnsOutcome::Reply && flags.is_some_and(|flags| flags & TC != 0)
        {
            DnsOutcome::Truncated
        } else {
            outcome
        };
        if let Some(pending) = self.0.take() {
            pending.report(outcome, flags.map(|f| (f & 15) as u8));
        }
    }
}

impl Drop for Lookup {
    fn drop(&mut self) {
        if let Some(pending) = self.0.take() {
            pending.report(DnsOutcome::Failed, None);
        }
    }
}

impl Pending {
    fn report(self, outcome: DnsOutcome, rcode: Option<u8>) {
        if self.ctx.is_package(self.uid, &self.app) {
            self.ctx.services.live.lookup(
                self.audience,
                &self.app,
                self.host,
                DnsEvent {
                    transport: self.transport,
                    query_type: self.kind,
                    outcome,
                    rcode,
                    elapsed_ms: u64::try_from(self.started.elapsed().as_millis())
                        .unwrap_or(u64::MAX),
                },
            );
        }
    }
}
