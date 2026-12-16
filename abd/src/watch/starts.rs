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

//! Multi-root cgroup watcher that turns kernel `mkdir` notifications into
//! process start hints, session-end hints, and overflow invalidations.

#![allow(unsafe_code, reason = "inotify watch management")]

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};

use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

use super::{events, read_inotify};

/// A process-start hint observed in an Android cgroup tree.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct StartEvent {
    pub uid: u32,
    /// Present when a `pid_<pid>` directory was created under a watched `uid_<uid>`
    /// directory; `None` when a `uid_<uid>` directory itself appeared.
    pub pid: Option<i32>,
}

/// Output of [`Starts::next_event`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WatchEvent {
    Started(StartEvent),
    /// A newly-wanted UID already had a `uid_<uid>` directory when its watch
    /// was attached; caller should run a conservative discovery pass.
    Existing(u32),
    /// A watched `uid_<uid>` directory was removed (`IN_IGNORED`), indicating
    /// the app's processes exited in that cgroup tree.
    UidGone(u32),
    /// The inotify queue overflowed or a watched root changed; watches have
    /// been rebuilt on a fresh inotify descriptor and caches must be invalidated.
    Overflow,
    /// Watcher health changed (for example, attaching a newly-created sub-root
    /// failed) without another event in the same batch.
    HealthChanged(bool),
}

const ROOT_MASK: u32 =
    libc::IN_CREATE | libc::IN_ONLYDIR | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;
const APP_MASK: u32 = libc::IN_CREATE | libc::IN_ONLYDIR;

#[derive(Clone, Copy, Debug)]
struct AppWatch {
    uid: u32,
    notified_existing: bool,
}

/// Watches every existing cgroup root in `configured_roots` for filtered apps.
pub struct Starts {
    fd: AsyncFd<OwnedFd>,
    configured_roots: Vec<PathBuf>,
    root_watches: HashMap<i32, Vec<PathBuf>>,
    app_watches: HashMap<i32, AppWatch>,
    wanted: BTreeSet<u32>,
    degraded: bool,
    pending: VecDeque<WatchEvent>,
}

