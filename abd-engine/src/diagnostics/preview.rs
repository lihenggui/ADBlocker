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

//! Test a single draft against a recording without changing the live filters.

use std::path::Path;

use anyhow::Result;

use crate::filter::{Filters, Page, parse_http_page, rule_url};
use crate::protocol_types::RuleTrial;
use crate::rulecheck::{self, SourcePermissions};
use crate::{apps, host, live};

impl RuleTrial {
    pub(crate) fn valid(&self) -> bool {
        let host = &self.host;
        self.rule.len() <= 4096
            && !self.rule.is_empty()
            && self.rule.trim() == self.rule
            && !self.rule.chars().any(char::is_control)
            && apps::Identity::parse(&self.app).is_some()
            && host.len() <= 255
            && ((host::is_host(host) && !host.contains(':'))
                || host::bracketed_ipv6(host).is_some())
            && self.method.as_deref().is_none_or(live::valid_method)
            && self.page.as_ref().is_none_or(|value| value.len() <= 2048)
            && self.kind.as_ref().is_none_or(|value| value.len() <= 64)
            && self.url.as_deref().is_none_or(|url| {
                url.len() <= 2048
                    && host::canonical_http_url(url).is_some_and(|url| {
                        let Some((_, tail)) = url.split_once("://") else {
                            return false;
                        };
                        let authority = tail.split('/').next().unwrap_or_default();
                        authority
                            .strip_prefix(host)
                            .is_some_and(|port| port.is_empty() || port.starts_with(':'))
                    })
            })
    }
}

pub(crate) fn matches(trial: &RuleTrial) -> Result<bool> {
    let checked = rulecheck::check(&trial.rule, SourcePermissions::USER);
    if checked.rules != 1 || !checked.issues.is_empty() {
        return Ok(false);
    }
    // A lone exception can appear to succeed even when it did not match.
    // Require it to override a real block at both the host and request gates.
    let allow = trial.rule.starts_with("@@");
    let text = if allow {
        format!("||{}^\n{}", trial.host, trial.rule)
    } else {
        trial.rule.clone()
    };
    let input = std::iter::once(Ok((Path::new("rules/user.txt"), text)));
    let filters = Filters::build(input, None, true, 2)?;
    let app = filters.for_app(&trial.app);
    let Some(url) = trial.url.as_deref() else {
        return Ok(app.blocks_domain(&trial.host) != allow);
    };
    if allow && app.blocks_host(&trial.host) {
        return Ok(false);
    }
    let Some(address) = rule_url(url) else {
        return Ok(false);
    };
    let source;
    let page = if trial.page.as_deref() == Some(url) {
        Page::Itself
    } else {
        source = trial.page.as_deref().and_then(parse_http_page);
        source.as_ref().map_or(Page::NONE, Page::Named)
    };
    let check = app.check_parsed(
        &address,
        page,
        trial.kind.as_deref().unwrap_or("other"),
        trial.method.as_deref().unwrap_or("GET"),
    );
    Ok(if allow {
        !check.blocked && check.exception.as_deref() == Some(&trial.rule)
    } else {
        check.blocked && check.rule.as_deref() == Some(&trial.rule)
    })
}
