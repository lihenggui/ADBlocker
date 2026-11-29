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
use crate::malformed::Malformed;
use crate::stealth::StealthConfig;

pub(super) fn run(
    ctx: &Ctx<'_>,
    args: &[&str],
    _input: &mut dyn Read,
    out: &mut dyn Write,
) -> Result<()> {
    let Ctx { paths, host, .. } = *ctx;
    match args {
        ["stealth"] => {
            let cfg = StealthConfig::try_load(&paths.stealth())?;
            writeln!(out, "hide_referer {}", cfg.hide_referer)?;
            writeln!(out, "strip_tracking_params {}", cfg.strip_tracking_params)?;
            writeln!(out, "strip_client_data {}", cfg.strip_client_data)?;
            writeln!(out, "send_gpc {}", cfg.send_gpc)?;
            writeln!(
                out,
                "block_third_party_cookies {}",
                cfg.block_third_party_cookies
            )?;
            Ok(())
        }
        ["stealth", "--json"] => {
            let cfg = StealthConfig::try_load(&paths.stealth())?;
            print_json(out, &cfg)
        }
        ["stealth", "reset"] => {
            StealthConfig::default().save(&paths.stealth())?;
            changed(host)
        }
        ["stealth", "set", rest @ ..] => {
            StealthConfig::update(&paths.stealth(), |cfg| apply_flags(cfg, rest))?;
            changed(host)
        }
        _ => unknown(args),
    }
}

fn apply_flags(cfg: &mut StealthConfig, mut rest: &[&str]) -> Result<()> {
    if rest.is_empty() {
        bail!(Malformed(
            "stealth set requires at least one option".to_owned()
        ));
    }
    while let Some((&flag, tail)) = rest.split_first() {
        let Some((&value, next)) = tail.split_first() else {
            bail!(Malformed(format!("missing value for {flag}")));
        };
        let enabled = parse_on_off(value, flag)?;
        match flag {
            "--hide-referer" => cfg.hide_referer = enabled,
            "--strip-tracking-params" => cfg.strip_tracking_params = enabled,
            "--strip-client-data" => cfg.strip_client_data = enabled,
            "--send-gpc" => cfg.send_gpc = enabled,
            "--block-third-party-cookies" => cfg.block_third_party_cookies = enabled,
            _ => bail!(Malformed(format!("unknown stealth set option: {flag:?}"))),
        }
        rest = next;
    }
    Ok(())
}

fn parse_on_off(value: &str, flag: &str) -> Result<bool> {
    match value {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => bail!(Malformed(format!("{flag} takes on or off, got {value:?}"))),
    }
}
