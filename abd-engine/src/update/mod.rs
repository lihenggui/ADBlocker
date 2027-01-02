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

//! Downloads the filter lists.

mod connect;
pub mod dialer_wire;
mod http;
mod includes;
mod kind;

use std::cell::Cell;
use std::future::poll_fn;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use bytes::Bytes;
use tokio::time::Instant;
use tokio_rustls::TlsConnector;

pub use connect::{Dial, DialError, RequiredDial, Transport, connect_tcp};
use http::{Client, Download, Redirects, get};
pub(crate) use kind::ListKind;

use crate::files;
use crate::list_files::check_growth;
pub use crate::list_url::{file_name, split};
use crate::paths::Paths;
use crate::protocol_types::{Failure, ListState, Update};
pub use crate::sources::prune_unsubscribed;
use crate::sources::{self, Included, Info, Validator, subscribed};

const MAX_SIZE: usize = crate::list_files::MAX_LIST;
const TIMEOUT: Duration = Duration::from_secs(4 * 60);
const REFRESH_TIMEOUT: Duration = Duration::from_secs(510);
const EXCLUSIONS_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const RETRY_DELAY: Duration = Duration::from_secs(2);
/// Caps simultaneous list fetches so one stalled server does not block the rest
/// while keeping memory and socket usage bounded.
pub(crate) const MAX_CONCURRENT_FETCHES: usize = 4;

/// The longest reason a list failed that is kept and told.
const MAX_ERROR: usize = 200;
/// Downloads and publishes both kinds of lists, or only the selected filter
/// list. The update reports each download and its result.
pub(crate) async fn refresh(
    paths: &Paths,
    roots: Arc<rustls::RootCertStore>,
    transport: Transport,
    only: Option<&str>,
    changed: &Cell<bool>,
    report: &mut dyn FnMut(ListKind, Update),
) -> Result<(Tally, Tally)> {
    let config = rustls::ClientConfig::builder_with_provider(crate::tls::crypto_provider())
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let client = &Client {
        tls: TlsConnector::from(Arc::new(config)),
        transport,
    };
    let fetch = |dir: PathBuf, limit| {
        move |url: String, saved: Option<Validator>, redirects| {
            let dir = dir.clone();
            async move { get(&url, client, saved.as_ref(), redirects, &dir, limit).await }
        }
    };
    let deadline = Instant::now() + REFRESH_TIMEOUT;
    let filters_deadline = if only.is_some() {
        deadline
    } else {
        deadline - EXCLUSIONS_TIMEOUT
    };
    let filters = fetch_validated(
        Subscription {
            changed,
            sources: &paths.sources(),
            default: crate::catalog::default_sources(),
            kind: ListKind::Filter,
            dir: &paths.lists(),
            info: Some(&paths.list_info()),
            only,
            deadline: filters_deadline,
        },
        &fetch(paths.lists(), crate::list_files::MAX_REMOTE_LIST),
        &mut |event| report(ListKind::Filter, event),
    )
    .await?;
    if only.is_some() {
        return Ok((filters, Tally::default()));
    }
    let exclusions = fetch_validated(
        Subscription {
            changed,
            sources: &paths.exclusion_sources(),
            default: crate::catalog::exclusion_sources(),
            kind: ListKind::HttpsExclusion,
            dir: &paths.exclusions(),
            info: Some(&paths.exclusions().join("info")),
            only: None,
            deadline,
        },
        &fetch(paths.exclusions(), MAX_SIZE),
        &mut |event| report(ListKind::HttpsExclusion, event),
    )
    .await?;
    Ok((filters, exclusions))
}

/// How the lists of one sources file fared.
#[derive(Debug, Default)]
pub struct Tally {
    pub updated: usize,
    pub unchanged: usize,
    pub failed: usize,
    removed: usize,
}

impl Tally {
    #[cfg(test)]
    pub(crate) fn changed(&self) -> usize {
        self.updated + self.removed
    }

    pub fn done(&self, exclusions_ready: bool, exclusions_failed: usize) -> Update {
        Update::Done {
            updated: self.updated,
            unchanged: self.unchanged,
            failed: self.failed,
            exclusions_ready,
            exclusions_failed,
        }
    }
}

