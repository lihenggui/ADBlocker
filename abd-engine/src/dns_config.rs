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

//! DNS upstream and blocking configuration (`<data>/dns`).

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::files;
use crate::malformed::Malformed;

/// Hard ceiling on the persisted JSON configuration file.
pub const MAX_FILE: usize = 8192;
const MAX_SERVER_LEN: usize = 256;
const MAX_BOOTSTRAP: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DnsMode {
    #[default]
    System,
    Dot,
    Doh,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockResponse {
    #[default]
    Zero,
    Nxdomain,
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsConfig {
    #[serde(default)]
    pub mode: DnsMode,
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub bootstrap: Vec<IpAddr>,
    #[serde(default)]
    pub block_response: BlockResponse,
    #[serde(default = "default_true")]
    pub cname_uncloaking: bool,
    #[serde(default)]
    pub block_dot_853: bool,
}

fn default_true() -> bool {
    true
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            mode: DnsMode::System,
            server: None,
            bootstrap: Vec::new(),
            block_response: BlockResponse::Zero,
            cname_uncloaking: true,
            block_dot_853: false,
        }
    }
}

/// Validated DoT server target (TLS SNI host + port).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DotTarget {
    pub host: String,
    pub port: u16,
}

/// Validated DoH server target (TLS host, port, and request path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DohTarget {
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl DnsConfig {
    /// Reads `<data>/dns` if present, returning defaults when absent.
    pub fn try_load(path: &Path) -> io::Result<Self> {
        let text = files::read_text(path, MAX_FILE)?;
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let cfg: Self = serde_json::from_str(&text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        cfg.validate()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(cfg)
    }

    /// Best-effort read falling back to defaults on missing or unreadable file.
    pub fn load(path: &Path) -> Self {
        Self::try_load(path).unwrap_or_default()
    }

    /// Validates and serializes this config without touching disk.
    pub fn format_checked(&self) -> Result<String> {
        self.validate()?;
        let mut json = serde_json::to_string_pretty(self)?;
        json.push('\n');
        ensure!(json.len() <= MAX_FILE, "DNS config exceeds size limit");
        Ok(json)
    }

    /// Validates and writes `<data>/dns` atomically.
    pub fn save(&self, path: &Path) -> Result<()> {
        let _lock = files::lock(path)?;
        let text = self.format_checked()?;
        files::replace_durable(path, text.as_bytes())?;
        Ok(())
    }

    /// Reads, modifies, validates and writes `<data>/dns` under a single lock.
    pub fn update(path: &Path, edit: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let _lock = files::lock(path)?;
        let mut cfg = Self::try_load(path)?;
        edit(&mut cfg)?;
        let text = cfg.format_checked()?;
        files::replace_durable(path, text.as_bytes())?;
        Ok(())
    }

    /// Checks every field for syntactic validity and safety invariants.
    pub fn validate(&self) -> Result<()> {
        if self.bootstrap.len() > MAX_BOOTSTRAP {
            bail!(Malformed(format!(
                "at most {MAX_BOOTSTRAP} bootstrap IP addresses are allowed"
            )));
        }
        for &ip in &self.bootstrap {
            if !valid_upstream_ip(ip) {
                bail!(Malformed(format!("invalid bootstrap IP address: {ip}")));
            }
        }
        match self.mode {
            DnsMode::System => {
                if let Some(server) = &self.server
                    && server.len() > MAX_SERVER_LEN
                {
                    bail!(Malformed("DNS server address is too long".to_owned()));
                }
            }
            DnsMode::Dot => {
                let target = self.dot_target()?;
                if target.host.parse::<IpAddr>().is_err() && self.bootstrap.is_empty() {
                    bail!(Malformed(
                        "DoT hostname requires at least one bootstrap IP address".to_owned()
                    ));
                }
            }
            DnsMode::Doh => {
                let target = self.doh_target()?;
                if target.host.parse::<IpAddr>().is_err() && self.bootstrap.is_empty() {
                    bail!(Malformed(
                        "DoH hostname requires at least one bootstrap IP address".to_owned()
                    ));
                }
            }
        }
        Ok(())
    }

    /// Parses the configured DoT server (`host` or `host:port`, default 853).
    pub fn dot_target(&self) -> Result<DotTarget> {
        let raw = self
            .server
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Malformed("DoT mode requires a server hostname".to_owned()))?;
        if raw.len() > MAX_SERVER_LEN || !raw.bytes().all(|b| b.is_ascii_graphic()) {
            bail!(Malformed("invalid DoT server address".to_owned()));
        }
        let stripped = raw.strip_prefix("tls://").unwrap_or(raw);
        let (host, port) = split_host_port(stripped, 853)?;
        validate_tls_host(&host)?;
        Ok(DotTarget { host, port })
    }

    /// Parses the configured DoH server (`https://host[:port]/path`).
    pub fn doh_target(&self) -> Result<DohTarget> {
        let raw = self
            .server
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| Malformed("DoH mode requires an https:// server URL".to_owned()))?;
        if raw.len() > MAX_SERVER_LEN || !raw.bytes().all(|b| b.is_ascii_graphic()) {
            bail!(Malformed("invalid DoH server URL".to_owned()));
        }
        let rest = raw
            .strip_prefix("https://")
            .ok_or_else(|| Malformed("DoH server must start with https://".to_owned()))?;
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/dns-query"),
        };
        if path.contains('?') || path.contains('#') {
            bail!(Malformed(
                "DoH server URL must not contain query or fragment".to_owned()
            ));
        }
        let (host, port) = split_host_port(authority, 443)?;
        validate_tls_host(&host)?;
        Ok(DohTarget {
            host,
            port,
            path: path.to_owned(),
        })
    }

    /// Returns resolved socket endpoints to connect to for the active encrypted mode.
    pub fn endpoints(&self, host: &str, port: u16) -> Vec<SocketAddr> {
        if !self.bootstrap.is_empty() {
            return self
                .bootstrap
                .iter()
                .map(|&ip| SocketAddr::new(ip, port))
                .collect();
        }
        host.parse::<IpAddr>()
            .ok()
            .filter(|&ip| valid_upstream_ip(ip))
            .map(|ip| vec![SocketAddr::new(ip, port)])
            .unwrap_or_default()
    }
}

