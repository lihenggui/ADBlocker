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
use crate::protocol_types::{TemporaryCommand as Command, TemporaryIssue, TemporaryMode as Mode};

fn grant(mode: Mode) -> Command {
    Command::Grant {
        app: PACKAGE.into(),
        host: HOST.into(),
        mode,
        minutes: 5,
        address: (mode == Mode::AllowPath).then(|| "https://site.test/ads/banner".into()),
    }
}

#[tokio::test]
async fn temporary_path_defers_a_domain_block_only_for_inspectable_requests() {
    let rig = rig(Setup {
        rules: "||site.test^\n",
        ..Setup::default()
    })
    .await;
    let ctx = &rig.ctx;
    assert!(ctx.blocks_lookup(UID, HOST));
    let state = ctx.temporary(grant(Mode::AllowPath)).unwrap();
    assert_eq!(state.issue, None);
    assert!(!ctx.blocks_lookup(UID, HOST));
    let (status, _, real) = rig
        .get(Trust::System, H1, "/ads/banner?x=1", None)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(!real);
    let (status, _, _) = rig
        .get(Trust::System, H1, "/ads/banner2", None)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::FORBIDDEN);
    ctx.selection.url_filtering.store(false, Relaxed);
    assert!(ctx.blocks_lookup(UID, HOST));
    assert!(
        rig.get(Trust::ServerOnly, H1, "/ads/banner", None)
            .await
            .is_err()
    );
    ctx.selection.url_filtering.store(true, Relaxed);
    ctx.temporary(Command::Revoke {
        id: state.entries[0].id.clone(),
    })
    .unwrap();
    assert!(ctx.blocks_lookup(UID, HOST));
}

#[tokio::test]
async fn temporary_https_exclusion_preserves_domain_blocks_until_an_explicit_host_grant() {
    let rig = rig(Setup {
        rules: "||site.test^\n",
        ..Setup::default()
    })
    .await;
    let mut wrong = grant(Mode::AllowHost);
    if let Command::Grant { app, .. } = &mut wrong {
        *app = "37:com.app".into();
    }
    assert_eq!(
        rig.ctx.temporary(wrong).unwrap().issue,
        Some(TemporaryIssue::Inactive)
    );
    rig.ctx.temporary(grant(Mode::SkipHttps)).unwrap();
    assert!(rig.ctx.blocks_lookup(UID, HOST));
    assert!(
        rig.get(Trust::ServerOnly, H1, "/ads/banner", None)
            .await
            .is_err()
    );
    rig.ctx.temporary(grant(Mode::AllowHost)).unwrap();
    assert!(!rig.ctx.blocks_lookup(UID, HOST));
    assert!(
        rig.get(Trust::ServerOnly, H1, "/ads/banner", None)
            .await
            .unwrap()
            .2
    );
}

#[tokio::test]
async fn temporary_skip_leaves_the_server_certificate_untouched() {
    let rig = rig(Setup {
        rules: "||site.test/ads/\n",
        ..Setup::default()
    })
    .await;
    rig.ctx.temporary(grant(Mode::SkipHttps)).unwrap();
    assert!(
        rig.get(Trust::ServerOnly, H1, "/ads/banner", None)
            .await
            .unwrap()
            .2
    );
}

#[tokio::test]
async fn temporary_dns_deferral_never_weakens_other_udp_or_cname_targets() {
    use crate::dns::{Question, blocked_answer, filter_reply};
    let rig = rig(Setup {
        rules: "||site.test^\n||ads.test^\n",
        ..Setup::default()
    })
    .await;
    let ctx = &rig.ctx;
    let raw = b"\xab\xcd\x01\0\0\x01\0\0\0\0\0\0\x04site\x04test\0\0\x01\0\x01";
    let q = Question::parse(raw, false).unwrap();
    assert!(blocked_answer(ctx, UID, &q, 30).is_some());
    let mut cmd = grant(Mode::AllowPath);
    if let Command::Grant { address, .. } = &mut cmd {
        *address = Some("http://site.test/ads/banner".into());
    }
    ctx.temporary(cmd).unwrap();
    assert!(blocked_answer(ctx, UID, &q, 30).is_none());
    assert!(!ctx.blocks_lookup(UID, "SITE.Test."));
    assert!(ctx.blocks_udp_host(UID, HOST));
    let mut answer = raw.to_vec();
    answer[2] = 0x81;
    answer[3] = 0x80;
    assert!(filter_reply(ctx, UID, &q, &answer, 30).is_none());
    answer[7] = 1;
    answer.extend_from_slice(b"\xc0\x0c\0\x05\0\x01\0\0\0\x3c\0\x0a\x03ads\x04test\0");
    let mut other = grant(Mode::AllowHost);
    if let Command::Grant { host, .. } = &mut other {
        *host = "ads.test".into();
    }
    ctx.temporary(other).unwrap();
    assert!(filter_reply(ctx, UID, &q, &answer, 30).is_some());
    ctx.temporary(grant(Mode::AllowHost)).unwrap();
    assert!(filter_reply(ctx, UID, &q, &answer, 30).is_none());
}