/// `e`, short enough to be kept and shown.
struct Reason {
    text: String,
    failure: Option<Failure>,
}

fn reason(e: &anyhow::Error) -> Reason {
    let mut text = format!("{e:#}");
    text.truncate(text.floor_char_boundary(MAX_ERROR));
    Reason {
        text,
        failure: failure(e),
    }
}

fn failure(e: &anyhow::Error) -> Option<Failure> {
    e.downcast_ref().copied()
}

/// Fetches every list named in `sources` (created with `default` if it is
/// not there) into `dir` with `get`, and removes from `dir` the lists no
/// longer named. With `info`, what is known of each list is kept there
/// (`sources::Info`). `report` is told what happens as it does.
#[cfg(test)]
pub(crate) async fn fetch_all<G, F>(
    sources: &Path,
    default: &str,
    dir: &Path,
    info: Option<&Path>,
    get: &G,
    report: &mut dyn FnMut(Update),
) -> Result<Tally>
where
    G: Fn(String) -> F,
    F: Future<Output = Result<Bytes>>,
{
    fetch_validated(
        Subscription {
            changed: &Cell::new(false),
            sources,
            default,
            kind: ListKind::Filter,
            dir,
            info,
            only: None,
            deadline: Instant::now() + REFRESH_TIMEOUT,
        },
        &|url, _, _| {
            let future = get(url);
            async move { Ok(Download::Body(http::Body::new(future.await?, None))) }
        },
        report,
    )
    .await
}

#[derive(Clone, Copy)]
struct Subscription<'a> {
    changed: &'a Cell<bool>,
    sources: &'a Path,
    default: &'a str,
    kind: ListKind,
    dir: &'a Path,
    info: Option<&'a Path>,
    only: Option<&'a str>,
    deadline: Instant,
}

struct Outcome {
    state: ListState,
    rules: Option<usize>,
    error: Option<String>,
}

enum ListDownload {
    Body(Bytes, Box<Info>),
    Unchanged,
}

impl ListDownload {
    fn filter(
        url: &str,
        text: String,
        validator: Option<Validator>,
        includes: Vec<Included>,
    ) -> Self {
        // Counting a large list must not stall edits under the sources lock.
        let info = Info {
            url: url.to_owned(),
            title: sources::title(&text),
            rules: Some(ListKind::Filter.count(&text)),
            rules_format: sources::RULE_COUNT_FORMAT,
            validator,
            includes: Some(includes),
            ..Info::default()
        };
        Self::Body(text.into(), Box::new(info))
    }
}

async fn request<G, F>(
    get: &G,
    url: &str,
    saved: Option<&Validator>,
    redirects: Redirects,
) -> Result<Download>
where
    G: Fn(String, Option<Validator>, Redirects) -> F,
    F: Future<Output = Result<Download>>,
{
    let reply =
        match tokio::time::timeout(TIMEOUT, get(url.to_owned(), saved.cloned(), redirects)).await {
            Ok(result) => result?,
            Err(_) => bail!(Failure::Timeout),
        };
    ensure!(
        !matches!(reply, Download::Unchanged) || saved.is_some(),
        Failure::Content
    );
    Ok(reply)
}

enum Commit {
    Finished(Outcome),
    RetryWithoutValidator,
}

