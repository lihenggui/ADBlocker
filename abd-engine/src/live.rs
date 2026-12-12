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

//! What happens to the filtered apps' connections, told as it happens to
//! `abd watch` and to nothing else.
//!
//! This is the only place the daemon hands what the apps talk to to
//! anyone: to a process of root's that asked, over a socket in the data
//! directory, which only root can reach. Nothing of it is written or
//! logged. While nobody watches, a connection pays one atomic load for it.
//!
//! Each watcher has a queue of its own, of [`QUEUE`] events. A watcher
//! that falls behind loses events and is told how many; a connection never
//! waits for it.

mod control;
pub use control::{Control, temporary};

use std::collections::VecDeque;
use std::io::{self, BufRead as _, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde::Serialize;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

use crate::protocol_types::{Dropped, Event, LocalAction, Reason, Seen, Stage};

/// The most watchers at a time: the app's screen, and a root shell.
pub const MAX_WATCHERS: usize = 2;
/// The events a watcher may fall behind by before it loses some.
pub const QUEUE: usize = 256;
/// Maximum recent events held strictly in memory when the rolling buffer is enabled.
pub const BUFFER_CAPACITY: usize = 1000;
/// What is told of an address or a page at most: an address can be as
/// long as the app likes.
const MAX_URL: usize = 2048;
/// Events written in one go.
const BATCH: usize = 64;
/// How long a watcher may take to read what it is sent, and to say what
/// it watches. Longer, it is let go.
const WRITE_TIME: Duration = Duration::from_secs(30);
const HELLO_TIME: Duration = Duration::from_secs(5);
const MAX_HELLO: u64 = crate::temporary::MAX_INPUT as u64 + 16;
/// Connections to the socket served at a time, watchers included.
const MAX_CONNECTIONS: usize = 8;
/// The longest line `abd watch` passes on.
const MAX_LINE: u64 = 64 << 10;

struct Watcher {
    id: u64,
    /// Only this app's, if any.
    app: Option<String>,
    queue: mpsc::Sender<Arc<Event>>,
    dropped: Arc<AtomicU64>,
}

pub struct Hub {
    /// How many watch: what a connection looks at, without a lock.
    watching: AtomicUsize,
    /// Opt-in rolling memory buffer, off by default and never written to disk.
    buffer_enabled: AtomicBool,
    /// Bumped on every clear or disable to invalidate in-flight backlog replays.
    buffer_epoch: AtomicU64,
    watchers: Mutex<Vec<Watcher>>,
    buffer: Mutex<VecDeque<Arc<Event>>>,
    capacity: usize,
    buffer_capacity: usize,
    ids: AtomicU64,
    /// Milliseconds since the epoch.
    clock: fn() -> u64,
}

/// A watcher, until dropped.
pub struct Joined {
    hub: Arc<Hub>,
    id: u64,
    backlog_epoch: u64,
    backlog: VecDeque<Arc<Event>>,
    events: mpsc::Receiver<Arc<Event>>,
    dropped: Arc<AtomicU64>,
}

impl Drop for Joined {
    fn drop(&mut self) {
        let mut watchers = self.hub.watchers.lock().unwrap();
        watchers.retain(|w| w.id != self.id);
        self.hub.watching.store(watchers.len(), Relaxed);
    }
}

/// At most `max` bytes of `s`, cut where a character begins.
fn cut(s: &str, max: usize) -> String {
    s[..s.floor_char_boundary(max)].to_owned()
}

/// Request facts borrowed until the hub knows somebody is listening.
pub(crate) struct Observation<'a> {
    pub blocked: bool,
    pub url: &'a str,
    pub page: Option<&'a str>,
    pub kind: &'static str,
    pub method: &'a str,
    pub stage: Stage,
    pub generation: Option<u64>,
    pub matched_rule: Option<&'a str>,
    pub action: Option<LocalAction>,
    pub rewritten: bool,
}

/// HTTP extension methods are tokens too. Never replay a partial method.
pub(crate) fn valid_method(method: &str) -> bool {
    !method.starts_with("--")
        && method.len() <= 32
        && hyper::Method::from_bytes(method.as_bytes()).is_ok()
}

impl Hub {
    pub fn new() -> Arc<Self> {
        Self::with(QUEUE, crate::clock::now_ms)
    }

    pub fn with(capacity: usize, clock: fn() -> u64) -> Arc<Self> {
        Arc::new(Self {
            watching: AtomicUsize::new(0),
            buffer_enabled: AtomicBool::new(false),
            buffer_epoch: AtomicU64::new(0),
            watchers: Mutex::default(),
            buffer: Mutex::default(),
            capacity,
            buffer_capacity: BUFFER_CAPACITY,
            ids: AtomicU64::new(0),
            clock,
        })
    }

