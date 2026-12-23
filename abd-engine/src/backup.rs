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

//! Local configuration backup export and atomic restore.
//!
//! Exports only user choices (settings, app selections, per-app overrides,
//! subscribed list URLs, custom rules, trusted sites, and HTTPS exclusions).
//! Never exports device-bound secrets or history (CA private key, pinned
//! hosts, statistics, or caches).

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail, ensure};
use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};

use crate::allow::Allow;
use crate::app_policy::{AppPolicies, AppPolicy};
use crate::apps::{self, Identity};
use crate::dns_config::DnsConfig;
use crate::exclusions::UserExclusions;
use crate::files;
use crate::filter;
use crate::list_files;
use crate::list_url;
use crate::malformed::Malformed;
use crate::paths::Paths;
use crate::settings::{self, Scope, Settings};
use crate::sources;
use crate::stealth::StealthConfig;
use crate::update;

/// Current backup JSON schema version.
pub const SCHEMA_VERSION: u32 = 1;
/// Hard ceiling on a serialized backup document (fits a 16 MiB escaped rule file plus settings).
pub const MAX_BACKUP_BYTES: usize = 32 << 20;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Backup {
    pub schema_version: u32,
    pub settings: BackupSettings,
    pub apps: BackupApps,
    #[serde(default)]
    pub app_policy: BTreeMap<String, AppPolicy>,
    pub sources: Vec<BackupSource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_sources: Vec<String>,
    pub user_rules: String,
    pub allow: Vec<String>,
    #[serde(default)]
    pub https_exclusions: Vec<String>,
    #[serde(default)]
    pub dns: DnsConfig,
    #[serde(default)]
    pub stealth: StealthConfig,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupSettings {
    pub url_filtering: bool,
    pub cosmetic: bool,
    pub scope: Scope,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupApps {
    #[serde(default)]
    pub chosen: Vec<String>,
    #[serde(default)]
    pub excluded: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupSource {
    pub url: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportSummary {
    pub lists: usize,
    pub rules: usize,
    pub apps: usize,
    pub skipped_apps: Vec<String>,
}

/// Read the current user configuration into a portable backup structure.
pub fn export(paths: &Paths, defaults: Settings) -> Result<Backup> {
    let settings = Settings::try_read(&paths.settings(), defaults).context("reading settings")?;
    let apps_text = files::read_text(&paths.apps(), apps::MAX_FILE).context("reading apps")?;
    let policies = AppPolicies::try_load(&paths.app_policy()).context("reading app policies")?;
    let configured_sources = sources::configured(paths).context("reading subscriptions")?;
    let user_rules =
        files::read_text(&paths.user_rules(), filter::MAX_LIST).context("reading custom rules")?;
    let allow = Allow::try_load(&paths.allow()).context("reading trusted sites")?;
    let https_exclusions =
        UserExclusions::try_load(&paths.https_exclusions()).context("reading HTTPS exclusions")?;
    let dns = DnsConfig::try_load(&paths.dns()).context("reading DNS config")?;
    let stealth = StealthConfig::try_load(&paths.stealth()).context("reading stealth config")?;

    let mut chosen: Vec<String> = apps::named(&apps_text)
        .into_iter()
        .map(str::to_owned)
        .collect();
    chosen.sort();
    let excluded: Vec<String> = apps::excluded(&apps_text)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let sources_list: Vec<BackupSource> = sources::parse(&configured_sources)
        .into_iter()
        .filter(|s| !list_url::is_local(&s.url))
        .map(|s| BackupSource {
            url: s.url,
            enabled: s.enabled,
        })
        .collect();
    let removed_sources: Vec<String> = sources::dismissed(&configured_sources)
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    Ok(Backup {
        schema_version: SCHEMA_VERSION,
        settings: BackupSettings {
            url_filtering: settings.url_filtering,
            cosmetic: settings.cosmetic,
            scope: settings.scope,
        },
        apps: BackupApps { chosen, excluded },
        app_policy: policies.entries().clone(),
        sources: sources_list,
        removed_sources,
        user_rules,
        allow: allow.hosts().map(str::to_owned).collect(),
        https_exclusions: https_exclusions.list(),
        dns,
        stealth,
    })
}

/// Export the current user configuration as bounded JSON.
pub fn export_json(paths: &Paths, defaults: Settings) -> Result<String> {
    let exported = export(paths, defaults)?;
    let json = serde_json::to_string(&exported)?;
    ensure!(
        json.len() <= MAX_BACKUP_BYTES,
        "exported backup exceeds maximum size"
    );
    Ok(json)
}

/// Validate and atomically restore a backup JSON document.
///
/// `validate_apps` receives deduplicated personal app identities and must return
/// only the subset eligible on this device; real inventory/system errors fail
/// the import instead of silently dropping apps.
pub fn import(
    paths: &Paths,
    raw: &str,
    validate_apps: impl FnOnce(&[&str]) -> Result<Vec<String>>,
) -> Result<ImportSummary> {
    if raw.len() > MAX_BACKUP_BYTES {
        bail!(Malformed("backup exceeds maximum size".to_owned()));
    }
    let backup: Backup =
        serde_json::from_str(raw).map_err(|e| Malformed(format!("invalid backup JSON: {e}")))?;

    let lock = files::lock(&paths.settings())?;
    recover_pending_locked(paths)?;
    let prepared = prepare(paths, backup, validate_apps)?;
    let writes = build_writes(paths, &prepared)?;
    let previous = snapshot_previous(&writes)?;
    let journal = paths.dir().join(RESTORE_JOURNAL);
    files::replace_durable(&journal, &serde_json::to_vec(&previous)?)
        .context("writing backup restore journal")?;
    if let Err(err) = apply_writes(&writes) {
        // A failed rollback keeps the journal, for the next start or import.
        return Err(match roll_back(&journal, &previous) {
            Ok(()) => err,
            Err(rollback) => {
                err.context(format!("previous configuration not restored: {rollback:#}"))
            }
        });
    }
    // Config files are durably committed; remove the rollback journal before
    // best-effort pruning of unsubscribed list copies so a prune failure never
    // reverts committed settings after deleting active files.
    remove_journal(&journal)?;
    if let Ok(configured) = sources::configured(paths)
        && let Err(err) =
            update::prune_unsubscribed(&configured, &paths.lists(), Some(&paths.list_info()), &lock)
    {
        eprintln!("backup import: pruning unsubscribed lists failed: {err:#}");
    }
    Ok(prepared.summary)
}

const RESTORE_JOURNAL: &str = "backup-restore.pending";

/// A file as it was before an import, in the restore journal.
#[derive(Serialize, Deserialize)]
struct Previous {
    path: PathBuf,
    content: Option<Vec<u8>>,
    /// The digest of what the import writes. Journals of earlier versions have none.
    #[serde(default)]
    written: Option<Vec<u8>>,
}

/// Roll back any interrupted backup restore journal left behind by a crash
/// or reboot before applying configuration.
pub fn recover_pending(paths: &Paths) -> Result<()> {
    let journal = paths.dir().join(RESTORE_JOURNAL);
    if !journal.exists() {
        return Ok(());
    }
    let _lock = files::lock(&paths.settings())?;
    recover_pending_locked(paths)
}

fn recover_pending_locked(paths: &Paths) -> Result<()> {
    let journal = paths.dir().join(RESTORE_JOURNAL);
    let raw = match std::fs::read(&journal) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mut previous: Vec<Previous> = match serde_json::from_slice(&raw) {
        Ok(previous) => previous,
        Err(err) => {
            // Nothing can be restored from it, and kept it would refuse every import.
            remove_journal(&journal)?;
            return Err(err).context("discarded an unreadable backup restore journal");
        }
    };
    previous.retain(|file| file.path.starts_with(paths.dir()));
    roll_back(&journal, &previous)
}

fn roll_back(journal: &Path, previous: &[Previous]) -> Result<()> {
    let mut result = Ok(());
    for file in previous {
        if let Err(err) = restore(file) {
            let failed = Err(err).with_context(|| format!("restoring {}", file.path.display()));
            result = result.and(failed);
        }
    }
    result?;
    remove_journal(journal)
}

/// Puts a file back unless the import did not get to it or it was changed
/// since, which can be long after a rollback that failed.
fn restore(file: &Previous) -> io::Result<()> {
    let current = read_if_present(&file.path)?;
    let imported = file
        .written
        .as_ref()
        .is_none_or(|written| current.as_deref().is_some_and(|c| sha256(c) == *written));
    if current == file.content || !imported {
        return Ok(());
    }
    match &file.content {
        Some(content) => write_durable(&file.path, content),
        None => remove_durable(&file.path),
    }
}

fn remove_journal(journal: &Path) -> Result<()> {
    remove_durable(journal).context("removing the backup restore journal")
}

fn sha256(content: &[u8]) -> Vec<u8> {
    digest(&SHA256, content).as_ref().to_vec()
}

struct Prepared {
    settings_text: String,
    apps_text: String,
    app_policy_text: String,
    sources_text: String,
    user_rules: String,
    allow_text: String,
    https_exclusions_text: String,
    dns_text: String,
    stealth_text: String,
    summary: ImportSummary,
}

fn prepare(
    paths: &Paths,
    backup: Backup,
    validate_apps: impl FnOnce(&[&str]) -> Result<Vec<String>>,
) -> Result<Prepared> {
    if backup.schema_version != SCHEMA_VERSION {
        bail!(Malformed(format!(
            "unsupported backup schema version: {}",
            backup.schema_version
        )));
    }
    if backup.user_rules.len() > filter::MAX_LIST {
        bail!(Malformed(
            "custom rules in backup exceed size limit".to_owned()
        ));
    }
    let (chosen, skipped_apps) = partition_apps(&backup.apps.chosen, validate_apps)?;
    let excluded = validate_exclusions(&backup.apps.excluded)?;
    let personal_policy: BTreeMap<String, AppPolicy> = backup
        .app_policy
        .into_iter()
        .filter(|(app, _)| Identity::parse(app).is_none_or(|id| id.profile_serial.is_none()))
        .collect();
    let app_policy_text = AppPolicies::format_checked(&personal_policy)?;
    let (mut sources_text, list_count, mut enabled_urls) =
        prepare_sources(&backup.sources, &backup.removed_sources)?;
    append_existing_local_sources(paths, &mut sources_text, &mut enabled_urls)?;
    check_combined_budget(paths, &enabled_urls, backup.user_rules.len())?;
    let allow_text = Allow::format_checked(&backup.allow)?;
    let https_exclusions_text = UserExclusions::format_checked(&backup.https_exclusions)?;
    let dns_text = backup.dns.format_checked()?;
    let stealth_text = backup.stealth.format_checked()?;
    let settings_text = format_settings_text(paths, backup.settings);
    let apps_text = format_apps_text(&chosen, &excluded)?;
    let rule_count = backup
        .user_rules
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with('!')
        })
        .count();
    Ok(Prepared {
        settings_text,
        apps_text,
        app_policy_text,
        sources_text,
        user_rules: backup.user_rules,
        allow_text,
        https_exclusions_text,
        dns_text,
        stealth_text,
        summary: ImportSummary {
            lists: list_count,
            rules: rule_count,
            apps: chosen.len(),
            skipped_apps,
        },
    })
}

fn append_existing_local_sources(
    paths: &Paths,
    sources_text: &mut String,
    enabled_urls: &mut BTreeSet<String>,
) -> Result<()> {
    // Preserve destination-local imported lists (and count enabled ones toward
    // the budget) since portable backups only carry remote HTTPS subscriptions.
    let existing_sources = sources::configured(paths).context("reading subscriptions")?;
    for source in sources::parse(&existing_sources) {
        if list_url::is_local(&source.url) {
            if !source.enabled {
                sources_text.push('#');
            } else {
                enabled_urls.insert(source.url.clone());
            }
            sources_text.push_str(&source.url);
            sources_text.push('\n');
        }
    }
    ensure!(
        sources_text.len() <= sources::MAX_FILE,
        "subscriptions section exceeds size limit"
    );
    Ok(())
}

fn format_settings_text(paths: &Paths, saved: BackupSettings) -> String {
    // Keep opt-in activity buffering local to this installation so restoring a
    // backup never starts retaining host/URL history without explicit consent.
    let existing_activity_buffer = Settings::try_read(&paths.settings(), Settings::UNSAID)
        .map(|s| s.activity_buffer)
        .unwrap_or(false);
    format!(
        "{} {}\n{} {}\n{} {}\n{} {}\n",
        settings::URL_FILTERING,
        on_off(saved.url_filtering),
        settings::COSMETIC,
        on_off(saved.cosmetic),
        settings::SCOPE,
        saved.scope.as_str(),
        settings::ACTIVITY_BUFFER,
        on_off(existing_activity_buffer),
    )
}

fn format_apps_text(chosen: &[String], excluded: &[String]) -> Result<String> {
    let mut apps_text = String::new();
    for app in chosen {
        apps_text.push_str(app);
        apps_text.push('\n');
    }
    for app in excluded {
        apps_text.push('!');
        apps_text.push_str(app);
        apps_text.push('\n');
    }
    ensure!(
        apps_text.len() <= apps::MAX_FILE,
        "apps section exceeds size limit"
    );
    Ok(apps_text)
}

fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

fn check_combined_budget(
    paths: &Paths,
    enabled_urls: &BTreeSet<String>,
    user_rules_bytes: usize,
) -> Result<()> {
    let mut total = user_rules_bytes as u64;
    let lists_dir = paths.lists();
    for url in enabled_urls {
        let (_, path) = sources::active_copy(&lists_dir, url);
        match path.metadata() {
            Ok(meta) => total = total.saturating_add(meta.len()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    if total > list_files::MAX_LISTS as u64 {
        bail!(Malformed(format!(
            "enabled filter lists and custom rules exceed the {} MiB limit",
            list_files::MAX_LISTS >> 20
        )));
    }
    Ok(())
}

fn partition_apps(
    chosen: &[String],
    validate_apps: impl FnOnce(&[&str]) -> Result<Vec<String>>,
) -> Result<(Vec<String>, Vec<String>)> {
    let mut personal = BTreeSet::new();
    let mut skipped = BTreeSet::new();
    for app in chosen {
        let Some(id) = Identity::parse(app) else {
            bail!(Malformed(format!(
                "invalid app identity in backup: {app:?}"
            )));
        };
        if id.profile_serial.is_some() {
            // Work profile serials are device-local; never import them onto another profile.
            skipped.insert(app.clone());
        } else {
            personal.insert(app.clone());
        }
    }
    let refs: Vec<&str> = personal.iter().map(String::as_str).collect();
    let eligible: BTreeSet<String> = validate_apps(&refs)?.into_iter().collect();
    let mut kept = BTreeSet::new();
    for app in personal {
        if eligible.contains(&app) {
            kept.insert(app);
        } else {
            skipped.insert(app);
        }
    }
    Ok((kept.into_iter().collect(), skipped.into_iter().collect()))
}

fn validate_exclusions(excluded: &[String]) -> Result<Vec<String>> {
    let mut out = BTreeSet::new();
    for app in excluded {
        let Some(id) = Identity::parse(app) else {
            bail!(Malformed(format!(
                "invalid excluded app identity in backup: {app:?}"
            )));
        };
        if id.profile_serial.is_some() {
            bail!(Malformed(format!(
                "work app cannot be a personal exclusion: {app:?}"
            )));
        }
        out.insert(app.clone());
    }
    Ok(out.into_iter().collect())
}

fn prepare_sources(
    list: &[BackupSource],
    removed: &[String],
) -> Result<(String, usize, BTreeSet<String>)> {
    let mut raw_seen = BTreeSet::new();
    let mut raw = String::new();
    for entry in list {
        if !list_url::valid_https(&entry.url) {
            bail!(Malformed(format!(
                "invalid subscription URL: {:?}",
                entry.url
            )));
        }
        if !raw_seen.insert(entry.url.as_str()) {
            continue;
        }
        if !entry.enabled {
            raw.push('#');
        }
        raw.push_str(&entry.url);
        raw.push('\n');
    }
    let mut out = sources::moved(raw);
    let parsed = sources::parse(&out);
    let seen: BTreeSet<String> = parsed.iter().map(|s| s.url.clone()).collect();
    let enabled_urls: BTreeSet<String> = parsed
        .iter()
        .filter(|s| s.enabled)
        .map(|s| s.url.clone())
        .collect();

    // Preserve explicit dismissals carried by the backup without guessing from
    // the destination device's catalog defaults (which vary by locale and release).
    let mut raw_removed_seen = BTreeSet::new();
    let mut raw_removed = String::new();
    for url in removed {
        if !list_url::valid_https(url) {
            bail!(Malformed(format!(
                "invalid removed subscription URL: {url:?}"
            )));
        }
        if !raw_removed_seen.insert(url.as_str()) {
            continue;
        }
        raw_removed.push_str("#-");
        raw_removed.push_str(url);
        raw_removed.push('\n');
    }
    let migrated_removed = sources::moved(raw_removed);
    let mut emitted_removed = BTreeSet::new();
    for url in sources::dismissed(&migrated_removed) {
        if !seen.contains(url) && emitted_removed.insert(url) {
            out.push_str("#-");
            out.push_str(url);
            out.push('\n');
        }
    }
    ensure!(
        out.len() <= sources::MAX_FILE,
        "subscriptions section exceeds size limit"
    );
    let count = enabled_urls.len();
    Ok((out, count, enabled_urls))
}

fn build_writes(paths: &Paths, prepared: &Prepared) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    Ok(vec![
        (paths.sources(), prepared.sources_text.as_bytes().to_vec()),
        (paths.user_rules(), prepared.user_rules.as_bytes().to_vec()),
        (paths.allow(), prepared.allow_text.as_bytes().to_vec()),
        (
            paths.https_exclusions(),
            prepared.https_exclusions_text.as_bytes().to_vec(),
        ),
        (paths.dns(), prepared.dns_text.as_bytes().to_vec()),
        (paths.stealth(), prepared.stealth_text.as_bytes().to_vec()),
        (
            paths.app_policy(),
            prepared.app_policy_text.as_bytes().to_vec(),
        ),
        (paths.apps(), prepared.apps_text.as_bytes().to_vec()),
        (paths.settings(), prepared.settings_text.as_bytes().to_vec()),
    ])
}

fn snapshot_previous(writes: &[(PathBuf, Vec<u8>)]) -> io::Result<Vec<Previous>> {
    writes
        .iter()
        .map(|(path, bytes)| {
            Ok(Previous {
                path: path.clone(),
                content: read_if_present(path)?,
                written: Some(sha256(bytes)),
            })
        })
        .collect()
}

fn read_if_present(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn apply_writes(writes: &[(PathBuf, Vec<u8>)]) -> Result<()> {
    for (path, bytes) in writes {
        write_durable(path, bytes)?;
    }
    Ok(())
}

fn write_durable(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    files::replace_durable(path, bytes)
}

fn remove_durable(path: &Path) -> io::Result<()> {
    if files::remove_if_present(path)? {
        files::sync_parent(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_policy;

    #[test]
    fn backup_round_trips_all_user_settings_and_excludes_secrets() {
        let src = tempfile::tempdir().unwrap();
        let src_paths = Paths::new(src.path());
        Settings::set(&src_paths.settings(), settings::URL_FILTERING, "off").unwrap();
        Settings::set(&src_paths.settings(), settings::COSMETIC, "off").unwrap();
        Settings::set(&src_paths.settings(), settings::SCOPE, "all").unwrap();
        std::fs::write(src_paths.apps(), "com.example.news\n!com.example.bank\n").unwrap();
        AppPolicies::set(
            &src_paths.app_policy(),
            "com.example.news",
            app_policy::Key::Https,
            false,
        )
        .unwrap();
        std::fs::create_dir_all(src_paths.rules()).unwrap();
        std::fs::write(src_paths.user_rules(), "||ads.example^\n").unwrap();
        Allow::edit(&src_paths.allow(), "trusted.example", true).unwrap();
        UserExclusions::edit(&src_paths.https_exclusions(), "bank.example", true).unwrap();
        UserExclusions::edit(&src_paths.https_exclusions(), "!override.example", true).unwrap();
        std::fs::write(src_paths.pinned(), "com.example.news pin.example 100\n").unwrap();
        std::fs::write(src_paths.stats(), "since 100\n").unwrap();

        let exported = export(&src_paths, Settings::UNSAID).unwrap();
        let json = serde_json::to_string_pretty(&exported).unwrap();
        assert!(!json.contains("pin.example"));

        let dst = tempfile::tempdir().unwrap();
        let dst_paths = Paths::new(dst.path());
        let summary = import(&dst_paths, &json, |apps| {
            Ok(apps.iter().map(|&a| a.to_owned()).collect())
        })
        .unwrap();
        assert_eq!(summary.apps, 1);
        assert_eq!(summary.rules, 1);
        assert!(summary.skipped_apps.is_empty());

        let re_exported = export(&dst_paths, Settings::UNSAID).unwrap();
        assert_eq!(re_exported, exported);
    }

    #[test]
    fn invalid_backup_leaves_existing_configuration_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        Allow::edit(&paths.allow(), "kept.example", true).unwrap();
        let bad = r#"{"schema_version":99,"settings":{"url_filtering":true,"cosmetic":true,"scope":"chosen"},"apps":{},"sources":[],"user_rules":"","allow":[]}"#;
        assert!(
            import(&paths, bad, |apps| {
                Ok(apps.iter().map(|&a| a.to_owned()).collect())
            })
            .is_err()
        );
        assert_eq!(
            Allow::load(&paths.allow()).hosts().collect::<Vec<_>>(),
            vec!["kept.example"]
        );
    }

    fn backup_of_other_choices() -> String {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        std::fs::create_dir_all(paths.rules()).unwrap();
        std::fs::write(paths.user_rules(), "||backup.example^\n").unwrap();
        Allow::edit(&paths.allow(), "backup.example", true).unwrap();
        export_json(&paths, Settings::UNSAID).unwrap()
    }

    fn own_choices(paths: &Paths) {
        std::fs::create_dir_all(paths.rules()).unwrap();
        std::fs::write(paths.user_rules(), "||mine.example^\n").unwrap();
        std::fs::write(paths.allow(), "mine.example\n").unwrap();
    }

    /// Replacements are staged where this puts a directory, so they fail,
    /// for root too.
    fn obstruct(file: &Path) -> PathBuf {
        let stage = file.with_extension("new");
        std::fs::create_dir(&stage).unwrap();
        stage
    }

    fn read(file: PathBuf) -> String {
        std::fs::read_to_string(file).unwrap()
    }

    #[test]
    fn a_failed_import_restores_the_previous_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        own_choices(&paths);
        obstruct(&paths.allow());

        import(&paths, &backup_of_other_choices(), |_| Ok(Vec::new())).unwrap_err();

        assert!(!paths.sources().exists());
        assert_eq!(read(paths.user_rules()), "||mine.example^\n");
        assert_eq!(read(paths.allow()), "mine.example\n");
        assert!(!dir.path().join(RESTORE_JOURNAL).exists());
    }

    #[test]
    fn a_rollback_that_fails_is_finished_later_and_keeps_what_changed_since() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let journal = dir.path().join(RESTORE_JOURNAL);
        own_choices(&paths);
        // An import that ended after its writes, before it was committed.
        let json = backup_of_other_choices();
        let prepared = prepare(&paths, serde_json::from_str(&json).unwrap(), |_| {
            Ok(Vec::new())
        });
        let writes = build_writes(&paths, &prepared.unwrap()).unwrap();
        let previous = serde_json::to_vec(&snapshot_previous(&writes).unwrap()).unwrap();
        std::fs::write(&journal, &previous).unwrap();
        apply_writes(&writes).unwrap();
        Allow::edit(&paths.allow(), "later.example", true).unwrap();
        let obstacle = obstruct(&paths.user_rules());

        recover_pending(&paths).unwrap_err();
        assert!(!paths.sources().exists());
        assert_eq!(read(paths.user_rules()), "||backup.example^\n");
        // Nor does another import replace what is still to be restored.
        import(&paths, &json, |_| Ok(Vec::new())).unwrap_err();
        assert_eq!(std::fs::read(&journal).unwrap(), previous);

        std::fs::remove_dir(obstacle).unwrap();
        recover_pending(&paths).unwrap();
        assert_eq!(read(paths.user_rules()), "||mine.example^\n");
        assert_eq!(read(paths.allow()), "backup.example\nlater.example\n");
        assert!(!journal.exists());
    }

    #[test]
    fn a_journal_of_an_earlier_version_is_restored() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        std::fs::write(paths.allow(), "backup.example\n").unwrap();
        std::fs::write(paths.dns(), "{}").unwrap();
        let journal = serde_json::to_vec(&[
            (paths.allow(), Some(b"mine.example\n")),
            (paths.dns(), None),
        ]);
        std::fs::write(dir.path().join(RESTORE_JOURNAL), journal.unwrap()).unwrap();
        recover_pending(&paths).unwrap();
        assert_eq!(read(paths.allow()), "mine.example\n");
        assert!(!paths.dns().exists());
    }

    #[test]
    fn an_unreadable_journal_is_reported_and_does_not_block_later_imports() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        std::fs::write(dir.path().join(RESTORE_JOURNAL), "[").unwrap();
        recover_pending(&paths).unwrap_err();
        recover_pending(&paths).unwrap();
    }

    #[test]
    fn an_import_keeps_local_lists_when_the_subscriptions_cannot_be_read() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let json = export_json(&paths, Settings::UNSAID).unwrap();
        let local =
            crate::sources_local::import_local(&paths, "local-one", "||ad.local^\n").unwrap();
        let copy = paths.lists().join(update::file_name(&local));
        std::fs::write(paths.sources(), b"\xff\n").unwrap();

        import(&paths, &json, |_| Ok(Vec::new())).unwrap_err();

        assert!(copy.exists());
        assert_eq!(std::fs::read(paths.sources()).unwrap(), b"\xff\n");
    }

    #[test]
    fn incompatible_apps_are_skipped_without_failing_import() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let doc = Backup {
            schema_version: SCHEMA_VERSION,
            settings: BackupSettings {
                url_filtering: true,
                cosmetic: true,
                scope: Scope::Chosen,
            },
            apps: BackupApps {
                chosen: vec!["com.example.ok".into(), "10:com.example.work".into()],
                excluded: vec![],
            },
            app_policy: BTreeMap::new(),
            sources: vec![],
            removed_sources: vec![],
            user_rules: String::new(),
            allow: vec![],
            https_exclusions: vec![],
            dns: DnsConfig::default(),
            stealth: StealthConfig::default(),
        };
        let json = serde_json::to_string(&doc).unwrap();
        let summary = import(&paths, &json, |apps| {
            Ok(apps.iter().map(|&a| a.to_owned()).collect())
        })
        .unwrap();
        assert_eq!(summary.apps, 1);
        assert_eq!(summary.skipped_apps, vec!["10:com.example.work"]);
    }

    #[test]
    fn inventory_error_fails_import_instead_of_skipping_apps() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let doc = Backup {
            schema_version: SCHEMA_VERSION,
            settings: BackupSettings {
                url_filtering: true,
                cosmetic: true,
                scope: Scope::Chosen,
            },
            apps: BackupApps {
                chosen: vec!["com.example.ok".into()],
                excluded: vec![],
            },
            app_policy: BTreeMap::from([(
                "10:com.example.work".into(),
                AppPolicy {
                    https: false,
                    cosmetic: true,
                },
            )]),
            sources: vec![],
            removed_sources: vec![],
            user_rules: String::new(),
            allow: vec![],
            https_exclusions: vec![],
            dns: DnsConfig::default(),
            stealth: StealthConfig::default(),
        };
        let json = serde_json::to_string(&doc).unwrap();
        assert!(import(&paths, &json, |_| bail!("pm unavailable")).is_err());

        let summary = import(&paths, &json, |apps| {
            Ok(apps.iter().map(|&a| a.to_owned()).collect())
        })
        .unwrap();
        assert_eq!(summary.apps, 1);
        assert!(AppPolicies::load(&paths.app_policy()).entries().is_empty());
    }

    #[test]
    fn export_includes_default_sources_when_sources_file_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let exported = export(&paths, Settings::UNSAID).unwrap();
        assert!(!exported.sources.is_empty());
    }

    #[test]
    fn backup_restore_preserves_destination_local_lists_and_activity_buffer_setting() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let local =
            crate::sources_local::import_local(&paths, "local-one", "||ad.local^\n").unwrap();
        Settings::set(&paths.settings(), settings::ACTIVITY_BUFFER, "on").unwrap();
        let json = export_json(&paths, Settings::UNSAID).unwrap();
        assert!(!json.contains("local-one"));
        import(&paths, &json, |apps| {
            Ok(apps.iter().map(|&a| a.to_owned()).collect())
        })
        .unwrap();
        let lists = crate::protocol::lists(&paths, None).unwrap();
        let kept = lists.iter().find(|l| l.url == local).unwrap();
        assert!(kept.enabled);
        assert_eq!(kept.rules, Some(1));
        assert!(
            Settings::try_read(&paths.settings(), Settings::UNSAID)
                .unwrap()
                .activity_buffer
        );
    }

    #[test]
    fn backup_restore_keeps_removed_default_sources_dismissed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let removed = sources::subscribed(crate::catalog::default_sources())
            .next()
            .unwrap();
        sources::edit(&paths, removed, sources::Change::Remove).unwrap();
        let json = export_json(&paths, Settings::UNSAID).unwrap();
        let exported: Backup = serde_json::from_str(&json).unwrap();
        assert!(exported.sources.iter().all(|s| s.url != removed));
        assert_eq!(exported.removed_sources, vec![removed.to_owned()]);

        let restored = tempfile::tempdir().unwrap();
        let restored_paths = Paths::new(restored.path());
        import(&restored_paths, &json, |apps| {
            Ok(apps.iter().map(|&a| a.to_owned()).collect())
        })
        .unwrap();
        assert!(
            sources::read(&restored_paths)
                .iter()
                .all(|s| s.url != removed)
        );
    }

    #[test]
    fn backup_restore_migrates_moved_default_urls_without_dismissing_them() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let old_mobile = "https://filters.adtidy.org/extension/ublock/filters/11.txt";
        let current_mobile = "https://filters.adtidy.org/android/filters/11.txt";
        let sources: Vec<BackupSource> = sources::subscribed(crate::catalog::default_sources())
            .map(|url| BackupSource {
                url: if url == current_mobile {
                    old_mobile.to_owned()
                } else {
                    url.to_owned()
                },
                enabled: true,
            })
            .collect();
        let expected_count = sources.len();
        let doc = Backup {
            schema_version: SCHEMA_VERSION,
            settings: BackupSettings {
                url_filtering: true,
                cosmetic: true,
                scope: Scope::Chosen,
            },
            apps: BackupApps {
                chosen: vec![],
                excluded: vec![],
            },
            app_policy: BTreeMap::new(),
            sources,
            removed_sources: vec![],
            user_rules: String::new(),
            allow: vec![],
            https_exclusions: vec![],
            dns: DnsConfig::default(),
            stealth: StealthConfig::default(),
        };
        let json = serde_json::to_string(&doc).unwrap();
        let summary = import(&paths, &json, |apps| {
            Ok(apps.iter().map(|&a| a.to_owned()).collect())
        })
        .unwrap();
        assert_eq!(summary.lists, expected_count);
        let restored = sources::read(&paths);
        assert_eq!(restored.len(), expected_count);
        assert!(
            restored
                .iter()
                .any(|s| s.url == current_mobile && s.enabled)
        );
    }

    #[test]
    fn backup_restore_counts_migrated_list_copy_in_combined_budget() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        std::fs::create_dir_all(paths.lists()).unwrap();

        let old_mobile = "https://filters.adtidy.org/extension/ublock/filters/11.txt";
        let others = [
            "https://one.example/list.txt",
            "https://two.example/list.txt",
            "https://three.example/list.txt",
        ];
        // Four 16 MiB copies equal MAX_LISTS (64 MiB); adding custom rules pushes over budget.
        let chunk = vec![b'a'; filter::MAX_LIST];
        std::fs::write(paths.lists().join(list_url::file_name(old_mobile)), &chunk).unwrap();
        for url in others {
            std::fs::write(paths.lists().join(list_url::file_name(url)), &chunk).unwrap();
        }
        let doc = Backup {
            schema_version: SCHEMA_VERSION,
            settings: BackupSettings {
                url_filtering: true,
                cosmetic: true,
                scope: Scope::Chosen,
            },
            apps: BackupApps::default(),
            app_policy: BTreeMap::new(),
            sources: std::iter::once(old_mobile)
                .chain(others)
                .map(|url| BackupSource {
                    url: url.to_owned(),
                    enabled: true,
                })
                .collect(),
            removed_sources: vec![],
            user_rules: "||overbudget.example^\n".to_owned(),
            allow: vec![],
            https_exclusions: vec![],
            dns: DnsConfig::default(),
            stealth: StealthConfig::default(),
        };
        let json = serde_json::to_string(&doc).unwrap();
        let err = import(&paths, &json, |apps| {
            Ok(apps.iter().map(|&a| a.to_owned()).collect())
        })
        .unwrap_err();
        assert!(err.is::<Malformed>());
    }

    #[test]
    fn backup_restore_preserves_regional_dismissals_and_keeps_legacy_backups_compatible() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let regional = "https://anti-ad.net/easylist.txt";
        let doc = Backup {
            schema_version: SCHEMA_VERSION,
            settings: BackupSettings {
                url_filtering: true,
                cosmetic: true,
                scope: Scope::Chosen,
            },
            apps: BackupApps::default(),
            app_policy: BTreeMap::new(),
            sources: vec![],
            removed_sources: vec![regional.to_owned()],
            user_rules: String::new(),
            allow: vec![],
            https_exclusions: vec![],
            dns: DnsConfig::default(),
            stealth: StealthConfig::default(),
        };
        let json = serde_json::to_string(&doc).unwrap();
        import(&paths, &json, |apps| {
            Ok(apps.iter().map(|&a| a.to_owned()).collect())
        })
        .unwrap();
        let saved = std::fs::read_to_string(paths.sources()).unwrap();
        assert!(saved.lines().any(|l| l == format!("#-{regional}")));
        // Defaults not listed in removed_sources remain enabled (legacy backup compatibility).
        let default_url = sources::subscribed(crate::catalog::default_sources())
            .next()
            .unwrap();
        assert!(
            sources::read(&paths)
                .iter()
                .any(|s| s.url == default_url && s.enabled)
        );
    }
}
