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

fn passed(hub: &Hub, app: &str, n: usize) {
    for i in 0..n {
        hub.passed(app, &format!("h{i}.example"), Reason::Pinned);
    }
}

fn lines(out: &[u8]) -> Vec<serde_json::Value> {
    out.split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .map(|l| serde_json::from_slice(l).unwrap())
        .collect()
}

#[test]
fn nothing_is_made_while_nobody_watches() {
    let hub = Hub::new();
    hub.send("com.app", |_| panic!("an event was made for nobody"));
    let watcher = hub.join(None).unwrap();
    drop(watcher);
    hub.send("com.app", |_| {
        panic!("an event was made for a watcher gone")
    });
}

#[tokio::test(start_paused = true)]
async fn a_slow_watcher_loses_events_and_is_told_how_many_and_nothing_waits_for_it() {
    let hub = Hub::with(8, || 1);
    let mut watcher = hub.join(None).unwrap();
    // Nobody reads meanwhile: every send returns at once all the same.
    let started = std::time::Instant::now();
    passed(&hub, "com.app", 10_000);
    assert!(started.elapsed() < Duration::from_secs(1));
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(1), feed(&mut watcher, &mut out)).await;
    let got = lines(&out);
    assert_eq!(got.len(), 9);
    assert_eq!(got[0]["host"], "h0.example");
    assert_eq!(got[8], serde_json::json!({ "dropped": 9992 }));
}

#[tokio::test(start_paused = true)]
async fn a_watcher_of_one_app_is_told_of_that_app_only() {
    let hub = Hub::with(8, || 1);
    let mut watcher = hub.join(Some("com.b".to_owned())).unwrap();
    passed(&hub, "com.a", 3);
    passed(&hub, "com.b", 1);
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(1), feed(&mut watcher, &mut out)).await;
    let got = lines(&out);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["app"], "com.b");
}

#[tokio::test(start_paused = true)]
async fn incomplete_observations_cannot_be_mistaken_for_replayable_requests() {
    let hub = Hub::with(8, || 1);
    let mut watcher = hub.join(None).unwrap();
    let long = "a".repeat(MAX_URL + 1);
    for (url, page, method) in [
        (&*long, None, "GET"),
        ("x", Some(&*long), "POST"),
        ("x", None, &*long),
    ] {
        hub.request(
            "com.a",
            "example.test",
            Observation {
                blocked: false,
                url,
                page,
                method,
                kind: "image",
                generation: Some(1),
                stage: Stage::Response,
                action: None,
                matched_rule: Some(&long),
                rewritten: false,
            },
        );
    }
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(1), feed(&mut watcher, &mut out)).await;
    let got = lines(&out);
    assert_eq!(got.len(), 3);
    assert!(
        got.iter()
            .all(|e| e["incomplete"] == true && e.get("matched_rule").is_none())
    );
    assert_eq!(got[0]["url"].as_str().unwrap().len(), MAX_URL);
    assert_eq!(got[1]["page"].as_str().unwrap().len(), MAX_URL);
    assert_eq!(got[1]["method"], "POST");
    assert!(got[2].get("method").is_none());
}

#[test]
fn no_more_than_a_few_watch_at_a_time() {
    let hub = Hub::new();
    let first = hub.join(None).unwrap();
    let _second = hub.join(None).unwrap();
    assert!(hub.join(None).is_none());
    drop(first);
    assert!(hub.join(None).is_some());
}

#[test]
fn an_address_told_is_cut_where_a_character_begins() {
    assert_eq!(cut("abc", 2), "ab");
    assert_eq!(cut("aé", 2), "a");
    assert_eq!(cut("a", 9), "a");
}

