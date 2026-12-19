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

//! User-managed HTTPS decryption exclusions and explicit force-include
//! overrides. Unlike `allow` (which skips both blocking and decryption),
//! an entry here only controls whether HTTPS connections are decrypted;
//! domain and DNS blocking still apply.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;

use anyhow::{Result, bail};

use crate::files;
use crate::host::{is_host, suffixes};
use crate::malformed::Malformed;

/// Maximum size of the user HTTPS exclusion file.
pub const MAX_USER_FILE: usize = 1 << 20;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserExclusions {
    excluded: BTreeSet<String>,
    included: BTreeSet<String>,
}

/// Outcome of checking user overrides for a host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UserDecision {
    Exclude,
    Include,
    None,
}

impl UserExclusions {
    pub fn try_load(file: &Path) -> io::Result<Self> {
        let text = files::read_text(file, MAX_USER_FILE)?;
        Ok(Self::parse(&text))
    }

    pub fn load(file: &Path) -> Self {
        Self::try_load(file).unwrap_or_default()
    }

    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        for line in text.lines() {
            if let Some((host, force_include)) = parse_entry(line) {
                if force_include {
                    out.excluded.remove(&host);
                    out.included.insert(host);
                } else {
                    out.included.remove(&host);
                    out.excluded.insert(host);
                }
            }
        }
        out
    }

    /// Most-specific domain suffix wins; on an exact tie, exclusion wins.
    pub(super) fn decide(&self, host: &str) -> UserDecision {
        for name in suffixes(host) {
            if self.excluded.contains(name) {
                return UserDecision::Exclude;
            }
            if self.included.contains(name) {
                return UserDecision::Include;
            }
        }
        UserDecision::None
    }

    /// Sorted list of persisted entries (`example.com` and `!example.com`).
    pub fn list(&self) -> Vec<String> {
        let mut entries: Vec<String> = self.excluded.iter().cloned().collect();
        entries.extend(self.included.iter().map(|h| format!("!{h}")));
        entries
    }

    pub fn format(&self) -> String {
        self.list()
            .into_iter()
            .map(|entry| format!("{entry}\n"))
            .collect()
    }

    pub fn edit(file: &Path, raw: &str, add: bool) -> Result<()> {
        let Some((host, force_include)) = parse_entry(raw) else {
            bail!(Malformed(format!("not an HTTPS exclusion host: {raw:?}")));
        };
        let _lock = files::lock(file)?;
        let mut set = Self::try_load(file)?;
        if add {
            if force_include {
                set.excluded.remove(&host);
                set.included.insert(host);
            } else {
                set.included.remove(&host);
                set.excluded.insert(host);
            }
        } else if force_include {
            set.included.remove(&host);
        } else {
            set.excluded.remove(&host);
        }
        Self::write_locked(file, &set)
    }

    pub fn format_checked(entries: &[String]) -> Result<String> {
        let mut set = Self::default();
        for raw in entries {
            let Some((host, force_include)) = parse_entry(raw) else {
                bail!(Malformed(format!("not an HTTPS exclusion host: {raw:?}")));
            };
            if force_include {
                set.excluded.remove(&host);
                set.included.insert(host);
            } else {
                set.included.remove(&host);
                set.excluded.insert(host);
            }
        }
        let text = set.format();
        if text.len() > MAX_USER_FILE {
            bail!("HTTPS exclusions file exceeds size limit");
        }
        Ok(text)
    }

    pub fn replace(file: &Path, entries: &[String]) -> Result<()> {
        let text = Self::format_checked(entries)?;
        let _lock = files::lock(file)?;
        files::replace_durable(file, text.as_bytes())?;
        Ok(())
    }

    fn write_locked(file: &Path, set: &Self) -> Result<()> {
        let text = set.format();
        if text.len() > MAX_USER_FILE {
            bail!("HTTPS exclusions file exceeds size limit");
        }
        files::replace_durable(file, text.as_bytes())?;
        Ok(())
    }
}

fn parse_entry(raw: &str) -> Option<(String, bool)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
        return None;
    }
    let (body, force_include) = match trimmed.strip_prefix('!') {
        Some(rest) => (rest, true),
        None => (trimmed, false),
    };
    let normalized = normalize_user_host(body)?;
    Some((normalized, force_include))
}

pub(super) fn normalize_user_host(raw: &str) -> Option<String> {
    let host = raw.trim_end_matches('.');
    if host.is_empty() || host.contains('*') || host.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    let ascii = if host.is_ascii() {
        is_host(host).then(|| host.to_ascii_lowercase())?
    } else {
        idna::domain_to_ascii_strict(host)
            .ok()
            .filter(|h| is_host(h))?
    };
    ascii.contains('.').then_some(ascii)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_exclusions_support_exclude_and_force_include_with_most_specific_precedence() {
        let set = UserExclusions::parse("bank.example\n!ads.bank.example\n!override.example\n");
        assert_eq!(set.decide("bank.example"), UserDecision::Exclude);
        assert_eq!(set.decide("api.bank.example"), UserDecision::Exclude);
        assert_eq!(set.decide("ads.bank.example"), UserDecision::Include);
        assert_eq!(set.decide("sub.ads.bank.example"), UserDecision::Include);
        assert_eq!(set.decide("override.example"), UserDecision::Include);
        assert_eq!(set.decide("other.example"), UserDecision::None);
    }

    #[test]
    fn editing_replaces_conflicting_polarity_and_rejects_invalid_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("https-exclusions");
        UserExclusions::edit(&file, "Bank.Example", true).unwrap();
        assert_eq!(UserExclusions::load(&file).list(), vec!["bank.example"]);

        UserExclusions::edit(&file, "!bank.example", true).unwrap();
        assert_eq!(UserExclusions::load(&file).list(), vec!["!bank.example"]);

        UserExclusions::edit(&file, "!bank.example", false).unwrap();
        assert!(UserExclusions::load(&file).list().is_empty());

        for bad in ["", "localhost", "1.2.3.4", "*.example.com", "bad host.com"] {
            assert!(UserExclusions::edit(&file, bad, true).is_err(), "{bad}");
        }
    }
}
