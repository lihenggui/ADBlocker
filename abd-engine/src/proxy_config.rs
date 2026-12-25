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

//! VPN-mode outbound proxy chaining configuration (`<data>/proxy`).
//!
//! Credentials stay strictly in the private data directory, are never logged,
//! never exported in portable backups, and are omitted from JSON status output.

use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::files;
use crate::malformed::Malformed;

pub const MAX_FILE: usize = 8192;
const MAX_HOST_LEN: usize = 255;
const MAX_CRED_LEN: usize = 255;
const MAX_BYPASS: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    #[default]
    Off,
    Socks5,
    Http,
}

impl ProxyMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Socks5 => "socks5",
            Self::Http => "http",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProxyConfig {
    pub mode: ProxyMode,
    pub host: Option<String>,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub bypass: Vec<String>,
    pub udp_direct_fallback: bool,
}

/// Wire representation emitted by `abd proxy --json`: never exposes raw passwords.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyConfigView {
    pub mode: ProxyMode,
    pub host: Option<String>,
    pub port: u16,
    pub username: Option<String>,
    pub has_password: bool,
    pub bypass: Vec<String>,
    pub udp_direct_fallback: bool,
}

impl ProxyConfig {
    pub fn is_enabled(&self) -> bool {
        self.mode != ProxyMode::Off && self.host.is_some() && self.port != 0
    }

    pub fn view(&self) -> ProxyConfigView {
        ProxyConfigView {
            mode: self.mode,
            host: self.host.clone(),
            port: self.port,
            username: self.username.clone(),
            has_password: self.password.as_deref().is_some_and(|p| !p.is_empty()),
            bypass: self.bypass.clone(),
            udp_direct_fallback: self.udp_direct_fallback,
        }
    }

    /// Whether traffic to `dst` should bypass the outbound proxy and connect directly.
    pub fn should_bypass(&self, dst: IpAddr) -> bool {
        if is_local_or_private(dst) {
            return true;
        }
        self.bypass
            .iter()
            .any(|entry| matches_bypass_entry(entry, dst))
    }

    pub fn try_load(path: &Path) -> Result<Self> {
        let text = files::read_text(path, MAX_FILE)?;
        if text.is_empty() {
            return Ok(Self::default());
        }
        parse(&text)
    }

    pub fn validate(&self) -> Result<()> {
        if self.mode != ProxyMode::Off {
            let host = self
                .host
                .as_deref()
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .ok_or_else(|| Malformed("proxy host is required when proxy is enabled".into()))?;
            validate_host(host)?;
            if self.port == 0 {
                bail!(Malformed("proxy port must be between 1 and 65535".into()));
            }
        } else if let Some(host) = self.host.as_deref().filter(|h| !h.is_empty()) {
            validate_host(host)?;
        }
        if let Some(user) = &self.username {
            validate_cred(user, "username")?;
        }
        if let Some(pass) = &self.password {
            validate_cred(pass, "password")?;
        }
        if self.bypass.len() > MAX_BYPASS {
            bail!(Malformed(format!(
                "too many proxy bypass entries (limit is {MAX_BYPASS})"
            )));
        }
        for entry in &self.bypass {
            validate_bypass(entry)?;
        }
        Ok(())
    }

    pub fn format_checked(&self) -> Result<String> {
        self.validate()?;
        let mut out = String::new();
        writeln!(out, "mode {}", self.mode.as_str())?;
        if let Some(host) = self
            .host
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
        {
            writeln!(out, "host {host}")?;
        }
        if self.port != 0 {
            writeln!(out, "port {}", self.port)?;
        }
        if let Some(user) = self.username.as_deref().filter(|u| !u.is_empty()) {
            writeln!(out, "username {user}")?;
        }
        if let Some(pass) = self.password.as_deref().filter(|p| !p.is_empty()) {
            writeln!(out, "password {pass}")?;
        }
        if !self.bypass.is_empty() {
            writeln!(out, "bypass {}", self.bypass.join(","))?;
        }
        writeln!(out, "udp-direct-fallback {}", self.udp_direct_fallback)?;
        if out.len() > MAX_FILE {
            bail!(Malformed("proxy configuration exceeds size limit".into()));
        }
        Ok(out)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = self.format_checked()?;
        let _lock = files::lock(path).context("locking proxy config")?;
        files::replace(path, text.as_bytes()).context("writing proxy config")
    }

