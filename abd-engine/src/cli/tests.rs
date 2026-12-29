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

use std::cell::Cell;

use crate::{filter, sources};

use super::*;

fn ask(paths: &Paths, args: &[&str], input: &str) -> Result<String> {
    let mut out = Vec::new();
    run(paths, &Nobody, args, &mut input.as_bytes(), &mut out)?;
    Ok(String::from_utf8(out).unwrap())
}

/// Counts the reloads it is asked for.
#[derive(Default)]
struct Owner(Cell<usize>);
impl Host for Owner {
    fn running(&self) -> Option<i32> {
        None
    }
    fn reload(&self) {
        self.0.set(self.0.get() + 1);
    }
    fn version(&self) -> Option<String> {
        None
    }
    fn boot_guard(&self) -> Option<u64> {
        None
    }
}

#[test]
fn rules_check_reports_include_and_malformed_directives_on_their_original_lines() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let text = "!#include child.txt\n!#if adguard &&\n||inactive.example^$unsupported\n!#else\n\
                ||active.example^\n!#endif\n!#endif\n";
    assert_eq!(
        ask(&paths, &["rules", "check"], text).unwrap(),
        "1: Unsupported (include-not-followed): !#include child.txt\n\
         2: Invalid (malformed-directive): !#if adguard &&\n\
         7: Invalid (malformed-directive): !#endif\n"
    );
    assert_eq!(crate::rulecheck::count(text), 1);
    assert_eq!(
        crate::rulecheck::check(text, crate::rulecheck::SourcePermissions::USER).rules,
        1
    );
}

#[test]
fn setup_commands_apply_choices_from_standard_input() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let regional = "https://regional.example/list.txt";
    assert_eq!(ask(&paths, &["list", "configure"], regional).unwrap(), "");
    assert!(
        sources::read(&paths)
            .iter()
            .any(|list| list.url == regional && list.enabled)
    );
    assert_eq!(
        ask(&paths, &["app", "configure"], "com.example.app").unwrap(),
        ""
    );
    assert_eq!(
        std::fs::read_to_string(paths.apps()).unwrap(),
        "com.example.app\n"
    );
    assert_eq!(ask(&paths, &["app", "configure"], "").unwrap(), "");
    assert_eq!(ask(&paths, &["app", "list"], "").unwrap(), "");
    assert!(
        ask(&paths, &["app", "configure"], "invalid/name")
            .unwrap_err()
            .is::<Malformed>()
    );
    assert!(
        ask(&paths, &["list", "configure"], "invalid")
            .unwrap_err()
            .is::<Malformed>()
    );
}

#[test]
fn a_command_answers_where_it_is_told_to_and_reads_what_it_is_given() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    assert_eq!(ask(&paths, &["app", "add", "com.a"], "").unwrap(), "");
    assert_eq!(ask(&paths, &["app", "list"], "").unwrap(), "com.a\n");
    let json = ask(&paths, &["app", "list", "--json"], "").unwrap();
    assert!(json.contains("\"com.a\"") && json.ends_with('\n'));

    assert!(json.contains("\"level\":\"full\",\"reason\":null"));
    ask(&paths, &["url-filtering", "off"], "").unwrap();
    let json = ask(&paths, &["app", "list", "--json"], "").unwrap();
    assert!(json.contains("\"level\":\"hosts\",\"reason\":\"url_filtering_off\""));
    ask(&paths, &["cosmetic", "off"], "").unwrap();
    let status = ask(&paths, &["status", "--json"], "").unwrap();
    assert!(status.contains("\"url_filtering\":false") && status.contains("\"cosmetic\":false"));
    ask(&paths, &["url-filtering", "on"], "").unwrap();
    let json = ask(&paths, &["app", "list", "--json"], "").unwrap();
    assert!(json.contains("\"level\":\"full\",\"reason\":null"));
    assert!(ask(&paths, &["app", "mode", "com.a", "hosts"], "").is_err());
    assert!(ask(&paths, &["url-filtering", "maybe"], "").is_err());

    ask(&paths, &["rules", "set"], "||ads.example^\n").unwrap();
    assert_eq!(
        ask(&paths, &["rules", "get"], "").unwrap(),
        "||ads.example^\n"
    );
}

