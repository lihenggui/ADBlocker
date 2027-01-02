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

//! Hosts an app refused our certificate for when it may still have gone by
//! roots it read before it was given ours.
//!
//! Such a refusal does not show that the host is pinned, and decrypting the
//! next connection would likely lose that one too. The host is passed
//! through for [`TIME`] and then decrypted again. Kept in memory only.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::MAX_PER_PACKAGE;

/// How long a host is held: longer than an app is `Trusting::Newly` after a
/// late mount, so that the next refusal can count as a pin.
const TIME: Duration = Duration::from_secs(30);
/// The most hosts held for all apps. With no room, a host is not held and
/// its next connection is decrypted.
const MAX_HELD: usize = 1024;

/// When each host was refused, by app.
#[derive(Default)]
pub(super) struct Holds(HashMap<String, HashMap<String, Instant>>);

impl Holds {
    pub fn add(&mut self, package: &str, host: &str, now: Instant) {
        self.0.retain(|_, hosts| {
            hosts.retain(|_, since| is_held(*since, now));
            !hosts.is_empty()
        });
        let all: usize = self.0.values().map(HashMap::len).sum();
        let own = self.0.get(package).map_or(0, HashMap::len);
        if all < MAX_HELD && own < MAX_PER_PACKAGE {
            self.0
                .entry(package.to_owned())
                .or_default()
                .insert(host.to_owned(), now);
        }
    }

    pub fn has(&self, package: &str, host: &str, now: Instant) -> bool {
        self.0
            .get(package)
            .and_then(|hosts| hosts.get(host))
            .is_some_and(|&since| is_held(since, now))
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&str, &str) -> bool) {
        self.0.retain(|package, hosts| {
            hosts.retain(|host, _| keep(package, host));
            !hosts.is_empty()
        });
    }
}

fn is_held(since: Instant, now: Instant) -> bool {
    now.duration_since(since) < TIME
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_is_held_for_its_app_until_the_time_is_over() {
        let mut holds = Holds::default();
        let now = Instant::now();
        holds.add("com.app", "a.example", now);
        assert!(holds.has("com.app", "a.example", now + TIME / 2));
        assert!(!holds.has("com.app", "a.example", now + TIME));
        assert!(!holds.has("com.app", "b.example", now));
        assert!(!holds.has("com.other", "a.example", now));
    }

    #[test]
    fn the_hosts_held_are_bounded_for_each_app_and_in_all() {
        let mut holds = Holds::default();
        let now = Instant::now();
        for n in 0..=MAX_PER_PACKAGE {
            holds.add("com.app", &format!("{n}.example"), now);
        }
        assert_eq!(holds.0["com.app"].len(), MAX_PER_PACKAGE);
        for n in 0..MAX_HELD {
            holds.add(&format!("com.app{n}"), "a.example", now);
        }
        assert_eq!(holds.0.values().map(HashMap::len).sum::<usize>(), MAX_HELD);

        holds.add("com.later", "a.example", now + TIME);
        assert_eq!(holds.0.len(), 1, "what is over makes room");
        assert!(holds.has("com.later", "a.example", now + TIME));
    }
}
