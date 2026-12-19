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
use crate::exclusions::UserExclusions;
use crate::malformed::Malformed;
use crate::protocol;

pub(super) fn run(
    ctx: &Ctx<'_>,
    args: &[&str],
    _input: &mut dyn Read,
    out: &mut dyn Write,
) -> Result<()> {
    let Ctx { paths, host, .. } = *ctx;
    match args {
        ["https-exclusion", change @ ("add" | "remove"), entry] => {
            UserExclusions::edit(&paths.https_exclusions(), entry, *change == "add")?;
            changed(host)
        }
        ["https-exclusion", "list"] => {
            for entry in protocol::https_exclusions(paths)? {
                writeln!(out, "{entry}")?;
            }
            Ok(())
        }
        ["https-exclusion", "list", "--json"] => {
            print_json(out, &protocol::https_exclusions(paths)?)
        }
        ["https-exclusion", "bundled", rest @ ..] => run_bundled(paths, rest, out),
        _ => unknown(args),
    }
}

fn run_bundled(paths: &crate::paths::Paths, rest: &[&str], out: &mut dyn Write) -> Result<()> {
    let mut json = false;
    let mut source: Option<&str> = None;
    let mut query: Option<&str> = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--json" if !json => {
                json = true;
                i += 1;
            }
            "--source" if source.is_none() && i + 1 < rest.len() => {
                source = Some(rest[i + 1]);
                i += 2;
            }
            "--query" if query.is_none() && i + 1 < rest.len() => {
                query = Some(rest[i + 1]);
                i += 2;
            }
            _ => bail!(Malformed(
                "invalid https-exclusion bundled arguments".to_owned()
            )),
        }
    }
    let bundled = protocol::bundled_https_exclusions(paths, source, query)?;
    if json {
        print_json(out, &bundled)
    } else {
        for entry in &bundled.entries {
            writeln!(out, "{}\t{}", entry.source, entry.rule)?;
        }
        if bundled.matched > bundled.entries.len() {
            writeln!(
                out,
                "# showing {} of {} matches",
                bundled.entries.len(),
                bundled.matched
            )?;
        }
        if !bundled.ready {
            let ready_count = bundled.sources.iter().filter(|s| s.ready).count();
            writeln!(
                out,
                "# incomplete: {} of {} built-in lists ready",
                ready_count,
                bundled.sources.len()
            )?;
        }
        Ok(())
    }
}