#[tokio::test]
async fn a_watcher_on_the_socket_is_told_and_a_reader_that_never_reads_holds_nothing_up() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("watch.sock");
    let hub = Hub::with(QUEUE, || 1);
    listen(&path, hub.clone(), Arc::new(|_| unreachable!())).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    let mut client = UnixStream::connect(&path).await.unwrap();
    client.write_all(b"all\n").await.unwrap();
    let mut answer = [0u8; 3];
    client.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"ok\n");
    // Without yielding: the daemon's writer has had no chance to run.
    passed(&hub, "com.app", 100_000);
    let mut read = tokio::io::BufReader::new(client);
    let mut got = Vec::new();
    loop {
        let mut l = String::new();
        read.read_line(&mut l).await.unwrap();
        got.push(serde_json::from_str::<serde_json::Value>(&l).unwrap());
        if got.last().unwrap().get("dropped").is_some() {
            break;
        }
    }
    assert_eq!(got.len(), QUEUE + 1);
    assert_eq!(got[QUEUE]["dropped"], 100_000 - QUEUE as u64);

    // Gone: its place is free.
    drop(read);
    for _ in 0..100 {
        if hub.watching.load(Relaxed) == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(hub.watching.load(Relaxed), 0);
}

#[tokio::test]
async fn abd_watch_passes_only_the_selected_work_groups_events_until_the_daemon_stops() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("watch.sock");
    let hub = Hub::with(QUEUE, || 7);
    listen(&path, hub.clone(), Arc::new(|_| unreachable!())).unwrap();
    let client = {
        let path = path.clone();
        tokio::task::spawn_blocking(move || {
            let stream = std::os::unix::net::UnixStream::connect(path).unwrap();
            let mut from = join(stream, Some("37:@com.shared")).unwrap();
            let mut out = Vec::new();
            let ended = copy_lines(&mut from, &mut out);
            (out, ended)
        })
    };
    while hub.watching.load(Relaxed) == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    passed(&hub, "@com.shared", 1);
    hub.host_blocked("37:@com.shared", "ads.example");
    // The daemon gone: the client's line ends.
    tokio::time::sleep(Duration::from_millis(50)).await;
    hub.watchers.lock().unwrap().clear();
    let (out, ended) = client.await.unwrap();
    assert!(ended.is_err());
    assert_eq!(
        lines(&out),
        [serde_json::json!({
            "time": 7, "app": "37:@com.shared", "stage": "connection", "verdict": "host_blocked", "host": "ads.example",
            "url": null, "page": null, "kind": null, "reason": null
        })]
    );
}

#[test]
fn abd_watch_stops_when_its_reader_is_gone() {
    struct Closed;
    impl io::Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut from = io::Cursor::new(b"{}\n{}\n".to_vec());
    assert!(copy_lines(&mut from, &mut Closed).is_ok());
}

#[test]
fn with_nobody_to_watch_it_says_whether_the_daemon_is_the_matter() {
    let dir = tempfile::tempdir().unwrap();
    let nobody = dir.path().join("watch.sock");
    let said = |running| watch(&nobody, None, running).unwrap_err().to_string();
    assert_eq!(said(false), "the daemon is not running");
    // Running, and not listening: not sent to start what runs.
    assert!(said(true).starts_with("the daemon runs"));
}

#[tokio::test(start_paused = true)]
async fn rolling_buffer_replays_matching_events_and_clears_when_disabled() {
    let hub = Hub::with(8, || 42);
    hub.set_buffer_enabled(true);
    hub.passed("com.a", "a.example", Reason::Pinned);
    hub.passed("com.b", "b.example", Reason::Pinned);
    let mut watcher = hub.join(Some("com.b".to_owned())).unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(1), feed(&mut watcher, &mut out)).await;
    let got = lines(&out);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["host"], "b.example");
    drop(watcher);

    hub.set_buffer_enabled(false);
    let mut after = hub.join(None).unwrap();
    out.clear();
    let _ = tokio::time::timeout(Duration::from_millis(50), feed(&mut after, &mut out)).await;
    assert!(lines(&out).is_empty());
}