#[test]
fn all_apps_can_pause_a_selected_work_app_independently_of_the_global_pause() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let work = "37:com.work";
    std::fs::write(paths.apps(), "37:com.work\ncom.personal\n").unwrap();
    ask(&paths, &["scope", "all"], "").unwrap();
    let pauses = || crate::pause::Pauses::read(&paths.pauses(), crate::clock::now());

    let missing = ask(
        &paths,
        &["app", "pause", "com.personal", "--minutes", "1"],
        "",
    )
    .unwrap_err();
    assert_eq!(missing.to_string(), "not a filtered app: com.personal");
    assert!(!missing.is::<Malformed>());
    let malformed = ask(&paths, &["app", "resume", work, "extra"], "").unwrap_err();
    assert!(malformed.is::<Malformed>());
    assert!(!paths.pauses().exists());

    assert_eq!(
        ask(&paths, &["app", "pause", work, "--minutes", "1"], "").unwrap(),
        ""
    );
    assert_eq!(ask(&paths, &["pause"], "").unwrap(), "");
    assert!(pauses().app(work).is_some());
    assert_eq!(pauses().all(), Some(None));

    assert_eq!(ask(&paths, &["app", "resume", work], "").unwrap(), "");
    assert!(pauses().app(work).is_none());
    assert_eq!(pauses().all(), Some(None));
    assert_eq!(ask(&paths, &["resume"], "").unwrap(), "");
    assert!(!paths.pauses().exists());
}

#[test]
fn user_scope_command_persists_and_reports_in_status_and_selections() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    ask(&paths, &["scope", "user"], "").unwrap();
    let status: serde_json::Value =
        serde_json::from_str(&ask(&paths, &["status", "--json"], "").unwrap()).unwrap();
    assert_eq!(status["scope"], "user");
    let selections: serde_json::Value =
        serde_json::from_str(&ask(&paths, &["app", "selections", "--json"], "").unwrap()).unwrap();
    assert_eq!(selections["scope"], "user");
}

#[test]
fn stats_json_requires_eight_nondecreasing_epoch_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let args = [
        "stats", "--json", "-3600", "0", "3600", "7200", "7200", "10800", "14400", "18000",
    ];
    assert_eq!(
        ask(&paths, &args, "").unwrap(),
        "{\"days\":[[0,0],[0,0],[0,0],[0,0],[0,0],[0,0],[0,0]],\"apps\":{},\"coverage\":{}}\n"
    );

    let mut extra = args.to_vec();
    extra.push("21600");
    let mut wrong_order = args;
    wrong_order.swap(3, 4);
    let mut not_seconds = args;
    not_seconds[2] = "local-midnight";
    let mut overflow = args;
    overflow[9] = "9223372036854775808";
    for args in [
        &args[..2],
        &args[..9],
        &extra,
        &wrong_order,
        &not_seconds,
        &overflow,
    ] {
        for command in ["stats", "overview"] {
            let mut args = args.to_vec();
            args[0] = command;
            assert!(ask(&paths, &args, "").unwrap_err().is::<Malformed>());
        }
    }
}

#[test]
fn stats_text_keeps_the_lifetime_counters_for_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    std::fs::write(
        paths.stats(),
        "since 1\nrequests_blocked 3\nhosts_blocked 5\npassed 7\npinned 9\nrefused 11\n",
    )
    .unwrap();
    assert_eq!(
        ask(&paths, &["stats"], "").unwrap(),
        "since 1970-01-01 00:00 UTC\n\
         hosts_blocked 5\n\
         passed 7\n\
         decrypted 0\n\
         requests_allowed 0\n\
         requests_blocked 3\n\
         pinned 9\n\
         refused 11\n"
    );
}

#[test]
fn concurrent_rule_appends_keep_each_addition_and_import() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    ask(&paths, &["rules", "set"], "! existing").unwrap();
    let start = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for rule in ["||first.example^", "||second.example^", "||first.example^"] {
            let (paths, start) = (&paths, &start);
            scope.spawn(move || {
                start.wait();
                ask(paths, &["rules", "append", "--unique"], rule).unwrap();
            });
        }
        start.wait();
        ask(&paths, &["rules", "append"], "! import\n||third.example^").unwrap();
    });
    let text = ask(&paths, &["rules", "get"], "").unwrap();
    let mut lines: Vec<_> = text.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        [
            "! existing",
            "! import",
            "||first.example^",
            "||second.example^",
            "||third.example^"
        ]
    );
}

