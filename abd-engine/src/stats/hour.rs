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

//! The original five counters are readable independently of the optional
//! attribution row. A pass with no attribution may predate this format.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::Serialize;

use super::{Counter, HOURLY};
use crate::protocol_types::Reason;

#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub struct Hour {
    pub counts: [u64; HOURLY],
    pub(super) classified: u64,
    pub(super) tls: [u64; Reason::ALL.len()],
}

impl Hour {
    pub(super) fn legacy(counts: [u64; HOURLY]) -> Self {
        Self {
            counts,
            ..Self::default()
        }
    }

    pub(super) fn record(&mut self, what: Counter, reason: Option<Reason>) {
        let value = &mut self.counts[what as usize];
        *value = value.saturating_add(1);
        if what == Counter::Passed {
            self.classified = self.classified.saturating_add(1);
            if let Some(reason) = reason {
                let n = &mut self.tls[reason as usize];
                *n = n.saturating_add(1);
            }
        }
    }

    pub(super) fn write_attribution(&self, text: &mut String, hour: u32, package: &str) {
        if self.classified == 0 {
            return;
        }
        let _ = write!(text, "tls {hour} {package} {}", self.classified);
        for (key, n) in self.reasons() {
            let _ = write!(text, " {key}={n}");
        }
        text.push('\n');
    }

    pub(super) fn read_attribution<'a>(
        &mut self,
        mut fields: impl Iterator<Item = &'a str>,
    ) -> Option<()> {
        let classified = fields.next()?.parse::<u64>().ok()?;
        if classified > self.counts[Counter::Passed as usize] || self.classified != 0 {
            return None;
        }
        let mut counts = [0; Reason::ALL.len()];
        let mut remaining = classified;
        for field in fields {
            let (key, value) = field.split_once('=')?;
            let count = value.parse::<u64>().ok()?;
            remaining = remaining.checked_sub(count)?;
            // Future keys do not turn into user-controlled labels. Keep the
            // original counts and mark this hour incomplete.
            let reason = Reason::ALL.into_iter().find(|r| <&str>::from(*r) == key)?;
            let slot = &mut counts[reason as usize];
            if *slot != 0 || count == 0 {
                return None;
            }
            *slot = count;
        }
        self.classified = classified;
        self.tls = counts;
        Some(())
    }

    fn reasons(&self) -> impl Iterator<Item = (&'static str, u64)> + '_ {
        Reason::ALL.into_iter().filter_map(|reason| {
            let n = self.tls[reason as usize];
            (n > 0).then_some((reason.into(), n))
        })
    }
}

#[derive(Default, Debug, Serialize)]
pub(crate) struct Coverage {
    pub requests_allowed: i64,
    pub decrypted: i64,
    pub tls_passthrough: BTreeMap<&'static str, i64>,
    pub partial: bool,
}

impl Coverage {
    pub(crate) fn include(&mut self, hour: &Hour) {
        let add =
            |sum: &mut i64, n: u64| *sum = sum.saturating_add(i64::try_from(n).unwrap_or(i64::MAX));
        add(
            &mut self.requests_allowed,
            hour.counts[Counter::RequestsAllowed as usize],
        );
        add(
            &mut self.decrypted,
            hour.counts[Counter::Decrypted as usize],
        );
        self.partial |= hour.classified < hour.counts[Counter::Passed as usize];
        for (key, n) in hour.reasons() {
            add(self.tls_passthrough.entry(key).or_default(), n);
        }
    }
}
