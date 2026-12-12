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

use super::*;

const INPUT: &str = include_str!("../../../testdata/protocol/temporary-input.json");
const APP: &str = "37:com.app";
const HOST: &str = "site.test";

fn grant(mode: Mode) -> Command {
    Command::Grant {
        app: APP.into(),
        host: HOST.into(),
        mode,
        address: (mode == Mode::AllowPath).then(|| "https://site.test/feed".into()),
        minutes: 5,
    }
}

#[test]
fn only_the_selected_profile_and_exact_route_are_allowed_until_the_deadline() {
    let table = Temporary::default();
    let input = parse(INPUT).unwrap();
    let mut state = table.apply_at(input, |_| true, || 10).unwrap();
    let entry = &mut state.entries[0];
    assert_eq!(entry.id.len(), 32);
    entry.id = "1234567890abcdef1234567890abcdef".into();
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("../../../testdata/protocol/temporary.json")).unwrap();
    assert_eq!(serde_json::to_value(state).unwrap(), expected);
    let url = Some("https://site.test/feed?where=here");
    assert!(!table.effect_at("com.app", HOST, url, || 11).path);
    assert!(!table.effect_at(APP, "sub.site.test", url, || 11).path);
    for other in [
        "https://site.test/feed/",
        "https://site.test/Feed",
        "http://site.test/feed",
        "https://site.test:80/feed",
    ] {
        assert!(!table.effect_at(APP, HOST, Some(other), || 11).path);
    }
    assert!(table.effect_at(APP, HOST, url, || 300_009).path);
    assert!(!table.effect_at(APP, HOST, url, || 300_010).path);
    assert!(!table.active.load(Ordering::Acquire));
}

#[test]
fn renewing_changes_the_revocation_id_and_deselection_removes_grants() {
    let table = Temporary::default();
    let apply = |cmd| table.apply(cmd, |_| true).unwrap().entries;
    let id = apply(grant(Mode::AllowHost))[0].id.clone();
    let next = apply(grant(Mode::AllowHost));
    assert_eq!(next.len(), 1);
    assert_ne!(next[0].id, id);
    assert_eq!(apply(Command::Revoke { id }).len(), 1);
    assert!(table.effect(APP, HOST, None).host);
    assert!(!table.effect(APP, "sub.site.test", None).host);
    table.retain(|_| false);
    assert!(apply(Command::List).is_empty());
}

#[test]
fn https_paths_and_skipping_inspection_conflict_in_either_order() {
    for (a, b) in [
        (Mode::AllowPath, Mode::SkipHttps),
        (Mode::SkipHttps, Mode::AllowPath),
    ] {
        let table = Temporary::default();
        assert_eq!(
            table.apply(grant(a), |_| false).unwrap().issue,
            Some(Issue::Inactive)
        );
        let apply = |mode| table.apply(grant(mode), |_| true).unwrap().issue;
        assert_eq!(apply(a), None);
        assert_eq!(apply(b), Some(Issue::Conflict));
        assert_eq!(apply(Mode::AllowHost), None);
    }
}

#[test]
fn a_full_table_allows_renewal_but_never_evicts_another_app() {
    let table = Temporary::default();
    let add = |n| {
        let mut input = grant(Mode::AllowHost);
        if let Command::Grant { host, .. } = &mut input {
            *host = format!("{n}.test");
        }
        table.apply(input, |_| true).unwrap().issue
    };
    for n in 0..LIMIT {
        assert_eq!(add(n), None);
    }
    assert_eq!(add(LIMIT), Some(Issue::Full));
    assert_eq!(add(0), None);
    assert_eq!(
        table.apply(Command::List, |_| true).unwrap().entries.len(),
        LIMIT
    );
}

#[test]
fn malformed_input_is_rejected_without_echoing_data() {
    for bad in [
        "https://site.test.other/feed",
        "https://site.test/feed?secret",
        "https://site.test/feed#secret",
        "https://secret@site.test/feed",
        "https://site.test/foo/../feed",
        "https://site.test/%2f",
    ] {
        let err = parse(&INPUT.replace("https://site.test/feed", bad)).unwrap_err();
        assert_eq!(err.to_string(), "invalid temporary exception");
    }
    for bad in [
        INPUT.replace(":5}", ":30}"),
        INPUT.replace("allow_path", "allow_host"),
        INPUT.replace("allow_path", "secret"),
    ] {
        assert!(parse(&bad).is_err());
    }
}