impl Starts {
    /// Watches all currently existing roots in `configured_roots`.
    /// Fails only when no root can be watched at all.
    pub fn watch(configured_roots: Vec<PathBuf>) -> io::Result<Self> {
        let fd = open_inotify()?;
        let mut this = Self {
            fd,
            configured_roots,
            root_watches: HashMap::new(),
            app_watches: HashMap::new(),
            wanted: BTreeSet::new(),
            degraded: false,
            pending: VecDeque::new(),
        };
        let mut last_err = None;
        for root in this.configured_roots.clone() {
            if let Err(err) = this.attach_root(&root) {
                if !is_missing(&err) {
                    this.degraded = true;
                }
                last_err = Some(err);
            }
        }
        if this.root_watches.is_empty() {
            return Err(last_err.unwrap_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "no cgroup roots available")
            }));
        }
        Ok(this)
    }

    /// Whether every existing root and wanted UID directory is watched without errors.
    pub fn is_healthy(&self) -> bool {
        !self.root_watches.is_empty() && !self.degraded
    }

    /// Updates watched UIDs. Returns `Existing(uid)` events (queued in `pending`)
    /// for newly-added UIDs that already have a `uid_<uid>` directory on disk.
    pub fn set(&mut self, uids: &BTreeSet<u32>) {
        self.degraded = false;
        self.refresh_missing_roots();
        let fd = self.fd.get_ref();
        let root_watches = &self.root_watches;
        self.app_watches.retain(|wd, watch| {
            let keep = uids.contains(&watch.uid);
            if !keep && !root_watches.contains_key(wd) {
                // SAFETY: releases an app watch on the descriptor owned here.
                unsafe { libc::inotify_rm_watch(fd.as_raw_fd(), *wd as _) };
            }
            keep
        });
        let newly_added: Vec<u32> = uids.difference(&self.wanted).copied().collect();
        self.wanted.clone_from(uids);
        for &uid in uids {
            let is_new = newly_added.contains(&uid);
            let existed = self.watch_uid_across_roots(uid, is_new);
            if existed && is_new {
                self.pending.push_back(WatchEvent::Existing(uid));
            }
        }
    }

    /// Waits for the next start hint, session-end hint, or overflow invalidation.
    pub async fn next_event(&mut self) -> io::Result<WatchEvent> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Ok(event);
            }
            if self.root_watches.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "all cgroup root watches were lost",
                ));
            }
            let mut buf = [0u8; 4096];
            let n = read_inotify(&self.fd, &mut buf).await?;
            self.handle_buffer(&buf[..n])?;
        }
    }

    fn handle_buffer(&mut self, buf: &[u8]) -> io::Result<()> {
        let was_healthy = self.is_healthy();
        let mut saw_overflow = false;
        let mut starts = BTreeSet::new();
        let mut gone = BTreeSet::new();
        for (wd, mask, name) in events(buf) {
            if wd == -1 || mask & libc::IN_Q_OVERFLOW != 0 {
                saw_overflow = true;
                continue;
            }
            if mask & (libc::IN_IGNORED | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF) != 0 {
                if self.handle_watch_removed(wd, mask, &mut gone) {
                    saw_overflow = true;
                }
                continue;
            }
            let name = std::str::from_utf8(name).unwrap_or_default();
            if let Some(roots) = self.root_watches.get(&wd).cloned() {
                if self.handle_root_event(&roots, name, &mut starts) {
                    saw_overflow = true;
                }
            } else if let Some(&watch) = self.app_watches.get(&wd)
                && let Some(pid) = name
                    .strip_prefix("pid_")
                    .and_then(|p| p.parse::<i32>().ok())
                    .filter(|&pid| pid > 0)
            {
                starts.insert(StartEvent {
                    uid: watch.uid,
                    pid: Some(pid),
                });
            }
        }
        if saw_overflow {
            self.rebuild_fresh()?;
            self.pending.push_back(WatchEvent::Overflow);
        }
        let now_healthy = self.is_healthy();
        if now_healthy != was_healthy && !saw_overflow {
            self.pending
                .push_back(WatchEvent::HealthChanged(now_healthy));
        }
        for uid in gone {
            self.pending.push_back(WatchEvent::UidGone(uid));
        }
        for event in starts {
            self.pending.push_back(WatchEvent::Started(event));
        }
        Ok(())
    }

    fn handle_watch_removed(&mut self, wd: i32, mask: u32, gone: &mut BTreeSet<u32>) -> bool {
        if let Some(watch) = self.app_watches.remove(&wd) {
            if self.wanted.contains(&watch.uid) {
                gone.insert(watch.uid);
            }
            return false;
        }
        let Some(dirs) = self.root_watches.remove(&wd) else {
            return false;
        };
        if mask & libc::IN_IGNORED == 0 {
            // SAFETY: removes the replaced root watch on the descriptor owned here.
            unsafe { libc::inotify_rm_watch(self.fd.get_ref().as_raw_fd(), wd as _) };
        }
        for dir in dirs {
            if let Err(err) = self.attach_root(&dir)
                && !is_missing(&err)
            {
                self.degraded = true;
            }
        }
        true
    }

    fn handle_root_event(
        &mut self,
        roots: &[PathBuf],
        name: &str,
        starts: &mut BTreeSet<StartEvent>,
    ) -> bool {
        let mut root_added = false;
        for root in roots {
            let child = root.join(name);
            if self.configured_roots.iter().any(|cfg| cfg == &child) {
                match self.attach_root(&child) {
                    Ok(()) => {
                        root_added = true;
                        for &uid in &self.wanted.clone() {
                            let _ = self.watch_uid_in_root(&child, uid, false);
                        }
                    }
                    Err(err) if !is_missing(&err) => {
                        self.degraded = true;
                    }
                    Err(_) => {}
                }
            }
        }
        if let Some(uid) = name
            .strip_prefix("uid_")
            .and_then(|u| u.parse().ok())
            .filter(|uid| self.wanted.contains(uid))
        {
            let mut any_attached = false;
            let mut any_already = false;
            for root in roots {
                match self.watch_uid_in_root(root, uid, false) {
                    WatchAttach::Attached => any_attached = true,
                    WatchAttach::AlreadyNotified => any_already = true,
                    WatchAttach::MissingOrFailed => {}
                }
            }
            if any_attached || !any_already {
                starts.insert(StartEvent { uid, pid: None });
            }
        }
        root_added
    }

    /// Rebuilds all watches on a brand-new inotify descriptor so no stale watch
    /// descriptors survive an overflow or root replacement.
    fn rebuild_fresh(&mut self) -> io::Result<()> {
        let mut fresh = Self::watch(self.configured_roots.clone())?;
        fresh.wanted.clone_from(&self.wanted);
        for &uid in &self.wanted {
            let _ = fresh.watch_uid_across_roots(uid, false);
        }
        self.fd = fresh.fd;
        self.root_watches = fresh.root_watches;
        self.app_watches = fresh.app_watches;
        self.degraded = fresh.degraded;
        Ok(())
    }

    fn refresh_missing_roots(&mut self) {
        let configured = self.configured_roots.clone();
        for root in configured {
            if !self
                .root_watches
                .values()
                .any(|paths| paths.iter().any(|p| p == &root))
                && let Err(err) = self.attach_root(&root)
                && !is_missing(&err)
            {
                self.degraded = true;
            }
        }
    }

    fn attach_root(&mut self, root: &Path) -> io::Result<()> {
        let wd = add_watch(self.fd.get_ref(), root, ROOT_MASK)?;
        let entry = self.root_watches.entry(wd).or_default();
        if !entry.iter().any(|p| p == root) {
            entry.push(root.to_owned());
        }
        Ok(())
    }

    fn watch_uid_across_roots(&mut self, uid: u32, mark_existing: bool) -> bool {
        let roots: Vec<PathBuf> = self
            .root_watches
            .values()
            .flat_map(|paths| paths.iter().cloned())
            .collect();
        let mut existed = false;
        for root in roots {
            if matches!(
                self.watch_uid_in_root(&root, uid, mark_existing),
                WatchAttach::Attached | WatchAttach::AlreadyNotified
            ) {
                existed = true;
            }
        }
        existed
    }

    fn watch_uid_in_root(&mut self, root: &Path, uid: u32, mark_existing: bool) -> WatchAttach {
        let dir = root.join(format!("uid_{uid}"));
        match add_watch(self.fd.get_ref(), &dir, APP_MASK) {
            Ok(wd) => {
                if let Some(existing) = self.app_watches.get_mut(&wd)
                    && existing.uid == uid
                {
                    if mark_existing {
                        existing.notified_existing = true;
                    }
                    if existing.notified_existing {
                        return WatchAttach::AlreadyNotified;
                    }
                    return WatchAttach::Attached;
                }
                self.app_watches.insert(
                    wd,
                    AppWatch {
                        uid,
                        notified_existing: mark_existing,
                    },
                );
                WatchAttach::Attached
            }
            Err(err) if is_missing(&err) => WatchAttach::MissingOrFailed,
            Err(_) => {
                self.degraded = true;
                WatchAttach::MissingOrFailed
            }
        }
    }
}

