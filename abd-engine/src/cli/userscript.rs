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
use crate::{files, userscript};

pub(super) fn run(
    ctx: &Ctx<'_>,
    args: &[&str],
    input: &mut dyn Read,
    out: &mut dyn Write,
) -> Result<()> {
    let Ctx { paths, host, .. } = *ctx;
    let dir = paths.userscripts();
    match args {
        ["userscripts"] => {
            for script in userscript::list(&dir)? {
                let state = if script.enabled { "on " } else { "off" };
                writeln!(out, "{state} {}  {}", script.id, script.name)?;
            }
            Ok(())
        }
        ["userscripts", "--json"] => print_json(out, &userscript::list(&dir)?),
        ["userscript", "import", name] => {
            let body = files::read_limited(input, userscript::MAX_SCRIPT_BYTES)?;
            let summary = userscript::import(&dir, name, &body)?;
            changed(host)?;
            writeln!(out, "{}", summary.id)?;
            Ok(())
        }
        ["userscript", "import", name, "--json"] => {
            let body = files::read_limited(input, userscript::MAX_SCRIPT_BYTES)?;
            let summary = userscript::import(&dir, name, &body)?;
            changed(host)?;
            print_json(out, &summary)
        }
        ["userscript", "enable", id] => {
            userscript::set_enabled(&dir, id, true)?;
            changed(host)
        }
        ["userscript", "disable", id] => {
            userscript::set_enabled(&dir, id, false)?;
            changed(host)
        }
        ["userscript", "remove", id] => {
            userscript::remove(&dir, id)?;
            changed(host)
        }
        _ => unknown(args),
    }
}
