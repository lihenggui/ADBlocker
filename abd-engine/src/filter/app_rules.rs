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

//! Rules for named apps (`$app=`), an option adblock-rust does not have.
//!
//! They are kept apart from the web rules, in engines where the source of
//! a request is the app that made it: the option is rewritten as the
//! source condition those engines index. The page a request came from is
//! not a source there, so a rule that also needs one is left out. An app
//! can be several sources (`app_patterns.rs`), and a rule is for it when
//! the rule matches with any of them.
//!
//! The members of a shared UID are not told apart, so none of these rules
//! is applied to them: which app a rule would need to know is not known.
//! An exception for one app that allows every address, as lists have them,
//! would otherwise allow it to every such group.

use std::collections::{BTreeMap, HashSet};

use adblock::Engine;
use adblock::blocker::BlockerResult;
use adblock::filters::network::{NetworkFilter, NetworkFilterMask as Mask};
use adblock::lists::{FilterSet, ParseOptions, RuleTypes};
use adblock::request::Request;
use adblock::sourcemap::FilterRuleDebugInfo;
use serde::{Deserialize, Serialize};

use super::Check;
use super::app_patterns::{EVERY_PACKAGE, Patterns};
use super::host_rules::{GuardCoverage, can_guard, write_guards};
use super::matcher::{MatcherList, MatcherLists, OriginalLines};
use super::numbered::Numbered;
use super::redirects::RedirectProjections;
use super::removeparam;
use crate::rule::{self, AppRule, Code, RuleReason, SourcePermissions, whole_pattern};

/// An exception for every address, as a guard: the exception it stands
/// for could not be narrowed to hosts.
const ANY_HOST: &str = "@@|https://";

/// The option that the apps of a rule are written as for adblock-rust.
pub(super) const SOURCE: &str = "domain=";

pub(crate) struct AppRules {
    pub(super) blocks: Engine,
    pub(super) parameters: Engine,
    pub(crate) block_originals: OriginalLines,
    pub(crate) exception_originals: OriginalLines,
    pub(crate) host_originals: OriginalLines,
    exceptions: Engine,
    /// The blocks of a whole host, for a connection that stays encrypted.
    pub(crate) hosts: Engine,
    /// Where an exception may apply, for a host refused before a request.
    guards: Engine,
    /// A policy found with one source of the app can have its exception
    /// with another.
    policies: Option<Numbered<Policy>>,
}

/// A policy for the pages of an app, or an exception to the one it names
/// or to all of them.
#[derive(Deserialize, Serialize)]
struct Policy {
    exception: bool,
    directive: Option<String>,
}

impl Policy {
    fn compile(lines: &[String]) -> Option<Numbered<Self>> {
        Numbered::compile(lines, |rule| Self {
            exception: rule.mask.contains(Mask::IS_EXCEPTION),
            directive: rule.modifier_option.map(str::to_owned),
        })
    }
}

struct Scoped<'a> {
    pattern: &'a str,
    unscoped: String,
    /// The apps as sources for adblock-rust.
    apps: String,
}

struct Projected<'a> {
    rule: Scoped<'a>,
    id: u64,
    bad: bool,
    is_redirect: bool,
    is_csp: bool,
    is_removeparam: bool,
    redirect_exception: bool,
    line: String,
    original: &'a str,
}

