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

//! Local `.user.js` userscript storage, metadata validation, URL matching,
//! and bounded inline injection.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::cosmetic::safe_raw_text;
use crate::files;
use crate::malformed::Malformed;

pub const MAX_SCRIPTS: usize = 64;
pub const MAX_SCRIPT_BYTES: usize = 512 * 1024;
pub const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;
const MAX_INJECTED_BYTES: usize = 512 * 1024;
const MAX_PATTERNS_PER_SCRIPT: usize = 64;
const MAX_PATTERN_LEN: usize = 256;
const MAX_ID_LEN: usize = 64;

const ENABLED_SUFFIX: &str = ".user.js";
const DISABLED_SUFFIX: &str = ".user.js.disabled";

/// Grants safe to run in page context without privileged cross-origin APIs.
const ALLOWED_GRANTS: &[&str] = &["none", "unsafeWindow", "GM_addStyle", "GM_info"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunAt {
    DocumentStart,
    #[default]
    DocumentEnd,
    DocumentIdle,
}

impl RunAt {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DocumentStart => "document-start",
            Self::DocumentEnd => "document-end",
            Self::DocumentIdle => "document-idle",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "document-start" => Ok(Self::DocumentStart),
            "document-end" => Ok(Self::DocumentEnd),
            "document-idle" => Ok(Self::DocumentIdle),
            other => bail!("unsupported @run-at value: {other}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserscriptSummary {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub enabled: bool,
    pub run_at: String,
    pub match_count: usize,
    pub bytes: usize,
}

#[derive(Clone, Debug)]
struct MatchPattern {
    scheme: MatchScheme,
    host: MatchHost,
    path_glob: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatchScheme {
    AnyHttp,
    Http,
    Https,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MatchHost {
    Any,
    Exact(String),
    Subdomain(String),
}

#[derive(Clone, Debug)]
struct Metadata {
    name: String,
    version: Option<String>,
    description: Option<String>,
    matches: Vec<MatchPattern>,
    includes: Vec<String>,
    exclude_matches: Vec<MatchPattern>,
    excludes: Vec<String>,
    no_frames: bool,
    run_at: RunAt,
}

#[derive(Clone, Debug)]
struct CompiledScript {
    meta: Metadata,
    source: String,
}

/// Enabled userscripts loaded into memory for page injection.
#[derive(Clone, Debug, Default)]
pub struct Userscripts {
    scripts: Vec<CompiledScript>,
}

impl Userscripts {
    pub fn is_empty(&self) -> bool {
        self.scripts.is_empty()
    }

    pub fn try_load(dir: &Path) -> Result<Self> {
        if !dir.exists() {
            return Ok(Self::default());
        }
        let entries = read_entries(dir)?;
        let mut scripts = Vec::new();
        let mut total_bytes = 0usize;
        for entry in entries {
            if !entry.enabled {
                continue;
            }
            if scripts.len() >= MAX_SCRIPTS {
                break;
            }
            let Ok(raw) = files::read_text(&entry.path, MAX_SCRIPT_BYTES) else {
                continue;
            };
            let Ok(source) = normalize_source(&raw) else {
                continue;
            };
            if total_bytes.saturating_add(source.len()) > MAX_TOTAL_BYTES {
                break;
            }
            let Ok(meta) = parse_metadata(&source, &entry.id) else {
                continue;
            };
            total_bytes += source.len();
            scripts.push(CompiledScript { meta, source });
        }
        Ok(Self { scripts })
    }

    /// Return independently wrapped JavaScript snippets for all enabled
    /// userscripts matching `url` (respecting `@noframes` for subframes).
    pub fn scripts_for(&self, url: &str, is_subframe: bool) -> Vec<String> {
        if self.scripts.is_empty() {
            return Vec::new();
        }
        let Some(parsed) = ParsedUrl::parse(url) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut total = 0usize;
        for script in &self.scripts {
            if !script.meta.matches_url(url, &parsed, is_subframe) {
                continue;
            }
            let wrapped = wrap_script(&script.meta, &script.source);
            if total.saturating_add(wrapped.len()) > MAX_INJECTED_BYTES {
                continue;
            }
            if !safe_raw_text(&wrapped) {
                continue;
            }
            total += wrapped.len();
            out.push(wrapped);
        }
        out
    }
}

pub fn list(dir: &Path) -> Result<Vec<UserscriptSummary>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entry in read_entries(dir)? {
        let raw = match files::read_text(&entry.path, MAX_SCRIPT_BYTES) {
            Ok(text) => text,
            Err(_) => continue,
        };
        let Ok(source) = normalize_source(&raw) else {
            continue;
        };
        let Ok(meta) = parse_metadata(&source, &entry.id) else {
            continue;
        };
        result.push(summary(&entry.id, &meta, entry.enabled, source.len()));
    }
    Ok(result)
}

pub fn import(dir: &Path, suggested_name: &str, content: &str) -> Result<UserscriptSummary> {
    let source = normalize_source(content)?;
    let fallback = sanitize_stem(suggested_name);
    let meta = parse_metadata(&source, &fallback)?;
    if wrap_script(&meta, &source).len() > MAX_INJECTED_BYTES {
        bail!(
            "userscript exceeds {} KiB injection limit",
            MAX_INJECTED_BYTES / 1024
        );
    }

    std::fs::create_dir_all(dir).context("creating userscripts directory")?;
    let _lock = files::lock(&dir.join(".lock")).context("locking userscripts")?;
    let existing = read_entries(dir)?;
    if existing.len() >= MAX_SCRIPTS {
        bail!("too many userscripts (limit is {MAX_SCRIPTS})");
    }
    let existing_bytes: usize = existing
        .iter()
        .filter_map(|e| std::fs::metadata(&e.path).ok())
        .map(|m| usize::try_from(m.len()).unwrap_or(usize::MAX))
        .fold(0usize, usize::saturating_add);
    if existing_bytes.saturating_add(source.len()) > MAX_TOTAL_BYTES {
        bail!("userscripts total size limit exceeded");
    }

    let id = unique_id(&existing, &fallback);
    let path = dir.join(format!("{id}{ENABLED_SUFFIX}"));
    files::replace(&path, source.as_bytes()).context("writing userscript")?;
    Ok(summary(&id, &meta, true, source.len()))
}

pub fn set_enabled(dir: &Path, id: &str, enabled: bool) -> Result<()> {
    validate_id(id)?;
    if !dir.exists() {
        bail!("unknown userscript: {id}");
    }
    let _lock = files::lock(&dir.join(".lock")).context("locking userscripts")?;
    let active = dir.join(format!("{id}{ENABLED_SUFFIX}"));
    let disabled = dir.join(format!("{id}{DISABLED_SUFFIX}"));
    match (enabled, active.is_file(), disabled.is_file()) {
        (true, true, _) | (false, _, true) => Ok(()),
        (true, false, true) => std::fs::rename(&disabled, &active).context("enabling userscript"),
        (false, true, false) => std::fs::rename(&active, &disabled).context("disabling userscript"),
        (_, false, false) => bail!("unknown userscript: {id}"),
    }
}

pub fn remove(dir: &Path, id: &str) -> Result<()> {
    validate_id(id)?;
    if !dir.exists() {
        bail!("unknown userscript: {id}");
    }
    let _lock = files::lock(&dir.join(".lock")).context("locking userscripts")?;
    let active = dir.join(format!("{id}{ENABLED_SUFFIX}"));
    let disabled = dir.join(format!("{id}{DISABLED_SUFFIX}"));
    let removed = remove_if_file(&active)? | remove_if_file(&disabled)?;
    if !removed {
        bail!("unknown userscript: {id}");
    }
    Ok(())
}

fn remove_if_file(path: &Path) -> Result<bool> {
    if !path.is_file() {
        return Ok(false);
    }
    std::fs::remove_file(path).context("removing userscript")?;
    Ok(true)
}

struct DiskEntry {
    id: String,
    path: PathBuf,
    enabled: bool,
}

fn read_entries(dir: &Path) -> Result<Vec<DiskEntry>> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(dir).context("reading userscripts directory")? {
        let item = item.context("reading userscripts entry")?;
        let path = item.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let (id, enabled) = if let Some(id) = name.strip_suffix(ENABLED_SUFFIX) {
            (id, true)
        } else if let Some(id) = name.strip_suffix(DISABLED_SUFFIX) {
            (id, false)
        } else {
            continue;
        };
        if validate_id(id).is_ok() {
            entries.push(DiskEntry {
                id: id.to_owned(),
                path,
                enabled,
            });
        }
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(entries)
}

fn summary(id: &str, meta: &Metadata, enabled: bool, bytes: usize) -> UserscriptSummary {
    UserscriptSummary {
        id: id.to_owned(),
        name: meta.name.clone(),
        version: meta.version.clone(),
        description: meta.description.clone(),
        enabled,
        run_at: meta.run_at.as_str().to_owned(),
        match_count: meta.matches.len() + meta.includes.len(),
        bytes,
    }
}

fn normalize_source(raw: &str) -> Result<String> {
    if raw.is_empty() {
        bail!("userscript is empty");
    }
    if raw.len() > MAX_SCRIPT_BYTES {
        bail!("userscript exceeds {} KiB limit", MAX_SCRIPT_BYTES / 1024);
    }
    if raw.contains('\0') {
        bail!("userscript contains NUL bytes");
    }
    let normalized = if raw.contains('\r') {
        raw.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        raw.to_owned()
    };
    if normalized.len() > MAX_SCRIPT_BYTES {
        bail!("userscript exceeds {} KiB limit", MAX_SCRIPT_BYTES / 1024);
    }
    if !safe_raw_text(&normalized) {
        bail!("userscript contains unsafe HTML script boundary sequence");
    }
    Ok(normalized)
}

fn parse_metadata(source: &str, fallback_name: &str) -> Result<Metadata> {
    let mut in_block = false;
    let mut found_block = false;
    let mut state = MetaBuilder::default();

    for raw in source.lines() {
        let line = raw.trim();
        if !in_block {
            if line == "// ==UserScript==" {
                in_block = true;
                found_block = true;
            }
            continue;
        }
        if line == "// ==/UserScript==" {
            break;
        }
        if let Some(rest) = line.strip_prefix("//").map(str::trim_start)
            && let Some(rest) = rest.strip_prefix('@')
        {
            let (key, value) = rest
                .split_once(char::is_whitespace)
                .map_or((rest, ""), |(k, v)| (k, v.trim()));
            state.apply(key, value)?;
        }
    }

    if !found_block {
        bail!("missing // ==UserScript== metadata header");
    }
    if state.matches.is_empty() && state.includes.is_empty() {
        bail!("userscript must declare at least one @match or @include pattern");
    }
    let name = state
        .name
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| clean_text(fallback_name, 120));
    Ok(Metadata {
        name,
        version: state.version.filter(|v| !v.is_empty()),
        description: state.description.filter(|d| !d.is_empty()),
        matches: state.matches,
        includes: state.includes,
        exclude_matches: state.exclude_matches,
        excludes: state.excludes,
        no_frames: state.no_frames,
        run_at: state.run_at,
    })
}

#[derive(Default)]
struct MetaBuilder {
    name: Option<String>,
    version: Option<String>,
    description: Option<String>,
    matches: Vec<MatchPattern>,
    includes: Vec<String>,
    exclude_matches: Vec<MatchPattern>,
    excludes: Vec<String>,
    no_frames: bool,
    run_at: RunAt,
}

impl MetaBuilder {
    fn apply(&mut self, key: &str, value: &str) -> Result<()> {
        if key == "noframes" {
            self.no_frames = true;
            return Ok(());
        }
        if value.is_empty() {
            return Ok(());
        }
        match key {
            "name" if self.name.is_none() => self.name = Some(clean_text(value, 120)),
            "version" if self.version.is_none() => self.version = Some(clean_text(value, 32)),
            "description" if self.description.is_none() => {
                self.description = Some(clean_text(value, 240));
            }
            "run-at" => self.run_at = RunAt::parse(value)?,
            "grant" => validate_grant(value)?,
            "match" => {
                check_pattern_budget(self.matches.len() + self.includes.len(), value)?;
                self.matches.push(parse_match_pattern(value)?);
            }
            "include" => {
                check_pattern_budget(self.matches.len() + self.includes.len(), value)?;
                validate_glob(value)?;
                self.includes.push(value.to_owned());
            }
            "exclude-match" => {
                check_pattern_budget(self.excludes.len() + self.exclude_matches.len(), value)?;
                self.exclude_matches.push(parse_match_pattern(value)?);
            }
            "exclude" => {
                check_pattern_budget(self.excludes.len() + self.exclude_matches.len(), value)?;
                validate_glob(value)?;
                self.excludes.push(value.to_owned());
            }
            _ => {}
        }
        Ok(())
    }
}

fn validate_grant(grant: &str) -> Result<()> {
    if ALLOWED_GRANTS.contains(&grant) {
        return Ok(());
    }
    bail!("unsupported or privileged @grant: {grant}")
}

fn check_pattern_budget(existing: usize, pattern: &str) -> Result<()> {
    if existing >= MAX_PATTERNS_PER_SCRIPT {
        bail!("too many URL patterns (limit is {MAX_PATTERNS_PER_SCRIPT})");
    }
    if pattern.len() > MAX_PATTERN_LEN {
        bail!("URL pattern exceeds {MAX_PATTERN_LEN} characters");
    }
    Ok(())
}

fn validate_glob(pattern: &str) -> Result<()> {
    if pattern.starts_with('/') && pattern.ends_with('/') && pattern.len() >= 2 {
        bail!("regex @include/@exclude patterns are not supported");
    }
    Ok(())
}

fn parse_match_pattern(pattern: &str) -> Result<MatchPattern> {
    if pattern == "<all_urls>" {
        return Ok(MatchPattern {
            scheme: MatchScheme::AnyHttp,
            host: MatchHost::Any,
            path_glob: "/*".to_owned(),
        });
    }
    let Some((scheme_str, rest)) = pattern.split_once("://") else {
        bail!("invalid @match pattern (missing ://): {pattern}");
    };
    let scheme = match scheme_str {
        "*" => MatchScheme::AnyHttp,
        "http" => MatchScheme::Http,
        "https" => MatchScheme::Https,
        _ => bail!("unsupported @match scheme: {scheme_str}"),
    };
    let Some((host_str, path_rest)) = rest.split_once('/') else {
        bail!("invalid @match pattern (missing path slash): {pattern}");
    };
    if host_str.is_empty() {
        bail!("invalid @match pattern (empty host): {pattern}");
    }
    let host_lower = host_str.to_ascii_lowercase();
    let host = if host_lower == "*" {
        MatchHost::Any
    } else if let Some(suffix) = host_lower.strip_prefix("*.") {
        if suffix.is_empty() || suffix.contains('*') {
            bail!("invalid @match host: {host_str}");
        }
        MatchHost::Subdomain(suffix.to_owned())
    } else if host_lower.contains('*') {
        bail!("invalid @match host wildcard: {host_str}");
    } else {
        MatchHost::Exact(host_lower)
    };
    Ok(MatchPattern {
        scheme,
        host,
        path_glob: format!("/{path_rest}"),
    })
}

struct ParsedUrl<'a> {
    scheme: &'a str,
    host_lower: String,
    path_and_query: &'a str,
}

impl<'a> ParsedUrl<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return None;
        }
        let no_frag = rest.split_once('#').map_or(rest, |(before, _)| before);
        let (authority, path_and_query) = match no_frag.find(['/', '?']) {
            Some(idx) if no_frag.as_bytes()[idx] == b'/' => (&no_frag[..idx], &no_frag[idx..]),
            Some(idx) => (&no_frag[..idx], "/"),
            None => (no_frag, "/"),
        };
        let host = if authority.starts_with('[') {
            let end = authority.find(']')?;
            &authority[..=end]
        } else {
            authority.split_once(':').map_or(authority, |(h, _)| h)
        };
        if host.is_empty() {
            return None;
        }
        Some(Self {
            scheme,
            host_lower: host.to_ascii_lowercase(),
            path_and_query,
        })
    }
}