    pub fn update(path: &Path, edit: impl FnOnce(&mut Self) -> Result<()>) -> Result<Self> {
        let _lock = files::lock(path).context("locking proxy config")?;
        let text = files::read_text(path, MAX_FILE)?;
        let mut config = if text.is_empty() {
            Self::default()
        } else {
            parse(&text)?
        };
        edit(&mut config)?;
        let text = config.format_checked()?;
        files::replace(path, text.as_bytes()).context("writing proxy config")?;
        Ok(config)
    }
}

fn parse(text: &str) -> Result<ProxyConfig> {
    let mut cfg = ProxyConfig::default();
    for (idx, raw) in text.lines().enumerate() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        // Preserve leading and trailing spaces in credentials after the key delimiter.
        let line = raw.trim_end_matches(['\r', '\n']).trim_start();
        let Some((key, value)) = line.split_once(' ') else {
            bail!("proxy config line {}: expected key value", idx + 1);
        };
        match key {
            "mode" => {
                cfg.mode = match value.trim() {
                    "off" => ProxyMode::Off,
                    "socks5" => ProxyMode::Socks5,
                    "http" => ProxyMode::Http,
                    _ => bail!("proxy config line {}: invalid mode", idx + 1),
                };
            }
            "host" => {
                let host = value.trim();
                if !host.is_empty() {
                    cfg.host = Some(host.to_owned());
                }
            }
            "port" => {
                cfg.port = value
                    .trim()
                    .parse()
                    .with_context(|| format!("proxy config line {}: invalid port", idx + 1))?;
            }
            "username" => {
                if !value.is_empty() {
                    cfg.username = Some(value.to_owned());
                }
            }
            "password" => {
                if !value.is_empty() {
                    cfg.password = Some(value.to_owned());
                }
            }
            "bypass" => {
                cfg.bypass = value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            "udp-direct-fallback" => {
                cfg.udp_direct_fallback = match value.trim() {
                    "true" | "on" | "1" => true,
                    "false" | "off" | "0" => false,
                    _ => bail!("proxy config line {}: invalid boolean", idx + 1),
                };
            }
            _ => {}
        }
    }
    cfg.validate()?;
    Ok(cfg)
}

fn validate_host(host: &str) -> Result<()> {
    if host.len() > MAX_HOST_LEN
        || host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '/')
    {
        bail!(Malformed("invalid proxy host".into()));
    }
    Ok(())
}

fn validate_cred(value: &str, kind: &str) -> Result<()> {
    if value.len() > MAX_CRED_LEN || value.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        bail!(Malformed(format!("invalid proxy {kind}")));
    }
    Ok(())
}

fn validate_bypass(entry: &str) -> Result<()> {
    if entry.is_empty()
        || entry.len() > MAX_HOST_LEN
        || entry.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        bail!(Malformed("invalid proxy bypass entry".into()));
    }
    if parse_cidr(entry).is_some() || entry.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    bail!(Malformed("proxy bypass entry must be an IP or CIDR".into()))
}

