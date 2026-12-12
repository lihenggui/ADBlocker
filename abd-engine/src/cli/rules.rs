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

use std::collections::HashSet;
use std::io::{Read, Write};

use anyhow::{Context as _, Result, bail};

use super::{Ctx, print_json, unknown};
use crate::list_files::{MAX_LIST, check_growth};
use crate::malformed::Malformed;
use crate::paths::Paths;
use crate::protocol::{RuleEdit, RulePreview, RuleTrial};
use crate::{files, rulecheck};

pub(super) fn run(
    ctx: &Ctx<'_>,
    args: &[&str],
    input: &mut dyn Read,
    out: &mut dyn Write,
) -> Result<()> {
    let Ctx { paths, host, .. } = *ctx;
    match args {
        ["rules", "get"] => {
            let text = files::read_text(&paths.user_rules(), MAX_LIST)?;
            write!(out, "{text}")?;
            Ok(())
        }
        ["rules", "set"]
        | ["rules", "append"]
        | ["rules", "append", "--unique", ..]
        | ["rules", "remove", ..] => {
            let mode = match args {
                ["rules", "set"] => RulesWrite::Replace,
                ["rules", "append"] => RulesWrite::Append,
                ["rules", "append", "--unique"] | ["rules", "append", "--unique", "--json"] => {
                    RulesWrite::AppendUnique
                }
                ["rules", "remove"] | ["rules", "remove", "--json"] => RulesWrite::Remove,
                _ => return unknown(args),
            };
            let changed = write_rules(paths, stdin(input)?, mode)?;
            if changed {
                host.reload();
            }
            if args.last() == Some(&"--json") {
                return print_json(out, &RuleEdit { changed });
            }
            Ok(())
        }
        ["rules", "preview", "--json"] => preview(input, out),
        ["rules", "check"] => {
            for issue in rulecheck::check(&stdin(input)?, rulecheck::SourcePermissions::USER).issues
            {
                writeln!(
                    out,
                    "{}: {:?} ({}): {}",
                    issue.line, issue.kind, issue.reason, issue.text
                )?;
            }
            Ok(())
        }
        ["rules", "check", "--json"] => print_json(
            out,
            &rulecheck::check(&stdin(input)?, rulecheck::SourcePermissions::USER),
        ),
        _ => unknown(args),
    }
}

fn preview(input: &mut dyn Read, out: &mut dyn Write) -> Result<()> {
    // Serialization errors can quote the rule or request. Keep both out of diagnostics.
    let malformed = || Malformed("expected a single rule and recorded request".to_owned());
    let text = files::read_limited(input, 32 * 1024).map_err(|_| malformed())?;
    let trial: RuleTrial = serde_json::from_str(&text).map_err(|_| malformed())?;
    if !trial.valid() {
        return Err(malformed().into());
    }
    let matched = crate::diagnostics::preview::matches(&trial)?;
    print_json(out, &RulePreview { matched })
}

/// The largest input taken: that of a list.
fn stdin(input: &mut dyn Read) -> Result<String> {
    files::read_limited(input, MAX_LIST).context("standard input")
}

enum RulesWrite {
    Replace,
    Append,
    AppendUnique,
    Remove,
}

/// Reads and changes user.txt under the same lock for CLI processes and VPN commands.
fn write_rules(paths: &Paths, input: String, mode: RulesWrite) -> Result<bool> {
    std::fs::create_dir_all(paths.rules())?;
    let _lock = files::lock(&paths.settings())?;
    let file = paths.user_rules();
    let dirs = [&*paths.lists(), &*paths.rules()];
    if matches!(mode, RulesWrite::Replace) {
        check_growth(&dirs, &[&file], input.len())?;
        files::replace(&file, input.as_bytes())?;
        return Ok(true);
    }
    let mut current = files::read_text(&file, MAX_LIST)?;
    if matches!(mode, RulesWrite::Remove) {
        // A blank line in the input names no rule; the user's blank lines stay.
        let requested: HashSet<_> = input
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let kept: String = current
            .split_inclusive('\n')
            .filter(|line| !requested.contains(line.trim()))
            .collect();
        if kept.len() == current.len() {
            return Ok(false);
        }
        files::replace(&file, kept.as_bytes())?;
        return Ok(true);
    }
    if matches!(mode, RulesWrite::AppendUnique) {
        let rule = input.trim();
        if rule.is_empty() || rule.lines().count() != 1 {
            bail!("expected one rule");
        }
        if current.lines().any(|line| line.trim() == rule) {
            return Ok(false);
        }
    }
    if input.is_empty() {
        return Ok(false);
    }
    let separator = !current.is_empty() && !current.ends_with('\n');
    if current.len() + usize::from(separator) + input.len() > MAX_LIST {
        bail!("combined rules exceed the size limit");
    }
    if separator {
        current.push('\n');
    }
    current.push_str(&input);
    check_growth(&dirs, &[&file], current.len())?;
    files::replace(&file, current.as_bytes())?;
    Ok(true)
}
