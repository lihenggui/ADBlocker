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

use std::cell::RefCell;

use flate2::Compression;
use flate2::write::GzEncoder;
use http_body_util::Full;
use hyper::Response;
use hyper::header::{ACCEPT_ENCODING, CONTENT_ENCODING};

use super::server::serve;
use super::*;

const LIST: &str = "||ads.example^\n";
const LIMIT: Duration = Duration::from_secs(60);

fn gzip(text: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(text).unwrap();
    encoder.finish().unwrap()
}

#[tokio::test]
async fn a_compressed_list_is_decoded_and_a_damaged_or_oversized_one_is_refused() {
    const ROOM: usize = 1 << 20;
    let whole = gzip(LIST.as_bytes());
    let cut = whole[..whole.len() - 1].to_vec();
    let numbered: String = (0..5000).map(|n| format!("||ads{n}.example^\n")).collect();
    let mut half = gzip(numbered.as_bytes());
    half.truncate(half.len() / 2);
    let mut corrupt = whole.clone();
    corrupt[whole.len() - 6] ^= 1;
    let two = [whole.clone(), whole.clone()].concat();
    let large = gzip(&vec![b'!'; ROOM + 1]);
    let server = serve(move |req| {
        assert_eq!(req.headers()[ACCEPT_ENCODING], "gzip");
        let status = if req.uri().path() == "/part" {
            206
        } else {
            200
        };
        let (coding, body) = match req.uri().path() {
            "/part" => ("gzip", &whole),
            "/whole" => ("gzip", &whole),
            "/two" => ("gzip", &two),
            "/cut" => ("gzip", &cut),
            "/half" => ("gzip", &half),
            "/corrupt" => ("gzip", &corrupt),
            "/large" => ("gzip", &large),
            _ => ("br", &whole),
        };
        Response::builder()
            .status(status)
            .header(CONTENT_ENCODING, coding)
            .body(Full::new(body.clone().into()))
            .unwrap()
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let fetch = async |path: &str| {
        let url = format!("{}/{path}", server.origin);
        let got = get(
            &url,
            &server.client,
            None,
            Redirects::List,
            dir.path(),
            ROOM,
        )
        .await?;
        let Download::Body(body) = got else { panic!() };
        Ok::<_, anyhow::Error>(files::read_file_bytes(body.file, ROOM)?)
    };
    assert_eq!(fetch("whole").await.unwrap(), LIST.as_bytes());
    assert_eq!(fetch("two").await.unwrap(), LIST.repeat(2).as_bytes());
    for (path, why) in [
        ("cut", Some(Failure::Content)),
        ("half", Some(Failure::Content)),
        ("corrupt", Some(Failure::Content)),
        ("large", Some(Failure::Size)),
        ("part", Some(Failure::Missing)),
        ("other", None),
    ] {
        assert_eq!(failure(&fetch(path).await.unwrap_err()), why, "{path}");
    }
}

async fn update<G, F>(paths: &Paths, get: &G) -> Tally
where
    G: Fn(String, Option<Validator>, Redirects) -> F,
    F: Future<Output = Result<Download>>,
{
    let sub = Subscription {
        changed: &Cell::new(false),
        sources: &paths.sources(),
        default: "",
        kind: ListKind::Filter,
        dir: &paths.lists(),
        info: Some(&paths.list_info()),
        only: None,
        deadline: Instant::now() + LIMIT,
    };
    fetch_validated(sub, get, &mut |_| {}).await.unwrap()
}

fn list() -> Download {
    Download::Body(http::Body::new(LIST.into(), None))
}

#[tokio::test(start_paused = true)]
async fn only_a_failure_that_may_pass_is_tried_once_more() {
    for (why, tries) in [
        (Failure::Dns, 2),
        (Failure::Connect, 2),
        (Failure::Timeout, 2),
        (Failure::Server, 2),
        (Failure::Tls, 1),
        (Failure::Missing, 1),
        (Failure::Content, 1),
        (Failure::Size, 1),
    ] {
        let (_dir, paths) = data();
        let tried = Cell::new(0);
        let fetch = |_, _, _| {
            tried.set(tried.get() + 1);
            std::future::ready(Err(anyhow!("cause").context(why)))
        };
        assert_eq!(update(&paths, &fetch).await.failed, 1);
        assert_eq!(tried.get(), tries, "{why}");
        let info = sources::info(&paths.list_info(), FIRST).unwrap();
        assert_eq!(info.failure, Some(why));

        let answers = RefCell::new(vec![Ok(list()), Err(why.into())]);
        let fetch = |_, _, _| std::future::ready(answers.borrow_mut().pop().unwrap());
        assert_eq!(update(&paths, &fetch).await.updated, tries - 1, "{why}");
    }
}

#[tokio::test(start_paused = true)]
async fn lists_not_fetched_in_time_fail_and_the_others_stay() {
    let (_dir, paths) = data();
    let stalled: String = (0..=MAX_CONCURRENT_FETCHES)
        .map(|n| format!("https://stalled{n}.example/list.txt\n"))
        .collect();
    std::fs::write(paths.sources(), format!("{FIRST}\n{stalled}")).unwrap();
    let asked = RefCell::new(Vec::new());
    let fetch = |url: String, _, _| {
        asked.borrow_mut().push(url.clone());
        async move {
            if url != FIRST {
                std::future::pending::<()>().await;
            }
            Ok(list())
        }
    };
    let started = Instant::now();
    let tally = update(&paths, &fetch).await;
    assert_eq!(started.elapsed(), LIMIT);
    assert_eq!(asked.borrow().len(), 1 + MAX_CONCURRENT_FETCHES);
    assert_eq!((tally.updated, tally.failed), (1, 5));
    assert!(paths.lists().join(file_name(FIRST)).is_file());
    let info = sources::info(&paths.list_info(), "https://stalled4.example/list.txt").unwrap();
    assert_eq!(info.failure, Some(Failure::Timeout));
}
