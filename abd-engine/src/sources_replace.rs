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

//! Atomic replacement of a remote filter list subscription address.

use anyhow::{Result, bail};

use crate::files;
use crate::list_url::{current_address, previous_address, valid_https};
use crate::malformed::Malformed;
use crate::paths::Paths;
use crate::sources;

/// Atomically replaces `old_url` with `new_url` under the sources lock,
/// resolving any moved catalog alias before touching cached copies or checking
/// duplicates. Returns `(effective_url, active_files_changed)`.
pub fn replace(
    paths: &Paths,
    old_url: &str,
    new_url: &str,
    enabled: bool,
) -> Result<(String, bool)> {
    if !valid_https(old_url) {
        bail!(Malformed(format!(
            "not an https address of a list: {old_url:?}"
        )));
    }
    if !valid_https(new_url) {
        bail!(Malformed(format!(
            "not an https address of a list: {new_url:?}"
        )));
    }
    let _lock = files::lock(&paths.sources())?;
    let text = sources::configured(paths)?;
    let canonical_old = current_address(old_url);
    let canonical_new = current_address(new_url);
    let current = sources::parse(&text);
    let Some(existing) = current.iter().find(|s| s.url == canonical_old) else {
        bail!("not a source: {old_url}");
    };
    if canonical_old == canonical_new {
        if existing.enabled == enabled {
            return Ok((canonical_new.to_owned(), false));
        }
        let next = rewrite_replaced(&text, canonical_old, canonical_new, enabled);
        sources::validate_size(&next)?;
        if enabled {
            sources::check_restore_budget(paths, canonical_new)?;
            files::replace(&paths.sources(), next.as_bytes())?;
            restore_replacement_copy(paths, canonical_new)?;
        } else {
            sources::withdraw(paths, canonical_new, &next, true)?;
        }
        return Ok((canonical_new.to_owned(), true));
    }
    if current.iter().any(|s| s.url == canonical_new) {
        bail!(Malformed("subscription already exists".to_owned()));
    }
    let next = rewrite_replaced(&text, canonical_old, canonical_new, enabled);
    sources::validate_size(&next)?;
    if enabled {
        sources::check_restore_budget(paths, canonical_new)?;
    }
    sources::withdraw(paths, canonical_old, &next, false)?;
    if enabled {
        restore_replacement_copy(paths, canonical_new)?;
    } else {
        // Park any stale active copy for the destination (such as a previously
        // downloaded regional default) so a disabled replacement cannot filter.
        sources::withdraw(paths, canonical_new, &next, true)?;
    }
    Ok((canonical_new.to_owned(), true))
}

