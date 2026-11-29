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

use std::io::{Read, Write};

use anyhow::{Result, bail};

use super::{Ctx, changed, print_json, unknown};
use crate::files;
use crate::malformed::Malformed;
use crate::proxy_config::{ProxyConfig, ProxyMode};

pub(super) fn run(
    ctx: &Ctx<'_>,
    args: &[&str],
    input: &mut dyn Read,
    out: &mut dyn Write,
) -> Result<()> {
    let Ctx { paths, host, .. } = *ctx;
    match args {
        ["proxy"] => {
            let cfg = ProxyConfig::try_load(&paths.proxy())?;
            writeln!(out, "mode {}", cfg.mode.as_str())?;
            if let Some(h) = &cfg.host {
                writeln!(out, "host {h}")?;
            }
            if cfg.port != 0 {
                writeln!(out, "port {}", cfg.port)?;
            }
            writeln!(out, "udp_direct_fallback {}", cfg.udp_direct_fallback)?;
            Ok(())
        }
        ["proxy", "--json"] => {
            let cfg = ProxyConfig::try_load(&paths.proxy())?;
            print_json(out, &cfg.view())
        }
        ["proxy", "reset"] => {
            ProxyConfig::default().save(&paths.proxy())?;
            changed(host)
        }
        ["proxy", "set", rest @ ..] => {
            let stdin_password = if rest.contains(&"--password-stdin") {
                let raw = files::read_limited(input, 512)?;
                Some(raw.trim_end_matches(['\r', '\n']).to_owned())
            } else {
                None
            };
            ProxyConfig::update(&paths.proxy(), |cfg| {
                apply_flags(cfg, rest, stdin_password.as_deref())
            })?;
            changed(host)
        }
        _ => unknown(args),
    }
}

fn apply_flags(
    cfg: &mut ProxyConfig,
    mut rest: &[&str],
    stdin_password: Option<&str>,
) -> Result<()> {
    if rest.is_empty() {
        bail!(Malformed("proxy set requires at least one option".into()));
    }
    let prev_endpoint = (cfg.mode, cfg.host.clone(), cfg.port);
    let mut password_explicit = false;
    let mut username_explicit = false;
    while let Some((&flag, tail)) = rest.split_first() {
        match flag {
            "--password-stdin" => {
                cfg.password = stdin_password.filter(|p| !p.is_empty()).map(str::to_owned);
                password_explicit = true;
                rest = tail;
                continue;
            }
            "--clear-password" => {
                cfg.password = None;
                password_explicit = true;
                rest = tail;
                continue;
            }
            _ => {}
        }
        let Some((&value, next)) = tail.split_first() else {
            bail!(Malformed(format!("missing value for {flag}")));
        };
        match flag {
            "--mode" => {
                cfg.mode = match value {
                    "off" => ProxyMode::Off,
                    "socks5" => ProxyMode::Socks5,
                    "http" => ProxyMode::Http,
                    _ => bail!(Malformed(format!("invalid proxy mode: {value:?}"))),
                };
            }
            "--host" => {
                let trimmed = value.trim();
                cfg.host = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            }
            "--port" => {
                cfg.port = value
                    .parse()
                    .map_err(|_| Malformed(format!("invalid proxy port: {value:?}")))?;
            }
            "--username" => {
                cfg.username = (!value.is_empty()).then(|| value.to_owned());
                username_explicit = true;
            }
            "--bypass" => {
                cfg.bypass = value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            "--udp-direct-fallback" => {
                cfg.udp_direct_fallback = match value {
                    "on" => true,
                    "off" => false,
                    _ => bail!(Malformed(format!(
                        "--udp-direct-fallback takes on or off, got {value:?}"
                    ))),
                };
            }
            _ => bail!(Malformed(format!("unknown proxy set option: {flag:?}"))),
        }
        rest = next;
    }
    // Never forward saved credentials to a different endpoint or protocol unless re-entered.
    if (cfg.mode, &cfg.host, cfg.port) != (prev_endpoint.0, &prev_endpoint.1, prev_endpoint.2) {
        if !password_explicit {
            cfg.password = None;
        }
        if !username_explicit {
            cfg.username = None;
        }
    }
    Ok(())
}
