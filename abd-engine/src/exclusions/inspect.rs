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

//! Read-only inspection and bounded search of bundled HTTPS exclusion lists.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;

use anyhow::{Result, bail};

use super::{Rule, complete, normalize_host, parse, user::normalize_user_host};
use crate::host::suffixes;
use crate::list_files::{MAX_LIST, read_list};
use crate::malformed::Malformed;
use crate::protocol_types::{BundledExclusionEntry, BundledExclusionSource, BundledExclusions};

/// Bounds response size for CLI and JNI inspection queries.
pub const MAX_ENTRIES: usize = 100;
/// Bounds query length to the maximum DNS host length.
pub const MAX_QUERY_LEN: usize = 253;

/// Returns source counts and up to [`MAX_ENTRIES`] matching bundled exclusion rules.
pub fn inspect_bundled(
    dir: &Path,
    source_filter: Option<&str>,
    query: Option<&str>,
) -> Result<BundledExclusions> {
    let query = normalize_query(query)?;
    let matcher = QueryMatcher {
        lower: query.as_deref().map(str::to_ascii_lowercase),
        host: query.as_deref().and_then(normalize_host),
    };
    let catalog_sources: Vec<(&str, &str)> = crate::catalog::exclusion_sources()
        .lines()
        .filter_map(|url| Some((source_id(url)?, url)))
        .collect();
    if let Some(id) = source_filter
        && !catalog_sources.iter().any(|(known, _)| *known == id)
    {
        bail!(Malformed(format!(
            "unknown bundled exclusion source: {id:?}"
        )));
    }

    let mut state = InspectState::new(catalog_sources.len());
    for (id, url) in catalog_sources {
        let include_source = source_filter.is_none_or(|wanted| wanted == id);
        inspect_source_file(dir, id, url, include_source, &matcher, &mut state);
    }

    let mut entries = state.covering;
    let remaining = MAX_ENTRIES.saturating_sub(entries.len());
    entries.extend(state.substring.into_iter().take(remaining));

    Ok(BundledExclusions {
        ready: complete(&state.loaded),
        total: state.total,
        sources: state.sources,
        matched: state.matched,
        entries,
    })
}

enum MatchKind {
    Covering,
    Substring,
}

struct QueryMatcher {
    lower: Option<String>,
    host: Option<String>,
}

struct InspectState {
    loaded: HashSet<OsString>,
    sources: Vec<BundledExclusionSource>,
    covering: Vec<BundledExclusionEntry>,
    substring: Vec<BundledExclusionEntry>,
    total: usize,
    matched: usize,
}

impl InspectState {
    fn new(capacity: usize) -> Self {
        Self {
            loaded: HashSet::new(),
            sources: Vec::with_capacity(capacity),
            covering: Vec::new(),
            substring: Vec::new(),
            total: 0,
            matched: 0,
        }
    }
}

fn inspect_source_file(
    dir: &Path,
    id: &str,
    url: &str,
    include_source: bool,
    matcher: &QueryMatcher,
    state: &mut InspectState,
) {
    let file = crate::list_url::file_name(url);
    let text = match read_list(&dir.join(&file), MAX_LIST) {
        Ok(Some(text)) => text,
        Ok(None) | Err(_) => {
            state.sources.push(BundledExclusionSource {
                id: id.to_owned(),
                count: 0,
                ready: false,
            });
            return;
        }
    };
    let mut usable = false;
    let mut count = 0usize;
    let mut seen = HashSet::new();
    for raw in text.lines() {
        let line = raw.trim();
        let Some((key, rule)) = parse(line) else {
            continue;
        };
        if !seen.insert(line) {
            continue;
        }
        usable |= rule.has_qualified_name(&key);
        count += 1;
        state.total += 1;
        if include_source && let Some(kind) = classify_match(line, &key, &rule, matcher) {
            state.matched += 1;
            let bucket = match kind {
                MatchKind::Covering => &mut state.covering,
                MatchKind::Substring => &mut state.substring,
            };
            if bucket.len() < MAX_ENTRIES {
                bucket.push(BundledExclusionEntry {
                    rule: line.to_owned(),
                    source: id.to_owned(),
                    override_host: override_host(&key, &rule),
                });
            }
        }
    }
    if usable {
        state.loaded.insert(OsString::from(file));
    }
    state.sources.push(BundledExclusionSource {
        id: id.to_owned(),
        count,
        ready: usable,
    });
}

fn normalize_query(raw: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = raw else { return Ok(None) };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_QUERY_LEN || trimmed.bytes().any(|b| b.is_ascii_control()) {
        bail!(Malformed("invalid bundled exclusion query".to_owned()));
    }
    Ok(Some(trimmed.to_owned()))
}

fn source_id(url: &str) -> Option<&str> {
    url.rsplit('/')
        .next()
        .and_then(|name| name.strip_suffix(".txt"))
        .filter(|id| !id.is_empty())
}

fn classify_match(line: &str, key: &str, rule: &Rule, matcher: &QueryMatcher) -> Option<MatchKind> {
    let Some(needle) = matcher.lower.as_deref() else {
        return Some(MatchKind::Substring);
    };
    if let Some(host) = matcher.host.as_deref()
        && suffixes(host).any(|name| {
            name == key && {
                let ancestors = &host[..host.len() - name.len()];
                rule.matches(None, ancestors)
            }
        })
    {
        return Some(MatchKind::Covering);
    }
    line.to_ascii_lowercase()
        .contains(needle)
        .then_some(MatchKind::Substring)
}

