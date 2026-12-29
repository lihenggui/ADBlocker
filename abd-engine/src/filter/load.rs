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

//! Read and compile a complete generation of filter lists.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, RwLock};

use adblock::Engine;
use adblock::filters::network::NetworkFilter;
use adblock::lists::FilterSet;
use anyhow::Result;

use super::host_rules::{AppHostBlocks, HostProjections, HostRules};
use super::html_rules::{HtmlProjections, HtmlSpecs};
use super::matcher::{MatcherList, MatcherLists};
use super::page_exceptions::{PageProjections, PageSpecs};
use super::response_rules::{ResponseProjections, ResponseSpecs};
use super::{
    AddressProjections, AppProjections, AppRules, Filters, ListFiles, Patterns, RequestRules,
    app_rules, redirects,
};
use crate::list_files::{MAX_LISTS, exceeds_budget, read_lists, readable_paths};
use crate::rule::driver::{Sink, drive};
use crate::rule::javascript::{ScriptTable, Scripts};
use crate::rule::{
    self, AppRule, Kind, Reason, ResponseRule, Rule, SourcePermissions, address, html, preprocess,
};

impl ListFiles {
    pub fn is_active(&self, active: &RwLock<Arc<Filters>>) -> bool {
        Some(self.generation) == active.read().unwrap().generation
    }

    /// Call on a fresh inventory after compilation. Each host serializes
    /// compilers, but the inputs may change while a build is in progress.
    pub fn publish_if_current(
        &self,
        active: &RwLock<Arc<Filters>>,
        generation: u64,
        result: Result<Filters>,
    ) -> Result<bool> {
        if self.generation != generation {
            return Ok(false);
        }
        let filters = Arc::new(result?);
        // Destroy a large retired generation after releasing the write lock.
        let old = std::mem::replace(&mut *active.write().unwrap(), filters);
        drop(old);
        Ok(true)
    }

    pub fn filters(&self, cache: Option<&Path>, debug: bool) -> Result<Filters> {
        crate::public_suffix::install();
        let cache = cache.filter(|_| !debug);
        if let Some(mut kept) = cache.and_then(|dir| Filters::read_cache(dir, self.generation)) {
            kept.copies = self.copies.clone();
            return Ok(kept);
        }
        let mut built = Filters::build(
            read_lists(&self.paths),
            Some(self.generation),
            debug,
            MAX_LISTS,
        )?;
        if let Some(dir) = cache {
            built.write_cache(dir, self.generation);
        }
        built.copies = self.copies.clone();
        Ok(built)
    }
}

pub(crate) fn badfilters<'a>(lists: impl Iterator<Item = &'a str>) -> HashSet<u64> {
    lists
        .flat_map(preprocess::lines)
        .filter(|line| rule::badfilter_candidate(line))
        .filter_map(|line| {
            let source = rule::read(line);
            source
                .network()
                .filter(NetworkFilter::is_badfilter)
                .map(|rule| rule.get_id())
        })
        .collect()
}

pub(super) fn use_resources(requests: &mut RequestRules, scripts: &ScriptTable) {
    requests.full.use_resources(
        rule::scriptlet_resources()
            .iter()
            .cloned()
            .chain(scripts.resources()),
    );
}

fn compile_apps(
    apps: AppProjections<'_>,
    debug: bool,
    redirects: &mut redirects::RedirectProjections,
) -> (Option<AppRules>, AppHostBlocks) {
    let mut app_blocks = AppHostBlocks::new();
    let apps = apps.compile(
        debug,
        |host, apps| {
            app_blocks
                .entry(host.to_ascii_lowercase())
                .or_default()
                .push(format!("^${}{}", app_rules::SOURCE, apps));
        },
        Some(redirects),
    );
    (apps, app_blocks)
}

fn add_parameters(list: &mut String, source: &rule::Rule<'_>, disabled: &HashSet<u64>) {
    if source.line.contains("removeparam")
        && source.network().is_some_and(|rule| {
            rule.is_removeparam() && !rule.is_badfilter() && !disabled.contains(&rule.get_id())
        })
    {
        list.push_str(&source.normalized());
        list.push('\n');
    }
}

