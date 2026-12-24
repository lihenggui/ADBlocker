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

//! Process and mount-namespace identities read from `/proc`.
//!
//! Process discovery (cgroup trees and `/proc` fallback) and trust mounting
//! share these identities so a PID reused by a later process or moved into a
//! new mount namespace is never mistaken for an earlier one.

#![allow(
    unsafe_code,
    reason = "openat below a pinned /proc directory and CLOCK_BOOTTIME/sysconf reads"
)]

pub mod cgroup;

use std::ffi::CStr;
use std::fs::File;
use std::io::{self, Read as _};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::sync::OnceLock;

/// A process identified by its PID and kernel `starttime` in clock ticks
/// (field 22 of `/proc/<pid>/stat`), which is consistent across cgroup and
/// `/proc` discovery.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Process {
    pub pid: i32,
    pub start_ticks: u64,
}

/// Identity of a mount namespace (`st_dev`, `st_ino` of `/proc/<pid>/ns/mnt`).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Namespace {
    pub dev: u64,
    pub ino: u64,
}

/// Lightweight readiness pre-check for a candidate process of an app UID.
///
/// This only avoids spawning `abd trust mount` before Zygote finishes
/// `setresuid` and mount-namespace isolation. `trust::mount_in` still enforces
/// the authoritative identity, namespace, and `!spreads()` checks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PidReadiness {
    Ready {
        process: Process,
        namespace: Namespace,
    },
    /// Still owned by root (pre-`setresuid`) or still in PID 1's mount namespace.
    Pending,
    /// Exited or belongs to another non-root owner.
    Gone,
    /// Android's native zygote of the app, which needs no certificates.
    NativeZygote,
    /// Could not be inspected reliably; caller must stay fail-open.
    Unknown,
}

/// Current `CLOCK_BOOTTIME` truncated to kernel clock ticks (`_SC_CLK_TCK`),
/// matching the timebase of `/proc/<pid>/stat` field 22 (`starttime`).
///
/// Because both values floor onto the same integer tick grid, `obs_tick < start_ticks`
/// proves the observation happened strictly before the process started.
pub fn boottime_ticks() -> Option<u64> {
    static CLK_TCK: OnceLock<Option<u64>> = OnceLock::new();
    let hz = (*CLK_TCK.get_or_init(|| {
        // SAFETY: `sysconf(_SC_CLK_TCK)` has no preconditions and reads a process-constant value.
        let raw = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        u64::try_from(raw).ok().filter(|&v| v > 0)
    }))?;
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid writable `timespec` for `clock_gettime`.
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &raw mut ts) } != 0 {
        return None;
    }
    let secs = u64::try_from(ts.tv_sec).ok()?;
    let nsecs = u64::try_from(ts.tv_nsec).ok()?;
    let whole = secs.checked_mul(hz)?;
    let frac = nsecs.checked_mul(hz)? / 1_000_000_000;
    whole.checked_add(frac)
}

/// Opens `name` below the pinned directory descriptor `dir`.
pub fn open_below(dir: &OwnedFd, name: &CStr, flags: i32) -> io::Result<OwnedFd> {
    // SAFETY: `name` is NUL-terminated and `dir` is a live directory fd.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` was just created and is exclusively owned here.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Treats missing or already-exited `/proc` entries as `Ok(None)`.
pub fn present<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Reads field 22 (`starttime`) from a `/proc/<pid>/stat` payload.
///
/// The comm field (field 2) is enclosed in parentheses and may contain spaces,
/// newlines, closing parentheses, or arbitrary non-UTF-8 bytes, so we locate
/// the last `)` before tokenizing the remaining ASCII fields.
pub fn parse_start_ticks(stat: &[u8]) -> Option<u64> {
    let close = stat.iter().rposition(|&b| b == b')')?;
    let after = stat.get(close + 1..)?;
    // Field 3 (`state`) is index 0 after `)`, so field 22 (`starttime`) is index 19.
    let field = after
        .split(|b| b.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .nth(19)?;
    std::str::from_utf8(field).ok()?.parse().ok()
}

/// Reads `starttime` from `stat` below an already-pinned `/proc/<pid>` directory.
pub fn read_start_ticks_below(dir: &OwnedFd) -> io::Result<Option<u64>> {
    const STAT_LIMIT: u64 = 4096;
    let Some(fd) = present(open_below(dir, c"stat", libc::O_RDONLY))? else {
        return Ok(None);
    };
    let mut buf = Vec::with_capacity(256);
    if let Err(err) = File::from(fd).take(STAT_LIMIT).read_to_end(&mut buf) {
        return match present(Err::<(), _>(err))? {
            None => Ok(None),
            Some(()) => unreachable!(),
        };
    }
    let Some(ticks) = parse_start_ticks(&buf) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "malformed /proc/<pid>/stat",
        ));
    };
    Ok(Some(ticks))
}

