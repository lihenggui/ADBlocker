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

/// Each would do something without the option.
const RULES: &str = "||ads.example/a$script,popup
@@||site.example^$popup
@@||site.example^$document,popup
@@||site.example^$elemhide,popup
||site.example^$popup,badfilter
||app.example^$app=com.reader,popup
@@||site.example^$app=com.reader,~popup
||ads.example/r$script,popup,redirect=noopjs
@@||site.example^$redirect,popup
||ads.example^$popup,csp=script-src 'none'
||ads.example^$document,popup,removeparam=ad
||ads.example^$popup,removeheader=x-test
/banner^$script,popup,denyallow=safe.example";

#[test]
fn a_rule_for_popups_is_for_none_of_the_other_types_it_names() {
    let dir = tempfile::tempdir().unwrap();
    let rules = dir.path().join("rules");
    std::fs::create_dir(&rules).unwrap();
    let load = |popups: &str| {
        let others = "||site.example^\n||site.example/r$script,redirect-rule=noopjs\n\
                      site.example##.ad";
        std::fs::write(rules.join("user.txt"), format!("{popups}\n{others}")).unwrap();
        Filters::load(&[&rules], true).unwrap()
    };
    let without = load(&RULES.replace(",popup", ""));
    for url in [
        "https://ads.example/a",
        "https://ads.example/r",
        "https://app.example/",
        "https://all.example/banner",
    ] {
        let app = without.for_app("com.reader");
        assert!(
            app.check_with_page(url, Page::NONE, "script", "GET")
                .blocked,
            "{url}"
        );
    }
    let f = load(RULES);
    for app in ["com.reader", "com.other"] {
        let app = f.for_app(app);
        for (url, blocked) in [
            ("https://ads.example/a", false),
            ("https://ads.example/r", false),
            ("https://ads.example/?ad=1", false),
            ("https://app.example/", false),
            ("https://all.example/banner", false),
            ("https://site.example/r", true),
        ] {
            for kind in ["script", "document", "other"] {
                let check = app.check_with_page(url, Page::NONE, kind, "GET");
                assert_eq!(check.blocked, blocked, "{url} {kind}");
                assert_eq!(check.redirect.is_some(), blocked && kind == "script");
                assert!(check.rewritten_url.is_none());
            }
            let url = rule_url(url).unwrap();
            assert!(app.csp(&url, Page::Itself, "document", "GET").is_none());
            assert!(app.response_matches(&url, Page::Itself, "GET").is_none());
        }
        assert!(app.blocks_host("site.example"));
        assert!(!app.blocks_domain("app.example"));
    }
    assert!(f.hiding("https://site.example/").css.is_some());
}

#[test]
fn a_rule_for_popups_is_reported_as_one_that_does_not_apply() {
    use crate::protocol_types::IssueKind;
    use crate::rulecheck::{SourcePermissions, check};

    let issues = check(RULES, SourcePermissions::USER).issues;
    assert_eq!(issues.len(), RULES.lines().count());
    for issue in issues {
        assert!(
            matches!(issue.kind, IssueKind::Inapplicable),
            "{}",
            issue.line
        );
        assert_eq!(issue.reason, "option:popup", "{}", issue.line);
    }
    for line in [
        "||ads.example/popup?a=$script",
        "example.org##a[href$=\"popup\"]",
        "example.org##a[onclick*=\"$popup\"]",
        "||ads.example/popup",
        "@@||ads.example/$removeheader=popup",
    ] {
        assert!(
            check(line, SourcePermissions::USER).issues.is_empty(),
            "{line}"
        );
    }
}