    /// Enables or disables the in-memory rolling buffer. Disabling clears
    /// buffered events immediately and invalidates any in-progress replay.
    pub fn set_buffer_enabled(&self, enabled: bool) {
        if enabled {
            self.buffer_enabled.store(true, Ordering::Release);
        } else {
            let mut buf = self.buffer.lock().unwrap();
            self.buffer_enabled.store(false, Ordering::Release);
            self.buffer_epoch.fetch_add(1, Ordering::Release);
            buf.clear();
        }
    }

    pub fn buffer_enabled(&self) -> bool {
        self.buffer_enabled.load(Ordering::Acquire)
    }

    /// Discards all events currently held in the in-memory rolling buffer
    /// and invalidates any pending backlog replay under the buffer lock so a
    /// joining watcher can never pair stale entries with the new epoch.
    pub fn clear_buffer(&self) {
        let mut buf = self.buffer.lock().unwrap();
        self.buffer_epoch.fetch_add(1, Ordering::Release);
        buf.clear();
    }

    pub(crate) fn request(&self, app: &str, host: &str, request: Observation<'_>) {
        self.send(app, |time| {
            let valid = valid_method(request.method);
            Event {
                time,
                app: app.to_owned(),
                verdict: if request.blocked {
                    Seen::Blocked
                } else {
                    Seen::Allowed
                },
                host: host.to_owned(),
                url: Some(cut(request.url, MAX_URL)),
                page: request.page.map(|p| cut(p, MAX_URL)),
                kind: Some(request.kind),
                reason: None,
                method: valid.then(|| request.method.to_owned()),
                generation: request.generation.map(|id| format!("{id:016x}")),
                matched_rule: request
                    .matched_rule
                    .filter(|rule| rule.len() <= 512)
                    .map(str::to_owned),
                stage: request.stage,
                action: request.action,
                rewritten: request.rewritten,
                incomplete: request.url.len() > MAX_URL
                    || request.page.is_some_and(|p| p.len() > MAX_URL)
                    || !valid,
            }
        });
    }

    /// A connection refused for its host.
    pub fn host_blocked(&self, app: &str, host: impl std::fmt::Display) {
        self.connection(app, host, Seen::HostBlocked, None);
    }

    /// A connection handed on unread.
    pub fn passed(&self, app: &str, host: &str, reason: Reason) {
        self.connection(app, host, Seen::Passed, Some(reason));
    }

    pub(crate) fn address_passed(&self, app: &str, endpoint: std::net::SocketAddr) {
        self.connection(app, endpoint, Seen::Passed, None);
    }

    fn connection(
        &self,
        app: &str,
        host: impl std::fmt::Display,
        verdict: Seen,
        reason: Option<Reason>,
    ) {
        self.send(app, |time| Event {
            time,
            app: app.to_owned(),
            verdict,
            host: host.to_string(),
            url: None,
            page: None,
            kind: None,
            reason,
            stage: Stage::Connection,
            method: None,
            generation: None,
            matched_rule: None,
            action: None,
            rewritten: false,
            incomplete: false,
        });
    }

    /// Gives the event `make` makes to every watcher of `app` and (when
    /// opted in) to the bounded in-memory rolling buffer. Lock order is
    /// always `watchers` then `buffer` to keep `join` replay linearizable.
    fn send(&self, app: &str, make: impl FnOnce(u64) -> Event) {
        let buffering = self.buffer_enabled.load(Relaxed);
        if self.watching.load(Relaxed) == 0 && !buffering {
            return;
        }
        let watchers = self.watchers.lock().unwrap();
        let mut make = Some(make);
        let mut event: Option<Arc<Event>> = None;
        for w in watchers.iter() {
            if w.app.as_deref().is_some_and(|a| a != app) {
                continue;
            }
            let event = event.get_or_insert_with(|| {
                let make = make.take().expect("made once");
                Arc::new(make((self.clock)()))
            });
            if let Err(mpsc::error::TrySendError::Full(_)) = w.queue.try_send(event.clone()) {
                w.dropped.fetch_add(1, Relaxed);
            }
        }
        if self.buffer_enabled.load(Relaxed) {
            let event = event.unwrap_or_else(|| {
                let make = make.take().expect("made once");
                Arc::new(make((self.clock)()))
            });
            let mut buf = self.buffer.lock().unwrap();
            if self.buffer_enabled.load(Relaxed) {
                if buf.len() >= self.buffer_capacity {
                    buf.pop_front();
                }
                buf.push_back(event);
            }
        }
    }