#[test]
fn an_append_over_the_combined_size_limit_preserves_the_existing_rules() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    ask(&paths, &["rules", "set"], "keep").unwrap();
    assert!(ask(&paths, &["rules", "append"], &"x".repeat(filter::MAX_LIST)).is_err());
    assert_eq!(ask(&paths, &["rules", "get"], "").unwrap(), "keep");
}

#[test]
fn a_file_that_cannot_be_read_is_not_reported_as_empty() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    for (file, args) in [
        (paths.sources(), &["lists", "--json"][..]),
        (paths.allow(), &["allow", "list", "--json"]),
    ] {
        ask(&paths, args, "").unwrap();
        std::fs::write(&file, b"\xff").unwrap();
        ask(&paths, args, "").unwrap_err();
    }
    // The overview still shows the status.
    let overview = ["overview", "--json", "1", "2", "3", "4", "5", "6", "7", "8"];
    ask(&paths, &overview, "").unwrap();
}

/// A host that Android does not tell which apps are installed.
struct Unlisted;
impl Host for Unlisted {
    fn running(&self) -> Option<i32> {
        None
    }
    fn reload(&self) {}
    fn version(&self) -> Option<String> {
        None
    }
    fn boot_guard(&self) -> Option<u64> {
        None
    }
    fn personal_app_identities(&self, _: &BTreeSet<&str>, _: bool) -> Result<Vec<String>> {
        bail!("could not list personal apps")
    }
}

#[test]
fn an_app_list_without_every_app_or_its_settings_is_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let list = |host: &dyn Host| {
        let args = ["app", "list", "--json"];
        run(&paths, host, &args, &mut &b""[..], &mut Vec::new())
    };
    // Chosen apps are known without the inventory.
    std::fs::write(paths.apps(), "com.a\n").unwrap();
    list(&Unlisted).unwrap();
    for scope in ["user", "all"] {
        ask(&paths, &["scope", scope], "").unwrap();
        list(&Nobody).unwrap();
        let error = list(&Unlisted).unwrap_err();
        assert_eq!(error.to_string(), "could not list personal apps");
    }
    let pause = ["app", "pause", "com.a", "--minutes", "1"];
    let error = run(&paths, &Unlisted, &pause, &mut &b""[..], &mut Vec::new()).unwrap_err();
    assert_eq!(error.to_string(), "could not list personal apps");

    std::fs::write(paths.app_policy(), b"\xff").unwrap();
    list(&Nobody).unwrap_err();
}

#[test]
fn an_app_is_deselected_in_the_engine_even_if_its_pause_cannot_be_ended() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    std::fs::write(paths.apps(), "com.a\n").unwrap();
    std::fs::write(paths.pauses(), b"\xff").unwrap();
    let host = Owner::default();
    for (reloads, action) in [(1, "remove"), (2, "exclude")] {
        run(
            &paths,
            &host,
            &["app", action, "com.a"],
            &mut &b""[..],
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_eq!(host.0.get(), reloads);
    }
}

#[test]
fn removing_exact_rules_preserves_other_bytes_and_reloads_only_after_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let host = Owner::default();
    let current = "! comment\r\n  ||remove.example^ \n||remove.example^$app=com.keep\n\n\t||remove.example^\r\n@@||second.example^\n||keep.example^";
    let remaining = "! comment\r\n||remove.example^$app=com.keep\n\n||keep.example^";
    ask(&paths, &["rules", "set"], current).unwrap();
    // The blank line in the input leaves the user's own blank line alone.
    let remove = " \t||remove.example^\r\n\n@@||second.example^ \n||absent.example^\n";
    let mut out = Vec::new();
    run(
        &paths,
        &host,
        &["rules", "remove"],
        &mut remove.as_bytes(),
        &mut out,
    )
    .unwrap();
    assert!(out.is_empty());
    assert_eq!(ask(&paths, &["rules", "get"], "").unwrap(), remaining);
    assert_eq!(host.0.get(), 1);

    run(
        &paths,
        &host,
        &["rules", "remove"],
        &mut remove.as_bytes(),
        &mut out,
    )
    .unwrap();
    assert!(out.is_empty());
    assert_eq!(ask(&paths, &["rules", "get"], "").unwrap(), remaining);
    assert_eq!(host.0.get(), 1);
    assert!(
        ask(&paths, &["rules", "remove", "extra"], "")
            .unwrap_err()
            .is::<Malformed>()
    );
}