fn scoped<'a>(rule: &AppRule<'a>, patterns: &mut Patterns) -> Result<Projected<'a>, RuleReason> {
    let original = rule.original;
    let condition = rule.condition().ok_or(Code::AppCondition)?;
    let prepared = patterns.prepare(condition.apps).ok_or(Code::AppPattern)?;
    let mut unscoped = condition.pattern.to_owned();
    let mut separator = '$';
    for option in condition.options {
        unscoped.push(separator);
        unscoped.push_str(option);
        separator = ',';
    }
    let unscoped = rule::canonical_host_options(&unscoped).into_owned();
    let sources = patterns.sources(&prepared.condition);
    let widened = sources.is_none();
    // Where there is no name left for its apps, an exception is for all.
    let sources = sources.or_else(|| {
        let exception = condition.pattern.starts_with("@@");
        exception.then(|| EVERY_PACKAGE.to_owned())
    });
    let rule = Scoped {
        pattern: condition.pattern,
        unscoped,
        apps: sources.ok_or(Code::AppPattern)?,
    };
    let line = rule.for_sources(&rule.apps);
    let source = rule::read(&line);
    let parsed = source.network().ok_or_else(|| {
        source
            .check_matcher(SourcePermissions::USER)
            .err()
            .unwrap_or_else(|| Code::NetworkSyntax.into())
    })?;
    if widened && parsed.is_badfilter() {
        // It would take back the exceptions for other apps.
        return Err(Code::AppPattern.into());
    }
    let named = prepared.condition.negates_patterns() && !widened;
    let line = named.then(|| rule.without_index(&parsed)).flatten();
    patterns.keep_named(prepared);
    Ok(Projected {
        rule,
        id: parsed.get_id(),
        bad: parsed.is_badfilter(),
        is_redirect: parsed.is_redirect(),
        is_csp: parsed.is_csp(),
        is_removeparam: parsed.is_removeparam(),
        redirect_exception: source.redirect_exception,
        line: line.unwrap_or_else(|| source.normalized().into_owned()),
        original,
    })
}

impl Scoped<'_> {
    fn exception(&self) -> bool {
        self.pattern.starts_with("@@")
    }

    /// The whole rule, for these sources.
    fn for_sources(&self, sources: &str) -> String {
        let has_options = self.pattern != self.unscoped;
        let separator = if has_options { ',' } else { '$' };
        format!("{}{separator}{SOURCE}{sources}", self.unscoped)
    }

    /// `rule`, which has no options, for the apps of this one.
    fn for_apps(&self, rule: &str) -> String {
        format!("{rule}${SOURCE}{}", self.apps)
    }

    /// The rule as adblock-rust would have it without a name for its apps,
    /// if it leaves that out, as one it could find by its destinations
    /// alone. The name would be a way to find it.
    fn without_index(&self, parsed: &NetworkFilter<'_>) -> Option<String> {
        if parsed.opt_to_domains.is_none() && parsed.opt_not_to_domains.is_none() {
            return None;
        }
        let line = self.for_sources(EVERY_PACKAGE);
        let source = rule::read(&line);
        let line = source.normalized();
        let found = source
            .network()
            .is_some_and(|rule| rule::denyallow_matcher_applies(&line, rule));
        (!found).then(|| line.into_owned())
    }

    fn whole_host(&self) -> Option<(String, &str)> {
        (self.pattern == self.unscoped)
            .then(|| whole_pattern(self.pattern))
            .flatten()
            .map(|(rule, host)| (self.for_apps(&rule), host))
    }

    fn guards(&self, out: &mut String) {
        let mut found = String::new();
        // A rule taken back with `$badfilter` is left out before this.
        let source = rule::read(&self.unscoped);
        let any_host = source
            .network()
            .filter(|rule| can_guard(&source, rule))
            .is_some_and(|rule| {
                matches!(
                    write_guards(&source, &rule, &mut found),
                    GuardCoverage::Unbounded
                )
            });
        for guard in found.lines().chain(any_host.then_some(ANY_HOST)) {
            out.push_str(&self.for_apps(guard));
            out.push('\n');
        }
    }
}

pub(crate) fn validate(rule: &AppRule<'_>, patterns: &mut Patterns) -> Result<(), RuleReason> {
    let projected = scoped(rule, patterns)?;
    if rule.has_denyallow()
        && !rule::parse_network(&projected.line)
            .is_some_and(|rule| rule::denyallow_matcher_applies(&projected.line, rule))
    {
        return Err(Code::DenyallowMatcher.into());
    }
    Ok(())
}

fn engine(rules: String, debug: bool) -> Engine {
    let mut set = FilterSet::new(debug);
    let options = ParseOptions {
        rule_types: RuleTypes::NetworkOnly,
        ..ParseOptions::default()
    };
    set.add_filter_list(rules, options);
    Engine::new_with_filter_set(set)
}

#[derive(Default)]
pub(crate) struct AppProjections<'a> {
    rules: Vec<Projected<'a>>,
}

