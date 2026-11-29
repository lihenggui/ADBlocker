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

use std::collections::BTreeSet;

use anyhow::Result;

use crate::{dns, rules};

/// The rules that bring the active apps' connections and lookups here,
/// changed together for the same apps.
pub(super) struct CaptureRules {
    tcp: rules::Rules,
    dns: dns::Dns,
    want_block_dot_853: bool,
}

impl CaptureRules {
    pub(super) fn new(tcp: rules::Rules, dns: dns::Dns) -> Self {
        Self {
            tcp,
            dns,
            want_block_dot_853: false,
        }
    }

    /// Only refuse TCP 853 when port-53 DNS capture is live and installed for
    /// the same UIDs and address families so apps always keep a working DNS path.
    pub(super) fn set_block_dot_853(&mut self, enabled: bool) {
        self.want_block_dot_853 = enabled;
    }

    /// Resolves once the DNS serving task stops so TCP 853 rejection can be
    /// withdrawn immediately.
    pub(super) async fn dns_stopped(&mut self) {
        self.dns.stopped().await;
    }

    /// Captures the apps of `uids`. Lookups follow what connections do:
    /// none are brought for apps whose connections are not. A failure of
    /// lookup capture is its own, and leaves connections filtered.
    pub(super) fn set(
        &mut self,
        uids: &BTreeSet<u32>,
        families: rules::Families,
        owners: rules::Owners,
    ) -> Result<()> {
        // Install port-53 DNS capture only when TCP capture succeeds, and tie
        // TCP 853 rejection strictly to live, installed DNS capture in the same
        // address families.
        let dot_families = self
            .want_block_dot_853
            .then(|| self.dns.active_families(families))
            .flatten();
        self.tcp.set_block_dot_853(dot_families);
        let tcp = self.tcp.set(uids, families, owners);
        let lookups = if tcp.is_ok() { uids } else { &BTreeSet::new() };
        let dns_installed = self.dns.set(lookups, families);
        if tcp.is_ok() && dot_families.is_some() && !dns_installed {
            self.tcp.set_block_dot_853(None);
            let _ = self.tcp.set(uids, families, rules::Owners::Confirmed);
        }
        tcp
    }

    /// Withdraws the lookup rules first: they need no lock, and the TCP
    /// rules may wait for one.
    pub(super) fn remove(&mut self) -> Result<()> {
        let withdrawn = self.dns.withdraw();
        let tcp = self.tcp.remove();
        let lookups = self.dns.remove();
        withdrawn.and(tcp).and(lookups)
    }
}