fn compile_requests(
    matcher: MatcherLists<'_>,
    redirects: redirects::RedirectProjections,
) -> RequestRules {
    let (full, originals) = matcher.compile();
    RequestRules {
        full,
        originals,
        redirects: redirects.compile(),
    }
}

/// Reserve bounded app patterns, address entries and JavaScript bodies with
/// exceptions first, without changing the order in which lists reach the matcher.
/// The patterns of `lists` with room taken for those of the exceptions, as
/// it is when the lists are loaded.
pub(crate) fn reserved_patterns(lists: &[(&Path, String)]) -> Patterns {
    let mut patterns = Patterns::default();
    reserve_exceptions(
        lists,
        &mut patterns,
        &mut AddressProjections::default(),
        &mut Scripts::default(),
    );
    patterns
}

fn reserve_exceptions<'a>(
    lists: &'a [(&Path, String)],
    patterns: &mut Patterns,
    addresses: &mut AddressProjections,
    scripts: &mut Scripts<'a>,
) {
    for (path, text) in lists {
        let permissions = SourcePermissions::for_path(path);
        for line in preprocess::lines(text).filter(|line| rule::may_reserve_exception(line)) {
            let source =
                rule::read_with_scripts(line, permissions.scripts().then_some(&mut *scripts));
            match source.kind {
                Kind::Address(address) if address.exception => {
                    // The projection counts drops at the address limit.
                    let _ = addresses.add(&address);
                }
                Kind::App(app) if source.line.starts_with("@@") => {
                    // A rejected exception has no app patterns to reserve.
                    let _ = app_rules::validate(&app, patterns);
                }
                Kind::Response(response)
                    if source.line.starts_with("@@") && permissions.allows_response(&response) =>
                {
                    let _ = super::validate_response_rule(&response, patterns);
                }
                _ => {}
            }
        }
    }
}

impl Filters {
    /// Loads every `*.txt` list in `dirs`. With `debug` the engine keeps the
    /// text of each rule, to name the one that matched; it costs memory.
    pub fn load(dirs: &[&Path], debug: bool) -> Result<Self> {
        Self::open(dirs, None, debug)
    }

    /// As [`Filters::load`], but from what was kept in `cache` when these
    /// same lists were loaded before, and keeping it there otherwise.
    pub fn load_cached(dirs: &[&Path], cache: &Path) -> Result<Self> {
        Self::open(dirs, Some(cache), false)
    }

    fn open(dirs: &[&Path], cache: Option<&Path>, debug: bool) -> Result<Self> {
        let load = || ListFiles::read(dirs)?.filters(cache, debug);
        match load() {
            Ok(filters) => Ok(filters),
            Err(e)
                if e.downcast_ref::<std::io::Error>()
                    .is_some_and(exceeds_budget) =>
            {
                Err(e)
            }
            Err(e) => {
                // No previous engine at startup: use the readable lists.
                // An incomplete generation must never enter the disk cache.
                eprintln!("lists: loading readable lists only: {e}");
                let paths = readable_paths(dirs);
                Self::build(
                    read_lists(&paths)
                        .filter(|entry| entry.as_ref().err().is_none_or(exceeds_budget)),
                    None,
                    debug,
                    MAX_LISTS,
                )
            }
        }
    }

    pub(crate) fn build<'a>(
        entries: impl Iterator<Item = std::io::Result<(&'a Path, String)>>,
        generation: Option<u64>,
        debug: bool,
        guard_budget: usize,
    ) -> Result<Self> {
        crate::public_suffix::install();
        Ok(prepare(entries, debug, guard_budget)?.compile(generation))
    }
}