#[test]
fn rule_edit_reports_whether_the_locked_edit_changed_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let added: serde_json::Value =
        serde_json::from_str(include_str!("../../../testdata/protocol/rules-edit.json")).unwrap();
    let rule = "||mine.example^";
    for args in [
        &["rules", "append", "--unique", "--json"][..],
        &["rules", "remove", "--json"],
    ] {
        let edit = |args| {
            serde_json::from_str::<serde_json::Value>(&ask(&paths, args, rule).unwrap()).unwrap()
        };
        assert_eq!(edit(args), added);
        assert_eq!(edit(args), serde_json::json!({ "changed": false }));
    }
}

#[test]
fn stealth_and_userscript_commands_match_the_protocol_fixtures() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());

    ask(
        &paths,
        &[
            "stealth",
            "set",
            "--hide-referer",
            "on",
            "--strip-tracking-params",
            "on",
            "--send-gpc",
            "on",
        ],
        "",
    )
    .unwrap();
    let got: serde_json::Value =
        serde_json::from_str(&ask(&paths, &["stealth", "--json"], "").unwrap()).unwrap();
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("../../../testdata/protocol/stealth.json")).unwrap();
    assert_eq!(got, expected);

    ask(&paths, &["stealth", "reset"], "").unwrap();
    let reset = ask(&paths, &["stealth", "--json"], "").unwrap();
    assert!(reset.contains("\"hide_referer\":false"));

    let script = "// ==UserScript==\n\
// @name        Clean News\n\
// @version     1.2\n\
// @description Removes sticky banners\n\
// @match       https://*.news.example/article/*\n\
// @run-at      document-idle\n\
// @grant       GM_addStyle\n\
// ==/UserScript==\n\
GM_addStyle('.sticky{display:none}');\n";
    let imported = ask(
        &paths,
        &["userscript", "import", "clean-news.user.js", "--json"],
        script,
    )
    .unwrap();
    assert!(imported.contains("\"id\":\"clean-news\""));

    let list: serde_json::Value =
        serde_json::from_str(&ask(&paths, &["userscripts", "--json"], "").unwrap()).unwrap();
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../../../testdata/protocol/userscripts.json")).unwrap();
    assert_eq!(list, fixture);

    assert!(
        ask(&paths, &["userscript", "enable", "INVALID"], "")
            .unwrap_err()
            .is::<Malformed>()
    );

    ask(&paths, &["userscript", "disable", "clean-news"], "").unwrap();
    assert!(
        ask(&paths, &["userscripts", "--json"], "")
            .unwrap()
            .contains("\"enabled\":false")
    );
    ask(&paths, &["userscript", "enable", "clean-news"], "").unwrap();
    assert!(
        ask(&paths, &["userscripts", "--json"], "")
            .unwrap()
            .contains("\"enabled\":true")
    );
    ask(&paths, &["userscript", "remove", "clean-news"], "").unwrap();
    assert_eq!(
        ask(&paths, &["userscripts", "--json"], "").unwrap().trim(),
        "[]"
    );
}

#[test]
fn proxy_commands_match_the_protocol_fixture_and_redact_password() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    ask(
        &paths,
        &[
            "proxy",
            "set",
            "--mode",
            "socks5",
            "--host",
            "127.0.0.1",
            "--port",
            "1080",
            "--username",
            "alice",
            "--password-stdin",
            "--bypass",
            "203.0.113.0/24",
            "--udp-direct-fallback",
            "on",
        ],
        "top-secret\n",
    )
    .unwrap();
    let proxy_out = ask(&paths, &["proxy", "--json"], "").unwrap();
    assert!(!proxy_out.contains("top-secret"));
    let got_proxy: serde_json::Value = serde_json::from_str(&proxy_out).unwrap();
    let expected_proxy: serde_json::Value =
        serde_json::from_str(include_str!("../../../testdata/protocol/proxy.json")).unwrap();
    assert_eq!(got_proxy, expected_proxy);
    // Changing the endpoint without re-entering credentials clears saved secrets.
    ask(&paths, &["proxy", "set", "--host", "198.51.100.2"], "").unwrap();
    let changed_host: serde_json::Value =
        serde_json::from_str(&ask(&paths, &["proxy", "--json"], "").unwrap()).unwrap();
    assert_eq!(changed_host["has_password"], false);
    assert!(changed_host["username"].is_null());

    ask(&paths, &["proxy", "reset"], "").unwrap();
    assert!(
        ask(&paths, &["proxy", "--json"], "")
            .unwrap()
            .contains("\"mode\":\"off\"")
    );
}