impl<'a> AppProjections<'a> {
    pub(crate) fn add(&mut self, rule: &AppRule<'a>, patterns: &mut Patterns) {
        // Rule diagnostics use the same projection to explain rejected rules.
        self.rules.extend(scoped(rule, patterns).ok());
    }

    /// Tell the host projection each host an app rule blocks whole.
    pub(crate) fn compile(
        self,
        debug: bool,
        mut visit_host: impl FnMut(&str, &str),
        mut redirects: Option<&mut RedirectProjections>,
    ) -> Option<AppRules> {
        let rules = self.rules;
        if rules.is_empty() {
            return None;
        }
        let disabled: HashSet<u64> = rules
            .iter()
            .filter_map(|entry| entry.bad.then_some(entry.id))
            .collect();
        let mut blocks = MatcherList::with_capacity(0);
        let mut exceptions = MatcherList::with_capacity(0);
        let mut hosts = MatcherList::with_capacity(0);
        let [mut guards, mut parameters] = [const { String::new() }; 2];
        let mut policies = Vec::new();
        for Projected {
            rule,
            id,
            bad,
            is_redirect,
            is_csp,
            is_removeparam,
            redirect_exception,
            line,
            original,
        } in rules
        {
            if bad || disabled.contains(&id) {
                continue;
            }
            if is_redirect && let Some(redirects) = &mut redirects {
                redirects.add_app(&line, redirect_exception);
            }
            if redirect_exception {
                continue;
            }
            let original = debug.then_some(original);
            if is_csp {
                policies.push(line);
            } else if rule.exception() {
                rule.guards(&mut guards);
                exceptions.push(&line, original);
            } else {
                if is_removeparam {
                    parameters.push_str(&line);
                    parameters.push('\n');
                }
                if let Some((line, host)) = rule.whole_host() {
                    visit_host(host, &rule.apps);
                    hosts.push(&line, original);
                }
                blocks.push(&line, original);
            }
        }
        let compile = |list| {
            let mut matcher = MatcherLists::new(debug);
            matcher.finish_list(
                list,
                ParseOptions {
                    rule_types: RuleTypes::NetworkOnly,
                    ..ParseOptions::default()
                },
            );
            matcher.compile()
        };
        let (blocks, block_originals) = compile(blocks);
        let (exceptions, exception_originals) = compile(exceptions);
        let (hosts, host_originals) = compile(hosts);
        Some(AppRules {
            blocks,
            parameters: engine(parameters, false),
            block_originals,
            exceptions,
            exception_originals,
            hosts,
            host_originals,
            guards: engine(guards, false),
            policies: Policy::compile(&policies),
        })
    }
}

impl AppRules {
    pub(crate) const PARTS: usize = 6;

    /// The engines as they are kept, each to be read back by
    /// [`AppRules::compiled`] in this order.
    pub(crate) fn serialized(&self) -> [Vec<u8>; Self::PARTS] {
        [
            self.blocks.serialize(),
            self.exceptions.serialize(),
            self.hosts.serialize(),
            self.guards.serialize(),
            self.parameters.serialize(),
            Numbered::serialized(self.policies.as_ref()),
        ]
    }

    /// What [`AppRules::serialized`] kept, if it is whole.
    pub(crate) fn compiled(kept: [&[u8]; Self::PARTS]) -> Option<Self> {
        let [blocks, exceptions, hosts, guards, parameters, policies] = kept;
        let engine = |compiled: &[u8]| {
            let mut engine = Engine::default();
            // Checked by the engine against its own checksum.
            engine.deserialize(compiled).ok()?;
            Some(engine)
        };
        Some(Self {
            blocks: engine(blocks)?,
            parameters: engine(parameters)?,
            block_originals: OriginalLines::default(),
            exception_originals: OriginalLines::default(),
            host_originals: OriginalLines::default(),
            exceptions: engine(exceptions)?,
            hosts: engine(hosts)?,
            guards: engine(guards)?,
            policies: Numbered::cached(policies)?,
        })
    }