fn prepare<'a>(
    entries: impl Iterator<Item = std::io::Result<(&'a Path, String)>>,
    debug: bool,
    guard_budget: usize,
) -> Result<PreparedCompilation> {
    let lists = entries.collect::<std::io::Result<Vec<_>>>()?;
    let texts = || lists.iter().map(|(_, text)| text.as_str());
    let disabled = badfilters(texts());
    // Bound the initial allocation while avoiding repeated rehashing on large lists.
    let anchor_capacity = if debug {
        0
    } else {
        (texts().map(str::len).sum::<usize>() / 64).min(192 * 1024)
    };
    let mut compilation = Compilation::new(debug, anchor_capacity);
    reserve_exceptions(
        &lists,
        &mut compilation.patterns,
        &mut compilation.addresses,
        &mut compilation.scripts,
    );
    let rules = lists
        .iter()
        .map(|(path, text)| {
            compilation.add_list(text, SourcePermissions::for_path(path), &disabled)
        })
        .sum();
    drop(disabled);
    Ok(compilation.prepare(texts(), rules, debug, guard_budget))
}

struct Compilation<'a> {
    matcher: MatcherLists<'a>,
    // Native blocks can suppress parameter removal, even when a replacement lets a request through.
    parameters: FilterSet,
    redirects: redirects::RedirectProjections,
    hosts: HostProjections<'a>,
    pages: PageProjections,
    apps: AppProjections<'a>,
    addresses: AddressProjections,
    responses: ResponseProjections<'a>,
    html: HtmlProjections<'a>,
    patterns: Patterns,
    scripts: Scripts<'a>,
}

impl<'a> Compilation<'a> {
    fn new(debug: bool, anchor_capacity: usize) -> Self {
        Self {
            matcher: MatcherLists::with_anchor_capacity(debug, anchor_capacity),
            parameters: FilterSet::new(false),
            redirects: redirects::RedirectProjections::default(),
            hosts: HostProjections::new(debug, anchor_capacity),
            pages: PageProjections::default(),
            apps: AppProjections::default(),
            addresses: AddressProjections::default(),
            responses: ResponseProjections::default(),
            html: HtmlProjections::default(),
            patterns: Patterns::default(),
            scripts: Scripts::default(),
        }
    }

    fn add_list(
        &mut self,
        text: &'a str,
        permissions: SourcePermissions,
        disabled: &HashSet<u64>,
    ) -> usize {
        let (count, normalized, parameters) = self.project_list(text, permissions, disabled);
        self.hosts.finish_list();
        self.matcher.finish_list(normalized, permissions.matcher());
        if !parameters.is_empty() {
            self.parameters
                .add_filter_list(parameters, permissions.matcher());
        }
        count
    }

    fn project_list(
        &mut self,
        text: &'a str,
        permissions: SourcePermissions,
        disabled: &HashSet<u64>,
    ) -> (usize, MatcherList, String) {
        let mut sink = CompileSink {
            build: self,
            permissions,
            disabled,
            normalized: MatcherList::with_capacity(text.len()),
            parameters: String::new(),
        };
        let count = drive(text, permissions, None, &mut sink);
        (count, sink.normalized, sink.parameters)
    }

    fn prepare(
        self,
        texts: impl Iterator<Item = &'a str>,
        rules: usize,
        debug: bool,
        guard_budget: usize,
    ) -> PreparedCompilation {
        let Self {
            matcher,
            parameters,
            mut redirects,
            hosts,
            pages,
            apps,
            addresses,
            responses,
            html,
            patterns,
            scripts,
        } = self;
        let (apps, app_blocks) = compile_apps(apps, debug, &mut redirects);
        let hosts = hosts.finish(&app_blocks, guard_budget);
        drop(app_blocks);
        PreparedCompilation {
            matcher: matcher.finish_projection(),
            parameters,
            redirects,
            hosts,
            pages: pages.prepare(texts),
            apps,
            addresses,
            responses: responses.prepare(),
            html: html.prepare(),
            patterns,
            scripts: scripts.finish(),
            rules,
        }
    }
}

/// Owns the matcher inputs and projections so the source texts can be freed
/// before the request matcher reaches its peak allocation.
struct PreparedCompilation {
    matcher: MatcherLists<'static>,
    parameters: FilterSet,
    redirects: redirects::RedirectProjections,
    hosts: HostRules,
    pages: PageSpecs,
    apps: Option<AppRules>,
    addresses: AddressProjections,
    responses: ResponseSpecs,
    html: HtmlSpecs,
    patterns: Patterns,
    scripts: ScriptTable,
    rules: usize,
}