enum WatchAttach {
    Attached,
    AlreadyNotified,
    MissingOrFailed,
}

fn open_inotify() -> io::Result<AsyncFd<OwnedFd>> {
    // SAFETY: `inotify_init1` takes only flags; the result is checked.
    let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: newly created descriptor owned exclusively here.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: descriptor stays owned by `AsyncFd` for its entire registration.
    Ok(unsafe { AsyncFd::register_with_interest(fd, Interest::READABLE) }?)
}

fn is_missing(err: &io::Error) -> bool {
    matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR))
}

fn add_watch(fd: &OwnedFd, dir: &Path, mask: u32) -> io::Result<i32> {
    let path = CString::new(dir.as_os_str().as_encoded_bytes())?;
    // SAFETY: `path` is NUL-terminated and outlives the syscall; `fd` is owned here.
    let wd = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), mask) };
    if wd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(wd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn watches_multiple_roots_and_reports_pid_and_existing_hints() {
        let tmp = tempfile::tempdir().unwrap();
        let root1 = tmp.path().join("cg");
        let root2 = root1.join("apps");
        std::fs::create_dir_all(&root1).unwrap();
        std::fs::create_dir_all(&root2).unwrap();
        std::fs::create_dir(root1.join("uid_1000")).unwrap();
        std::fs::create_dir(root2.join("uid_10001")).unwrap();

        let mut starts = Starts::watch(vec![root1.clone(), root2.clone()]).unwrap();
        assert!(starts.is_healthy());
        starts.set(&BTreeSet::from([10001, 10002]));
        // Newly-wanted 10001 already has a uid dir -> emits Existing(10001).
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Existing(10001)
        );

        std::fs::create_dir(root2.join("uid_10009")).unwrap();
        std::fs::create_dir(root2.join("uid_10009/pid_5")).unwrap();
        std::fs::create_dir(root2.join("uid_10001/pid_42")).unwrap();
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Started(StartEvent {
                uid: 10001,
                pid: Some(42)
            })
        );

        std::fs::create_dir(root2.join("uid_10002")).unwrap();
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Started(StartEvent {
                uid: 10002,
                pid: None
            })
        );
        std::fs::create_dir(root2.join("uid_10002/pid_77")).unwrap();
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Started(StartEvent {
                uid: 10002,
                pid: Some(77)
            })
        );
    }

    #[tokio::test]
    async fn attaches_to_a_configured_child_root_that_appears_after_startup() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cg");
        let apps = root.join("apps");
        std::fs::create_dir_all(&root).unwrap();

        let mut starts = Starts::watch(vec![root.clone(), apps.clone()]).unwrap();
        starts.set(&BTreeSet::from([10001]));

        std::fs::create_dir(&apps).unwrap();
        assert_eq!(starts.next_event().await.unwrap(), WatchEvent::Overflow);

        std::fs::create_dir(apps.join("uid_10001")).unwrap();
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Started(StartEvent {
                uid: 10001,
                pid: None
            })
        );
        std::fs::create_dir(apps.join("uid_10001/pid_99")).unwrap();
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Started(StartEvent {
                uid: 10001,
                pid: Some(99)
            })
        );
    }

    #[tokio::test]
    async fn reports_uid_gone_and_forgets_watch_when_uid_directory_is_removed() {
        let tree = tempfile::tempdir().unwrap();
        let app = tree.path().join("uid_10001");
        std::fs::create_dir(&app).unwrap();
        let mut starts = Starts::watch(vec![tree.path().to_owned()]).unwrap();
        starts.set(&BTreeSet::from([10001]));
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Existing(10001)
        );

        std::fs::remove_dir(&app).unwrap();
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::UidGone(10001)
        );
        assert!(starts.app_watches.is_empty());

        std::fs::create_dir(&app).unwrap();
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Started(StartEvent {
                uid: 10001,
                pid: None
            })
        );
        assert_eq!(starts.app_watches.len(), 1);
    }

    #[tokio::test]
    async fn overflow_rebuilds_fresh_watches_and_delivers_subsequent_starts() {
        let tree = tempfile::tempdir().unwrap();
        std::fs::create_dir(tree.path().join("uid_10001")).unwrap();
        let mut starts = Starts::watch(vec![tree.path().to_owned()]).unwrap();
        starts.set(&BTreeSet::from([10001]));
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Existing(10001)
        );

        // Hold a duplicate of the original fd so the rebuilt fd cannot reuse the same number.
        let kept_old = starts.fd.get_ref().try_clone().unwrap();
        let old_fd = starts.fd.get_ref().as_raw_fd();
        let mut raw = [0u8; 16];
        raw[0..4].copy_from_slice(&(-1i32).to_ne_bytes());
        raw[4..8].copy_from_slice(&libc::IN_Q_OVERFLOW.to_ne_bytes());
        starts.handle_buffer(&raw).unwrap();
        assert_eq!(starts.next_event().await.unwrap(), WatchEvent::Overflow);
        assert_ne!(starts.fd.get_ref().as_raw_fd(), old_fd);
        drop(kept_old);
        assert_eq!(starts.app_watches.len(), 1);
        std::fs::create_dir(tree.path().join("uid_10001/pid_55")).unwrap();
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Started(StartEvent {
                uid: 10001,
                pid: Some(55)
            })
        );
    }

    #[tokio::test]
    async fn late_subroot_attach_error_emits_health_changed() {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

        // SAFETY: `geteuid` has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let tree = tempfile::tempdir().unwrap();
        let subroot = tree.path().join("apps");
        let mut starts = Starts::watch(vec![tree.path().to_owned(), subroot.clone()]).unwrap();
        assert!(starts.is_healthy());

        std::fs::DirBuilder::new()
            .mode(0o000)
            .create(&subroot)
            .unwrap();
        let event = starts.next_event().await.unwrap();
        let _ = std::fs::set_permissions(&subroot, std::fs::Permissions::from_mode(0o700));
        assert_eq!(event, WatchEvent::HealthChanged(false));
        assert!(!starts.is_healthy());
    }

    #[tokio::test]
    async fn backlogged_create_for_already_existing_uid_does_not_emit_started() {
        let tree = tempfile::tempdir().unwrap();
        let mut starts = Starts::watch(vec![tree.path().to_owned()]).unwrap();
        // Create uid_10001 while unselected so IN_CREATE sits in the inotify backlog.
        let app = tree.path().join("uid_10001");
        std::fs::create_dir(&app).unwrap();
        // Selecting uid_10001 attaches the directory watch and queues Existing(10001).
        starts.set(&BTreeSet::from([10001]));
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Existing(10001)
        );
        // Create pid_42 so next_event returns promptly after draining the backlogged IN_CREATE.
        std::fs::create_dir(app.join("pid_42")).unwrap();
        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Started(StartEvent {
                uid: 10001,
                pid: Some(42)
            })
        );
    }

    #[tokio::test]
    async fn republishing_set_before_create_event_does_not_swallow_cold_start() {
        let tree = tempfile::tempdir().unwrap();
        let mut starts = Starts::watch(vec![tree.path().to_owned()]).unwrap();
        let wanted = BTreeSet::from([10001]);
        starts.set(&wanted);

        // App starts while IN_CREATE is still unread, then a config republish
        // calls set() again and pre-attaches the directory watch without Existing.
        let app = tree.path().join("uid_10001");
        std::fs::create_dir(&app).unwrap();
        std::fs::create_dir(app.join("pid_42")).unwrap();
        starts.set(&wanted);

        assert_eq!(
            starts.next_event().await.unwrap(),
            WatchEvent::Started(StartEvent {
                uid: 10001,
                pid: None
            })
        );
    }
}