fn parse_cidr(entry: &str) -> Option<(IpAddr, u8)> {
    let (addr_str, prefix_str) = entry.split_once('/')?;
    let addr: IpAddr = addr_str.parse().ok()?;
    let prefix: u8 = prefix_str.parse().ok()?;
    let max = match addr {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    (prefix <= max).then_some((addr, prefix))
}

fn matches_bypass_entry(entry: &str, dst: IpAddr) -> bool {
    if let Ok(ip) = entry.parse::<IpAddr>() {
        return ip == dst;
    }
    let Some((net, prefix)) = parse_cidr(entry) else {
        return false;
    };
    match (net, dst) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let mask = if prefix == 0 {
                0
            } else {
                !0u32 << (32 - prefix)
            };
            (u32::from(a) & mask) == (u32::from(b) & mask)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let mask = if prefix == 0 {
                0
            } else {
                !0u128 << (128 - prefix)
            };
            (u128::from(a) & mask) == (u128::from(b) & mask)
        }
        _ => false,
    }
}

fn is_local_or_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_local_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_local_v4(mapped);
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn is_local_v4(v4: Ipv4Addr) -> bool {
    let octets = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_broadcast()
        || v4.is_multicast()
        || v4.is_unspecified()
        || (octets[0] == 100 && (octets[1] & 0xc0) == 64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_proxy_config_and_redacts_password_in_view() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("proxy");
        assert_eq!(
            ProxyConfig::try_load(&path).unwrap(),
            ProxyConfig::default()
        );

        let updated = ProxyConfig::update(&path, |cfg| {
            cfg.mode = ProxyMode::Socks5;
            cfg.host = Some("127.0.0.1".into());
            cfg.port = 1080;
            cfg.username = Some("alice".into());
            cfg.password = Some("s3cr3t".into());
            cfg.bypass = vec!["203.0.113.0/24".into()];
            cfg.udp_direct_fallback = true;
            Ok(())
        })
        .unwrap();

        assert_eq!(ProxyConfig::try_load(&path).unwrap(), updated);
        let view = updated.view();
        assert!(view.has_password);
        let json = serde_json::to_string(&view).unwrap();
        assert!(!json.contains("s3cr3t"));
    }

    #[test]
    fn bypasses_private_lan_and_configured_cidrs() {
        let cfg = ProxyConfig {
            mode: ProxyMode::Socks5,
            host: Some("127.0.0.1".into()),
            port: 1080,
            bypass: vec!["203.0.113.0/24".into(), "2001:db8::/32".into()],
            ..ProxyConfig::default()
        };
        assert!(cfg.should_bypass(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5))));
        assert!(cfg.should_bypass(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))));
        assert!(cfg.should_bypass(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42))));
        assert!(!cfg.should_bypass(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1))));
        assert!(cfg.should_bypass("2001:db8::1".parse().unwrap()));
        assert!(!cfg.should_bypass("2606:4700:4700::1111".parse().unwrap()));
    }

    #[test]
    fn preserves_leading_and_trailing_spaces_in_proxy_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("proxy");
        let saved = ProxyConfig {
            mode: ProxyMode::Http,
            host: Some("127.0.0.1".into()),
            port: 8080,
            username: Some(" alice ".into()),
            password: Some(" p@ss ".into()),
            ..ProxyConfig::default()
        };
        saved.save(&path).unwrap();
        assert_eq!(ProxyConfig::try_load(&path).unwrap(), saved);

        let all_spaces = ProxyConfig {
            password: Some("   ".into()),
            ..saved
        };
        all_spaces.save(&path).unwrap();
        assert_eq!(ProxyConfig::try_load(&path).unwrap(), all_spaces);
    }

    #[test]
    fn an_invalid_bypass_entry_is_not_quoted_in_the_error() {
        for entry in ["192.168.10.0/99", "proxy.example"] {
            let error = parse(&format!("bypass {entry}\n")).unwrap_err();
            assert!(!format!("{error:#}").contains(entry), "{error:#}");
        }
    }

    #[test]
    fn rejects_invalid_proxy_settings_as_malformed() {
        let invalid = ProxyConfig {
            mode: ProxyMode::Http,
            host: None,
            port: 8080,
            ..ProxyConfig::default()
        };
        assert!(invalid.validate().unwrap_err().is::<Malformed>());
    }
}
