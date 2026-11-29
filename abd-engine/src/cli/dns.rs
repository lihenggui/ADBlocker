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
use std::net::IpAddr;

use anyhow::{Result, bail};

use super::{Ctx, changed, print_json, unknown};
use crate::dns_config::{BlockResponse, DnsConfig, DnsMode};
use crate::malformed::Malformed;

pub(super) fn run(
    ctx: &Ctx<'_>,
    args: &[&str],
    _input: &mut dyn Read,
    out: &mut dyn Write,
) -> Result<()> {
    let Ctx { paths, host, .. } = *ctx;
    match args {
        ["dns"] => {
            let cfg = DnsConfig::try_load(&paths.dns())?;
            writeln!(out, "mode {:?}", cfg.mode)?;
            if let Some(server) = &cfg.server {
                writeln!(out, "server {server}")?;
            }
            writeln!(out, "block_response {:?}", cfg.block_response)?;
            writeln!(out, "cname_uncloaking {}", cfg.cname_uncloaking)?;
            writeln!(out, "block_dot_853 {}", cfg.block_dot_853)?;
            Ok(())
        }
        ["dns", "--json"] => {
            let cfg = DnsConfig::try_load(&paths.dns())?;
            print_json(out, &cfg)
        }
        ["dns", "reset"] => {
            DnsConfig::default().save(&paths.dns())?;
            changed(host)
        }
        ["dns", "set", rest @ ..] => {
            DnsConfig::update(&paths.dns(), |cfg| apply_flags(cfg, rest))?;
            changed(host)
        }
        _ => unknown(args),
    }
}

fn apply_flags(cfg: &mut DnsConfig, mut rest: &[&str]) -> Result<()> {
    if rest.is_empty() {
        bail!(Malformed("dns set requires at least one option".to_owned()));
    }
    while let Some((&flag, tail)) = rest.split_first() {
        let Some((&value, next)) = tail.split_first() else {
            bail!(Malformed(format!("missing value for {flag}")));
        };
        match flag {
            "--mode" => {
                cfg.mode = match value {
                    "system" => {
                        cfg.server = None;
                        cfg.bootstrap.clear();
                        DnsMode::System
                    }
                    "dot" => DnsMode::Dot,
                    "doh" => DnsMode::Doh,
                    _ => bail!(Malformed(format!("invalid DNS mode: {value:?}"))),
                };
            }
            "--server" => {
                cfg.server = if value.is_empty() {
                    None
                } else {
                    Some(value.to_owned())
                };
            }
            "--bootstrap" => {
                cfg.bootstrap = parse_bootstrap(value)?;
            }
            "--block-mode" => {
                cfg.block_response = match value {
                    "zero" => BlockResponse::Zero,
                    "nxdomain" => BlockResponse::Nxdomain,
                    "refused" => BlockResponse::Refused,
                    _ => bail!(Malformed(format!("invalid DNS block mode: {value:?}"))),
                };
            }
            "--cname" => {
                cfg.cname_uncloaking = parse_on_off(value, "--cname")?;
            }
            "--block-dot-853" => {
                cfg.block_dot_853 = parse_on_off(value, "--block-dot-853")?;
            }
            _ => bail!(Malformed(format!("unknown dns set option: {flag:?}"))),
        }
        rest = next;
    }
    Ok(())
}

fn parse_bootstrap(value: &str) -> Result<Vec<IpAddr>> {
    if value.trim().is_empty() {
        return Ok(Vec::new());
    }
    value
        .split(',')
        .map(|s| {
            s.trim()
                .parse::<IpAddr>()
                .map_err(|_| Malformed(format!("invalid bootstrap IP: {s:?}")).into())
        })
        .collect()
}

fn parse_on_off(value: &str, flag: &str) -> Result<bool> {
    match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => bail!(Malformed(format!("{flag} takes on or off"))),
    }
}