async fn fetch_validated<G, F>(
    lists: Subscription<'_>,
    get: &G,
    report: &mut dyn FnMut(Update),
) -> Result<Tally>
where
    G: Fn(String, Option<Validator>, Redirects) -> F,
    F: Future<Output = Result<Download>>,
{
    let urls: Vec<String> = {
        let _lock = files::lock(lists.sources)?;
        let configured = lists.kind.start_sources(lists.sources, lists.default)?;
        let mut enabled = subscribed(&configured).filter(|url| !crate::list_url::is_local(url));
        match lists.only {
            Some(target) if crate::list_url::is_local(target) => Vec::new(),
            Some(target) => (enabled.any(|url| url == target)
                || lists.parked_previous(target, &configured).is_some())
            .then(|| target.to_owned())
            .into_iter()
            .collect(),
            None => enabled.map(str::to_owned).collect(),
        }
    };
    std::fs::create_dir_all(lists.dir)?;

    type FetchFuture<'a> = Pin<Box<dyn Future<Output = Result<Outcome>> + 'a>>;
    report(Update::Start { lists: urls.len() });
    let mut tally = Tally::default();
    let mut pending = urls.iter();
    let mut active: Vec<(&str, FetchFuture<'_>)> = Vec::with_capacity(MAX_CONCURRENT_FETCHES);

    loop {
        while active.len() < MAX_CONCURRENT_FETCHES
            && let Some(url) = pending.next()
        {
            report(Update::List {
                url: url.clone(),
                state: ListState::Fetching,
                rules: None,
                error: None,
            });
            active.push((url.as_str(), Box::pin(lists.fetch_one(url, get))));
        }
        if active.is_empty() {
            break;
        }
        let (index, result) = poll_fn(|cx| {
            for (index, (_, fut)) in active.iter_mut().enumerate() {
                if let Poll::Ready(result) = fut.as_mut().poll(cx) {
                    return Poll::Ready((index, result));
                }
            }
            Poll::Pending
        })
        .await;
        let (url, _) = active.remove(index);
        let Outcome {
            state,
            rules,
            error,
        } = result?;
        match state {
            ListState::Updated => tally.updated += 1,
            ListState::Unchanged => tally.unchanged += 1,
            ListState::Failed => tally.failed += 1,
            ListState::Fetching => unreachable!("a fetch has finished"),
        }
        // A reader can be slow. It never holds the data lock.
        report(Update::List {
            url: url.to_owned(),
            state,
            rules,
            error,
        });
    }
    if lists.only.is_none() {
        tally.removed = lists.cleanup()?;
    }
    Ok(tally)
}

impl Subscription<'_> {
    fn parked_previous(self, url: &str, configured: &str) -> Option<PathBuf> {
        match self.kind {
            ListKind::Filter => sources::parked_previous_copy(self.dir, url, configured),
            ListKind::HttpsExclusion => None,
        }
    }

    async fn fetch_one<G, F>(self, url: &str, get: &G) -> Result<Outcome>
    where
        G: Fn(String, Option<Validator>, Redirects) -> F,
        F: Future<Output = Result<Download>>,
    {
        let file = self.dir.join(file_name(url));
        let saved = self
            .info
            .and_then(|dir| sources::info(dir, url))
            .filter(|i| {
                i.validator
                    .as_ref()
                    .is_none_or(|v| Some(v.file) == file_stamp(&file))
            })
            .filter(|i| match self.kind {
                // A copy from before include expansion needs a fresh body
                // even when its publisher could answer with a 304.
                ListKind::Filter => i
                    .includes
                    .as_ref()
                    .is_some_and(|i| i.len() <= crate::limits::MAX_INCLUDES),
                ListKind::HttpsExclusion => true,
            });
        let mut condition = saved.as_ref();
        loop {
            let fetched =
                tokio::time::timeout_at(self.deadline, self.download_any(url, condition, get))
                    .await
                    .unwrap_or_else(|_| Err(Failure::Timeout.into()))
                    .map_err(|e| reason(&e));
            match self.commit(url, &file, condition, fetched)? {
                Commit::Finished(outcome) => return Ok(outcome),
                Commit::RetryWithoutValidator => condition = None,
            }
        }
    }

    async fn download_any<G, F>(
        self,
        url: &str,
        saved: Option<&Info>,
        get: &G,
    ) -> Result<ListDownload>
    where
        G: Fn(String, Option<Validator>, Redirects) -> F,
        F: Future<Output = Result<Download>>,
    {
        ensure!(Instant::now() < self.deadline, Failure::Timeout);
        let first = self.download(url, url, saved, get).await;
        let Err(error) = &first else { return first };
        let mirrors = crate::catalog::mirrors(url);
        if mirrors.is_empty() && failure(error).is_some_and(Failure::may_pass) {
            tokio::time::sleep(RETRY_DELAY).await;
            return self.download(url, url, saved, get).await;
        }
        for mirror in mirrors {
            let other = self.download(url, mirror, saved, get).await;
            if other.is_ok() {
                return other;
            }
        }
        first
    }

    async fn download<G, F>(
        self,
        url: &str,
        address: &str,
        saved: Option<&Info>,
        get: &G,
    ) -> Result<ListDownload>
    where
        G: Fn(String, Option<Validator>, Redirects) -> F,
        F: Future<Output = Result<Download>>,
    {
        if matches!(self.kind, ListKind::Filter) {
            return includes::download(url, address, saved, get, self.dir).await;
        }
        let bundled = subscribed(self.default).any(|source| source == url);
        let validator = saved.and_then(|info| info.validator.as_ref());
        Ok(
            match request(get, address, validator, Redirects::of(url, address)).await? {
                Download::Body(body) => {
                    let bytes = files::read_file_bytes(body.file, MAX_SIZE)?;
                    ensure!(self.kind.accepts(&bytes, bundled), Failure::Content);
                    ListDownload::Body(
                        bytes.into(),
                        Box::new(Info {
                            url: url.to_owned(),
                            validator: body.validator,
                            ..Info::default()
                        }),
                    )
                }
                Download::Unchanged => ListDownload::Unchanged,
            },
        )
    }

    fn commit(
        self,
        url: &str,
        file: &Path,
        condition: Option<&Info>,
        fetched: Result<ListDownload, Reason>,
    ) -> Result<Commit> {
        let _lock = files::lock(self.sources)?;
        let configured = self.kind.sources(self.sources, self.default)?;
        let enabled = subscribed(&configured).any(|source| source == url);
        let parked_previous = (!enabled)
            .then(|| self.parked_previous(url, &configured))
            .flatten();
        if !enabled && parked_previous.is_none() {
            return Ok(Commit::Finished(Outcome {
                state: ListState::Unchanged,
                rules: None,
                error: None,
            }));
        }
        // An explicitly refreshed or in-flight moved list can replace its
        // parked fallback without contributing any active rules.
        let parked_file;
        let file = if enabled {
            file
        } else {
            parked_file = file.with_extension("disabled");
            &parked_file
        };
        let fetched = fetched.and_then(|download| {
            self.prepare_download(url, file, parked_previous.as_deref(), download)
                .map_err(|error| reason(&error))
        });
        let previous = || {
            self.info
                .and_then(|dir| sources::info(dir, url))
                .unwrap_or_else(|| Info {
                    url: url.to_owned(),
                    ..Info::default()
                })
        };
        let failed = |why: Reason| {
            let mut known = previous();
            known.error = Some(why.text);
            known.failure = why.failure;
            (ListState::Failed, known)
        };
        let (state, known) = match fetched {
            Ok(ListDownload::Body(body, info)) => {
                commit_body(file, body, *info).unwrap_or_else(|e| failed(reason(&e)))
            }
            Ok(ListDownload::Unchanged) => {
                let mut known = previous();
                // A concurrent edit or replacement invalidates the response.
                // Retry once without a validator, outside the lock.
                if known.includes.as_ref() != condition.and_then(|i| i.includes.as_ref())
                    || known.validator.as_ref() != condition.and_then(|i| i.validator.as_ref())
                    || known
                        .validator
                        .as_ref()
                        .is_none_or(|v| Some(v.file) != file_stamp(file))
                {
                    return Ok(Commit::RetryWithoutValidator);
                }
                known.error = None;
                known.failure = None;
                known.updated = Some(crate::clock::now());
                if matches!(self.kind, ListKind::Filter) {
                    known.refresh_rule_count(file);
                }
                (ListState::Unchanged, known)
            }
            Err(why) => failed(why),
        };
        // From here on a metadata error cannot undo the renamed file.
        if state == ListState::Updated && enabled {
            self.changed.set(true);
        }
        self.persist_outcome(url, state, known)
    }

    fn persist_outcome(self, url: &str, state: ListState, known: Info) -> Result<Commit> {
        if state != ListState::Failed && matches!(self.kind, ListKind::Filter) {
            sources::prune_previous_copy(self.dir, self.info, url)?;
        }
        if let Some(dir) = self.info {
            sources::write_info(dir, &known)?;
        }
        Ok(Commit::Finished(Outcome {
            state,
            rules: if state == ListState::Failed {
                None
            } else {
                known.rules
            },
            error: known.error,
        }))
    }

    fn prepare_download(
        self,
        url: &str,
        file: &Path,
        parked_previous: Option<&Path>,
        download: ListDownload,
    ) -> Result<ListDownload> {
        let ListDownload::Body(body, mut info) = download else {
            return Ok(download);
        };
        let body = if let Some(previous) = parked_previous {
            sources::check_parked_replacement(self.dir, previous, file, body.len())?;
            body
        } else {
            self.prepare_body(url, file, body)?
        };
        if matches!(self.kind, ListKind::HttpsExclusion) {
            let text = std::str::from_utf8(&body)?;
            info.rules = Some(self.kind.count(text));
            info.rules_format = sources::RULE_COUNT_FORMAT;
            info.title = sources::title(text);
        }
        Ok(ListDownload::Body(body, info))
    }

    fn prepare_body(self, url: &str, file: &Path, body: Bytes) -> Result<Bytes> {
        if matches!(self.kind, ListKind::Filter) {
            let base = self.sources.parent().unwrap_or_else(|| Path::new("."));
            let (address, active) = sources::active_copy(self.dir, url);
            let replacing = if address == url { file } else { &active };
            check_growth(
                &[self.dir, &Paths::new(base).rules()],
                &[replacing],
                body.len(),
            )?;
        }
        self.kind.retain_previous(file, body)
    }

    fn cleanup(self) -> Result<usize> {
        let lock = files::lock(self.sources)?;
        let configured = self.kind.sources(self.sources, self.default)?;
        let result = prune_unsubscribed(&configured, self.dir, self.info, &lock);
        // Pruning may fail after removing only some of the copies.
        if !matches!(result, Ok(0)) {
            self.changed.set(true);
        }
        result
    }
}

