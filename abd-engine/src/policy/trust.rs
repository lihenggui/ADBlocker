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

//! Per-app certificate trust inferred in VPN mode.
//!
//! Installing the local authority in the user store enables HTTPS inspection
//! globally, while many Android apps ignore user certificates by default. Once
//! an app accumulates [`UNTRUSTED_APP_HOSTS`] fresh pinned hosts on a live
//! rejection without sending a decrypted request in this run, its remaining
//! HTTPS hosts stay encrypted and are filtered by domain rules.

use std::collections::{BTreeSet, HashMap};

use crate::limits::MAX_APPS_WITH_PAGES;

use super::fresh;

/// Distinct fresh pins needed to infer that a VPN app rejects the user CA.
const UNTRUSTED_APP_HOSTS: usize = 3;

pub(super) enum Trust {
    Accepted,
    Untrusted(u64),
}

#[derive(Default)]
pub(super) struct AppTrust {
    packages: HashMap<String, Trust>,
}

impl AppTrust {
    pub(super) fn remember(&mut self, package: &str, trust: Trust, now: u64) {
        if let Some(current) = self.packages.get_mut(package) {
            *current = trust;
            return;
        }
        if self.packages.len() >= MAX_APPS_WITH_PAGES {
            self.packages
                .retain(|_, trust| !matches!(trust, Trust::Untrusted(when) if !fresh(*when, now)));
        }
        if self.packages.len() < MAX_APPS_WITH_PAGES {
            self.packages.insert(package.to_owned(), trust);
        }
    }

    pub(super) fn pinned(&mut self, package: &str, hosts: &HashMap<String, u64>, now: u64) {
        if matches!(self.packages.get(package), Some(Trust::Accepted)) {
            return;
        }
        let count = hosts
            .values()
            .filter(|&&when| fresh(when, now))
            .take(UNTRUSTED_APP_HOSTS)
            .count();
        if count == UNTRUSTED_APP_HOSTS {
            self.remember(package, Trust::Untrusted(now), now);
        }
    }

    pub(super) fn is_untrusted(&self, package: &str, now: u64) -> bool {
        matches!(self.packages.get(package), Some(Trust::Untrusted(when)) if fresh(*when, now))
    }

    pub(super) fn forget(&mut self, package: &str) -> bool {
        self.packages.remove(package).is_some()
    }

    pub(super) fn keep_only(&mut self, packages: &BTreeSet<&str>) {
        self.packages
            .retain(|package, _| packages.contains(package.as_str()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::KEEP;

    #[test]
    fn only_fresh_pins_count_and_vpn_fallback_expires() {
        let mut trust = AppTrust::default();
        let mut hosts = HashMap::from([
            ("a.example".to_owned(), 0),
            ("b.example".to_owned(), KEEP),
            ("c.example".to_owned(), KEEP),
        ]);
        trust.pinned("com.app", &hosts, KEEP);
        assert!(!trust.is_untrusted("com.app", KEEP));
        hosts.insert("a.example".to_owned(), KEEP);
        trust.pinned("com.app", &hosts, KEEP);
        assert!(trust.is_untrusted("com.app", 2 * KEEP - 1));
        assert!(!trust.is_untrusted("com.app", 2 * KEEP));
    }

    #[test]
    fn vpn_app_trust_is_bounded_and_expired_entries_free_space() {
        let mut trust = AppTrust::default();
        trust.remember("com.expiring", Trust::Untrusted(0), 0);
        for n in 1..MAX_APPS_WITH_PAGES {
            trust.remember(&format!("com.app{n}"), Trust::Accepted, 0);
        }
        trust.remember("com.extra", Trust::Accepted, KEEP - 1);
        assert_eq!(trust.packages.len(), MAX_APPS_WITH_PAGES);
        assert!(!trust.packages.contains_key("com.extra"));
        trust.remember("com.extra", Trust::Accepted, KEEP);
        assert_eq!(trust.packages.len(), MAX_APPS_WITH_PAGES);
        assert!(!trust.packages.contains_key("com.expiring"));
        assert!(trust.packages.contains_key("com.extra"));
    }
}