#[test]
fn what_only_one_program_does_is_not_known_here() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    for args in [
        &["update"][..],
        &["watch"],
        &["run"],
        &["handoff", "begin", "92883ed4-48f5-434d-bafe-db87c3aa1832"],
        &[],
    ] {
        let e = ask(&paths, args, "").unwrap_err();
        assert!(e.downcast_ref::<Malformed>().is_some());
    }
}

#[test]
fn a_method_specific_check_uses_the_recorded_verb_and_the_loaded_generation() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    ask(
        &paths,
        &["rules", "set"],
        "||ads.example/item$method=post\n",
    )
    .unwrap();
    let query = |method: &str| {
        ask(
            &paths,
            &[
                "check",
                "--json",
                "--app",
                "com.example.news",
                "--method",
                method,
                "https://ads.example/item",
            ],
            "",
        )
    };
    let post: serde_json::Value = serde_json::from_str(&query("POST").unwrap()).unwrap();
    let get: serde_json::Value = serde_json::from_str(&query("GET").unwrap()).unwrap();
    assert_eq!(post["blocked"], true);
    assert_eq!(get["blocked"], false);
    assert_eq!(post["generation"], get["generation"]);
    assert_eq!(post["generation"].as_str().unwrap().len(), 16);
    let mut expected: serde_json::Value =
        serde_json::from_str(include_str!("../../../testdata/protocol/check-method.json")).unwrap();
    expected["generation"] = post["generation"].clone();
    assert_eq!(post, expected);
    ask(&paths, &["rules", "set"], "").unwrap();
    let updated: serde_json::Value = serde_json::from_str(&query("POST").unwrap()).unwrap();
    assert_ne!(post["generation"], updated["generation"]);
    for bad in ["", "P OST", "GET\n", "--app", "--host", &"A".repeat(33)] {
        assert!(query(bad).unwrap_err().is::<crate::malformed::Malformed>());
    }
}

#[test]
fn a_check_of_a_popup_is_one_of_an_unknown_type() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    ask(&paths, &["rules", "set"], "||ads.example/item$other\n").unwrap();
    for kind in ["other", "popup", "fixture"] {
        let said = ask(&paths, &["check", "https://ads.example/item", "", kind], "").unwrap();
        assert!(said.starts_with("blocked "), "{kind}: {said}");
        let trial = serde_json::json!({
            "rule": "||ads.example/item$other",
            "app": "com.reader",
            "host": "ads.example",
            "url": "https://ads.example/item",
            "kind": kind,
        });
        let said = ask(&paths, &["rules", "preview", "--json"], &trial.to_string()).unwrap();
        let said: serde_json::Value = serde_json::from_str(&said).unwrap();
        assert_eq!(said["matched"], true, "{kind}");
    }
}

#[test]
fn a_trial_proves_an_exception_overrides_a_host_block_without_publishing_it() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let preview = |input: &str| ask(&paths, &["rules", "preview", "--json"], input);
    let trial = include_str!("../../../testdata/protocol/rules-preview-input.json");
    let yes: serde_json::Value = serde_json::from_str(include_str!(
        "../../../testdata/protocol/rules-preview.json"
    ))
    .unwrap();
    let no: serde_json::Value = serde_json::from_str(include_str!(
        "../../../testdata/protocol/rules-preview-miss.json"
    ))
    .unwrap();
    for input in [
        trial.to_owned(),
        trial.replace("@@", ""),
        trial.replace("page=4&type=ad", "type=ad&page=4"),
    ] {
        let got: serde_json::Value = serde_json::from_str(&preview(&input).unwrap()).unwrap();
        assert_eq!(got, yes, "{input}");
    }
    for value in ["type=ad2", "type=AD", "mytype=ad", "z=type=ad"] {
        let input = trial.replace("page=4&type=ad", value);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&preview(&input).unwrap()).unwrap(),
            no
        );
    }
    for input in [
        trial.replace("37:com.reader", "com.other"),
        trial.replace("/feed?", "/feed/child?"),
        r#"{"rule":"! comment","app":"com.reader","host":"ads.example"}"#.to_owned(),
    ] {
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&preview(&input).unwrap()).unwrap(),
            no
        );
    }
    for rule in ["||ads.example^", "@@||ads.example^$app=com.reader"] {
        let input = serde_json::json!({"rule":rule, "host":"ads.example", "app":"com.reader"});
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&preview(&input.to_string()).unwrap())
                .unwrap(),
            yes
        );
    }
    assert!(!paths.user_rules().exists());
    assert!(!paths.cache().exists());
    for bad in [
        "{}",
        "private.example",
        &"s".repeat(32769),
        &trial.replace("POST", "GET POST"),
        &trial.replace("@@", r"@@\n"),
    ] {
        let err = preview(bad).unwrap_err();
        assert!(err.is::<Malformed>());
        assert!(!err.to_string().contains("example"));
    }
}

