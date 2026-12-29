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

//! Interns app patterns so network and response rules can share package matches.
//!
//! adblock-rust takes one source host for a request, and holds it and the
//! domains above it against those of a rule. A package is given to it as a
//! host of one label. What else is known of the package, as that a pattern
//! matches it, is a host of its own, and the request is asked about again
//! with that as its source.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use adblock::request::Request;
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use super::app_package;
use crate::apps::valid_package;
use crate::files;
use crate::limits::{
    MAX_APP_EXPRESSION, MAX_APP_PATTERN_PACKAGES, MAX_APP_PATTERNS, MAX_APP_REGEX,
};
use crate::rule::quoting::{delimiter, unescape, unescaped};

/// The domain above every source that is not a package. A package name
/// cannot have an '@', so none of these names is one.
const KNOWN: &str = "@known";
/// Excluded by a rule for a negated list, and never a source. It keeps the
/// list a restriction to adblock-rust, which would otherwise index the rule
/// by the list's name and no longer by its URL.
const NEVER: &str = "@never";
/// The condition of a rule for any one package.
pub(super) const EVERY_PACKAGE: &str = "~@known";

/// With its dots, `com.reader` would also be a domain above
/// `beta.com.reader`. No package name has a '-' to take this for.
fn package_name(package: &str) -> String {
    package.replace('.', "-")
}

fn pattern_name(index: usize) -> String {
    format!("{index}.pattern.{KNOWN}")
}

fn negated_name(index: usize) -> String {
    format!("{index}.negated.{KNOWN}")
}

enum Matcher {
    Prefix,
    Regex(Regex),
}

struct Pattern {
    text: String,
    matcher: Matcher,
}

impl Pattern {
    fn new(text: String) -> Option<Self> {
        let matcher = if let Some(prefix) = text.strip_suffix('*') {
            (valid_package(prefix) && prefix == prefix.to_ascii_lowercase())
                .then_some(Matcher::Prefix)?
        } else {
            let body = text.strip_prefix('/')?.strip_suffix('/')?;
            if body.len() > MAX_APP_EXPRESSION
                || delimiter(body).is_some()
                || (*b"$,|")
                    .into_iter()
                    .any(|b| unescaped(body, b).next().is_some())
                || text.as_bytes().iter().any(u8::is_ascii_control)
            {
                return None;
            }
            let expr = unescape(body, &['/', '$', ',', '|']);
            Matcher::Regex(
                RegexBuilder::new(&expr)
                    .size_limit(MAX_APP_REGEX)
                    .dfa_size_limit(MAX_APP_REGEX)
                    .build()
                    .ok()?,
            )
        };
        Some(Self { text, matcher })
    }

    fn matches(&self, package: &str, lowercase: &str) -> bool {
        match &self.matcher {
            Matcher::Prefix => lowercase.starts_with(&self.text[..self.text.len() - 1]),
            Matcher::Regex(regex) => regex.is_match(package),
        }
    }
}

/// The packages and patterns of an app option, sorted and each once.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct Condition {
    negated: bool,
    /// In lower case.
    packages: Vec<String>,
    patterns: Vec<usize>,
}

impl Condition {
    pub(super) fn matches(&self, scope: &Scope) -> bool {
        self.holds(&scope.package, &scope.known)
    }

    fn holds(&self, package: &str, known: &Known) -> bool {
        let named = self.packages.iter().any(|name| name == package)
            || self
                .patterns
                .iter()
                .any(|index| known.patterns.contains(index));
        if self.negated {
            // It needs the result of every pattern before it can hold.
            !named && (self.patterns.is_empty() || known.complete)
        } else {
            named
        }
    }

    /// Whether what a package matches has to be known for it to be excluded.
    pub(super) fn negates_patterns(&self) -> bool {
        self.negated && !self.patterns.is_empty()
    }
}