fn rewrite_replaced(text: &str, old_url: &str, new_url: &str, enabled: bool) -> String {
    let old_disabled = format!("#{old_url}");
    let new_removed = format!("#-{new_url}");
    let replacement = if enabled {
        new_url.to_owned()
    } else {
        format!("#{new_url}")
    };
    let is_old = |line: &str| {
        let trimmed = line.trim();
        trimmed == old_url || trimmed == old_disabled
    };
    let mut lines: Vec<String> = Vec::new();
    let mut replaced = false;
    for line in text.lines() {
        if line.trim() == new_removed {
            continue;
        }
        if is_old(line) {
            if !replaced {
                lines.push(replacement.clone());
                replaced = true;
            }
            continue;
        }
        lines.push(line.to_owned());
    }
    if !replaced {
        lines.push(replacement);
    }
    if old_url != new_url
        && sources::subscribed(crate::catalog::default_sources()).any(|d| d == old_url)
    {
        lines.push(format!("#-{old_url}"));
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn restore_replacement_copy(paths: &Paths, url: &str) -> Result<()> {
    let dir = paths.lists();
    let (address, disabled) = if sources::has_copy(&dir, url, "txt") {
        (url, sources::copy_path(&dir, url, "disabled"))
    } else {
        sources::preferred_copy(&dir, url, "disabled")
    };
    let _ = sources::restore_copy(&dir, address, &disabled)?;
    if sources::has_copy(&dir, url, "txt") && previous_address(url).is_some() {
        sources::prune_previous_copy(&dir, Some(&paths.list_info()), url)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list_url::file_name;

    #[test]
    fn replacing_with_legacy_alias_of_disabled_list_rejects_without_activating_cached_copy() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        std::fs::create_dir_all(paths.lists()).unwrap();

        let custom = "https://custom.example/list.txt";
        let old_mobile = "https://filters.adtidy.org/extension/ublock/filters/11.txt";
        let current_mobile = "https://filters.adtidy.org/android/filters/11.txt";

        sources::edit(&paths, custom, sources::Change::Add).unwrap();
        sources::edit(&paths, current_mobile, sources::Change::Disable).unwrap();
        let disabled_copy = paths
            .lists()
            .join(file_name(old_mobile))
            .with_extension("disabled");
        std::fs::write(&disabled_copy, "||ads.example^\n").unwrap();

        let err = replace(&paths, custom, old_mobile, true).unwrap_err();
        assert!(err.is::<Malformed>());
        // Neither the disabled copy nor the original custom subscription was disturbed.
        assert!(disabled_copy.is_file());
        assert!(!paths.lists().join(file_name(old_mobile)).is_file());
        let list = sources::read(&paths);
        assert!(list.iter().any(|s| s.url == custom && s.enabled));
        assert!(list.iter().any(|s| s.url == current_mobile && !s.enabled));
    }

    #[test]
    fn replacing_disabled_list_writes_replacement_disabled_and_removes_old() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let old_url = "https://old.example/list.txt";
        let new_url = "https://new.example/list.txt";
        sources::edit(&paths, old_url, sources::Change::Add).unwrap();
        sources::edit(&paths, old_url, sources::Change::Disable).unwrap();

        let (effective, changed) = replace(&paths, old_url, new_url, false).unwrap();
        assert_eq!(effective, new_url);
        assert!(changed);
        let list = sources::read(&paths);
        assert!(list.iter().all(|s| s.url != old_url));
        assert!(list.iter().any(|s| s.url == new_url && !s.enabled));
    }

    #[test]
    fn replacing_with_unsubscribed_legacy_alias_returns_current_catalog_address() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let custom = "https://custom.example/list.txt";
        let old_mobile = "https://filters.adtidy.org/extension/ublock/filters/11.txt";
        let current_mobile = "https://filters.adtidy.org/android/filters/11.txt";

        sources::edit(&paths, custom, sources::Change::Add).unwrap();
        sources::edit(&paths, current_mobile, sources::Change::Remove).unwrap();

        let (effective, changed) = replace(&paths, custom, old_mobile, true).unwrap();
        assert_eq!(effective, current_mobile);
        assert!(changed);
        let list = sources::read(&paths);
        assert!(list.iter().all(|s| s.url != custom));
        assert!(list.iter().any(|s| s.url == current_mobile && s.enabled));
    }

    #[test]
    fn replacing_disabled_list_withdraws_stale_active_copy_of_destination() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        std::fs::create_dir_all(paths.lists()).unwrap();

        let old_url = "https://old.example/list.txt";
        let dest_url = "https://regional.example/list.txt";
        sources::edit(&paths, old_url, sources::Change::Add).unwrap();
        sources::edit(&paths, old_url, sources::Change::Disable).unwrap();
        // Simulate a stale active copy left behind on disk for dest_url.
        let dest_active = paths.lists().join(file_name(dest_url));
        std::fs::write(&dest_active, "||stale-ad.example^\n").unwrap();

        let (effective, changed) = replace(&paths, old_url, dest_url, false).unwrap();
        assert_eq!(effective, dest_url);
        assert!(changed);
        assert!(!dest_active.is_file());
        assert!(dest_active.with_extension("disabled").is_file());
    }

    #[test]
    fn replacing_equivalent_url_with_different_enabled_state_applies_state_change() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let custom = "https://custom.example/list.txt";
        sources::edit(&paths, custom, sources::Change::Add).unwrap();

        let (effective, changed) = replace(&paths, custom, custom, false).unwrap();
        assert_eq!(effective, custom);
        assert!(changed);
        assert!(
            sources::read(&paths)
                .iter()
                .any(|s| s.url == custom && !s.enabled)
        );
    }

    #[test]
    fn adding_legacy_alias_restores_dismissed_default_subscription() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let old_mobile = "https://filters.adtidy.org/extension/ublock/filters/11.txt";
        let current_mobile = "https://filters.adtidy.org/android/filters/11.txt";

        sources::edit(&paths, current_mobile, sources::Change::Remove).unwrap();
        assert!(
            sources::read(&paths)
                .iter()
                .all(|s| s.url != current_mobile)
        );

        sources::edit(&paths, old_mobile, sources::Change::Add).unwrap();
        assert!(
            sources::read(&paths)
                .iter()
                .any(|s| s.url == current_mobile && s.enabled)
        );
    }
}
