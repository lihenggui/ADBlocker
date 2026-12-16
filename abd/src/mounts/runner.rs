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

//! External operations used by the mount coordinator: bounded cgroup/`/proc`
//! scans, single-threaded `abd trust mount|unmount` helpers, and trust-store
//! broadcasts. Abstracted so coordinator concurrency can be tested without root.

use std::collections::BTreeSet;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Semaphore;

use crate::processes::cgroup::{CacheAnchor, Discovery, discover_uid, existing_wanted_uids};
use crate::processes::{PidReadiness, Process, first_namespace, inspect_pid};
use crate::trust::{EXIT_GONE, EXIT_HAD};

/// How long one helper (`abd trust mount|unmount`) or broadcast may run.
pub const MOUNT_TIME: Duration = Duration::from_secs(5);
const SCAN_TIME: Duration = Duration::from_secs(1);
const TRUST_STORE_CHANGED: &str = "android.security.action.TRUST_STORE_CHANGED";

/// Result of running `abd trust mount` for one process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MountOutcome {
    /// Mounted at least one store just now.
    Mounted,
    /// Both stores were already mounted in that namespace.
    Had,
    /// Process exited or its PID was reused before mounting.
    Gone,
    /// Helper exited cleanly with an error before mounting.
    Failed,
    /// Helper timed out or died by signal; mount side effects are unknown.
    Indeterminate,
}

/// Result of running `abd trust unmount` for one process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnmountOutcome {
    Absent,
    Gone,
    StillMounted,
    Failed,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait MountOps: Send + Sync + 'static {
    fn discover(&self, uid: u32, watcher_healthy: bool) -> BoxFuture<'_, Option<Discovery>>;
    fn inspect_pid(&self, pid: i32, uid: u32) -> BoxFuture<'_, Option<PidReadiness>>;
    fn check_anchor(&self, anchor: CacheAnchor) -> BoxFuture<'_, Option<bool>>;
    fn group_members(&self, uid: u32, group: String) -> BoxFuture<'_, Option<Arc<[String]>>>;
    fn mount(&self, process: Process, uid: u32) -> BoxFuture<'_, MountOutcome>;
    fn unmount(&self, process: Process, uid: u32) -> BoxFuture<'_, UnmountOutcome>;
    fn broadcast_package(&self, package: String) -> BoxFuture<'_, ()>;
    fn existing_wanted(&self, wanted: BTreeSet<u32>) -> BoxFuture<'_, Option<BTreeSet<u32>>>;
    fn clock_ticks(&self) -> Option<u64> {
        crate::processes::boottime_ticks()
    }
}

/// Runs a blocking filesystem scan under the shared concurrency and time limit.
/// The permit is moved into `spawn_blocking` so a timed-out scan cannot pile up
/// background threads beyond the bound.
async fn scan<T: Send + 'static>(read: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    static SCANNERS: Semaphore = Semaphore::const_new(2);
    tokio::time::timeout(SCAN_TIME, async {
        let slot = SCANNERS.acquire().await.ok()?;
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            read()
        })
        .await
        .ok()
    })
    .await
    .ok()?
}

/// Production [`MountOps`] backed by real cgroups, `/proc`, and `abd trust`.
pub struct SystemOps {
    program: PathBuf,
    roots: Vec<PathBuf>,
    proc_root: PathBuf,
}

impl SystemOps {
    pub fn new(program: PathBuf, roots: Vec<PathBuf>, proc_root: PathBuf) -> Self {
        Self {
            program,
            roots,
            proc_root,
        }
    }

    async fn run_trust(&self, what: &str, process: Process, uid: u32) -> RunStatus {
        let mut command = tokio::process::Command::new(&self.program);
        command
            .args([
                "trust",
                what,
                &process.pid.to_string(),
                &uid.to_string(),
                &process.start_ticks.to_string(),
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        match tokio::time::timeout(MOUNT_TIME, command.status()).await {
            Ok(Ok(status)) => match status.code() {
                Some(code) => RunStatus::Exited(code),
                None => RunStatus::Signaled,
            },
            Ok(Err(_)) => RunStatus::SpawnFailed,
            Err(_) => RunStatus::TimedOut,
        }
    }
}

enum RunStatus {
    Exited(i32),
    Signaled,
    SpawnFailed,
    TimedOut,
}

impl MountOps for SystemOps {
    fn discover(&self, uid: u32, watcher_healthy: bool) -> BoxFuture<'_, Option<Discovery>> {
        let roots = self.roots.clone();
        let proc_root = self.proc_root.clone();
        Box::pin(scan(move || {
            discover_uid(&roots, &proc_root, uid, watcher_healthy)
        }))
    }

    fn inspect_pid(&self, pid: i32, uid: u32) -> BoxFuture<'_, Option<PidReadiness>> {
        let proc_root = self.proc_root.clone();
        Box::pin(scan(move || {
            let first = first_namespace(&proc_root);
            inspect_pid(&proc_root, pid, uid, first)
        }))
    }

    fn check_anchor(&self, anchor: CacheAnchor) -> BoxFuture<'_, Option<bool>> {
        Box::pin(scan(move || anchor.matches_disk()))
    }

    fn group_members(&self, uid: u32, group: String) -> BoxFuture<'_, Option<Arc<[String]>>> {
        Box::pin(async move {
            let members = scan(move || crate::android::personal_group_members(uid, &group))
                .await?
                .map(Arc::from)?;
            Some(members)
        })
    }

    fn mount(&self, process: Process, uid: u32) -> BoxFuture<'_, MountOutcome> {
        Box::pin(async move {
            match self.run_trust("mount", process, uid).await {
                RunStatus::Exited(0) => MountOutcome::Mounted,
                RunStatus::Exited(EXIT_HAD) => MountOutcome::Had,
                RunStatus::Exited(EXIT_GONE) => MountOutcome::Gone,
                RunStatus::Exited(_) | RunStatus::SpawnFailed => MountOutcome::Failed,
                RunStatus::Signaled | RunStatus::TimedOut => MountOutcome::Indeterminate,
            }
        })
    }

    fn unmount(&self, process: Process, uid: u32) -> BoxFuture<'_, UnmountOutcome> {
        Box::pin(async move {
            match self.run_trust("unmount", process, uid).await {
                RunStatus::Exited(0) => UnmountOutcome::Absent,
                RunStatus::Exited(EXIT_GONE) => UnmountOutcome::Gone,
                RunStatus::Exited(_) => UnmountOutcome::StillMounted,
                RunStatus::Signaled | RunStatus::SpawnFailed | RunStatus::TimedOut => {
                    UnmountOutcome::Failed
                }
            }
        })
    }

    fn broadcast_package(&self, package: String) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let mut command = tokio::process::Command::new("/system/bin/cmd");
            command
                .args([
                    "activity",
                    "broadcast",
                    "--user",
                    "0",
                    "-a",
                    TRUST_STORE_CHANGED,
                    "-p",
                    &package,
                ])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            // Best-effort notification: apps that retain earlier roots are
            // detected as pinned if they still refuse the authority.
            let _ = tokio::time::timeout(MOUNT_TIME, command.status()).await;
        })
    }

    fn existing_wanted(&self, wanted: BTreeSet<u32>) -> BoxFuture<'_, Option<BTreeSet<u32>>> {
        let roots = self.roots.clone();
        Box::pin(scan(move || existing_wanted_uids(&roots, &wanted)))
    }
}