/// What the patterns say of one package.
#[derive(Default)]
struct Known {
    patterns: Vec<usize>,
    complete: bool,
    /// The sources it has besides its own name.
    names: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Patterns {
    entries: Vec<Pattern>,
    /// The conditions that adblock-rust is given a name for, as it cannot
    /// tell from one source that no pattern matches.
    negated: Vec<Condition>,
    packages: Mutex<HashMap<String, Arc<Known>>>,
    dropped: usize,
}

/// A rule can claim new slots only after all its conditions are valid.
pub(super) struct Prepared {
    pub(super) condition: Condition,
    pending: Vec<Pattern>,
}

/// One app and what is known of it, shared across the engines of a generation.
pub(crate) struct Scope {
    /// In lower case.
    package: String,
    known: Arc<Known>,
}

impl Scope {
    /// `req` as the engines for apps are asked about it: once for each
    /// source that the app has there.
    pub(crate) fn requests(&self, req: &Request) -> Vec<Request> {
        let package = package_name(&self.package);
        std::iter::once(&package)
            .chain(&self.known.names)
            .map(|source| {
                let mut own = Request::new_preparsed(
                    &req.url,
                    &req.hostname,
                    source,
                    "",
                    req.is_third_party,
                    "",
                );
                own.request_type = req.request_type.clone();
                own.method = req.method;
                own
            })
            .collect()
    }
}

/// Read a single entry up to a pipe outside its regex delimiters.
fn entry(text: &str) -> Option<(&str, &str)> {
    let end = if let Some(body) = text.strip_prefix('/') {
        delimiter(body)? + 2
    } else {
        text.find('|').unwrap_or(text.len())
    };
    Some(text.split_at(end))
}

impl Patterns {
    /// Deduplicate entries before compiling regexes or charging the budget.
    pub(super) fn prepare(&mut self, mut names: &str) -> Option<Prepared> {
        let mut pending = Vec::new();
        let mut packages = Vec::new();
        let mut patterns = Vec::new();
        let negated = names.starts_with('~');
        loop {
            let text = names.strip_prefix('~').unwrap_or(names);
            if negated != (text.len() != names.len()) {
                return None;
            }
            let (name, rest) = entry(text)?;
            if name.starts_with('/') || name.ends_with('*') {
                let key = if name.starts_with('/') {
                    name.to_owned()
                } else {
                    name.to_ascii_lowercase()
                };
                patterns.push(self.intern(&mut pending, key)?);
            } else if valid_package(name) {
                packages.push(name.to_ascii_lowercase());
            } else {
                return None;
            }
            if rest.is_empty() {
                break;
            }
            names = rest.strip_prefix('|')?;
        }
        packages.sort_unstable();
        packages.dedup();
        patterns.sort_unstable();
        patterns.dedup();
        Some(Prepared {
            condition: Condition {
                negated,
                packages,
                patterns,
            },
            pending,
        })
    }

    fn intern(&mut self, pending: &mut Vec<Pattern>, key: String) -> Option<usize> {
        let mut known = self.entries.iter().chain(pending.iter());
        if let Some(index) = known.position(|pattern| pattern.text == key) {
            return Some(index);
        }
        let index = self.entries.len() + pending.len();
        if index == MAX_APP_PATTERNS {
            self.dropped += 1;
            return None;
        }
        pending.push(Pattern::new(key)?);
        Some(index)
    }

    pub(super) fn keep(&mut self, prepared: Prepared) -> Condition {
        self.entries.extend(prepared.pending);
        prepared.condition
    }

    /// The condition as the sources of a rule for adblock-rust. `None` when
    /// it needs a name and there is no room for one.
    pub(super) fn sources(&mut self, condition: &Condition) -> Option<String> {
        if condition.negates_patterns() {
            let index = self.negated.iter().position(|kept| kept == condition);
            let index = index.unwrap_or(self.negated.len());
            if index == MAX_APP_PATTERNS {
                self.dropped += 1;
                return None;
            }
            return Some(format!("{}|~{NEVER}", negated_name(index)));
        }
        let packages = condition.packages.iter().map(|name| package_name(name));
        Some(if condition.negated {
            // Judged with the package alone. Another source of the request
            // does not say which package it is from.
            packages
                .map(|name| format!("~{name}|"))
                .chain([EVERY_PACKAGE.to_owned()])
                .collect()
        } else {
            packages
                .chain(condition.patterns.iter().copied().map(pattern_name))
                .collect::<Vec<_>>()
                .join("|")
        })
    }

