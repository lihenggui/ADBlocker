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

//! Render list update progress for the daemon and the VPN command stream.

use std::io::{self, Write as _};
use std::sync::Arc;

use anyhow::{Context as _, Result};

use crate::paths::Paths;
use crate::protocol_types::{ListState, Update};
use crate::update::{self, ListKind, Transport};

pub struct Options {
    pub(super) json: bool,
    pub(super) list: Option<String>,
    pub transport: Transport,
}

/// Fetches the filter lists and the lists of hosts never decrypted, each
/// from the addresses in its sources file. A list that cannot be fetched
/// keeps its previous copy. Calls `reload` if any lists changed.
///
/// With `json`, what becomes of each filter list is printed as it happens,
/// an event a line (`Update`); the lists of hosts never
/// decrypted are told of on standard error, as text. If progress cannot be
/// delivered, the update still finishes and reloads before reporting the error.
pub async fn run(
    paths: &Paths,
    roots: Arc<rustls::RootCertStore>,
    options: Options,
    reload: impl FnOnce(),
) -> Result<()> {
    run_cancellable(paths, roots, options, reload, std::future::pending()).await
}

/// Same as [`run`], ending pending downloads once `cancelled` resolves.
pub async fn run_cancellable(
    paths: &Paths,
    roots: Arc<rustls::RootCertStore>,
    options: Options,
    reload: impl FnOnce(),
    cancelled: impl Future<Output = ()>,
) -> Result<()> {
    run_reporting(
        paths,
        roots,
        options,
        reload,
        |said| {
            let mut out = io::stdout().lock();
            writeln!(out, "{said}")?;
            out.flush()
        },
        cancelled,
    )
    .await
}

async fn run_reporting(
    paths: &Paths,
    roots: Arc<rustls::RootCertStore>,
    options: Options,
    reload: impl FnOnce(),
    mut print: impl FnMut(&str) -> io::Result<()>,
    cancelled: impl Future<Output = ()>,
) -> Result<()> {
    // Output is independent of list publication. Keep the first error and
    // leave the rest of the update free of writes to the failed stream.
    let mut delivery = Ok(());
    let mut line = |said: &str| {
        if delivery.is_ok() {
            delivery = print(said);
        }
    };
    run_to(paths, roots, options, &mut line, reload, cancelled).await?;
    delivery.context("writing update progress")
}

/// Cancellation stops pending downloads. Any completed file changes still
/// need to reach the running engine, even if a later operation failed.
pub async fn run_to(
    paths: &Paths,
    roots: Arc<rustls::RootCertStore>,
    options: Options,
    line: &mut dyn FnMut(&str),
    reload: impl FnOnce(),
    cancelled: impl Future<Output = ()>,
) -> Result<()> {
    let Options {
        json,
        list,
        transport,
    } = options;
    let mut report = |kind, event| {
        if json && matches!(kind, ListKind::Filter) {
            if let Ok(said) = serde_json::to_string(&event) {
                line(&said);
            }
        } else if let Some(said) = said(&event) {
            if json {
                eprintln!("{said}");
            } else {
                line(&said);
            }
        }
    };
    let changed = std::cell::Cell::new(false);
    let result = tokio::select! {
        result = update::refresh(paths, roots, transport, list.as_deref(), &changed, &mut report) => Some(result),
        () = cancelled => None,
    };
    if changed.get() {
        reload();
    }
    let Some(result) = result else { return Ok(()) };
    let (filters, exclusions) = result?;
    if json {
        let ready = crate::exclusions::Exclusions::load(&paths.exclusions()).ready();
        report(ListKind::Filter, filters.done(ready, exclusions.failed));
    }
    Ok(())
}

