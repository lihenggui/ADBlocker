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
use crate::{backup, files};

pub(super) fn run(
    ctx: &Ctx<'_>,
    args: &[&str],
    input: &mut dyn Read,
    out: &mut dyn Write,
) -> Result<()> {
    let Ctx {
        paths,
        host,
        defaults,
    } = *ctx;
    match args {
        ["backup", "export"] | ["backup", "export", "--json"] => {
            let json = backup::export_json(paths, defaults)?;
            writeln!(out, "{json}")?;
            Ok(())
        }
        ["backup", "import"] => {
            let raw = files::read_limited(input, backup::MAX_BACKUP_BYTES)?;
            let _ = backup::import(paths, &raw, |apps| host.filter_restorable_apps(apps))?;
            changed(host)
        }
        ["backup", "import", "--json"] => {
            let raw = files::read_limited(input, backup::MAX_BACKUP_BYTES)?;
            let summary = backup::import(paths, &raw, |apps| host.filter_restorable_apps(apps))?;
            changed(host)?;
            print_json(out, &summary)
        }
        _ => unknown(args),
    }
}