/// Whether a process in PID 1's mount namespace is an app's native zygote
/// (Android 17 and later), which never leaves that namespace.
///
/// It runs under the app's UID, but it only forks isolated processes, and
/// Android's SELinux policy denies its domain every TCP and UDP socket.
fn is_native_zygote(dir: &OwnedFd) -> bool {
    const CONTEXT_LIMIT: u64 = 256;
    let mut context = Vec::new();
    // Without a readable context the process is judged as any other.
    open_below(dir, c"attr/current", libc::O_RDONLY)
        .and_then(|fd| File::from(fd).take(CONTEXT_LIMIT).read_to_end(&mut context))
        .is_ok_and(|_| context.split(|&b| b == b':').nth(2) == Some(b"native_app_zygote"))
}

/// Identity of PID 1's mount namespace, if readable (always readable as root).
pub fn first_namespace(proc_root: &Path) -> Option<Namespace> {
    let meta = std::fs::metadata(proc_root.join("1/ns/mnt")).ok()?;
    Some(Namespace {
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

/// Inspects `pid` under `proc_root` for app `uid`, holding `/proc/<pid>` open
/// so UID, `starttime`, and mount namespace all refer to the same process.
pub fn inspect_pid(
    proc_root: &Path,
    pid: i32,
    uid: u32,
    first_ns: Option<Namespace>,
) -> PidReadiness {
    let dir_file = match present(File::open(proc_root.join(pid.to_string()))) {
        Ok(Some(file)) => file,
        Ok(None) => return PidReadiness::Gone,
        Err(_) => return PidReadiness::Unknown,
    };
    let meta = match present(dir_file.metadata()) {
        Ok(Some(meta)) => meta,
        Ok(None) => return PidReadiness::Gone,
        Err(_) => return PidReadiness::Unknown,
    };
    if meta.uid() == 0 {
        return PidReadiness::Pending;
    }
    if meta.uid() != uid {
        return PidReadiness::Gone;
    }
    let dir = OwnedFd::from(dir_file);
    let start_ticks = match read_start_ticks_below(&dir) {
        Ok(Some(ticks)) => ticks,
        Ok(None) => return PidReadiness::Gone,
        Err(_) => return PidReadiness::Unknown,
    };
    let ns_fd = match present(open_below(&dir, c"ns/mnt", libc::O_RDONLY)) {
        Ok(Some(fd)) => fd,
        Ok(None) => return PidReadiness::Gone,
        Err(_) => return PidReadiness::Unknown,
    };
    let ns_meta = match present(File::from(ns_fd).metadata()) {
        Ok(Some(meta)) => meta,
        Ok(None) => return PidReadiness::Gone,
        Err(_) => return PidReadiness::Unknown,
    };
    let namespace = Namespace {
        dev: ns_meta.dev(),
        ino: ns_meta.ino(),
    };
    if first_ns.is_some_and(|first| first == namespace) {
        return if is_native_zygote(&dir) {
            PidReadiness::NativeZygote
        } else {
            PidReadiness::Pending
        };
    }
    PidReadiness::Ready {
        process: Process { pid, start_ticks },
        namespace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_start_ticks_even_with_spaces_parens_newlines_and_non_utf8_in_comm() {
        let mut line = b"1234 (weird ) name\n\xff) S ".to_vec();
        // Fields 4..=21 (18 fields), then field 22 = 987654321, then trailing fields.
        line.extend_from_slice(b"1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 987654321 0 0\n");
        assert_eq!(parse_start_ticks(&line), Some(987_654_321));
    }

    #[test]
    fn rejects_truncated_or_malformed_stat_payloads() {
        assert_eq!(parse_start_ticks(b""), None);
        assert_eq!(parse_start_ticks(b"1234 (no_close S 1 2 3"), None);
        assert_eq!(parse_start_ticks(b"1234 (short) S 1 2 3"), None);
        let mut bad = b"1234 (bad) S ".to_vec();
        bad.extend_from_slice(b"1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 notanumber\n");
        assert_eq!(parse_start_ticks(&bad), None);
    }

    #[test]
    fn reads_current_process_start_ticks_from_real_proc() {
        let stat = std::fs::read("/proc/self/stat").unwrap();
        let parsed = parse_start_ticks(&stat).unwrap();
        assert!(parsed > 0);
        let dir = OwnedFd::from(File::open("/proc/self").unwrap());
        assert_eq!(read_start_ticks_below(&dir).unwrap(), Some(parsed));
    }

    #[test]
    fn inspect_pid_distinguishes_ready_pending_gone_and_unknown() {
        let proc = tempfile::tempdir().unwrap();
        let pid_dir = proc.path().join("42");
        std::fs::create_dir_all(pid_dir.join("ns")).unwrap();
        std::fs::write(pid_dir.join("ns/mnt"), b"").unwrap();
        let stat = format!(
            "42 (app) S {} 77777 0\n",
            (4..=21)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(" ")
        );
        std::fs::write(pid_dir.join("stat"), stat).unwrap();
        let owner = std::fs::metadata(&pid_dir).unwrap().uid();
        let ns_meta = std::fs::metadata(pid_dir.join("ns/mnt")).unwrap();
        let ns = Namespace {
            dev: ns_meta.dev(),
            ino: ns_meta.ino(),
        };

        if owner == 0 {
            assert_eq!(
                inspect_pid(proc.path(), 42, owner, None),
                PidReadiness::Pending
            );
        } else {
            assert_eq!(
                inspect_pid(proc.path(), 42, owner, None),
                PidReadiness::Ready {
                    process: Process {
                        pid: 42,
                        start_ticks: 77_777,
                    },
                    namespace: ns,
                }
            );
            // Same mount namespace as PID 1 is treated as still specializing.
            assert_eq!(
                inspect_pid(proc.path(), 42, owner, Some(ns)),
                PidReadiness::Pending
            );
            // Non-matching owner (when not root) means PID was reused by another UID.
            assert_eq!(
                inspect_pid(proc.path(), 42, owner + 1, None),
                PidReadiness::Gone
            );
            // Malformed stat yields Unknown, not Ready or Gone.
            std::fs::write(pid_dir.join("stat"), b"corrupt").unwrap();
            assert_eq!(
                inspect_pid(proc.path(), 42, owner, None),
                PidReadiness::Unknown
            );
        }
        // Missing PID is Gone.
        assert_eq!(
            inspect_pid(proc.path(), 99999, owner, None),
            PidReadiness::Gone
        );
    }

    #[test]
    fn an_apps_native_zygote_is_told_from_a_process_that_is_still_starting() {
        let proc = tempfile::tempdir().unwrap();
        let pid_dir = proc.path().join("42");
        std::fs::create_dir_all(pid_dir.join("attr")).unwrap();
        std::fs::create_dir_all(pid_dir.join("ns")).unwrap();
        std::fs::write(pid_dir.join("ns/mnt"), b"").unwrap();
        let fields = ["0"; 18].join(" ");
        std::fs::write(
            pid_dir.join("stat"),
            format!("42 (app) S {fields} 77777 0\n"),
        )
        .unwrap();
        let owner = std::fs::metadata(&pid_dir).unwrap().uid();
        if owner == 0 {
            return;
        }
        let ns = std::fs::metadata(pid_dir.join("ns/mnt")).unwrap();
        let first = Some(Namespace {
            dev: ns.dev(),
            ino: ns.ino(),
        });
        for (context, expected) in [
            (
                "u:r:native_app_zygote:s0:c512,c768\0",
                PidReadiness::NativeZygote,
            ),
            ("u:r:native_app_zygote_other:s0\0", PidReadiness::Pending),
            ("u:r:zygote_next:s0\0", PidReadiness::Pending),
            (
                "u:r:untrusted_app_34:s0:c184,c256,c512,c768\0",
                PidReadiness::Pending,
            ),
            ("", PidReadiness::Pending),
        ] {
            std::fs::write(pid_dir.join("attr/current"), context).unwrap();
            assert_eq!(
                inspect_pid(proc.path(), 42, owner, first),
                expected,
                "{context}"
            );
        }
    }
}