    /// Judges `req` by the rules of `web` and those of the app together:
    /// a block of either is taken back by an exception of either, and an
    /// `$important` block by none. `blocks` is the engine of this that
    /// stands beside `web`, and `own` is `req` as the app's
    /// (`Scope::requests`).
    pub(crate) fn check(
        &self,
        web: &Engine,
        blocks: (&Engine, &OriginalLines),
        req: &Request,
        own: &[Request],
        web_originals: Option<&OriginalLines>,
    ) -> Check {
        let found = web.check_network_request(req);
        let web_rule = found.filter.is_some();
        let show_web = |rule: FilterRuleDebugInfo| match web_originals {
            Some(originals) => originals.shown(rule),
            None => rule.raw_line,
        };
        let mut check = Check {
            blocked: found.should_block(),
            rule: found.filter.and_then(show_web),
            exception: found.exception.and_then(show_web),
            redirect: None,
            rewritten_url: found.rewritten_url,
        };
        if found.important {
            return check;
        }
        let blocked = blocked(blocks.0, own);
        let exception = (!blocked.important && (web_rule || blocked.filter.is_some()))
            .then(|| self.exception(own))
            .flatten();
        if !blocked.important {
            check.rewritten_url =
                removeparam::merge(&req.url, check.rewritten_url, blocked.rewritten_url);
        }
        if blocked.important {
            check.blocked = true;
            check.exception = None;
        } else if let Some(exception) = exception {
            check.blocked = false;
            check.exception = self.exception_originals.shown(exception);
        } else if !web_rule && blocked.filter.is_some() {
            // The web rules had no block to look for an exception to.
            let exception = web.check_network_request_subset(req, true, true).exception;
            check.blocked = exception.is_none();
            check.exception = exception.and_then(show_web);
        }
        // The rule that decided: the app's where no web rule matched, and
        // where its `$important` block stands against a web exception.
        if !web_rule || blocked.important {
            check.rule = blocked.filter.and_then(|rule| blocks.1.shown(rule));
        }
        check
    }

    fn exception(&self, own: &[Request]) -> Option<FilterRuleDebugInfo> {
        own.iter().find_map(|req| {
            self.exceptions
                .check_network_request_subset(req, true, true)
                .exception
        })
    }

    /// Whether no exception of the app could apply to a request of the host
    /// that `own` is for.
    pub(super) fn unguarded(&self, own: &[Request], web: Option<&Engine>) -> bool {
        own.iter().all(|req| {
            super::unguarded(&self.guards, req)
                && web.is_none_or(|guards| super::unguarded(guards, req))
        })
    }

    /// The URL without the parameters that the app's rules remove.
    pub(super) fn rewritten_url(&self, own: &[Request]) -> Option<String> {
        own.iter().fold(None, |rewritten, req| {
            let next = self.parameters.check_network_request(req).rewritten_url;
            removeparam::merge(&req.url, rewritten, next)
        })
    }

    /// The policies of the app's rules for a page.
    pub(super) fn csp(&self, own: &[Request]) -> Option<String> {
        let rules = self.policies.as_ref()?;
        let found: BTreeMap<_, _> = own.iter().flat_map(|req| rules.matching(req)).collect();
        let mut excepted = HashSet::new();
        for policy in found.values().filter(|policy| policy.exception) {
            excepted.insert(policy.directive.as_deref()?);
        }
        // Each once: a directive already taken is left out like an excepted one.
        let mut left_out = excepted;
        let directives: Vec<_> = found
            .values()
            .filter(|policy| !policy.exception)
            .filter_map(|policy| policy.directive.as_deref())
            .filter(|directive| left_out.insert(*directive))
            .collect();
        (!directives.is_empty()).then(|| directives.join(","))
    }
}

