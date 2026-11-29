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
use crate::stealth::StealthConfig;
use crate::userscript::{self, Userscripts};

#[tokio::test]
async fn stealth_strips_tracking_params_and_headers_unless_excepted() {
    let rig = rig(Setup {
        rules: "@@||site.test/transformed/nostealth^$stealth\n",
        ..Setup::default()
    })
    .await;
    *rig.ctx.selection.stealth.write().unwrap() = Arc::new(StealthConfig {
        hide_referer: true,
        strip_tracking_params: true,
        strip_client_data: true,
        send_gpc: true,
        block_third_party_cookies: true,
    });

    // Normal request: tracking query params stripped, X-Client-Data removed.
    let (status, body, _) = rig
        .get(
            Trust::System,
            H1,
            "/transformed/item?id=7&utm_source=x&fbclid=y",
            None,
        )
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "/transformed/item?id=7");

    let mut tx = h1_sender(&rig).await;
    let req = Request::get("/headers/check")
        .header(HOST_HEADER, HOST)
        .header("x-client-data", "tracked")
        .header(REFERER, "https://external.example/from")
        .body(Empty::new())
        .unwrap();
    let resp = tx.send_request(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()["x-seen-client-data"], "absent");

    // $stealth page exception disables tracking parameter stripping on that path.
    let (status, body, _) = rig
        .get(
            Trust::System,
            H1,
            "/transformed/nostealth?id=7&utm_source=x&fbclid=y",
            None,
        )
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "/transformed/nostealth?id=7&utm_source=x&fbclid=y");
}

#[tokio::test]
async fn userscript_injects_into_matching_html_pages_unless_extension_excepted() {
    let rig = rig(Setup {
        rules: "@@||site.test/page-noext^$extension\n",
        ..Setup::default()
    })
    .await;
    let scripts_dir = rig.dir.path().join("userscripts");
    let script = "// ==UserScript==\n\
// @name        Marker\n\
// @match       https://site.test/page*\n\
// @run-at      document-start\n\
// ==/UserScript==\n\
window.__abdUserscriptMarker = 1;\n";
    userscript::import(&scripts_dir, "marker.user.js", script).unwrap();
    *rig.ctx.selection.userscripts.write().unwrap() =
        Arc::new(Userscripts::try_load(&scripts_dir).unwrap());

    let (headers, status, body, _) = rig
        .get_response(Trust::System, H1, "/page", None)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("<script>(()=>{\nconst unsafeWindow=window;")
            && body.contains("window.__abdUserscriptMarker = 1;"),
        "expected isolated userscript in HTML body: {body}"
    );
    assert_eq!(headers[hyper::header::CACHE_CONTROL], "no-store");

    let (status, body, _) = rig
        .get(Trust::System, H1, "/page-noext", None)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(
        !body.contains("window.__abdUserscriptMarker"),
        "$extension exception must skip userscript injection: {body}"
    );
}