fn split_host_port(authority: &str, default_port: u16) -> Result<(String, u16)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((ip, tail)) = rest.split_once(']') else {
            bail!(Malformed("unclosed IPv6 literal in DNS server".to_owned()));
        };
        let port = match tail {
            "" => default_port,
            t => t
                .strip_prefix(':')
                .and_then(|p| p.parse::<u16>().ok())
                .filter(|&p| p > 0)
                .ok_or_else(|| Malformed("invalid port in DNS server".to_owned()))?,
        };
        return Ok((ip.to_owned(), port));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => {
            let port = p
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| Malformed("invalid port in DNS server".to_owned()))?;
            (h, port)
        }
        _ => (authority, default_port),
    };
    Ok((host.to_ascii_lowercase(), port))
}

fn validate_tls_host(host: &str) -> Result<()> {
    if host.is_empty() || host.contains('/') {
        bail!(Malformed("invalid DNS server hostname".to_owned()));
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if !valid_upstream_ip(ip) {
            bail!(Malformed(format!("disallowed DNS server IP: {ip}")));
        }
        return Ok(());
    }
    if rustls::pki_types::ServerName::try_from(host).is_err() {
        bail!(Malformed(format!("invalid DNS server hostname: {host:?}")));
    }
    Ok(())
}

pub(crate) fn valid_upstream_ip(ip: IpAddr) -> bool {
    !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn defaults_and_round_trip_validate_dot_and_doh() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("dns");
        assert_eq!(DnsConfig::try_load(&file).unwrap(), DnsConfig::default());

        let dot = DnsConfig {
            mode: DnsMode::Dot,
            server: Some("dns.quad9.net".into()),
            bootstrap: vec![IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9))],
            block_response: BlockResponse::Nxdomain,
            cname_uncloaking: true,
            block_dot_853: true,
        };
        dot.save(&file).unwrap();
        assert_eq!(DnsConfig::try_load(&file).unwrap(), dot);
        assert_eq!(
            dot.dot_target().unwrap(),
            DotTarget {
                host: "dns.quad9.net".into(),
                port: 853,
            }
        );

        let doh = DnsConfig {
            mode: DnsMode::Doh,
            server: Some("https://cloudflare-dns.com/dns-query".into()),
            bootstrap: vec![
                IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
                IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111)),
            ],
            block_response: BlockResponse::Refused,
            cname_uncloaking: false,
            block_dot_853: false,
        };
        doh.save(&file).unwrap();
        assert_eq!(DnsConfig::try_load(&file).unwrap(), doh);
        assert_eq!(
            doh.doh_target().unwrap(),
            DohTarget {
                host: "cloudflare-dns.com".into(),
                port: 443,
                path: "/dns-query".into(),
            }
        );
    }

    #[test]
    fn rejects_hostname_without_bootstrap_and_loopback_ips() {
        let missing_bootstrap = DnsConfig {
            mode: DnsMode::Dot,
            server: Some("dns.google".into()),
            ..DnsConfig::default()
        };
        assert!(missing_bootstrap.validate().is_err());

        let loopback_bootstrap = DnsConfig {
            mode: DnsMode::Dot,
            server: Some("dns.google".into()),
            bootstrap: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            ..DnsConfig::default()
        };
        assert!(loopback_bootstrap.validate().is_err());

        let ip_literal_ok = DnsConfig {
            mode: DnsMode::Dot,
            server: Some("1.1.1.1".into()),
            ..DnsConfig::default()
        };
        assert!(ip_literal_ok.validate().is_ok());
    }
}
