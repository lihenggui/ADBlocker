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

//! What to send in place of a blocked response, by the rules for every app
//! and those for the one that asked together.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use adblock::Engine;
use adblock::filters::network::NetworkFilterMask as Mask;
use adblock::lists::{FilterSet, ParseOptions, RuleTypes};
use adblock::request::Request;
use adblock::resources::{InMemoryResourceStorage, Resource, ResourceStorage};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use bytes::Bytes;
use hyper::header::HeaderValue;
use serde::{Deserialize, Serialize};

use super::numbered::Numbered;
use crate::rule::options::literal_parts;
use crate::rule::{REDIRECT_EXCEPTION, Rule};

/// The fixed resource to send in place of a blocked request's response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redirect {
    pub content_type: HeaderValue,
    pub body: Bytes,
}

impl Redirect {
    /// The bundled resource of this name.
    fn bundled(name: &str) -> Option<Self> {
        // The build-time bundle embeds 104,577 bytes of JSON for the fixed
        // substitutes. Kept apart, they are not in scriptlet lookup.
        static RESOURCES: LazyLock<ResourceStorage> = LazyLock::new(|| {
            let resources: Vec<Resource> =
                serde_json::from_str(include_str!("../../resources/redirects.json"))
                    .expect("bundled redirect resources are valid");
            ResourceStorage::from_backend(InMemoryResourceStorage::from_resources(resources))
        });
        Self::decode(&RESOURCES.get_redirect_resource(name)?)
    }

    fn decode(data_url: &str) -> Option<Self> {
        let (mime, data) = data_url.strip_prefix("data:")?.split_once(";base64,")?;
        Some(Self {
            content_type: HeaderValue::from_str(mime).ok()?,
            body: BASE64_STANDARD.decode(data).ok()?.into(),
        })
    }
}

/// A rule that names a resource, to send it or as an exception to that.
#[derive(Deserialize, Serialize)]
struct Substitute {
    exception: bool,
    /// The resource and its priority, as written.
    name: String,
}

/// The rules for one kind of source. Those for a page can match an app's
/// name, and the reverse, so the two are kept apart.
struct Side {
    substitutes: Option<Numbered<Substitute>>,
    /// The exceptions to every substitute, of which one match is enough.
    exceptions: Engine,
}

pub(crate) struct Redirects {
    page: Side,
    app: Side,
}

/// The resource named and its priority, as adblock-rust reads them.
fn prioritized(substitute: &str) -> (&str, i32) {
    substitute
        .rsplit_once(':')
        .and_then(|(name, priority)| Some((name, priority.parse().ok()?)))
        .unwrap_or((substitute, 0))
}

impl Side {
    /// The rules that match any of `requests`, in the order of the lists.
    fn matching(&self, requests: &[Request]) -> impl Iterator<Item = &Substitute> {
        // One can match with several sources of an app.
        let found: BTreeMap<_, _> = self
            .substitutes
            .iter()
            .flat_map(|rules| requests.iter().flat_map(|req| rules.matching(req)))
            .collect();
        found.into_values()
    }

    fn excepts(&self, requests: &[Request]) -> bool {
        requests
            .iter()
            .any(|req| self.exceptions.check_network_request(req).important)
    }

    fn cached(substitutes: &[u8], exceptions: &[u8]) -> Option<Self> {
        let mut engine = Engine::default();
        // Checked by the engine against its own checksum.
        engine.deserialize(exceptions).ok()?;
        Some(Self {
            substitutes: Numbered::cached(substitutes)?,
            exceptions: engine,
        })
    }
}

impl Redirects {
    pub(super) const PARTS: usize = 4;