    /// As [`Patterns::keep`], for a rule written with
    /// [`Patterns::sources`].
    pub(super) fn keep_named(&mut self, prepared: Prepared) {
        let condition = self.keep(prepared);
        if condition.negates_patterns()
            && self.negated.len() < MAX_APP_PATTERNS
            && !self.negated.contains(&condition)
        {
            self.negated.push(condition);
        }
    }

    pub(crate) fn report_dropped(&self) {
        if self.dropped != 0 {
            eprintln!(
                "lists: skipped {} app rules at the pattern limit",
                self.dropped
            );
        }
    }

    pub(crate) fn scope(&self, app: &str) -> Option<Scope> {
        let package = app_package(app)?;
        let known = if self.entries.is_empty() {
            Arc::default()
        } else {
            let mut packages = self.packages.lock().unwrap();
            if let Some(known) = packages.get(package) {
                Arc::clone(known)
            } else if packages.len() == MAX_APP_PATTERN_PACKAGES {
                Arc::default()
            } else {
                let known = Arc::new(self.known(package));
                packages.insert(package.to_owned(), Arc::clone(&known));
                known
            }
        };
        Some(Scope {
            package: package.to_ascii_lowercase(),
            known,
        })
    }

    fn known(&self, package: &str) -> Known {
        let lower = package.to_ascii_lowercase();
        let matched =
            |(index, pattern): (usize, &Pattern)| pattern.matches(package, &lower).then_some(index);
        let mut known = Known {
            patterns: self
                .entries
                .iter()
                .enumerate()
                .filter_map(matched)
                .collect(),
            complete: true,
            names: Vec::new(),
        };
        let negated = self.negated.iter().enumerate();
        let negated = negated.filter(|(_, condition)| condition.holds(&lower, &known));
        known.names = known
            .patterns
            .iter()
            .copied()
            .map(pattern_name)
            .chain(negated.map(|(index, _)| negated_name(index)))
            .collect();
        known
    }

    pub(crate) fn serialized(&self) -> Vec<u8> {
        let kept = serde_json::to_vec(&(self.keys(), &self.negated)).expect("serializing strings");
        files::sealed(&kept)
    }

    pub(super) fn keys(&self) -> Vec<&str> {
        self.entries
            .iter()
            .map(|pattern| pattern.text.as_str())
            .collect()
    }

    pub(crate) fn cached(bytes: &[u8]) -> Option<Self> {
        let (keys, negated): (_, Vec<Condition>) =
            serde_json::from_slice(files::unsealed(bytes)?).ok()?;
        let patterns = Self::from_keys(keys)?;
        let known = |index: &usize| *index < patterns.entries.len();
        if negated.len() > MAX_APP_PATTERNS
            || !negated.iter().all(|condition| {
                condition.negates_patterns() && condition.patterns.iter().all(known)
            })
        {
            return None;
        }
        Some(Self {
            negated,
            ..patterns
        })
    }

