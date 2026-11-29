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

use anyhow::Result;

use super::{Ctx, changed, print_json, unknown};
use crate::exclusions::UserExclusions;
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
        _ => unknown(args),
    }
}
