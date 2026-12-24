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

//! Unified Android cgroup and `/proc` process discovery for personal apps.
//!
//! Both `watch::Starts` and `Mounts` read from the same candidate cgroup roots
//! so split hierarchies (such as Android's `cgroup_v2_sys_app_isolation`,
//! where apps live under `/sys/fs/cgroup/apps` while system services live under
//! `/sys/fs/cgroup/system` or `/sys/fs/cgroup`) are discovered consistently.

use std::collections::BTreeSet;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{Namespace, PidReadiness, Process, first_namespace, inspect_pid, present};

/// Candidate roots where Android keeps `uid_<uid>/pid_<pid>` directories.
pub const GROUPS: [&str; 3] = ["/sys/fs/cgroup", "/sys/fs/cgroup/apps", "/acct"];

/// Metadata fingerprint of a single `uid_<uid>` directory.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirStamp {
    pub dev: u64,
    pub ino: u64,
    pub mtime: i64,
    pub mtime_nsec: i64,
}

/// Composite hot-path validation anchor covering every candidate cgroup root
/// (`Some(stamp)` where `uid_<uid>` existed, `None` where it did not).
///
/// Checking this performs at most one `stat` per configured root (3 on Android)
/// and detects appearance, removal, replacement, or modification in any root.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CacheAnchor {
    entries: Vec<(Arc<Path>, Option<DirStamp>)>,
}

impl CacheAnchor {
    pub fn from_entries(entries: Vec<(Arc<Path>, Option<DirStamp>)>) -> Self {
        Self { entries }
    }

    pub fn matches_disk(&self) -> bool {
        !self.entries.is_empty()
            && self.entries.iter().all(
                |(dir, expected)| matches!(dir_stamp_checked(dir), Ok(got) if got == *expected),
            )
    }
}

/// Result of discovering and pre-checking all processes of one UID.
#[derive(Debug, Default)]
pub struct Discovery {
    pub ready: Vec<(Process, Namespace)>,
    pub pending: Vec<i32>,
    pub unknown: Vec<i32>,
    /// Whether every consulted source was enumerated without unexpected I/O errors.
    pub complete: bool,
    /// Whether every consulted cgroup directory kept the same stamp across the scan.
    pub stable: bool,
    /// Present only when cgroups cleanly and stably covered a non-empty,
    /// all-ready set while the inotify watcher was healthy.
    pub cache_anchor: Option<CacheAnchor>,
}

/// Default candidate roots on a real Android device.
pub fn default_roots() -> Vec<PathBuf> {
    GROUPS.iter().map(PathBuf::from).collect()
}

