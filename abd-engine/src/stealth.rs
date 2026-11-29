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

//! Opt-in tracking protection (Stealth Mode) for decrypted and cleartext HTTP.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use hyper::HeaderMap;
use hyper::header::{COOKIE, HeaderName, HeaderValue, REFERER, SET_COOKIE};
use serde::{Deserialize, Serialize};

use crate::files;

pub const MAX_FILE: usize = 4096;

static X_CLIENT_DATA: HeaderName = HeaderName::from_static("x-client-data");
static SEC_GPC: HeaderName = HeaderName::from_static("sec-gpc");
static DNT: HeaderName = HeaderName::from_static("dnt");
static ONE: HeaderValue = HeaderValue::from_static("1");

/// Well-known cross-site click/campaign tracking query parameters.
const TRACKING_PARAMS: &[&str] = &[
    "fbclid",
    "gclid",
    "gbraid",
    "wbraid",
    "dclid",
    "msclkid",
    "mc_eid",
    "mc_cid",
    "yclid",
    "igshid",
    "spm",
    "vd_source",
    "si",
    "ref_src",
    "ref_url",
    "_hsenc",
    "_hsmi",
    "mkt_tok",
    "oly_enc_id",
    "oly_anon_id",
    "vero_id",
    "wickedid",
    "twclid",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StealthConfig {
    #[serde(default)]
    pub hide_referer: bool,
    #[serde(default)]
    pub strip_tracking_params: bool,
    #[serde(default)]
    pub strip_client_data: bool,
    #[serde(default)]
    pub send_gpc: bool,
    #[serde(default)]
    pub block_third_party_cookies: bool,
}

/// Per-request stealth actions computed after checking page exceptions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StealthPlan {
    pub(crate) hide_referer: bool,
    pub(crate) strip_client_data: bool,
    pub(crate) send_gpc: bool,
    pub(crate) block_cookies: bool,
}

impl StealthConfig {
    pub fn is_enabled(&self) -> bool {
        self.hide_referer
            || self.strip_tracking_params
            || self.strip_client_data
            || self.send_gpc
            || self.block_third_party_cookies
    }

    pub fn try_load(path: &Path) -> Result<Self> {
        let text = files::read_text(path, MAX_FILE)?;
        if text.is_empty() {
            return Ok(Self::default());
        }
        parse(&text)
    }

    pub fn load_or_default(path: &Path) -> Self {
        Self::try_load(path).unwrap_or_default()
    }

    pub fn format_checked(&self) -> Result<String> {
        let mut out = String::new();
        writeln!(out, "hide-referer {}", self.hide_referer)?;
        writeln!(out, "strip-tracking-params {}", self.strip_tracking_params)?;
        writeln!(out, "strip-client-data {}", self.strip_client_data)?;
        writeln!(out, "send-gpc {}", self.send_gpc)?;
        writeln!(
            out,
            "block-third-party-cookies {}",
            self.block_third_party_cookies
        )?;
        Ok(out)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = self.format_checked()?;
        let _lock = files::lock(path).context("locking stealth config")?;
        files::replace(path, text.as_bytes()).context("writing stealth config")
    }

    pub fn update(path: &Path, edit: impl FnOnce(&mut Self) -> Result<()>) -> Result<Self> {
        let _lock = files::lock(path).context("locking stealth config")?;
        let text = files::read_text(path, MAX_FILE)?;
        let mut config = if text.is_empty() {
            Self::default()
        } else {
            parse(&text)?
        };
        edit(&mut config)?;
        let text = config.format_checked()?;
        files::replace(path, text.as_bytes()).context("writing stealth config")?;
        Ok(config)
    }
}

fn parse(text: &str) -> Result<StealthConfig> {
    let mut config = StealthConfig::default();
    for (idx, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(char::is_whitespace) else {
            bail!("stealth line {}: expected key value", idx + 1);
        };
        let parsed = parse_bool(value.trim())
            .with_context(|| format!("stealth line {}: invalid boolean for {key}", idx + 1))?;
        match key {
            "hide-referer" => config.hide_referer = parsed,
            "strip-tracking-params" => config.strip_tracking_params = parsed,
            "strip-client-data" => config.strip_client_data = parsed,
            "send-gpc" => config.send_gpc = parsed,
            "block-third-party-cookies" => config.block_third_party_cookies = parsed,
            _ => {}
        }
    }
    Ok(config)
}

fn parse_bool(value: &str) -> Result<bool> {
    match value {
        "true" | "on" | "1" => Ok(true),
        "false" | "off" | "0" => Ok(false),
        _ => bail!("expected on/off or true/false"),
    }
}

fn is_tracking_param(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("utm_") || TRACKING_PARAMS.contains(&lower.as_str())
}

