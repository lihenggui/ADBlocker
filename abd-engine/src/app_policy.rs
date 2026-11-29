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

//! Per-app filtering overrides (HTTPS decryption and cosmetic element hiding).
//!
//! Each line holds an app identity (`apps::Identity`) followed by one or more
//! `key=value` tokens (`https=off`, `cosmetic=off`). Entries with all defaults
//! enabled are omitted. Unknown keys or values are ignored for forward
//! compatibility.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::apps::Identity;
use crate::files;
use crate::malformed::Malformed;

/// Maximum size of the per-app policy file.
pub const MAX_FILE: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Https,
    Cosmetic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPolicy {
    pub https: bool,
    pub cosmetic: bool,
}

impl Default for AppPolicy {
    fn default() -> Self {
        Self {
            https: true,
            cosmetic: true,
        }
    }
}

impl AppPolicy {
    pub fn is_default(self) -> bool {
        self.https && self.cosmetic
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppPolicies {
    entries: BTreeMap<String, AppPolicy>,
}

impl AppPolicies {
    pub fn try_load(file: &Path) -> io::Result<Self> {
        let text = files::read_text(file, MAX_FILE)?;
        Ok(Self::parse(&text))
    }

    pub fn load(file: &Path) -> Self {
        Self::try_load(file).unwrap_or_default()
    }

    pub fn parse(text: &str) -> Self {
        let mut entries = BTreeMap::new();
        for line in text.lines() {
            let mut parts = line.split_ascii_whitespace();
            let Some(id) = parts
                .next()
                .filter(|token| Identity::parse(token).is_some())
            else {
                continue;
            };
            let mut policy = AppPolicy::default();
            for token in parts {
                match token {
                    "https=off" => policy.https = false,
                    "https=on" => policy.https = true,
                    "cosmetic=off" => policy.cosmetic = false,
                    "cosmetic=on" => policy.cosmetic = true,
                    _ => {}
                }
            }
            if !policy.is_default() {
                entries.insert(id.to_owned(), policy);
            }
        }
        Self { entries }
    }

    pub fn get(&self, identity: &str) -> AppPolicy {
        self.entries.get(identity).copied().unwrap_or_default()
    }

    pub fn https_enabled(&self, identity: &str) -> bool {
        self.get(identity).https
    }

    pub fn cosmetic_enabled(&self, identity: &str) -> bool {
        self.get(identity).cosmetic
    }

    pub fn entries(&self) -> &BTreeMap<String, AppPolicy> {
        &self.entries
    }

    pub fn format(&self) -> String {
        let mut out = String::new();
        for (id, policy) in &self.entries {
            if policy.is_default() {
                continue;
            }
            out.push_str(id);
            if !policy.https {
                out.push_str(" https=off");
            }
            if !policy.cosmetic {
                out.push_str(" cosmetic=off");
            }
            out.push('\n');
        }
        out
    }

    pub fn set(file: &Path, identity: &str, key: Key, enabled: bool) -> Result<()> {
        if Identity::parse(identity).is_none() {
            bail!(Malformed(format!("not an app identity: {identity:?}")));
        }
        let _lock = files::lock(file)?;
        let mut policies = Self::try_load(file)?;
        let entry = policies.entries.entry(identity.to_owned()).or_default();
        match key {
            Key::Https => entry.https = enabled,
            Key::Cosmetic => entry.cosmetic = enabled,
        }
        if entry.is_default() {
            policies.entries.remove(identity);
        }
        Self::write_locked(file, &policies)
    }

    pub fn format_checked(entries: &BTreeMap<String, AppPolicy>) -> Result<String> {
        let mut filtered = BTreeMap::new();
        for (id, policy) in entries {
            if Identity::parse(id).is_none() {
                bail!(Malformed(format!("not an app identity: {id:?}")));
            }
            if !policy.is_default() {
                filtered.insert(id.clone(), *policy);
            }
        }
        let text = Self { entries: filtered }.format();
        if text.len() > MAX_FILE {
            bail!("per-app policy file exceeds size limit");
        }
        Ok(text)
    }

    pub fn replace(file: &Path, entries: BTreeMap<String, AppPolicy>) -> Result<()> {
        let text = Self::format_checked(&entries)?;
        let _lock = files::lock(file)?;
        files::replace_durable(file, text.as_bytes())?;
        Ok(())
    }

    fn write_locked(file: &Path, policies: &Self) -> Result<()> {
        let text = policies.format();
        if text.len() > MAX_FILE {
            bail!("per-app policy file exceeds size limit");
        }
        files::replace_durable(file, text.as_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_app_overrides_default_on_and_drop_lines_when_restored() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app-policy");
        assert!(AppPolicies::load(&file).https_enabled("com.example.bank"));
        assert!(AppPolicies::load(&file).cosmetic_enabled("com.example.bank"));

        AppPolicies::set(&file, "com.example.bank", Key::Https, false).unwrap();
        AppPolicies::set(&file, "10:com.example.work", Key::Cosmetic, false).unwrap();
        AppPolicies::set(&file, "@com.example.shared", Key::Https, false).unwrap();
        AppPolicies::set(&file, "@com.example.shared", Key::Cosmetic, false).unwrap();

        let loaded = AppPolicies::try_load(&file).unwrap();
        assert!(!loaded.https_enabled("com.example.bank"));
        assert!(loaded.cosmetic_enabled("com.example.bank"));
        assert!(loaded.https_enabled("10:com.example.work"));
        assert!(!loaded.cosmetic_enabled("10:com.example.work"));
        assert!(!loaded.https_enabled("@com.example.shared"));
        assert!(!loaded.cosmetic_enabled("@com.example.shared"));

        AppPolicies::set(&file, "com.example.bank", Key::Https, true).unwrap();
        let loaded = AppPolicies::try_load(&file).unwrap();
        assert!(loaded.https_enabled("com.example.bank"));
        assert!(!loaded.entries().contains_key("com.example.bank"));
    }

    #[test]
    fn malformed_identity_is_rejected_without_touching_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app-policy");
        assert!(AppPolicies::set(&file, "bad app", Key::Https, false).is_err());
        assert!(!file.exists());
    }
}