    /// A new watcher, of `app`'s connections or of all; none if there are
    /// [`MAX_WATCHERS`] already. Replays any buffered matching events first.
    pub fn join(self: &Arc<Self>, app: Option<String>) -> Option<Joined> {
        let mut watchers = self.watchers.lock().unwrap();
        if watchers.len() >= MAX_WATCHERS {
            return None;
        }
        let (queue, events) = mpsc::channel(self.capacity);
        let dropped = Arc::new(AtomicU64::new(0));
        let id = self.ids.fetch_add(1, Relaxed);
        let (backlog_epoch, backlog) = {
            let buf = self.buffer.lock().unwrap();
            let epoch = self.buffer_epoch.load(Ordering::Acquire);
            if self.buffer_enabled.load(Ordering::Acquire) {
                let items = buf
                    .iter()
                    .filter(|e| app.as_deref().is_none_or(|a| a == e.app))
                    .cloned()
                    .collect();
                (epoch, items)
            } else {
                (epoch, VecDeque::new())
            }
        };
        watchers.push(Watcher {
            id,
            app,
            queue,
            dropped: dropped.clone(),
        });
        self.watching.store(watchers.len(), Relaxed);
        Some(Joined {
            hub: self.clone(),
            id,
            backlog_epoch,
            backlog,
            events,
            dropped,
        })
    }
}

fn line(batch: &mut Vec<u8>, value: &impl Serialize) {
    if serde_json::to_writer(&mut *batch, value).is_ok() {
        batch.push(b'\n');
    }
}

/// Writes what `joined` is told to `out`, an event a line, until writing
/// fails or takes longer than [`WRITE_TIME`].
pub async fn feed(joined: &mut Joined, out: &mut (impl AsyncWrite + Unpin)) -> io::Result<()> {
    let mut batch = Vec::new();
    while !joined.backlog.is_empty() {
        if joined.hub.buffer_epoch.load(Ordering::Acquire) != joined.backlog_epoch {
            joined.backlog.clear();
            break;
        }
        batch.clear();
        for _ in 0..BATCH {
            match joined.backlog.pop_front() {
                Some(event) => line(&mut batch, &*event),
                None => break,
            }
        }
        if joined.hub.buffer_epoch.load(Ordering::Acquire) != joined.backlog_epoch {
            joined.backlog.clear();
            break;
        }
        tokio::time::timeout(WRITE_TIME, out.write_all(&batch))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    }
    while let Some(event) = joined.events.recv().await {
        batch.clear();
        line(&mut batch, &*event);
        for _ in 1..BATCH {
            match joined.events.try_recv() {
                Ok(event) => line(&mut batch, &*event),
                Err(_) => break,
            }
        }
        // Once what was queued is out: events were left out after it.
        if joined.events.is_empty() {
            let dropped = joined.dropped.swap(0, Relaxed);
            if dropped > 0 {
                line(&mut batch, &Dropped { dropped });
            }
        }
        tokio::time::timeout(WRITE_TIME, out.write_all(&batch))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    }
    Ok(())
}

/// Listens on `path` for `abd watch`. Only a process of the user the
/// daemon runs as, root, can connect: the socket is that user's alone, in
/// a directory that is too.
pub fn listen(path: &Path, hub: Arc<Hub>, control: Control) -> io::Result<()> {
    crate::files::remove_if_present(path)?;
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    // Ours, as we made it.
    let owner = std::fs::metadata(path)?.uid();
    let serving = Arc::new(AtomicUsize::new(0));
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                // Out of descriptors, most likely.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            if serving.fetch_add(1, Relaxed) >= MAX_CONNECTIONS {
                serving.fetch_sub(1, Relaxed);
                continue;
            }
            let (hub, serving, control) = (hub.clone(), serving.clone(), control.clone());
            tokio::spawn(async move {
                serve(hub, stream, owner, control).await;
                serving.fetch_sub(1, Relaxed);
            });
        }
    });
    Ok(())
}