pub fn dir_stamp_checked(dir: &Path) -> io::Result<Option<DirStamp>> {
    match std::fs::metadata(dir) {
        Ok(meta) => Ok(meta.is_dir().then_some(DirStamp {
            dev: meta.dev(),
            ino: meta.ino(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
        })),
        Err(err) if matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Returns which UIDs from `wanted` currently have a `uid_<uid>` directory in
/// any of `roots`. Used for bounded recovery after an inotify overflow.
pub fn existing_wanted_uids(roots: &[PathBuf], wanted: &BTreeSet<u32>) -> BTreeSet<u32> {
    let mut present_uids = BTreeSet::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if let Some(uid) = name
                .to_str()
                .and_then(|s| s.strip_prefix("uid_"))
                .and_then(|u| u.parse().ok())
                && wanted.contains(&uid)
            {
                present_uids.insert(uid);
            }
        }
    }
    present_uids
}

/// Discovers all processes belonging to `uid` across every candidate cgroup
/// root, falling back to `proc_root` whenever cgroups yield no PIDs or fail to
/// enumerate cleanly.
pub fn discover_uid(
    roots: &[PathBuf],
    proc_root: &Path,
    uid: u32,
    watcher_healthy: bool,
) -> Discovery {
    let mut pids = BTreeSet::new();
    let mut anchor_entries: Vec<(Arc<Path>, Option<DirStamp>)> = Vec::with_capacity(roots.len());
    let mut any_dir = false;
    let mut cgroup_err = false;
    let uid_dir_name = format!("uid_{uid}");

    for root in roots {
        let dir = root.join(&uid_dir_name);
        match read_cgroup_pids(&dir, &mut pids) {
            Ok(Some(stamp)) => {
                any_dir = true;
                anchor_entries.push((Arc::from(dir.as_path()), Some(stamp)));
            }
            Ok(None) => {
                anchor_entries.push((Arc::from(dir.as_path()), None));
            }
            Err(_) => {
                cgroup_err = true;
            }
        }
    }

    let used_fallback = pids.is_empty() || cgroup_err || !any_dir;
    let complete = if used_fallback {
        scan_proc_pids(proc_root, uid, &mut pids)
    } else {
        true
    };

    let (ready, pending, unknown) = inspect_candidates(proc_root, uid, pids);
    // Verify no cgroup directory appeared, disappeared, or changed mid-scan.
    let anchor = CacheAnchor::from_entries(anchor_entries);
    let stable = if used_fallback {
        true
    } else {
        anchor.matches_disk()
    };
    let cache_anchor = (watcher_healthy
        && !used_fallback
        && complete
        && stable
        && pending.is_empty()
        && unknown.is_empty()
        && !ready.is_empty())
    .then_some(anchor);

    Discovery {
        ready,
        pending,
        unknown,
        complete,
        stable,
        cache_anchor,
    }
}

fn inspect_candidates(
    proc_root: &Path,
    uid: u32,
    pids: BTreeSet<i32>,
) -> (Vec<(Process, Namespace)>, Vec<i32>, Vec<i32>) {
    let first_ns = first_namespace(proc_root);
    let mut ready = Vec::new();
    let mut pending = Vec::new();
    let mut unknown = Vec::new();
    for pid in pids {
        match inspect_pid(proc_root, pid, uid, first_ns) {
            PidReadiness::Ready { process, namespace } => ready.push((process, namespace)),
            PidReadiness::Pending => pending.push(pid),
            PidReadiness::Gone | PidReadiness::NativeZygote => {}
            PidReadiness::Unknown => unknown.push(pid),
        }
    }
    (ready, pending, unknown)
}

/// Reads `pid_*` entries from a single `uid_<uid>` directory.
/// Returns `Ok(None)` when the directory does not exist, `Err` on unexpected
/// read failures so callers know the enumeration was incomplete.
fn read_cgroup_pids(dir: &Path, out: &mut BTreeSet<i32>) -> io::Result<Option<DirStamp>> {
    let Some(stamp) = dir_stamp_checked(dir)? else {
        return Ok(None);
    };
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) => {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(pid) = name
            .to_str()
            .and_then(|s| s.strip_prefix("pid_"))
            .and_then(|p| p.parse::<i32>().ok())
            .filter(|&pid| pid > 0)
        {
            out.insert(pid);
        }
    }
    Ok(Some(stamp))
}

