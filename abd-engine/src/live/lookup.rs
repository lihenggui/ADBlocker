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

//! A response must not cross a recording boundary or refill a cleared buffer.

use super::*;
use crate::protocol_types::{DnsEvent, DnsOutcome};

#[derive(Clone, Copy)]
pub(crate) struct Audience {
    pub(super) until: u64,
    pub(super) buffer: Option<u64>,
}

impl Hub {
    pub(crate) fn audience(&self, app: &str) -> Option<Audience> {
        let epoch = self.buffer_epoch.load(Ordering::Acquire);
        let buffer = self.buffer_enabled().then_some(epoch);
        if buffer.is_none() && self.watching.load(Relaxed) == 0 {
            return None;
        }
        let watchers = self.watchers.lock().unwrap();
        if buffer.is_none()
            && !watchers
                .iter()
                .any(|w| w.app.as_deref().is_none_or(|name| name == app))
        {
            return None;
        }
        Some(Audience {
            until: self.ids.load(Relaxed),
            buffer,
        })
    }

    pub(crate) fn lookup(&self, audience: Audience, app: &str, host: String, dns: DnsEvent) {
        self.deliver(app, Some(audience), |time| Event {
            time,
            app: app.to_owned(),
            host,
            verdict: match dns.outcome {
                DnsOutcome::Blocked | DnsOutcome::AliasBlocked => Seen::HostBlocked,
                DnsOutcome::Failed => Seen::DnsFailed,
                DnsOutcome::Truncated | DnsOutcome::Reply => Seen::Allowed,
            },
            dns: Some(dns),
            stage: Stage::Dns,
            url: None,
            page: None,
            kind: None,
            reason: None,
            method: None,
            generation: None,
            matched_rule: None,
            action: None,
            rewritten: false,
            incomplete: false,
        });
    }
}