/// What the rules of `engine` say of the app's request: an `$important` one
/// before the others, and the parameters that any of them removes.
fn blocked(engine: &Engine, own: &[Request]) -> BlockerResult {
    let mut found = BlockerResult::default();
    for req in own {
        let next = engine.check_network_request_subset(req, false, false);
        found.rewritten_url =
            removeparam::merge(&req.url, found.rewritten_url.take(), next.rewritten_url);
        if found.filter.is_none() || (next.important && !found.important) {
            found.filter = next.filter;
            found.important = next.important;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::{Filters, Page};

    fn filters(rules: &str) -> Filters {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("list.txt"), rules).unwrap();
        Filters::load(&[dir.path()], true).unwrap()
    }

    fn blocked(filters: &Filters, app: &str, url: &str) -> bool {
        filters
            .for_app(app)
            .check_with_page(url, Page::NONE, "other", "GET")
            .blocked
    }

    #[test]
    fn a_rule_for_an_app_blocks_that_app_and_no_other() {
        let f = filters("||shop.example^$app=com.reader|com.Viewer\n");
        for app in ["com.reader", "com.viewer", "12:com.reader"] {
            assert!(blocked(&f, app, "https://api.shop.example/ad"), "{app}");
            assert!(f.for_app(app).blocks_domain("api.shop.example"), "{app}");
            assert!(f.for_app(app).blocks_host("api.shop.example"), "{app}");
        }
        for app in ["com.shop", "com.reader.lite", "reader", "@com.reader"] {
            assert!(!blocked(&f, app, "https://api.shop.example/ad"), "{app}");
            assert!(!f.for_app(app).blocks_domain("api.shop.example"), "{app}");
            assert!(!f.for_app(app).blocks_host("api.shop.example"), "{app}");
        }
        assert!(!f.blocks_host("api.shop.example"));
        let any = f.check("https://api.shop.example/ad", "", "other", "GET");
        assert!(!any.blocked);
    }

    #[test]
    fn a_rule_for_an_app_keeps_mixed_case_destination_options() {
        let f = filters("||ads.example/asset$app=com.reader,to=ADS.example");
        assert!(blocked(&f, "com.reader", "https://ads.example/asset"));
        assert!(!blocked(&f, "com.other", "https://ads.example/asset"));
    }

    #[test]
    fn a_rule_for_every_app_but_one_spares_that_one() {
        let f = filters("||shop.example^$app=~com.shop\n");
        assert!(blocked(&f, "com.reader", "https://shop.example/"));
        assert!(f.for_app("com.reader").blocks_host("shop.example"));
        assert!(!blocked(&f, "com.shop", "https://shop.example/"));
        assert!(!f.for_app("com.shop").blocks_domain("shop.example"));
    }

    #[test]
    fn an_exception_for_an_app_takes_back_a_block_for_every_app() {
        let f = filters("||ads.example^\n@@||ads.example^$app=com.reader\n");
        assert!(!blocked(&f, "com.reader", "https://ads.example/a.js"));
        assert!(!f.for_app("com.reader").blocks_domain("ads.example"));
        assert!(!f.for_app("com.reader").blocks_host("ads.example"));
        assert!(blocked(&f, "com.other", "https://ads.example/a.js"));
        assert!(f.for_app("com.other").blocks_host("ads.example"));
        assert!(f.blocks_host("ads.example"));
    }

    #[test]
    fn an_exception_for_every_app_takes_back_a_block_for_one() {
        let f = filters("||shop.example^$app=com.reader\n@@||shop.example/pay\n");
        assert!(blocked(&f, "com.reader", "https://shop.example/ad"));
        assert!(!blocked(&f, "com.reader", "https://shop.example/pay"));
        // A request to the host may be the one excepted.
        assert!(!f.for_app("com.reader").blocks_host("shop.example"));
        assert!(f.for_app("com.reader").blocks_domain("shop.example"));
    }

    #[test]
    fn a_host_is_not_refused_before_a_request_an_app_exception_may_allow() {
        let f = filters(
            "||ads.example^\n||wide.example^\n\
             @@||ads.example/ok.js$app=com.reader\n\
             @@/consent.$app=com.wide\n",
        );
        assert!(!f.for_app("com.reader").blocks_host("ads.example"));
        assert!(blocked(&f, "com.reader", "https://ads.example/ad.js"));
        assert!(!blocked(&f, "com.reader", "https://ads.example/ok.js"));
        assert!(f.for_app("com.reader").blocks_host("wide.example"));
        assert!(f.for_app("com.other").blocks_host("ads.example"));
        // An exception without a host can apply to any.
        assert!(!f.for_app("com.wide").blocks_host("wide.example"));
        assert!(!blocked(&f, "com.wide", "https://wide.example/consent.js"));
    }

    #[test]
    fn an_important_block_is_taken_back_by_no_exception() {
        let f = filters(
            "||ads.example^$important,app=com.reader\n@@||ads.example^\n\
             ||web.example^$important\n@@||web.example^$app=com.reader\n",
        );
        assert!(blocked(&f, "com.reader", "https://ads.example/"));
        assert!(!blocked(&f, "com.other", "https://ads.example/"));
        assert!(blocked(&f, "com.reader", "https://web.example/"));

        let f = filters("||x.example^\n@@||x.example^\n||x.example^$important,app=com.reader\n");
        let check = f.for_app("com.reader").check_with_page(
            "https://x.example/",
            Page::NONE,
            "other",
            "GET",
        );
        assert!(check.blocked);
        assert_eq!(
            check.rule.as_deref(),
            Some("||x.example^$important,app=com.reader")
        );
    }

    #[test]
    fn a_shared_uid_is_judged_by_the_rules_for_every_app_alone() {
        let f = filters(
            "||ads.example^\n@@||ads.example^$app=com.member\n\
             ||shop.example^$app=com.member\n\
             ||other.example^\n@@*$app=com.cinema\n",
        );
        let group = "@com.shared";
        assert!(blocked(&f, group, "https://ads.example/"));
        assert!(f.for_app(group).blocks_host("ads.example"));
        assert!(!blocked(&f, group, "https://shop.example/"));
        assert!(!f.for_app(group).blocks_domain("shop.example"));
        // An exception that allows one app every address allows it no other.
        assert!(blocked(&f, group, "https://other.example/"));
        assert!(f.for_app(group).blocks_domain("other.example"));
        assert!(blocked(&f, "com.member", "https://other.example/"));
        assert!(!blocked(&f, "com.cinema", "https://other.example/"));
        assert!(!f.for_app("com.cinema").blocks_host("other.example"));
    }

    #[test]
    fn a_rule_for_an_app_that_needs_a_page_is_left_out() {
        let f = filters(
            "||shop.example^$app=com.reader,third-party\n\
             ||ads.example^\n@@||ads.example^$app=com.reader,domain=news.example\n",
        );
        assert!(!blocked(&f, "com.reader", "https://shop.example/"));
        assert!(blocked(&f, "com.reader", "https://ads.example/"));
    }

    #[test]
    fn a_rule_for_an_app_is_taken_back_by_its_badfilter() {
        let f = filters(
            "||shop.example^$app=com.reader\n||shop.example^$app=com.reader,badfilter\n\
             ||ads.example^$app=com.reader\n",
        );
        assert!(!blocked(&f, "com.reader", "https://shop.example/"));
        assert!(!f.for_app("com.reader").blocks_domain("shop.example"));
        assert!(blocked(&f, "com.reader", "https://ads.example/"));
    }

    #[test]
    fn the_rule_that_matched_is_named_with_its_apps() {
        let f = filters("||shop.example^$app=com.Reader,script\n");
        let check = f.for_app("com.reader").check_with_page(
            "https://shop.example/a.js",
            Page::NONE,
            "script",
            "GET",
        );
        assert!(check.blocked);
        assert_eq!(
            check.rule.as_deref(),
            Some("||shop.example^$app=com.Reader,script")
        );
    }

    #[test]
    fn the_reference_app_examples_match_their_named_packages() {
        for (entries, yes, no) in [
            ("org.example.app", "org.example.app", "org.example.app1"),
            (
                "org.example.app1|org.example.app2",
                "org.example.app2",
                "org.other",
            ),
            ("~org.example.app", "org.other", "org.example.app"),
            (
                "~org.example.app1|~org.example.app2",
                "org.other",
                "org.example.app2",
            ),
            (
                "org.example.*",
                "ORG.EXAMPLE.utility",
                "org.examples.utility",
            ),
            (
                r"/org\.example\.[a-z0-9_]+/",
                "x.org.example.app1",
                "org.example.A",
            ),
            (
                r"/^org\.example\.app\$\|^org\.example\.[ab].*/",
                "org.example.beta",
                "org.example.c",
            ),
            (
                r"org.example.app|org.example.*|/org\.example\.[a-z]+/",
                "x.org.example.abc",
                "org.other",
            ),
            (
                r"/com\..*\.music/",
                "com.example.music",
                "com.example.video",
            ),
            (
                r"/^org\.example\.App\$/",
                "org.example.App",
                "org.example.app",
            ),
            (
                r"/(?i)^org\.example\.App\$/",
                "org.example.app",
                "x.org.example.app",
            ),
            (
                r"/[\/\,]\|^com\.reader\$/|com.viewer",
                "com.reader",
                "com.reader.lite",
            ),
            (r"~com.reader*|~/^com\.viewer\$/", "com.other", "com.viewer"),
        ] {
            let rule = format!("||baddomain.com^$app={entries}");
            let f = filters(&rule);
            let url = "https://baddomain.com/a";
            assert!(blocked(&f, yes, url), "{rule} {yes}");
            assert!(!blocked(&f, no, url), "{rule} {no}");
        }
    }

    #[test]
    fn a_pattern_block_and_its_app_and_page_guards_share_the_same_scope() {
        let f = filters(
            r"||graph.facebook.com^$app=com.vitastudio.*
@@||graph.facebook.com/ok$app=/\.reader\$/
@@||graph.facebook.com/browser$domain=page.example",
        );
        let host = "graph.facebook.com";
        let url = "https://graph.facebook.com/";
        assert!(
            f.for_app_with_pages("com.vitastudio.game", false)
                .blocks_host(host)
        );
        assert!(!f.for_app("com.vitastudio.game").blocks_host(host));
        assert!(
            !f.for_app_with_pages("com.vitastudio.reader", false)
                .blocks_host(host)
        );
        assert!(!blocked(&f, "com.vitastudio.reader", &format!("{url}ok")));
        assert!(blocked(&f, "com.vitastudio.reader", &format!("{url}ad")));
        for other in [
            "com.other",
            "@com.vitastudio.game",
            "42:@com.vitastudio.reader",
        ] {
            assert!(!f.for_app(other).blocks_host(host));
            assert!(!blocked(&f, other, url));
        }
    }

    #[test]
    fn an_invalid_app_option_cannot_turn_into_a_web_block() {
        let f = filters(r"||bad.example^$app=/bad$script");
        let check = f.for_app("com.reader").check_with_page(
            "https://bad.example/ad.js",
            Page::NONE,
            "script",
            "GET",
        );
        assert!(!check.blocked);
        assert!(!f.for_app("com.reader").blocks_host("bad.example"));
    }

    #[test]
    fn exceeding_the_pattern_limit_drops_the_whole_rule_across_lists() {
        use crate::limits::MAX_APP_PATTERNS;

        let dir = tempfile::tempdir().unwrap();
        let text: String = (0..MAX_APP_PATTERNS)
            .map(|p| {
                format!(
                    "||ads.example^$app=com.p{p}.*
"
                )
            })
            .collect();
        std::fs::write(dir.path().join("a.txt"), text).unwrap();
        std::fs::write(
            dir.path().join("b.txt"),
            "||over.example^$app=com.reader|com.new.*
\
             ||reuse.example^$app=com.p0.*
||plain.example^$app=com.reader",
        )
        .unwrap();
        let f = Filters::load(&[dir.path()], true).unwrap();
        assert!(!blocked(&f, "com.reader", "https://over.example/"));
        assert!(!blocked(&f, "com.new.reader", "https://over.example/"));
        assert!(blocked(&f, "com.p0.reader", "https://reuse.example/"));
        assert!(blocked(&f, "com.reader", "https://plain.example/"));
    }

    #[test]
    fn a_negated_list_with_a_pattern_is_for_the_apps_that_none_of_it_matches() {
        let f = filters(
            "||block.example^$app=~com.v*|~com.reader\n\
             ||exempt.example^\n@@||exempt.example^$app=~/^com\\.v/|~com.reader\n\
             ||undone.example^$app=~com.v*|~com.reader\n\
             ||undone.example^$app=~com.Reader|~com.V*|~com.v*,badfilter\n",
        );
        for (app, others) in [
            ("com.viewer", false),
            ("com.reader", false),
            ("com.reader.lite", true),
            ("org.game", true),
        ] {
            assert_eq!(blocked(&f, app, "https://block.example/"), others, "{app}");
            assert_eq!(f.for_app(app).blocks_host("block.example"), others, "{app}");
            assert_eq!(
                blocked(&f, app, "https://exempt.example/"),
                !others,
                "{app}"
            );
            assert_eq!(
                f.for_app(app).blocks_host("exempt.example"),
                !others,
                "{app}"
            );
            assert!(!blocked(&f, app, "https://undone.example/"), "{app}");
        }
        for app in ["@com.shared", "@com.viewer"] {
            assert!(!blocked(&f, app, "https://block.example/"));
            assert!(blocked(&f, app, "https://exempt.example/"));
        }
    }

    #[test]
    fn a_name_for_a_negated_list_does_not_index_a_rule_by_it() {
        // Neither is found by adblock-rust with `~com.viewer`.
        let f = filters(
            "*$app=~com.v*,to=~safe.example\n/needle^$app=~com.v*\n\
             ||other.example^$app=~com.v*,to=~safe.example,empty\n",
        );
        assert!(!blocked(&f, "com.reader", "https://any.example/"));
        assert!(!blocked(&f, "com.reader", "https://any.example/needle*"));
        assert!(blocked(&f, "com.reader", "https://any.example/needle/"));
        assert!(blocked(&f, "com.reader", "https://other.example/"));
    }

    #[test]
    fn past_the_limit_on_negated_lists_an_exception_is_for_every_app() {
        use crate::limits::MAX_APP_PATTERNS;

        let mut text: String = (0..MAX_APP_PATTERNS)
            .map(|n| format!("@@||other.example^$app=~com.v*|~com.p{n}\n"))
            .collect();
        text.push_str(
            "||exempt.example^\n@@||exempt.example^$app=~com.v*|~com.last\n\
             @@||exempt.example^$app=~com.v*|~com.later,badfilter\n\
             ||block.example^$app=~com.v*|~com.last\n",
        );
        let f = filters(&text);
        for app in ["com.reader", "com.viewer", "com.last"] {
            assert!(!blocked(&f, app, "https://exempt.example/"), "{app}");
            assert!(!blocked(&f, app, "https://block.example/"), "{app}");
        }
        assert!(blocked(&f, "@com.shared", "https://exempt.example/"));
    }

    #[test]
    fn rules_for_apps_are_kept_with_the_compiled_lists() {
        let dir = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let rules = r"||ads.example^
@@||ads.example^$app=/^com\.member\$/
||shop.example^$app=com.read*";
        std::fs::write(dir.path().join("list.txt"), rules).unwrap();
        let built = Filters::load_cached(&[dir.path()], cache.path()).unwrap();
        let cached = Filters::read_cache(cache.path(), built.generation.unwrap()).unwrap();
        for f in [built, cached] {
            assert!(f.for_app("com.reader").blocks_host("shop.example"));
            assert!(!f.for_app("com.other").blocks_host("shop.example"));
            assert!(!f.for_app("com.member").blocks_host("ads.example"));
            assert!(f.for_app("@com.shared").blocks_host("ads.example"));
            assert!(f.for_app("com.reader").blocks_host("ads.example"));
        }
        for name in super::super::cache::APPS {
            assert!(cache.path().join(name).exists(), "{name}");
        }
    }
}

#[cfg(test)]
#[test]
fn app_pattern_slots_are_reserved_for_exceptions() {
    use std::fmt::Write as _;
    let mut text = String::from("||ads.example^\n");
    for p in 0..crate::limits::MAX_APP_PATTERNS {
        writeln!(text, "||other.test^$app=com.p{p}.*").unwrap();
    }
    text.push_str("@@||ads.example^$app=com.reader*\n");
    let filters = super::Filters::build(
        [Ok((std::path::Path::new("subscription.txt"), text))].into_iter(),
        None,
        false,
        16,
    )
    .unwrap();
    assert!(!filters.for_app("com.reader").blocks_host("ads.example"));
    assert!(filters.for_app("com.other").blocks_host("ads.example"));
}