/// Scans `proc_root` for numeric PID directories owned by `uid`.
/// Returns `true` when the directory listing completed without unexpected errors.
fn scan_proc_pids(proc_root: &Path, uid: u32, out: &mut BTreeSet<i32>) -> bool {
    let Ok(entries) = std::fs::read_dir(proc_root) else {
        return false;
    };
    let mut complete = true;
    for entry in entries {
        let Ok(entry) = entry else {
            complete = false;
            continue;
        };
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|&pid| pid > 0)
        else {
            continue;
        };
        match present(entry.metadata()) {
            Ok(Some(meta)) if meta.uid() == uid => {
                out.insert(pid);
            }
            Ok(_) => {}
            Err(_) => complete = false,
        }
    }
    complete
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_proc_entry(proc_root: &Path, pid: i32, start_ticks: u64) -> (u32, Namespace) {
        let pid_dir = proc_root.join(pid.to_string());
        std::fs::create_dir_all(pid_dir.join("ns")).unwrap();
        std::fs::write(pid_dir.join("ns/mnt"), b"").unwrap();
        let stat = format!(
            "{pid} (app) S {} {start_ticks} 0\n",
            (4..=21)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        );
        std::fs::write(pid_dir.join("stat"), stat).unwrap();
        let owner = std::fs::metadata(&pid_dir).unwrap().uid();
        let ns_meta = std::fs::metadata(pid_dir.join("ns/mnt")).unwrap();
        (
            owner,
            Namespace {
                dev: ns_meta.dev(),
                ino: ns_meta.ino(),
            },
        )
    }

    #[test]
    fn discovers_pids_from_second_cgroup_tree_and_keeps_composite_anchor() {
        let tmp = tempfile::tempdir().unwrap();
        let root1 = tmp.path().join("cg1");
        let root2 = tmp.path().join("cg2");
        let proc = tmp.path().join("proc");
        let (uid, ns) = write_proc_entry(&proc, 123, 500);
        std::fs::create_dir_all(root1.join(format!("uid_{uid}"))).unwrap();
        std::fs::create_dir_all(root2.join(format!("uid_{uid}/pid_123"))).unwrap();

        let found = discover_uid(&[root1.clone(), root2], &proc, uid, true);
        assert!(found.complete);
        assert!(found.stable);
        if uid == 0 {
            assert_eq!(found.pending, vec![123]);
            return;
        }
        assert_eq!(
            found.ready,
            vec![(
                Process {
                    pid: 123,
                    start_ticks: 500
                },
                ns
            )]
        );
        // Composite anchor covers both roots and invalidates if the first root changes.
        let anchor = found.cache_anchor.unwrap();
        assert!(anchor.matches_disk());
        std::fs::remove_dir(root1.join(format!("uid_{uid}"))).unwrap();
        assert!(!anchor.matches_disk());
    }

    #[test]
    fn composite_anchor_invalidates_when_absent_root_creates_uid_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let root1 = tmp.path().join("cg1");
        let root2 = tmp.path().join("cg2");
        let proc = tmp.path().join("proc");
        let (uid, _) = write_proc_entry(&proc, 123, 500);
        std::fs::create_dir_all(&root1).unwrap();
        std::fs::create_dir_all(root2.join(format!("uid_{uid}/pid_123"))).unwrap();

        let found = discover_uid(&[root1.clone(), root2], &proc, uid, true);
        if uid == 0 {
            assert_eq!(found.pending, vec![123]);
            return;
        }
        let anchor = found.cache_anchor.unwrap();
        assert!(anchor.matches_disk());
        std::fs::create_dir(root1.join(format!("uid_{uid}"))).unwrap();
        assert!(!anchor.matches_disk());
    }

    #[test]
    fn deduplicates_pids_across_multiple_trees_and_falls_back_when_all_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let root1 = tmp.path().join("cg1");
        let root2 = tmp.path().join("cg2");
        let proc = tmp.path().join("proc");
        let (uid, ns1) = write_proc_entry(&proc, 100, 10);
        let (_, ns2) = write_proc_entry(&proc, 200, 20);
        std::fs::create_dir_all(root1.join(format!("uid_{uid}/pid_100"))).unwrap();
        std::fs::create_dir_all(root2.join(format!("uid_{uid}/pid_100"))).unwrap();
        std::fs::create_dir_all(root2.join(format!("uid_{uid}/pid_200"))).unwrap();

        let found = discover_uid(&[root1.clone(), root2.clone()], &proc, uid, true);
        assert!(found.complete);
        if uid == 0 {
            assert_eq!(found.pending, vec![100, 200]);
            return;
        }
        assert_eq!(
            found.ready,
            vec![
                (
                    Process {
                        pid: 100,
                        start_ticks: 10
                    },
                    ns1
                ),
                (
                    Process {
                        pid: 200,
                        start_ticks: 20
                    },
                    ns2
                ),
            ]
        );

        std::fs::remove_dir(root1.join(format!("uid_{uid}/pid_100"))).unwrap();
        std::fs::remove_dir(root2.join(format!("uid_{uid}/pid_100"))).unwrap();
        std::fs::remove_dir(root2.join(format!("uid_{uid}/pid_200"))).unwrap();
        let fallback = discover_uid(&[root1, root2], &proc, uid, true);
        assert!(fallback.complete);
        assert_eq!(fallback.ready.len(), 2);
        assert!(fallback.cache_anchor.is_none());
    }

    #[test]
    fn cgroup_and_proc_fallback_produce_identical_process_identity() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cg");
        let proc = tmp.path().join("proc");
        let (uid, _) = write_proc_entry(&proc, 88, 12345);
        std::fs::create_dir_all(root.join(format!("uid_{uid}/pid_88"))).unwrap();

        let via_cgroup = discover_uid(&[root], &proc, uid, true);
        let via_proc = discover_uid(&[], &proc, uid, true);
        assert_eq!(via_cgroup.ready, via_proc.ready);
        assert_eq!(via_cgroup.pending, via_proc.pending);
    }

    #[test]
    fn an_apps_native_zygote_does_not_keep_its_other_processes_from_being_trusted() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("cg");
        let proc = tmp.path().join("proc");
        let (uid, ns) = write_proc_entry(&proc, 100, 10);
        write_proc_entry(&proc, 200, 20);
        if uid == 0 {
            return;
        }
        // The native zygote shares its mount namespace with PID 1.
        std::fs::create_dir_all(proc.join("1/ns")).unwrap();
        std::fs::hard_link(proc.join("200/ns/mnt"), proc.join("1/ns/mnt")).unwrap();
        std::fs::create_dir_all(proc.join("200/attr")).unwrap();
        std::fs::write(
            proc.join("200/attr/current"),
            "u:r:native_app_zygote:s0:c512,c768\0",
        )
        .unwrap();
        for pid in [100, 200] {
            std::fs::create_dir_all(root.join(format!("uid_{uid}/pid_{pid}"))).unwrap();
        }

        let found = discover_uid(&[root], &proc, uid, true);
        let process = Process {
            pid: 100,
            start_ticks: 10,
        };
        assert_eq!(found.ready, vec![(process, ns)]);
        assert!(found.pending.is_empty());
        assert!(found.cache_anchor.is_some());
    }

    #[test]
    fn existing_wanted_uids_intersects_across_all_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let root1 = tmp.path().join("cg1");
        let root2 = tmp.path().join("cg2");
        std::fs::create_dir_all(root1.join("uid_10001")).unwrap();
        std::fs::create_dir_all(root1.join("uid_10002")).unwrap();
        std::fs::create_dir_all(root2.join("uid_10003")).unwrap();
        let wanted = BTreeSet::from([10001, 10003, 10004]);
        assert_eq!(
            existing_wanted_uids(&[root1, root2], &wanted),
            BTreeSet::from([10001, 10003])
        );
    }

    #[test]
    fn cache_anchor_detects_creation_and_removal_independently_of_uid() {
        let tmp = tempfile::tempdir().unwrap();
        let d1 = tmp.path().join("cg1/uid_10001");
        let d2 = tmp.path().join("cg2/uid_10001");
        std::fs::create_dir_all(&d1).unwrap();
        std::fs::create_dir_all(d2.parent().unwrap()).unwrap();

        let anchor = CacheAnchor::from_entries(vec![
            (Arc::from(d1.as_path()), dir_stamp_checked(&d1).unwrap()),
            (Arc::from(d2.as_path()), dir_stamp_checked(&d2).unwrap()),
        ]);
        assert!(anchor.matches_disk());
        std::fs::create_dir(&d2).unwrap();
        assert!(!anchor.matches_disk());
        std::fs::remove_dir(&d2).unwrap();
        assert!(anchor.matches_disk());
        std::fs::remove_dir(&d1).unwrap();
        assert!(!anchor.matches_disk());
    }
}