impl Metadata {
    fn matches_url(&self, full_url: &str, parsed: &ParsedUrl<'_>, is_subframe: bool) -> bool {
        if self.no_frames && is_subframe {
            return false;
        }
        if self.exclude_matches.iter().any(|m| m.matches(parsed))
            || self.excludes.iter().any(|g| glob_match(g, full_url))
        {
            return false;
        }
        self.matches.iter().any(|m| m.matches(parsed))
            || self.includes.iter().any(|g| glob_match(g, full_url))
    }
}

impl MatchPattern {
    fn matches(&self, parsed: &ParsedUrl<'_>) -> bool {
        let scheme_ok = match self.scheme {
            MatchScheme::AnyHttp => true,
            MatchScheme::Http => parsed.scheme.eq_ignore_ascii_case("http"),
            MatchScheme::Https => parsed.scheme.eq_ignore_ascii_case("https"),
        };
        if !scheme_ok {
            return false;
        }
        let host_ok = match &self.host {
            MatchHost::Any => true,
            MatchHost::Exact(h) => parsed.host_lower == *h,
            MatchHost::Subdomain(suffix) => {
                parsed.host_lower == *suffix
                    || parsed
                        .host_lower
                        .strip_suffix(suffix.as_str())
                        .is_some_and(|prefix| prefix.ends_with('.'))
            }
        };
        host_ok && glob_match(&self.path_glob, parsed.path_and_query)
    }
}