/// One connection to the socket. It says what it watches in a line, `all`
/// or `app <package>`, and is answered `ok`, then the events, or `busy`.
async fn serve(hub: Arc<Hub>, stream: UnixStream, owner: u32, control: Control) {
    if !stream.peer_cred().is_ok_and(|c| c.uid() == owner) {
        return;
    }
    let (read, mut write) = stream.into_split();
    let mut read = tokio::io::BufReader::new(read);
    let mut hello = String::new();
    let asked = tokio::time::timeout(
        HELLO_TIME,
        (&mut read).take(MAX_HELLO).read_line(&mut hello),
    )
    .await;
    if !matches!(asked, Ok(Ok(n)) if n > 0) {
        return;
    }
    if let Some(input) = hello.strip_prefix("temporary ") {
        if let Some(reply) = input
            .strip_suffix('\n')
            .and_then(|line| control::answer(&control, line))
        {
            // A disconnected caller can read back the table on its next command.
            let _ = tokio::time::timeout(HELLO_TIME, write.write_all(&reply)).await;
        }
        return;
    }
    let trimmed = hello.trim_end();
    if trimmed == "clear" {
        hub.clear_buffer();
        let _ = tokio::time::timeout(WRITE_TIME, write.write_all(b"ok\n")).await;
        return;
    }
    let app = match trimmed.split_once(' ') {
        None if trimmed == "all" => None,
        Some(("app", key)) if crate::apps::Identity::parse(key).is_some() => Some(key.to_owned()),
        _ => return,
    };
    let Some(mut joined) = hub.join(app) else {
        let _ = tokio::time::timeout(WRITE_TIME, write.write_all(b"busy\n")).await;
        return;
    };
    if !matches!(
        tokio::time::timeout(WRITE_TIME, write.write_all(b"ok\n")).await,
        Ok(Ok(()))
    ) {
        return;
    }
    let mut rest = [0u8; 64];
    tokio::select! {
        _ = feed(&mut joined, &mut write) => {}
        // A watcher says nothing more: anything, or the end, is its leaving.
        _ = read.read(&mut rest) => {}
    }
}

/// `abd watch`: passes on what the daemon tells, a line at a time, until
/// standard input ends or standard output is closed.
///
/// `running` is whether the daemon runs, as whoever asks found out: with
/// nobody listening at `path` it says which of the two is the matter.
pub fn watch(path: &Path, app: Option<&str>, running: bool) -> Result<()> {
    let stream = std::os::unix::net::UnixStream::connect(path).context(if running {
        "the daemon runs, but could not open what it tells this on: see its log"
    } else {
        "the daemon is not running"
    })?;
    let mut from = join(stream, app)?;
    std::thread::spawn(|| {
        let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        std::process::exit(0);
    });
    copy_lines(&mut from, &mut io::stdout().lock())
}

/// Clears the running daemon's in-memory rolling buffer. Succeeds silently
/// when no daemon is running since no buffer exists.
pub fn clear_buffer(path: &Path, running: bool) -> Result<()> {
    let mut stream = match std::os::unix::net::UnixStream::connect(path) {
        Ok(stream) => stream,
        Err(_) if !running => return Ok(()),
        Err(e) => {
            return Err(e)
                .context("the daemon runs, but could not open what it tells this on: see its log");
        }
    };
    stream.set_read_timeout(Some(HELLO_TIME))?;
    stream.write_all(b"clear\n")?;
    let mut from = io::BufReader::new(stream);
    let mut answer = String::new();
    from.by_ref().take(MAX_HELLO).read_line(&mut answer)?;
    match answer.trim_end() {
        "ok" => Ok(()),
        _ => bail!("the daemon did not answer"),
    }
}

/// Says what is watched on `stream`, and reads the answer.
fn join(
    mut stream: std::os::unix::net::UnixStream,
    app: Option<&str>,
) -> Result<io::BufReader<std::os::unix::net::UnixStream>> {
    stream.set_read_timeout(Some(HELLO_TIME))?;
    let hello = match app {
        Some(app) => format!("app {app}\n"),
        None => "all\n".to_owned(),
    };
    stream.write_all(hello.as_bytes())?;
    let mut from = io::BufReader::new(stream);
    let mut answer = String::new();
    from.by_ref().take(MAX_HELLO).read_line(&mut answer)?;
    match answer.trim_end() {
        "ok" => {}
        "busy" => bail!("watched {MAX_WATCHERS} times already"),
        _ => bail!("the daemon did not answer"),
    }
    from.get_ref().set_read_timeout(None)?;
    Ok(from)
}

/// Passes lines on from `from` to `to` until `to` is closed. The end of
/// `from` is the daemon's: it stopped, or let go of a reader that read
/// nothing for `WRITE_TIME`.
fn copy_lines(from: &mut impl io::BufRead, to: &mut impl io::Write) -> Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if from.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)? == 0 {
            bail!("the daemon ended the watch: it stopped, or what it sent was not read");
        }
        if to.write_all(&line).and_then(|()| to.flush()).is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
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
}