/// Remove known tracking query parameters from `url`, preserving untouched
/// parameters, percent-encoding, and any fragment. Returns `None` if unchanged.
pub(crate) fn strip_tracking_params(url: &str) -> Option<String> {
    let (before_fragment, fragment) = match url.split_once('#') {
        Some((before, frag)) => (before, Some(frag)),
        None => (url, None),
    };
    let (base, query) = before_fragment.split_once('?')?;
    if query.is_empty() {
        return None;
    }
    let mut kept = Vec::new();
    let mut removed = false;
    for pair in query.split('&') {
        let name = pair.split_once('=').map_or(pair, |(k, _)| k);
        if !name.is_empty() && is_tracking_param(name) {
            removed = true;
        } else {
            kept.push(pair);
        }
    }
    if !removed {
        return None;
    }
    let mut out = String::with_capacity(url.len());
    out.push_str(base);
    if !kept.is_empty() {
        out.push('?');
        for (i, pair) in kept.iter().enumerate() {
            if i > 0 {
                out.push('&');
            }
            out.push_str(pair);
        }
    }
    if let Some(frag) = fragment {
        out.push('#');
        out.push_str(frag);
    }
    Some(out)
}

/// Registrable site identifier (eTLD+1 in ASCII lowercase, or canonical IP).
pub(crate) fn site_key(host: &str) -> String {
    let trimmed = host.trim().trim_end_matches('.');
    let lower = trimmed.to_ascii_lowercase();
    if let Some(name) = crate::public_suffix::Name::parse(&lower)
        && let Some(root) = name.root()
    {
        return root.to_owned();
    }
    lower
}

pub(crate) fn is_cross_site_referer(referer: &str, request_host: &str) -> bool {
    let Some(page) = crate::filter::parse_http_page(referer) else {
        return false;
    };
    let referer_host = page.hostname();
    if referer_host.is_empty() || request_host.is_empty() {
        return false;
    }
    site_key(referer_host) != site_key(request_host)
}

pub(crate) fn apply_request_headers(plan: StealthPlan, headers: &mut HeaderMap, host: &str) {
    if plan.hide_referer
        && headers
            .get(REFERER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|referer| is_cross_site_referer(referer, host))
    {
        headers.remove(REFERER);
    }
    if plan.strip_client_data {
        headers.remove(&X_CLIENT_DATA);
    }
    if plan.send_gpc {
        if !headers.contains_key(&SEC_GPC) {
            headers.insert(SEC_GPC.clone(), ONE.clone());
        }
        if !headers.contains_key(&DNT) {
            headers.insert(DNT.clone(), ONE.clone());
        }
    }
    if plan.block_cookies {
        headers.remove(COOKIE);
    }
}

pub(crate) fn apply_response_headers(plan: StealthPlan, headers: &mut HeaderMap) {
    if plan.block_cookies {
        headers.remove(SET_COOKIE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_stealth_config_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stealth");
        assert_eq!(
            StealthConfig::try_load(&path).unwrap(),
            StealthConfig::default()
        );

        let updated = StealthConfig::update(&path, |cfg| {
            cfg.hide_referer = true;
            cfg.strip_tracking_params = true;
            cfg.send_gpc = true;
            Ok(())
        })
        .unwrap();
        assert!(updated.is_enabled());
        assert_eq!(StealthConfig::try_load(&path).unwrap(), updated);
    }

    #[test]
    fn strips_tracking_parameters_and_preserves_functional_ones() {
        assert_eq!(
            strip_tracking_params(
                "https://shop.example/item?id=42&utm_source=news&fbclid=abc&color=blue#top"
            )
            .as_deref(),
            Some("https://shop.example/item?id=42&color=blue#top")
        );
        assert_eq!(
            strip_tracking_params("https://shop.example/item?UTM_CAMPAIGN=spring&gclid=123")
                .as_deref(),
            Some("https://shop.example/item")
        );
        assert_eq!(
            strip_tracking_params("https://shop.example/item?id=42&sort=asc"),
            None
        );
    }

    #[test]
    fn hides_only_cross_site_referer_and_applies_headers() {
        let mut same = HeaderMap::new();
        same.insert(
            REFERER,
            HeaderValue::from_static("https://sub.example.co.uk/page"),
        );
        same.insert(X_CLIENT_DATA.clone(), HeaderValue::from_static("secret"));
        same.insert(COOKIE, HeaderValue::from_static("session=1"));

        let plan = StealthPlan {
            hide_referer: true,
            strip_client_data: true,
            send_gpc: true,
            block_cookies: false,
        };
        apply_request_headers(plan, &mut same, "api.example.co.uk");
        assert!(same.contains_key(REFERER));
        assert!(!same.contains_key(&X_CLIENT_DATA));
        assert_eq!(same.get(&SEC_GPC).unwrap(), "1");
        assert_eq!(same.get(&DNT).unwrap(), "1");
        assert!(same.contains_key(COOKIE));

        let mut cross = HeaderMap::new();
        cross.insert(REFERER, HeaderValue::from_static("https://other.test/ref"));
        cross.insert(COOKIE, HeaderValue::from_static("track=1"));
        let cross_plan = StealthPlan {
            block_cookies: true,
            ..plan
        };
        apply_request_headers(cross_plan, &mut cross, "api.example.co.uk");
        assert!(!cross.contains_key(REFERER));
        assert!(!cross.contains_key(COOKIE));

        let mut resp = HeaderMap::new();
        resp.insert(SET_COOKIE, HeaderValue::from_static("track=2; Path=/"));
        apply_response_headers(cross_plan, &mut resp);
        assert!(!resp.contains_key(SET_COOKIE));
    }
}