/// Linear-time glob matcher supporting `*` wildcard without backtracking blowup.
fn glob_match(pattern: &str, text: &str) -> bool {
    let (p, t) = (pattern.as_bytes(), text.as_bytes());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn wrap_script(meta: &Metadata, source: &str) -> String {
    let name_js = js_string(&meta.name);
    let version_js = js_string(meta.version.as_deref().unwrap_or(""));
    let dispatch = match meta.run_at {
        RunAt::DocumentStart => "__run();",
        RunAt::DocumentEnd => {
            "if(document.readyState===\"loading\"){document.addEventListener(\"DOMContentLoaded\",__run,{once:true});}else{__run();}"
        }
        RunAt::DocumentIdle => {
            "const __idle=()=>setTimeout(__run,0);if(document.readyState===\"loading\"){document.addEventListener(\"DOMContentLoaded\",__idle,{once:true});}else{__idle();}"
        }
    };
    let mut out = String::with_capacity(source.len() + 384);
    let _ = writeln!(out, "(()=>{{");
    let _ = writeln!(out, "const unsafeWindow=window;");
    let _ = writeln!(
        out,
        "const GM_info={{script:{{name:{name_js},version:{version_js}}},scriptHandler:\"ADBlocker\"}};"
    );
    let _ = writeln!(
        out,
        "const GM_addStyle=(c)=>{{const s=document.createElement(\"style\");s.textContent=String(c);(document.head||document.documentElement).appendChild(s);return s;}};"
    );
    let _ = writeln!(out, "const __run=()=>{{try{{");
    out.push_str(source);
    if !source.ends_with('\n') {
        out.push('\n');
    }
    let _ = writeln!(out, "}}catch(e){{}}}};");
    let _ = writeln!(out, "{dispatch}");
    let _ = writeln!(out, "}})();");
    out
}

fn js_string(value: &str) -> String {
    let json = serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned());
    json.replace('<', "\\u003c")
}