    pub(super) fn from_keys(keys: Vec<String>) -> Option<Self> {
        if keys.len() > MAX_APP_PATTERNS {
            return None;
        }
        Some(Self {
            entries: keys.into_iter().map(Pattern::new).collect::<Option<_>>()?,
            ..Self::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn condition(patterns: &mut Patterns, names: &str) -> Condition {
        let prepared = patterns.prepare(names).unwrap();
        patterns.keep(prepared)
    }

    fn sources(patterns: &mut Patterns, names: &str) -> Option<String> {
        let prepared = patterns.prepare(names).unwrap();
        let sources = patterns.sources(&prepared.condition);
        patterns.keep_named(prepared);
        sources
    }

    #[test]
    fn a_full_package_cache_keeps_old_matches_and_uses_only_the_new_packages_name() {
        let mut patterns = Patterns::default();
        let prefix = condition(&mut patterns, "com.reader*");
        let excluded = condition(&mut patterns, "~com.reader*");
        let plain = condition(&mut patterns, "com.reader.overflow");
        let others = condition(&mut patterns, "~com.viewer");
        for n in 0..MAX_APP_PATTERN_PACKAGES {
            let package = format!("com.reader{n}");
            assert!(prefix.matches(&patterns.scope(&package).unwrap()));
        }
        let app = "com.reader.overflow";
        let scope = patterns.scope(app).unwrap();
        assert!(plain.matches(&scope));
        assert!(others.matches(&scope));
        assert!(!prefix.matches(&scope));
        assert!(!excluded.matches(&scope));
        assert!(prefix.matches(&patterns.scope("com.reader0").unwrap()));
        assert!(patterns.scope("@com.reader0").is_none());
    }

    #[test]
    fn a_package_past_the_cache_is_not_taken_to_match_no_pattern() {
        let mut patterns = Patterns::default();
        sources(&mut patterns, "~com.viewer*").unwrap();
        for n in 0..MAX_APP_PATTERN_PACKAGES {
            let scope = patterns.scope(&format!("com.p{n}")).unwrap();
            assert_eq!(scope.known.names, ["0.negated.@known"]);
        }
        assert!(patterns.scope("com.last").unwrap().known.names.is_empty());
    }

    #[test]
    fn a_negated_list_has_one_name_however_it_is_written() {
        let mut patterns = Patterns::default();
        let name = sources(&mut patterns, "~com.v*|~com.Reader|~/^org\\.A/").unwrap();
        assert_eq!(name, "0.negated.@known|~@never");
        for same in [
            "~com.reader|~com.v*|~/^org\\.A/",
            "~/^org\\.A/|~com.V*|~com.reader|~com.v*",
        ] {
            assert_eq!(sources(&mut patterns, same).as_ref(), Some(&name));
        }
        // An expression can tell capitals apart.
        let other = sources(&mut patterns, "~com.v*|~com.reader|~/^org\\.a/");
        assert_eq!(other.as_deref(), Some("1.negated.@known|~@never"));
        for (package, names) in [
            ("com.viewer", &["0.pattern.@known"][..]),
            ("com.reader", &[]),
            ("org.Any", &["1.pattern.@known", "1.negated.@known"]),
            ("com.other", &["0.negated.@known", "1.negated.@known"]),
        ] {
            assert_eq!(patterns.scope(package).unwrap().known.names, names);
        }
    }

    #[test]
    fn patterns_and_negated_lists_are_read_back_as_they_were() {
        let mut patterns = Patterns::default();
        sources(&mut patterns, "~com.v*|~com.reader").unwrap();
        sources(&mut patterns, "/^org\\./|com.lite").unwrap();
        let cached = Patterns::cached(&patterns.serialized()).unwrap();
        for package in ["com.viewer", "com.reader", "org.any", "com.lite", "net.any"] {
            assert_eq!(
                cached.scope(package).unwrap().known.names,
                patterns.scope(package).unwrap().known.names,
                "{package}"
            );
        }
        for damaged in [
            r#"[["com.v*"],[{"negated":true,"packages":[],"patterns":[1]}]]"#,
            r#"[["com.v*"],[{"negated":false,"packages":[],"patterns":[0]}]]"#,
            r#"[["com.v*"],[{"negated":true,"packages":["com.reader"],"patterns":[]}]]"#,
        ] {
            let kept = files::sealed(damaged.as_bytes());
            assert!(Patterns::cached(&kept).is_none(), "{damaged}");
        }
        let kept = patterns.serialized();
        for at in 0..kept.len() {
            let mut damaged = kept.clone();
            damaged[at] ^= 1;
            assert!(Patterns::cached(&damaged).is_none(), "{at}");
        }
    }
}