fn override_host(key: &str, rule: &Rule) -> Option<String> {
    // Only offer a one-tap `!host` override for unrestricted DNS hostnames that
    // round-trip unchanged through both engine and Android validation (no
    // wildcards, quotes, app filters, ports, trailing dots, or underscores).
    if rule.wildcard_prefix.is_some()
        || rule.exact
        || !rule.apps.is_empty()
        || !is_plain_dns_host(key)
    {
        return None;
    }
    normalize_user_host(key).filter(|normalized| normalized == key)
}

fn is_plain_dns_host(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && host.contains('.')
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_source(dir: &Path, name: &str, body: &str) {
        let url = crate::catalog::exclusion_sources()
            .lines()
            .find(|u| u.ends_with(&format!("/{name}.txt")))
            .expect("bundled exclusion source");
        std::fs::write(dir.join(crate::list_url::file_name(url)), body).unwrap();
    }

    #[test]
    fn inspect_reports_counts_matches_subdomains_and_bounds_entries() {
        let dir = tempfile::tempdir().unwrap();
        write_source(
            dir.path(),
            "banks",
            "bank.example\n*.wild.example\ntrailing.example.\nbank.example:443\n",
        );
        write_source(dir.path(), "sensitive", "pay.example\n");
        write_source(
            dir.path(),
            "android",
            "googleapis.com\n\"exact.example\"$app=com.app\n",
        );
        write_source(dir.path(), "firefox", "mozilla.org\n");
        write_source(dir.path(), "issues", "192.0.2.1\nissue.example\n");

        let all = inspect_bundled(dir.path(), None, None).unwrap();
        assert!(all.ready);
        assert_eq!(all.total, 10);
        assert_eq!(all.matched, 10);
        assert_eq!(all.sources.len(), 5);

        // Searching a subdomain matches the covering bundled rule.
        let sub = inspect_bundled(dir.path(), None, Some("android.googleapis.com")).unwrap();
        assert_eq!(sub.matched, 1);
        assert_eq!(sub.entries[0].rule, "googleapis.com");
        assert_eq!(sub.entries[0].source, "android");
        assert_eq!(
            sub.entries[0].override_host.as_deref(),
            Some("googleapis.com")
        );

        // Wildcards, exact/app-scoped rules, and IP addresses cannot be
        // overridden with a one-tap !host entry.
        let wild = inspect_bundled(dir.path(), Some("banks"), Some("wild")).unwrap();
        assert_eq!(wild.matched, 1);
        assert_eq!(wild.entries[0].override_host, None);

        let exact = inspect_bundled(dir.path(), Some("android"), Some("exact.example")).unwrap();
        assert_eq!(exact.matched, 1);
        assert_eq!(exact.entries[0].override_host, None);

        let trailing =
            inspect_bundled(dir.path(), Some("banks"), Some("trailing.example.")).unwrap();
        assert_eq!(trailing.matched, 1);
        assert_eq!(trailing.entries[0].override_host, None);

        let ported = inspect_bundled(dir.path(), Some("banks"), Some("bank.example:443")).unwrap();
        assert_eq!(ported.matched, 1);
        assert_eq!(ported.entries[0].override_host, None);

        let ip = inspect_bundled(dir.path(), Some("issues"), Some("192.0.2.1")).unwrap();
        assert_eq!(ip.matched, 1);
        assert_eq!(ip.entries[0].override_host, None);

        // Unknown sources and oversized queries are rejected as malformed.
        assert!(inspect_bundled(dir.path(), Some("unknown"), None).is_err());
        assert!(inspect_bundled(dir.path(), None, Some(&"a".repeat(MAX_QUERY_LEN + 1))).is_err());
    }

    #[test]
    fn inspect_caps_returned_entries_while_reporting_total_matches() {
        let dir = tempfile::tempdir().unwrap();
        let many: String = (0..150).map(|i| format!("host{i}.example\n")).collect();
        write_source(dir.path(), "banks", &many);
        let result = inspect_bundled(dir.path(), Some("banks"), None).unwrap();
        assert!(!result.ready);
        assert_eq!(result.total, 150);
        assert_eq!(result.matched, 150);
        assert_eq!(result.entries.len(), MAX_ENTRIES);
    }

    #[test]
    fn inspect_prioritizes_covering_exclusions_before_applying_result_cap() {
        let dir = tempfile::tempdir().unwrap();
        let mut body: String = (0..105)
            .map(|i| format!("login{i}.bank.example\n"))
            .collect();
        body.push_str("bank.example\n");
        write_source(dir.path(), "banks", &body);

        let result = inspect_bundled(dir.path(), Some("banks"), Some("bank.example")).unwrap();
        assert_eq!(result.matched, 106);
        assert_eq!(result.entries.len(), MAX_ENTRIES);
        assert_eq!(result.entries[0].rule, "bank.example");
        assert_eq!(
            result.entries[0].override_host.as_deref(),
            Some("bank.example")
        );
    }

    #[test]
    fn inspect_reports_per_source_readiness_independently_of_rule_counts() {
        let dir = tempfile::tempdir().unwrap();
        write_source(dir.path(), "banks", "Unavailable\n");
        write_source(dir.path(), "sensitive", "pay.example\n");
        write_source(dir.path(), "android", "googleapis.com\n");
        write_source(dir.path(), "firefox", "mozilla.org\n");
        write_source(dir.path(), "issues", "issue.example\n");

        let result = inspect_bundled(dir.path(), None, None).unwrap();
        assert!(!result.ready);
        let banks = result.sources.iter().find(|s| s.id == "banks").unwrap();
        assert_eq!(banks.count, 1);
        assert!(!banks.ready);
        assert_eq!(result.sources.iter().filter(|s| s.ready).count(), 4);
    }
}