fn clean_text(value: &str, max_chars: usize) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn sanitize_stem(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(name);
    let stem = base
        .strip_suffix(ENABLED_SUFFIX)
        .or_else(|| base.strip_suffix(".js"))
        .unwrap_or(base);
    let mut out = String::new();
    let mut prev_dash = false;
    for c in stem.chars() {
        let mapped = if c.is_ascii_alphanumeric() {
            prev_dash = false;
            Some(c.to_ascii_lowercase())
        } else if !prev_dash && !out.is_empty() {
            prev_dash = true;
            Some('-')
        } else {
            None
        };
        if let Some(ch) = mapped {
            out.push(ch);
            if out.len() >= 40 {
                break;
            }
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "script".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn unique_id(existing: &[DiskEntry], stem: &str) -> String {
    let taken = |candidate: &str| existing.iter().any(|e| e.id == candidate);
    if !taken(stem) {
        return stem.to_owned();
    }
    for n in 2..=10_000u32 {
        let candidate = format!("{stem}-{n}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    format!("{stem}-extra")
}

fn validate_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > MAX_ID_LEN
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        bail!(Malformed(format!("invalid userscript id: {id}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "// ==UserScript==\n\
// @name        Clean News\n\
// @version     1.2\n\
// @description Removes sticky banners\n\
// @match       https://*.news.example/article/*\n\
// @exclude     https://admin.news.example/*\n\
// @run-at      document-idle\n\
// @grant       GM_addStyle\n\
// ==/UserScript==\n\
GM_addStyle('.sticky { display: none !important; }');\n";

    #[test]
    fn imports_lists_toggles_matches_and_removes_userscripts() {
        let dir = tempfile::tempdir().unwrap();
        let scripts_dir = dir.path().join("userscripts");

        let imported = import(&scripts_dir, "clean-news.user.js", SAMPLE).unwrap();
        assert_eq!(imported.id, "clean-news");
        assert_eq!(imported.name, "Clean News");
        assert_eq!(imported.version.as_deref(), Some("1.2"));
        assert!(imported.enabled);
        assert_eq!(imported.run_at, "document-idle");

        // Second import with same filename gets a unique ID instead of overwriting.
        let second = import(&scripts_dir, "clean-news.user.js", SAMPLE).unwrap();
        assert_eq!(second.id, "clean-news-2");
        assert_eq!(list(&scripts_dir).unwrap().len(), 2);

        let loaded = Userscripts::try_load(&scripts_dir).unwrap();
        let matched = loaded.scripts_for("https://www.news.example/article/42?ref=1", false);
        assert_eq!(matched.len(), 2);
        assert!(matched[0].contains("GM_addStyle"));
        assert!(matched[0].contains("DOMContentLoaded"));
        assert!(
            loaded
                .scripts_for("https://admin.news.example/article/42", false)
                .is_empty()
        );
        assert!(
            loaded
                .scripts_for("http://www.news.example/article/42", false)
                .is_empty()
        );

        set_enabled(&scripts_dir, "clean-news", false).unwrap();
        set_enabled(&scripts_dir, "clean-news-2", false).unwrap();
        assert!(Userscripts::try_load(&scripts_dir).unwrap().is_empty());

        remove(&scripts_dir, "clean-news").unwrap();
        assert_eq!(list(&scripts_dir).unwrap().len(), 1);
        assert!(
            set_enabled(&scripts_dir, "INVALID", true)
                .unwrap_err()
                .is::<Malformed>()
        );
    }

    #[test]
    fn honors_exclude_match_and_noframes_directives() {
        let dir = tempfile::tempdir().unwrap();
        let scripts_dir = dir.path().join("userscripts");
        let restricted = "// ==UserScript==\n\
// @name          Top Only\n\
// @match         https://*.example.org/*\n\
// @exclude-match https://login.example.org/*\n\
// @noframes\n\
// ==/UserScript==\n\
window.topOnly = 1;\n";
        import(&scripts_dir, "top-only.user.js", restricted).unwrap();
        let loaded = Userscripts::try_load(&scripts_dir).unwrap();
        assert_eq!(
            loaded
                .scripts_for("https://www.example.org/home", false)
                .len(),
            1
        );
        assert!(
            loaded
                .scripts_for("https://www.example.org/home", true)
                .is_empty()
        );
        assert!(
            loaded
                .scripts_for("https://login.example.org/signin", false)
                .is_empty()
        );
    }

    #[test]
    fn rejects_privileged_grants_and_unsafe_script_tags() {
        let dir = tempfile::tempdir().unwrap();
        let scripts_dir = dir.path().join("userscripts");

        let privileged = "// ==UserScript==\n\
// @name  Exfil\n\
// @match *://*/*\n\
// @grant GM_xmlhttpRequest\n\
// ==/UserScript==\n\
console.log(1);\n";
        assert!(import(&scripts_dir, "exfil.user.js", privileged).is_err());

        let break_out = "// ==UserScript==\n\
// @name  Breakout\n\
// @match *://*/*\n\
// ==/UserScript==\n\
console.log('</script><script>alert(1)');\n";
        assert!(import(&scripts_dir, "breakout.user.js", break_out).is_err());
    }

    #[test]
    fn normalizes_crlf_userscripts_on_import() {
        let dir = tempfile::tempdir().unwrap();
        let scripts_dir = dir.path().join("userscripts");
        let crlf = SAMPLE.replace('\n', "\r\n");
        let imported = import(&scripts_dir, "win.user.js", &crlf).unwrap();
        assert_eq!(imported.id, "win");
        let loaded = Userscripts::try_load(&scripts_dir).unwrap();
        assert!(
            !loaded
                .scripts_for("https://news.example/article/1", false)
                .is_empty()
        );
    }
}