impl PreparedCompilation {
    fn compile(self, generation: Option<u64>) -> Filters {
        let Self {
            matcher,
            parameters,
            redirects,
            hosts,
            pages,
            apps,
            addresses,
            responses,
            html,
            mut patterns,
            scripts,
            rules,
        } = self;
        let mut requests = compile_requests(matcher, redirects);
        use_resources(&mut requests, &scripts);
        let responses = responses.compile(&mut patterns);
        patterns.report_dropped();
        let (html, omissions) = html.compile();
        let page_exceptions = pages.compile();
        let addresses = addresses.finish();
        // Report the bounded projections in their established order.
        omissions.report();
        Filters {
            generation,
            copies: None,
            requests,
            parameters: Engine::new_with_filter_set(parameters),
            scripts,
            page_exceptions,
            hosts: Engine::new_with_filter_set(hosts.whole),
            host_guards: Engine::new_with_filter_set(hosts.guards),
            page_host_guards: hosts.page_guards.map(Engine::new_with_filter_set),
            app_host_guards: hosts.app_guards.map(Engine::new_with_filter_set),
            app_page_host_guards: hosts.app_page_guards.map(Engine::new_with_filter_set),
            guards_incomplete: hosts.guards_incomplete,
            apps,
            patterns,
            addresses,
            responses,
            html,
            rules,
            host_rules: hosts.count,
        }
    }
}

struct CompileSink<'a, 'build> {
    build: &'build mut Compilation<'a>,
    permissions: SourcePermissions,
    disabled: &'build HashSet<u64>,
    normalized: MatcherList,
    parameters: String,
}

impl<'a> CompileSink<'a, '_> {
    fn project_matcher(&mut self, source: &Rule<'a>) {
        if !self.build.matcher.add(&mut self.normalized, source) {
            add_parameters(&mut self.parameters, source, self.disabled);
            self.build.redirects.add_web(source, self.disabled);
        }
    }
}

impl<'a> Sink<'a> for CompileSink<'a, '_> {
    fn script_table(&mut self) -> Option<&mut Scripts<'a>> {
        Some(&mut self.build.scripts)
    }

    fn observe(&mut self, source: &Rule<'a>) {
        if !matches!(source.kind, Kind::Comment) {
            self.build.hosts.add(source, self.disabled);
        }
    }

    fn comment(&mut self, _: &Rule<'a>) {}

    fn matcher(&mut self, _: usize, source: &Rule<'a>) {
        self.project_matcher(source);
    }

    fn app(&mut self, _: usize, source: &Rule<'a>, app: &AppRule<'a>) {
        self.build.pages.add(source);
        self.build.apps.add(app, &mut self.build.patterns);
    }

    fn response(&mut self, _: usize, line: &'a str, rule: ResponseRule<'a>) {
        if self.permissions.allows_response(&rule) {
            self.build.responses.add(line, rule);
        }
    }

    fn page_exception(&mut self, _: usize, source: &Rule<'a>) {
        self.project_matcher(source);
        self.build.pages.add(source);
    }

    fn cosmetic(&mut self, _: usize, source: &Rule<'a>) {
        self.project_matcher(source);
    }

    fn html(&mut self, _: usize, line: &'a str, rule: html::Rule) {
        // Like hiding elements, cutting them is available to any source.
        self.build.html.add(line, rule);
    }

    fn address(&mut self, _: usize, _: &'a str, rule: address::AddressRule<'a>) {
        if !rule.exception {
            // Exceptions already had first use of the bounded table.
            let _ = self.build.addresses.add(&rule);
        }
    }

    fn script(&mut self, _: usize, source: &Rule<'a>) {
        self.project_matcher(source);
    }

    fn redirect(&mut self, _: usize, source: &Rule<'a>) {
        self.project_matcher(source);
    }

    fn not_applied(&mut self, _: usize, source: &Rule<'a>, _: &Reason) {
        self.project_matcher(source);
    }

    fn directive(&mut self, _: usize, _: &'a str, _: preprocess::DirectiveIssue) {}
}

#[cfg(test)]
#[path = "tests/dedup.rs"]
mod tests;