fn commit_body(file: &Path, body: Bytes, mut info: Info) -> Result<(ListState, Info)> {
    let state = if identical(file, &body)? {
        ListState::Unchanged
    } else {
        let stage = file.with_extension("new");
        let options = &mut std::fs::OpenOptions::new();
        options.create(true).write(true).truncate(true);
        if let Err(error) = files::replace_synced(file, &stage, options, |f| f.write_all(&body)) {
            if let Err(cleanup) = files::remove_if_present(&stage) {
                return Err(
                    anyhow::Error::new(error).context(format!("stage cleanup failed: {cleanup}"))
                );
            }
            return Err(error.into());
        }
        ListState::Updated
    };
    info.updated = Some(crate::clock::now());
    info.validator = info.validator.and_then(|mut validator| {
        validator.file = file_stamp(file)?;
        Some(validator)
    });
    Ok((state, info))
}

/// A full response to an unconditional request can still be identical.
fn identical(path: &Path, body: &[u8]) -> std::io::Result<bool> {
    let mut old = match std::fs::File::open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    if old.metadata()?.len() != body.len() as u64 {
        return Ok(false);
    }
    let mut buffer = [0u8; 8192];
    for chunk in body.chunks(buffer.len()) {
        let read = &mut buffer[..chunk.len()];
        old.read_exact(read)?;
        if read != chunk {
            return Ok(false);
        }
    }
    Ok(true)
}

fn file_stamp(file: &Path) -> Option<[u64; 5]> {
    use std::os::unix::fs::MetadataExt as _;
    let m = file.metadata().ok()?;
    (m.is_file() && m.len() <= crate::list_files::input_limit(file) as u64).then(|| {
        [
            m.dev(),
            m.ino(),
            m.len(),
            m.ctime() as u64,
            m.ctime_nsec() as u64,
        ]
    })
}

#[cfg(test)]
mod tests;