#[test]
fn https_exclusion_bundled_cli_filters_and_rejects_invalid_flags() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    std::fs::create_dir_all(paths.exclusions()).unwrap();
    let android_url = crate::catalog::exclusion_sources()
        .lines()
        .find(|u| u.ends_with("/android.txt"))
        .unwrap();
    std::fs::write(
        paths
            .exclusions()
            .join(crate::list_url::file_name(android_url)),
        "googleapis.com\n",
    )
    .unwrap();

    let text = ask(
        &paths,
        &[
            "https-exclusion",
            "bundled",
            "--source",
            "android",
            "--query",
            "android.googleapis.com",
        ],
        "",
    )
    .unwrap();
    assert_eq!(
        text,
        "android\tgoogleapis.com\n# incomplete: 1 of 5 built-in lists ready\n"
    );

    let missing_source = ask(
        &paths,
        &[
            "https-exclusion",
            "bundled",
            "--source",
            "banks",
            "--query",
            "bank.example",
        ],
        "",
    )
    .unwrap();
    assert_eq!(
        missing_source,
        "# incomplete: 1 of 5 built-in lists ready\n"
    );

    let json: serde_json::Value = serde_json::from_str(
        &ask(
            &paths,
            &["https-exclusion", "bundled", "--json", "--query", "google"],
            "",
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(json["matched"], 1);
    assert_eq!(json["entries"][0]["override_host"], "googleapis.com");

    for bad in [
        &["https-exclusion", "bundled", "--unknown"][..],
        &["https-exclusion", "bundled", "--source"][..],
        &["https-exclusion", "bundled", "--source", "nope"][..],
        &["https-exclusion", "bundled", "--json", "--json"][..],
    ] {
        assert!(ask(&paths, bad, "").unwrap_err().is::<Malformed>());
    }
}

#[test]
fn https_exclusion_bundled_cli_reports_truncation_and_incomplete_lists() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    std::fs::create_dir_all(paths.exclusions()).unwrap();
    let android_url = crate::catalog::exclusion_sources()
        .lines()
        .find(|u| u.ends_with("/android.txt"))
        .unwrap();
    let many: String = (0..120).map(|i| format!("host{i}.example\n")).collect();
    std::fs::write(
        paths
            .exclusions()
            .join(crate::list_url::file_name(android_url)),
        many,
    )
    .unwrap();
    let truncated = ask(
        &paths,
        &["https-exclusion", "bundled", "--source", "android"],
        "",
    )
    .unwrap();
    let lines: Vec<&str> = truncated.lines().collect();
    assert_eq!(lines.len(), 102);
    assert_eq!(lines[100], "# showing 100 of 120 matches");
    assert_eq!(lines[101], "# incomplete: 1 of 5 built-in lists ready");
}

#[test]
fn list_replace_cli_replaces_atomically_and_returns_effective_url() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let old_url = "https://old.example/list.txt";
    let new_url = "https://new.example/list.txt";
    ask(&paths, &["list", "add", old_url], "").unwrap();

    let json: serde_json::Value = serde_json::from_str(
        &ask(
            &paths,
            &["list", "replace", old_url, new_url, "--disabled", "--json"],
            "",
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(json["url"], new_url);
    let list = crate::sources::read(&paths);
    assert!(list.iter().all(|s| s.url != old_url));
    assert!(list.iter().any(|s| s.url == new_url && !s.enabled));
}
