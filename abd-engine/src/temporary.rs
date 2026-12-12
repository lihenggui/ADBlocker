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

//! App-scoped exceptions only for the lifetime of this engine.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use ring::rand::{SecureRandom, SystemRandom};

use crate::malformed::Malformed;
use crate::protocol_types::{
    TemporaryCommand as Command, TemporaryEntry as Entry, TemporaryIssue as Issue,
    TemporaryMode as Mode, TemporaryState as State,
};
use crate::{apps, host};

const LIMIT: usize = 64;
pub const MAX_INPUT: usize = 8192;

// Boottime advances through Android deep sleep and is unaffected by clock corrections.
fn elapsed_ms() -> u64 {
    use rustix::time::{ClockId, clock_gettime};
    let now = clock_gettime(ClockId::Boottime);
    now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000
}

pub fn parse(text: &str) -> Result<Command> {
    let invalid = || Malformed("invalid temporary exception".to_owned());
    if text.len() > MAX_INPUT {
        return Err(invalid().into());
    }
    let mut command: Command = serde_json::from_str(text).map_err(|_| invalid())?;
    match &mut command {
        Command::List => {}
        Command::Revoke { id } => {
            if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(invalid().into());
            }
        }
        Command::Grant {
            app,
            host,
            minutes,
            mode,
            address,
        } => {
            if apps::Identity::parse(app).is_none()
                || !matches!(*minutes, 5 | 15 | 60)
                || host.len() > 255
                || host.contains(['/', '@', '?', '#'])
            {
                return Err(invalid().into());
            }
            *host = host::canonical_authority(host, "https", 443)
                .filter(|a| !a.explicit_port)
                .ok_or_else(invalid)?
                .host;
            if *mode == Mode::AllowPath {
                let value = address.as_mut().ok_or_else(invalid)?;
                *value = path(value, host).ok_or_else(invalid)?;
            } else if address.is_some() {
                return Err(invalid().into());
            }
        }
    }
    Ok(command)
}

fn path(url: &str, host: &str) -> Option<String> {
    if url.len() > 1024
        || !url.bytes().all(|c| c.is_ascii_graphic())
        || url.contains(['?', '#', '\\', '@', '%'])
        || url.split('/').any(|p| p == "." || p == "..")
    {
        return None;
    }
    let canonical = host::canonical_http_url(url)?;
    let (_, tail) = canonical.split_once("://")?;
    let authority = tail.split_once('/')?.0;
    let port = authority.strip_prefix(host)?;
    (port.is_empty() || port.starts_with(':')).then_some(canonical)
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Effect {
    pub host: bool,
    pub skip_https: bool,
    pub https_path: bool,
    pub http_path: bool,
    pub path: bool,
}

struct Grant {
    entry: Entry,
    deadline: u64,
}

#[derive(Default)]
pub struct Temporary {
    active: AtomicBool,
    grants: Mutex<Vec<Grant>>,
}

impl Temporary {
    pub(crate) fn effect(&self, app: &str, host: &str, url: Option<&str>) -> Effect {
        if !self.active.load(Ordering::Acquire) {
            return Effect::default();
        }
        self.effect_at(app, host, url, elapsed_ms)
    }

    fn effect_at(
        &self,
        app: &str,
        host: &str,
        url: Option<&str>,
        now: impl FnOnce() -> u64,
    ) -> Effect {
        let mut grants = self.grants.lock().unwrap();
        let now = now();
        let mut effect = Effect::default();
        let path = url.map(|v| v.split_once('?').map_or(v, |(address, _)| address));
        grants.retain(|grant| {
            if grant.deadline <= now {
                return false;
            }
            let e = &grant.entry;
            if e.app == app && e.host == host {
                match e.mode {
                    Mode::AllowHost => effect.host = true,
                    Mode::SkipHttps => effect.skip_https = true,
                    Mode::AllowPath => {
                        if let Some(route) = &e.address {
                            effect.https_path |= route.starts_with("https://");
                            effect.http_path |= route.starts_with("http://");
                            effect.path |= Some(route.as_str()) == path;
                        }
                    }
                }
            }
            true
        });
        self.active.store(!grants.is_empty(), Ordering::Release);
        effect
    }

    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        let mut grants = self.grants.lock().unwrap();
        grants.retain(|grant| keep(&grant.entry.app));
        self.active.store(!grants.is_empty(), Ordering::Release);
    }

    pub(crate) fn apply(&self, command: Command, active: impl Fn(&str) -> bool) -> Result<State> {
        self.apply_at(command, active, elapsed_ms)
    }

    fn apply_at(
        &self,
        command: Command,
        active: impl Fn(&str) -> bool,
        now: impl FnOnce() -> u64,
    ) -> Result<State> {
        let mut grants = self.grants.lock().unwrap();
        let now = now();
        grants.retain(|grant| grant.deadline > now);
        let mut issue = None;
        match command {
            Command::List => {}
            Command::Revoke { id } => grants.retain(|grant| grant.entry.id != id),
            Command::Grant {
                app,
                host,
                mode,
                address,
                minutes,
            } => {
                let same = |e: &Entry| e.app == app && e.host == host;
                let https_path =
                    |value: Option<&str>| value.is_some_and(|v| v.starts_with("https://"));
                if !active(&app) {
                    issue = Some(Issue::Inactive);
                } else if grants.iter().any(|g| {
                    let e = &g.entry;
                    same(e)
                        && ((mode == Mode::SkipHttps && https_path(e.address.as_deref()))
                            || (e.mode == Mode::SkipHttps && https_path(address.as_deref())))
                }) {
                    issue = Some(Issue::Conflict);
                } else {
                    let previous = grants.iter().position(|g| {
                        same(&g.entry) && mode == g.entry.mode && address == g.entry.address
                    });
                    if grants.len() >= LIMIT && previous.is_none() {
                        issue = Some(Issue::Full);
                    } else {
                        let id = new_id()?;
                        if let Some(i) = previous {
                            grants.remove(i);
                        }
                        let remaining_ms = u64::from(minutes) * 60_000;
                        grants.push(Grant {
                            deadline: now + remaining_ms,
                            entry: Entry {
                                id,
                                app,
                                host,
                                mode,
                                address,
                                remaining_ms,
                            },
                        });
                    }
                }
            }
        }
        self.active.store(!grants.is_empty(), Ordering::Release);
        let entries = grants
            .iter()
            .rev()
            .map(|g| Entry {
                remaining_ms: g.deadline - now,
                ..g.entry.clone()
            })
            .collect();
        Ok(State { entries, issue })
    }
}

fn new_id() -> Result<String> {
    let mut id = [0; 16];
    SystemRandom::new()
        .fill(&mut id)
        .map_err(|_| anyhow::anyhow!("temporary id unavailable"))?;
    Ok(format!("{:032x}", u128::from_le_bytes(id)))
}

#[cfg(test)]
mod tests;