/// An event as `abd update` without `--json` says it.
fn said(event: &Update) -> Option<String> {
    match event {
        Update::List {
            url,
            state,
            rules,
            error,
        } => match state {
            ListState::Fetching => None,
            ListState::Updated => Some(format!("fetched {url} ({} rules)", rules.unwrap_or(0))),
            ListState::Unchanged => Some(format!("unchanged {url}")),
            ListState::Failed => Some(format!("skipped {url}: {}", error.as_deref().unwrap_or(""))),
        },
        Update::Start { .. } | Update::Done { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn losing_the_progress_stream_fails_the_command_after_changes_are_reloaded() {
        for (fail_at, kind) in [
            ("start", io::ErrorKind::BrokenPipe),
            ("done", io::ErrorKind::WriteZero),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let paths = Paths::new(dir.path());
            let no_lists = crate::sources::tests::defaults_off(&[]);
            std::fs::write(paths.sources(), no_lists).unwrap();
            std::fs::write(paths.exclusion_sources(), "").unwrap();
            std::fs::create_dir_all(paths.lists()).unwrap();
            let stale = paths
                .lists()
                .join(update::file_name("https://first.example/list.txt"));
            std::fs::write(&stale, "||old.example^\n").unwrap();
            let mut written = Vec::new();
            let mut reloaded = false;

            let error = run_reporting(
                &paths,
                Arc::new(rustls::RootCertStore::empty()),
                Options {
                    json: true,
                    list: None,
                    transport: Transport::Direct,
                },
                || {
                    assert!(!stale.exists());
                    reloaded = true;
                },
                |line| {
                    let event: serde_json::Value = serde_json::from_str(line).unwrap();
                    let event = event["event"].as_str().unwrap();
                    written.push(event.to_owned());
                    if event == fail_at {
                        Err(kind.into())
                    } else {
                        Ok(())
                    }
                },
                std::future::pending(),
            )
            .await
            .unwrap_err();

            assert!(reloaded);
            assert_eq!(error.downcast_ref::<io::Error>().unwrap().kind(), kind);
            assert_eq!(written.first().map(String::as_str), Some("start"));
            assert_eq!(written.last().map(String::as_str), Some(fail_at));
            assert_eq!(written.len(), if fail_at == "start" { 1 } else { 2 });
        }
    }

    #[tokio::test]
    async fn pruning_reloads_even_if_reading_exclusion_sources_fails_and_retry_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        std::fs::write(paths.sources(), crate::sources::tests::defaults_off(&[])).unwrap();
        std::fs::create_dir_all(paths.lists()).unwrap();
        let stale = paths
            .lists()
            .join(update::file_name("https://first.example/list.txt"));
        std::fs::write(&stale, "||old.example^\n").unwrap();
        std::fs::create_dir(paths.exclusion_sources()).unwrap();
        for failed in [true, false] {
            let mut reloaded = 0;
            let result = run_reporting(
                &paths,
                Arc::new(rustls::RootCertStore::empty()),
                Options {
                    json: true,
                    list: None,
                    transport: Transport::Direct,
                },
                || {
                    crate::files::lock(&paths.sources()).unwrap();
                    reloaded += 1;
                },
                |_| Ok(()),
                std::future::pending(),
            )
            .await;
            assert!(!stale.exists());
            assert_eq!(result.is_err(), failed);
            assert_eq!(reloaded, usize::from(failed));
            if failed {
                std::fs::remove_dir(paths.exclusion_sources()).unwrap();
                std::fs::write(paths.exclusion_sources(), "").unwrap();
            }
        }
    }

    #[tokio::test]
    async fn cancelling_during_exclusion_downloads_reloads_only_if_filters_changed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        std::fs::write(paths.sources(), crate::sources::tests::defaults_off(&[])).unwrap();
        std::fs::create_dir_all(paths.lists()).unwrap();
        let stale = paths
            .lists()
            .join(update::file_name("https://first.example/list.txt"));
        for changed in [true, false] {
            if changed {
                std::fs::write(&stale, "||old.example^\n").unwrap();
            }
            // Stall the entire first batch locally before any bundled download starts.
            let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("https://{}/list.txt\n", server.local_addr().unwrap());
            std::fs::write(
                paths.exclusion_sources(),
                url.repeat(update::MAX_CONCURRENT_FETCHES),
            )
            .unwrap();
            let mut reloaded = false;
            let mut cancelled = false;
            let mut ignore = |_: &str| {};
            let run = run_to(
                &paths,
                Arc::new(rustls::RootCertStore::empty()),
                Options {
                    json: true,
                    list: None,
                    transport: Transport::Direct,
                },
                &mut ignore,
                || reloaded = true,
                async {
                    server.accept().await.unwrap();
                    cancelled = true;
                },
            );
            tokio::time::timeout(std::time::Duration::from_secs(5), run)
                .await
                .unwrap()
                .unwrap();
            assert!(cancelled);
            assert!(!stale.exists());
            assert_eq!(reloaded, changed);
        }
    }
}
