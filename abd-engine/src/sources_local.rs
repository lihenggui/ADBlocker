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

//! Local filter list imports (`local://<id>`), stored as untrusted user lists.

use std::collections::HashSet;

use anyhow::{Context as _, Result, bail};

use crate::files;
use crate::list_files::{MAX_LIST, check_growth};
use crate::list_url::{LOCAL_SCHEME, file_name, is_local, valid_local};
use crate::malformed::Malformed;
use crate::paths::Paths;
use crate::sources::{self, Info, RULE_COUNT_FORMAT};

const MAX_LOCAL_ID: usize = 64;

/// Normalizes a local list name into a valid `local://<id>` URL.
pub fn local_url(name: &str) -> Result<String> {
    let raw = name.trim();
    let candidate = if is_local(raw) {
        raw.to_owned()
    } else {
        let slug: String = raw
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '-'
                }
            })
            .take(MAX_LOCAL_ID)
            .collect();
        let slug = slug.trim_matches(|c| matches!(c, '.' | '_' | '-'));
        let slug = slug.replace("..", "-");
        format!("{LOCAL_SCHEME}{slug}")
    };
    if !valid_local(&candidate) {
        bail!(Malformed(format!("invalid local list name: {name:?}")));
    }
    Ok(candidate)
}

fn unique_local_url(base: &str, existing: &HashSet<&str>) -> String {
    if !existing.contains(base) {
        return base.to_owned();
    }
    let stem = base.strip_prefix(LOCAL_SCHEME).unwrap_or(base);
    for n in 2u32..=10_000 {
        let suffix = format!("-{n}");
        let keep = MAX_LOCAL_ID.saturating_sub(suffix.len());
        let prefix = stem[..stem.len().min(keep)].trim_end_matches(['.', '_', '-']);
        let prefix = if prefix.is_empty() { "list" } else { prefix };
        let candidate = format!("{LOCAL_SCHEME}{prefix}{suffix}");
        if valid_local(&candidate) && !existing.contains(candidate.as_str()) {
            return candidate;
        }
    }
    base.to_owned()
}

/// Imports a local filter list from `body` under a distinct `local://<id>`,
/// enforcing the per-list and combined collection size budgets, and enables it
/// in `sources`. Rolls back the written list file if metadata or subscription
/// publication fails so an unsubscribed `.txt` file is never left active.
pub fn import_local(paths: &Paths, name: &str, body: &str) -> Result<String> {
    let base = local_url(name)?;
    if body.len() > MAX_LIST {
        bail!(Malformed(format!(
            "local filter list exceeds the {} MiB limit",
            MAX_LIST >> 20
        )));
    }
    let _lock = files::lock(&paths.sources())?;
    let dir = paths.lists();
    std::fs::create_dir_all(&dir)?;

    let text = sources::configured(paths)?;
    let existing: HashSet<&str> = text
        .lines()
        .map(|line| line.trim().trim_start_matches('#'))
        .collect();
    let url = unique_local_url(&base, &existing);

    let dest = dir.join(file_name(&url));
    check_growth(&[&dir, &paths.rules()], &[&dest], body.len())
        .context("checking filter list storage budget")?;

    let mut next = text;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(&url);
    next.push('\n');
    if next.len() > sources::MAX_FILE {
        bail!(Malformed(
            "subscription file exceeds its size limit".to_owned()
        ));
    }

    let info_dir = paths.list_info();
    let info_path = sources::info_file(&info_dir, &url);
    let info = Info {
        url: url.clone(),
        title: sources::title(body).or_else(|| url.strip_prefix(LOCAL_SCHEME).map(str::to_owned)),
        rules: Some(crate::rule::count(body)),
        rules_format: RULE_COUNT_FORMAT,
        updated: Some(crate::clock::now()),
        error: None,
        failure: None,
        validator: None,
        includes: None,
    };

    files::replace(&dest, body.as_bytes())?;
    if let Err(err) = sources::write_info(&info_dir, &info)
        .and_then(|()| files::replace(&paths.sources(), next.as_bytes()).map_err(Into::into))
    {
        let _ = files::remove_if_present(&dest);
        let _ = files::remove_if_present(&info_path);
        return Err(err);
    }
    Ok(url)
}
