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

//! Rules of which every match is needed.
//!
//! adblock-rust answers with the rule that wins among those it is asked
//! about in one request. Where the rules for an app or for a page have to
//! be weighed against each other after that, each is written for it as a
//! content security policy, which it returns all of, and the text of that
//! policy is the number of the rule here.

use adblock::Engine;
use adblock::filters::network::{
    NetworkFilter, NetworkFilterFeaturesMask as Features, NetworkFilterMask as Mask,
};
use adblock::request::{Request, RequestType};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::{files, rule};

pub(crate) struct Numbered<T> {
    engine: Engine,
    rows: Vec<Row<T>>,
}

#[derive(Deserialize, Serialize)]
struct Row<T> {
    /// The rule's own request types: a policy is asked for as for a document.
    types: Mask,
    rule: T,
}

impl<T> Numbered<T> {
    /// `None` without a rule. `read` takes what is to be known of a rule
    /// when it matches.
    pub(super) fn compile(
        lines: &[String],
        read: impl Fn(&NetworkFilter<'_>) -> T,
    ) -> Option<Self> {
        let numbers: Vec<_> = (0..lines.len()).map(|number| number.to_string()).collect();
        let mut rows = Vec::with_capacity(lines.len());
        let mut filters = Vec::with_capacity(lines.len());
        // The projections give only lines that they have parsed.
        for line in lines {
            let Some(mut filter) = rule::parse_network(line) else {
                continue;
            };
            let number = &numbers[rows.len()];
            rows.push(Row {
                types: filter.mask & Mask::FROM_ALL_TYPES,
                rule: read(&filter),
            });
            filter.mask.remove(Mask::IS_EXCEPTION | Mask::IS_IMPORTANT);
            filter.mask.insert(Mask::FROM_DOCUMENT);
            filter.features_mask = Features::IS_CSP;
            filter.modifier_option = Some(number);
            filters.push(filter);
        }
        (!rows.is_empty()).then(|| Self {
            engine: Engine::new_with_parsed_rules(filters, Vec::new()),
            rows,
        })
    }

    /// The rules that match `req`, each with its number, in no order.
    pub(super) fn matching(&self, req: &Request) -> Vec<(usize, &T)> {
        let kind = Mask::from(&req.request_type);
        let mut document = req.clone();
        document.request_type = RequestType::Document;
        let numbers = self.engine.get_csp_directives(&document);
        numbers
            .iter()
            .flat_map(|numbers| numbers.split(','))
            .filter_map(|number| {
                let number: usize = number.parse().ok()?;
                let row = self.rows.get(number)?;
                row.types.contains(kind).then_some((number, &row.rule))
            })
            .collect()
    }
}

impl<T: DeserializeOwned + Serialize> Numbered<T> {
    /// The rules and their matcher in one, as neither is of use with
    /// another's. That there are no rules is kept too: without a checksum of
    /// its own, a file that lost its contents would say the same.
    pub(super) fn serialized(rules: Option<&Self>) -> Vec<u8> {
        let mut kept = Vec::new();
        if let Some(Self { engine, rows }) = rules {
            let rows = serde_json::to_vec(rows).expect("serializing masks and strings");
            kept.extend((rows.len() as u32).to_le_bytes());
            kept.extend(rows);
            kept.extend(engine.serialize());
        }
        files::sealed(&kept)
    }

    /// What [`Numbered::serialized`] kept, if it is whole.
    pub(super) fn cached(kept: &[u8]) -> Option<Option<Self>> {
        let kept = files::unsealed(kept)?;
        if kept.is_empty() {
            return Some(None);
        }
        let (size, kept) = kept.split_first_chunk()?;
        let (rows, compiled) = kept.split_at_checked(u32::from_le_bytes(*size) as usize)?;
        let mut engine = Engine::default();
        engine.deserialize(compiled).ok()?;
        Some(Some(Self {
            engine,
            rows: serde_json::from_slice(rows).ok()?,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: [&str; 6] = [
        "||ads.example/a$script,redirect=noopjs",
        "@@||ads.example/a$image,redirect=noopjs",
        "||ads.example/a$document,important",
        "||ads.example/a$~script,method=post",
        "||ads.example/a$domain=page.example,csp=img-src 'none'",
        "||other.example/a",
    ];

    fn numbered() -> Numbered<bool> {
        Numbered::compile(&RULES.map(str::to_owned), |rule| {
            rule.mask.contains(Mask::IS_EXCEPTION)
        })
        .unwrap()
    }

    fn matching(rules: &Numbered<bool>, kind: &str, method: &str) -> Vec<usize> {
        let url = "https://ads.example/a";
        let req = Request::new_preparsed(url, "ads.example", "page.example", kind, true, method);
        let mut found: Vec<_> = rules
            .matching(&req)
            .into_iter()
            .map(|(number, exception)| {
                assert_eq!(*exception, RULES[number].starts_with("@@"));
                number
            })
            .collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn every_rule_is_found_by_its_own_types_whatever_its_effect() {
        let rules = numbered();
        let cached = Numbered::cached(&Numbered::serialized(Some(&rules)))
            .flatten()
            .unwrap();
        for rules in [&rules, &cached] {
            assert_eq!(matching(rules, "script", "GET"), [0, 4]);
            assert_eq!(matching(rules, "image", "GET"), [1, 4]);
            assert_eq!(matching(rules, "image", "POST"), [1, 3, 4]);
            // An exception is also one for documents.
            assert_eq!(matching(rules, "document", "GET"), [1, 2, 4]);
        }
    }

    #[test]
    fn what_was_kept_is_read_back_whole_or_not_at_all() {
        type Rules = Numbered<bool>;
        let kept = Numbered::serialized(Some(&numbered()));
        for size in [0, 3, 32, 36, 60, kept.len() - 1] {
            assert!(Rules::cached(&kept[..size]).is_none(), "{size}");
        }
        for at in [0, 32, 40, kept.len() - 1] {
            let mut damaged = kept.clone();
            damaged[at] ^= 1;
            assert!(Rules::cached(&damaged).is_none(), "{at}");
        }
        assert!(Rules::cached(&Rules::serialized(None)).unwrap().is_none());
        assert!(Rules::compile(&[], |_| unreachable!()).is_none());
    }
}