    /// What to send for the blocked request `req`, which `own` is as the
    /// app's. Of equal priorities the first in the lists stands, and the
    /// rules for apps are after those for every app.
    pub(super) fn find(&self, req: &Request, own: &[Request]) -> Option<Redirect> {
        let page = std::slice::from_ref(req);
        let found: Vec<_> = self
            .page
            .matching(page)
            .chain(self.app.matching(own))
            .collect();
        let excepted: HashSet<_> = found
            .iter()
            .filter(|rule| rule.exception)
            .map(|rule| rule.name.as_str())
            .collect();
        let (name, _) = found
            .iter()
            .filter(|rule| !rule.exception && !excepted.contains(rule.name.as_str()))
            .map(|rule| prioritized(&rule.name))
            .reduce(|best, next| if next.1 > best.1 { next } else { best })?;
        if self.page.excepts(page) || self.app.excepts(own) {
            return None;
        }
        Redirect::bundled(name)
    }

    /// To be read back by [`Redirects::cached`].
    pub(super) fn serialized(&self) -> [Vec<u8>; Self::PARTS] {
        [
            Numbered::serialized(self.page.substitutes.as_ref()),
            self.page.exceptions.serialize(),
            Numbered::serialized(self.app.substitutes.as_ref()),
            self.app.exceptions.serialize(),
        ]
    }

    /// What [`Redirects::serialized`] kept, if it is whole.
    pub(super) fn cached(kept: [&[u8]; Self::PARTS]) -> Option<Self> {
        let [page, page_exceptions, app, app_exceptions] = kept;
        Some(Self {
            page: Side::cached(page, page_exceptions)?,
            app: Side::cached(app, app_exceptions)?,
        })
    }
}

/// The rules of a [`Side`], as they are found in the lists.
#[derive(Default)]
struct Lines {
    substitutes: Vec<String>,
    exceptions: String,
}

impl Lines {
    /// `bare` is an exception that names no resource.
    fn add(&mut self, line: &str, bare: bool) {
        if !bare {
            self.substitutes.push(line.to_owned());
            return;
        }
        let Some((pattern, options)) = literal_parts(line) else {
            return;
        };
        let out = &mut self.exceptions;
        // As an exception it would also be one for documents.
        out.push_str(pattern.strip_prefix("@@").expect("bare redirect exception"));
        let options = options.split(',').filter(|option| *option != "important");
        for (separator, option) in std::iter::once('$')
            .chain(std::iter::repeat(','))
            .zip(options)
        {
            out.push(separator);
            out.push_str(if option == REDIRECT_EXCEPTION {
                "important"
            } else {
                option
            });
        }
        out.push('\n');
    }

    fn compile(self) -> Side {
        let mut set = FilterSet::new(false);
        let options = ParseOptions {
            rule_types: RuleTypes::NetworkOnly,
            ..ParseOptions::default()
        };
        set.add_filter_list(self.exceptions, options);
        Side {
            substitutes: Numbered::compile(&self.substitutes, |rule| Substitute {
                exception: rule.mask.contains(Mask::IS_EXCEPTION),
                name: rule.modifier_option.unwrap_or_default().to_owned(),
            }),
            // As in `MatcherLists::compile`.
            exceptions: Engine::new_with_filter_set_no_optimize(set),
        }
    }
}

#[derive(Default)]
pub(crate) struct RedirectProjections {
    page: Lines,
    app: Lines,
}

impl RedirectProjections {
    pub(crate) fn add_web(&mut self, source: &Rule<'_>, disabled: &HashSet<u64>) {
        // Parsing an ordinary rule a second time here is unnecessary.
        if !source.has_redirect_option() {
            return;
        }
        if source.network().is_some_and(|rule| {
            rule.is_redirect() && !rule.is_badfilter() && !disabled.contains(&rule.get_id())
        }) {
            self.page
                .add(&source.normalized(), source.redirect_exception);
        }
    }

    pub(super) fn add_app(&mut self, line: &str, bare: bool) {
        self.app.add(line, bare);
    }

    /// `None` where there is nothing to send.
    pub(crate) fn compile(self) -> Option<Redirects> {
        let [page, app] = [self.page, self.app].map(Lines::compile);
        (page.substitutes.is_some() || app.substitutes.is_some()).then_some(Redirects { page, app })
    }
}
