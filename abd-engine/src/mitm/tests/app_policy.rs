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
use crate::app_policy::AppPolicies;
use crate::exclusions::UserExclusions;

#[tokio::test]
async fn per_app_https_off_keeps_tls_encrypted_while_still_blocking_domains() {
    let rig = rig(Setup {
        rules: "||site.test/ads/\n",
        ..Setup::default()
    })
    .await;
    *rig.ctx.selection.app_policies.write().unwrap() =
        Arc::new(AppPolicies::parse(&format!("{PACKAGE} https=off\n")));

    let (status, _, real) = rig
        .get(Trust::ServerOnly, H1, "/ads/banner", None)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(real, "per-app HTTPS off must leave TLS encrypted");

    // Whole-host blocking still applies when per-app HTTPS is disabled.
    let blocked = super::rig(Setup {
        rules: "||site.test^\n",
        ..Setup::default()
    })
    .await;
    *blocked.ctx.selection.app_policies.write().unwrap() =
        Arc::new(AppPolicies::parse(&format!("{PACKAGE} https=off\n")));
    assert!(blocked.get(Trust::ServerOnly, H1, "/", None).await.is_err());
    assert_eq!(blocked.count(Counter::HostsBlocked), 1);
}

#[tokio::test]
async fn per_app_cosmetic_off_skips_hiding_while_keeping_url_filtering() {
    let rig = rig(Setup {
        rules: "site.test##.ad\n||site.test/ads/\n",
        ..Setup::default()
    })
    .await;
    *rig.ctx.selection.app_policies.write().unwrap() =
        Arc::new(AppPolicies::parse(&format!("{PACKAGE} cosmetic=off\n")));

    let (status, body, real) = rig.get(Trust::System, H1, "/page", None).await.unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(!real);
    assert!(
        !body.contains("<style>.ad"),
        "per-app cosmetic off must not inject styles: {body}"
    );

    let (status, _, real) = rig
        .get(Trust::System, H1, "/ads/banner", None)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!real);
}

#[tokio::test]
async fn user_https_exclusions_skip_decryption_and_force_include_overrides_bundled() {
    let rig = rig(Setup {
        rules: "||site.test/ads/\n",
        ..Setup::default()
    })
    .await;
    {
        let mut exclusions = rig.ctx.lists.exclusions.write().unwrap();
        *exclusions = Arc::new(exclusions.with_user(UserExclusions::parse("site.test\n")));
    }
    let (status, _, real) = rig
        .get(Trust::ServerOnly, H1, "/ads/banner", None)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(real, "user HTTPS exclusion must keep connection encrypted");

    // Force-include overrides a bundled exclusion.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("banks.txt"), "site.test\n").unwrap();
    let bundled = Exclusions::load(dir.path()).assume_ready();
    assert!(bundled.covers(PACKAGE, "site.test"));
    let overridden = bundled.with_user(UserExclusions::parse("!site.test\n"));
    assert!(!overridden.covers(PACKAGE, "site.test"));

    let rig2 = super::rig(Setup {
        rules: "||site.test/ads/\n",
        exclusions: overridden,
        ..Setup::default()
    })
    .await;
    let (status, _, real) = rig2
        .get(Trust::System, H1, "/ads/banner", None)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!real, "!host override must restore HTTPS URL filtering");
}

#[tokio::test]
async fn recorded_coverage_attributes_encrypted_connections_separately_from_requests() {
    let rig = rig(Setup {
        rules: "||site.test/ads/\n",
        ..Setup::default()
    })
    .await;
    let _ = rig.get(Trust::System, H1, "/page", None).await.unwrap();
    let _ = rig
        .get(Trust::System, H1, "/ads/banner", None)
        .await
        .unwrap();
    *rig.ctx.selection.app_policies.write().unwrap() =
        Arc::new(AppPolicies::parse(&format!("{PACKAGE} https=off\n")));
    assert!(
        rig.get(Trust::ServerOnly, H1, "/page", None)
            .await
            .unwrap()
            .2
    );
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("stats");
    rig.ctx.services.stats.finish_writing(&file).unwrap();
    let data = std::fs::read_to_string(&file).unwrap();
    assert!(!data.contains(HOST));
    assert!(!data.contains("/page"));
    let snapshot = crate::stats::Snapshot::read(&file, crate::clock::now()).unwrap();
    let mut coverage = crate::stats::Coverage::default();
    for hour in snapshot.apps[PACKAGE].values() {
        coverage.include(hour);
    }
    assert_eq!(coverage.requests_allowed, 1);
    assert_eq!(coverage.decrypted, 2);
    assert_eq!(coverage.tls_passthrough["hosts_only"], 1);
    assert!(!coverage.partial);
}
