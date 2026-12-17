// Copyright (C) 2026 My-Responsitories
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

//! `xt_bpf` socket-filter programs backed by private BPF maps.
//!
//! A short-lived child process forked before the async runtime starts
//! transitions to Android's `bpfloader` SELinux domain, creates the UID
//! hash map and config array map, pins the five immutable `SOCKET_FILTER`
//! programs into `/sys/fs/bpf/netd_shared/`, and passes the two map
//! descriptors back over an anonymous `SOCK_CLOEXEC` socket pair.
//!
//! Because the pinned programs carry the `bpfloader` security context and
//! `fs_bpf_netd_shared` file label, Android's `netd` can re-validate
//! `mangle` and `filter` tables during `IPT_SO_SET_REPLACE` under SELinux
//! Enforcing without injecting any SELinux policy rules. The maps remain
//! unpinned and private to this process.

#![allow(
    unsafe_code,
    reason = "loader child fork, pidfd wait, and pinned program permissions"
)]

mod sys;

use std::collections::BTreeSet;
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

use sys::*;

const BPF_DIR: &str = "/sys/fs/bpf/netd_shared";
pub const PIN_UID: &str = "/sys/fs/bpf/netd_shared/adblocker_uid";
pub const PIN_DOT_V4: &str = "/sys/fs/bpf/netd_shared/adblocker_dot_v4";
pub const PIN_DOT_V6: &str = "/sys/fs/bpf/netd_shared/adblocker_dot_v6";
pub const PIN_DNS_V4: &str = "/sys/fs/bpf/netd_shared/adblocker_dns_v4";
pub const PIN_DNS_V6: &str = "/sys/fs/bpf/netd_shared/adblocker_dns_v6";

pub const ALL_PINS: [&str; 5] = [PIN_UID, PIN_DOT_V4, PIN_DOT_V6, PIN_DNS_V4, PIN_DNS_V6];

pub const CFG_DOT_V4: u32 = 0;
pub const CFG_DOT_V6: u32 = 1;
pub const CFG_DNS_V4: u32 = 2;
pub const CFG_DNS_V6: u32 = 3;
const CFG_ENTRIES: u32 = 4;
const MAX_UIDS: u32 = 4096;
const LOADER_TIMEOUT: Duration = Duration::from_secs(2);
const KILL_GRACE: Duration = Duration::from_millis(500);
/// Sentinel UID used only during startup write-probing of `uid_map`.
const PROBE_UID: u32 = u32::MAX - 1;

/// Android's `AID_NET_ADMIN` group, matching netd's own pinned `xt_bpf` files.
const AID_NET_ADMIN: u32 = 3005;
const BPFLOADER_CONTEXT: &[u8] = b"u:r:bpfloader:s0\0";

/// Live BPF map interface shared by TCP and DNS rule controllers.
pub trait Selector: Send + Sync {
    fn sync_uids(&self, uids: &BTreeSet<u32>) -> Result<()>;
    fn set_config(&self, slot: u32, enabled: bool) -> Result<()>;
}

/// Handle to the live `xt_bpf` maps owned by the daemon.
#[derive(Clone)]
pub struct XtBpf {
    inner: Arc<dyn Selector>,
}

impl XtBpf {
    /// Creates a handle backed by a custom selector (for unit tests).
    #[cfg(test)]
    pub fn from_selector(selector: Arc<dyn Selector>) -> Self {
        Self { inner: selector }
    }

    pub fn sync_uids(&self, uids: &BTreeSet<u32>) -> Result<()> {
        self.inner.sync_uids(uids)
    }

    pub fn set_config(&self, slot: u32, enabled: bool) -> Result<()> {
        self.inner.set_config(slot, enabled)
    }
}

struct KernelSelector {
    uid_map: OwnedFd,
    cfg_map: OwnedFd,
    active_uids: Mutex<BTreeSet<u32>>,
}

/// Permanent kernel rejection while updating or deleting a live BPF map entry.
/// Only BPF map operations emit this error so non-BPF `io::Error` failures
/// (such as netlink or quota gate writes) never trigger a BPF fallback.
#[derive(Debug)]
pub struct BpfMapRejected(io::Error);

impl std::fmt::Display for BpfMapRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for BpfMapRejected {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

/// Classifies a BPF map syscall error, wrapping permanent access/compatibility
/// failures in [`BpfMapRejected`] while leaving capacity/transient errors
/// (such as `E2BIG`) retryable.
pub(crate) fn map_error(err: io::Error) -> anyhow::Error {
    if matches!(
        err.raw_os_error(),
        Some(
            libc::EPERM
                | libc::EACCES
                | libc::EBADF
                | libc::EROFS
                | libc::EOPNOTSUPP
                | libc::EINVAL
        )
    ) {
        BpfMapRejected(err).into()
    } else {
        err.into()
    }
}

fn sync_uid_set(
    current: &mut BTreeSet<u32>,
    wanted: &BTreeSet<u32>,
    mut delete: impl FnMut(u32) -> io::Result<()>,
    mut insert: impl FnMut(u32) -> io::Result<()>,
) -> Result<()> {
    // Delete obsolete entries first so a full map can accept replacement UIDs,
    // and update `current` after each syscall so it stays in sync on partial errors.
    let to_remove: Vec<u32> = current.difference(wanted).copied().collect();
    for uid in to_remove {
        delete(uid)
            .map_err(map_error)
            .with_context(|| format!("removing UID {uid} from xt_bpf map"))?;
        current.remove(&uid);
    }
    let to_add: Vec<u32> = wanted.difference(current).copied().collect();
    for uid in to_add {
        insert(uid)
            .map_err(map_error)
            .with_context(|| format!("adding UID {uid} to xt_bpf map"))?;
        current.insert(uid);
    }
    Ok(())
}

impl Selector for KernelSelector {
    fn sync_uids(&self, wanted: &BTreeSet<u32>) -> Result<()> {
        let mut current = self.active_uids.lock().unwrap();
        let uid_fd = self.uid_map.as_raw_fd();
        sync_uid_set(
            &mut current,
            wanted,
            |uid| map_delete_u32(uid_fd, uid),
            |uid| map_update_u8(uid_fd, uid, 1),
        )
    }

    fn set_config(&self, slot: u32, enabled: bool) -> Result<()> {
        let value = u32::from(enabled);
        map_update_u32(self.cfg_map.as_raw_fd(), slot, value)
            .map_err(map_error)
            .with_context(|| format!("updating xt_bpf config slot {slot}"))
    }
}

/// Returns whether any pinned `xt_bpf` program file exists on bpffs.
pub fn has_pins() -> bool {
    ALL_PINS.iter().any(|path| Path::new(path).exists())
}

/// Removes all pinned `xt_bpf` program files. Call only after every
/// `iptables` chain referencing them has been deleted. Ignores missing files
/// and reports any other filesystem error so callers can retry.
pub fn remove_pins() -> Result<()> {
    remove_pin_paths(&ALL_PINS)
}

fn remove_pin_paths(paths: &[&str]) -> Result<()> {
    let mut first_error: Option<anyhow::Error> = None;
    for path in paths {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                let err = anyhow::Error::new(err).context(format!("removing xt_bpf pin {path}"));
                first_error = Some(match first_error {
                    Some(prev) => prev.context(format!("also failed: {err:#}")),
                    None => err,
                });
            }
        }
    }
    match first_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn remove_pins_best_effort() {
    if let Err(err) = remove_pins() {
        eprintln!("rules: {err:#}");
    }
}

/// Returns whether `err` represents a permanent BPF map access failure
/// ([`BpfMapRejected`]), excluding non-BPF `io::Error`s and `E2BIG`.
pub fn is_permanent_error(err: &anyhow::Error) -> bool {
    err.chain()
        .any(|cause| cause.downcast_ref::<BpfMapRejected>().is_some())
}

/// Initializes the `xt_bpf` maps and pins the socket-filter programs using
/// a short-lived `bpfloader` child process. Must be called while the
/// process is single-threaded (before starting the async runtime).
pub fn open() -> Result<XtBpf> {
    if !Path::new(BPF_DIR).is_dir() {
        bail!("{BPF_DIR} is absent");
    }
    let (uid_map, cfg_map) = spawn_loader()?;
    if let Err(error) =
        probe_maps(uid_map.as_raw_fd(), cfg_map.as_raw_fd()).and_then(|()| set_pin_permissions())
    {
        remove_pins_best_effort();
        return Err(error);
    }
    Ok(XtBpf {
        inner: Arc::new(KernelSelector {
            uid_map,
            cfg_map,
            active_uids: Mutex::new(BTreeSet::new()),
        }),
    })
}

fn probe_maps(uid_map: RawFd, cfg_map: RawFd) -> Result<()> {
    map_update_u32(cfg_map, CFG_DOT_V4, 0).context("probing xt_bpf config map write")?;
    map_update_u8(uid_map, PROBE_UID, 1).context("probing xt_bpf UID map write")?;
    map_delete_u32(uid_map, PROBE_UID).context("probing xt_bpf UID map delete")?;
    Ok(())
}

fn spawn_loader() -> Result<(OwnedFd, OwnedFd)> {
    run_loader_with(LOADER_TIMEOUT, run_loader_child, remove_pins_best_effort)
}

fn run_loader_with(
    timeout: Duration,
    child: impl FnOnce(RawFd) -> i32,
    on_cleanup: impl FnOnce(),
) -> Result<(OwnedFd, OwnedFd)> {
    let mut sv = [-1i32; 2];
    // SAFETY: `sv` is a valid 2-element array for `socketpair`.
    if unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC,
            0,
            sv.as_mut_ptr(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error()).context("socketpair");
    }
    // SAFETY: both descriptors were returned by `socketpair`.
    let (parent_sock, child_sock) =
        unsafe { (OwnedFd::from_raw_fd(sv[0]), OwnedFd::from_raw_fd(sv[1])) };

    // SAFETY: called during single-threaded startup before tokio starts;
    // the child runs only raw syscalls and exits via `_exit`.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(io::Error::last_os_error()).context("fork bpfloader helper");
    }
    if pid == 0 {
        drop(parent_sock);
        let code = child(child_sock.as_raw_fd());
        // SAFETY: immediate child termination without running parent destructors.
        unsafe { libc::_exit(code) };
    }
    drop(child_sock);

    let deadline = Instant::now() + timeout;
    let received = recv_two_fds(parent_sock.as_raw_fd(), deadline);
    drop(parent_sock);
    let waited = wait_child_bounded(pid, deadline);
    let status = match (received, waited) {
        (Err(recv_err), Ok(status)) => {
            on_cleanup();
            return Err(recv_err.context(format!(
                "bpfloader helper exited with {}",
                format_wait_status(status)
            )));
        }
        (Err(recv_err), Err(wait_fail)) => {
            if wait_fail.reaped {
                on_cleanup();
            }
            return Err(recv_err.context(format!(
                "also failed to wait for helper: {:#}",
                wait_fail.err
            )));
        }
        (Ok(_), Err(wait_fail)) => {
            if wait_fail.reaped {
                on_cleanup();
            }
            return Err(wait_fail.err);
        }
        (Ok(fds), Ok(status)) => (fds, status),
    };
    if !libc::WIFEXITED(status.1) || libc::WEXITSTATUS(status.1) != 0 {
        on_cleanup();
        bail!(
            "bpfloader helper exited with {}",
            format_wait_status(status.1)
        );
    }
    Ok(status.0)
}

fn format_wait_status(status: libc::c_int) -> String {
    if libc::WIFEXITED(status) {
        format!("code {}", libc::WEXITSTATUS(status))
    } else if libc::WIFSIGNALED(status) {
        format!("signal {}", libc::WTERMSIG(status))
    } else {
        format!("status {status}")
    }
}

struct WaitFailure {
    err: anyhow::Error,
    reaped: bool,
}

fn terminate_and_reap(pid: libc::pid_t, pidfd: Option<RawFd>, base: anyhow::Error) -> WaitFailure {
    let mut err = base;
    let sig_res = match pidfd {
        Some(fd) => match pidfd_send_signal(fd, libc::SIGKILL) {
            Err(sig_err) if sig_err.raw_os_error() == Some(libc::ENOSYS) => {
                // SAFETY: `pid` is our un-reaped forked child; fallback when `pidfd_send_signal` is absent.
                let r = unsafe { libc::kill(pid, libc::SIGKILL) };
                if r < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            }
            other => other,
        },
        None => {
            // SAFETY: `pid` is our un-reaped forked child so its PID cannot be reused yet.
            let r = unsafe { libc::kill(pid, libc::SIGKILL) };
            if r < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
    };
    if let Err(sig_err) = sig_res
        && sig_err.raw_os_error() != Some(libc::ESRCH)
    {
        err = err.context(format!("also failed to signal bpfloader helper: {sig_err}"));
    }
    match reap_child_bounded(pid, pidfd, Instant::now() + KILL_GRACE) {
        Ok(_) => WaitFailure { err, reaped: true },
        Err(reap_err) => WaitFailure {
            err: err.context(format!(
                "also failed to reap bpfloader helper: {reap_err:#}"
            )),
            reaped: false,
        },
    }
}

fn wait_child_bounded(
    pid: libc::pid_t,
    deadline: Instant,
) -> std::result::Result<libc::c_int, WaitFailure> {
    let pidfd = match pidfd_open(pid) {
        Ok(fd) => fd,
        Err(err) => {
            return Err(terminate_and_reap(
                pid,
                None,
                anyhow::Error::new(err).context("pidfd_open bpfloader helper"),
            ));
        }
    };
    if let Err(err) = wait_readable(pidfd.as_raw_fd(), deadline) {
        return Err(terminate_and_reap(
            pid,
            Some(pidfd.as_raw_fd()),
            anyhow::Error::new(err).context("bpfloader helper timed out before exiting"),
        ));
    }
    reap_child_bounded(pid, Some(pidfd.as_raw_fd()), Instant::now() + KILL_GRACE)
        .map_err(|err| WaitFailure { err, reaped: false })
}

fn reap_child_bounded(
    pid: libc::pid_t,
    pidfd: Option<RawFd>,
    deadline: Instant,
) -> Result<libc::c_int> {
    let mut status: libc::c_int = 0;
    let mut waited_pidfd = false;
    loop {
        // SAFETY: non-blocking wait for the child PID we forked.
        let waited = unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) };
        if waited == pid {
            return Ok(status);
        }
        if waited < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                if deadline.saturating_duration_since(Instant::now()).is_zero() {
                    bail!("bpfloader helper did not exit within reap deadline");
                }
                continue;
            }
            return Err(err).context("waitpid bpfloader helper");
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!("bpfloader helper did not exit within reap deadline");
        }
        if let Some(fd) = pidfd
            && !waited_pidfd
        {
            wait_readable(fd, deadline).context("waiting to reap bpfloader helper")?;
            waited_pidfd = true;
        } else {
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        }
    }
}

fn run_loader_child(sock: RawFd) -> i32 {
    if setcon(BPFLOADER_CONTEXT).is_err() {
        return 10;
    }
    let Ok(uid_fd) = create_map(BPF_MAP_TYPE_HASH, 4, 1, MAX_UIDS) else {
        return 11;
    };
    let Ok(cfg_fd) = create_map(BPF_MAP_TYPE_ARRAY, 4, 4, CFG_ENTRIES) else {
        return 12;
    };
    let uid_insns = uid_program(uid_fd);
    let dot_v4 = gated_uid_program(cfg_fd, CFG_DOT_V4, uid_fd);
    let dot_v6 = gated_uid_program(cfg_fd, CFG_DOT_V6, uid_fd);
    let dns_v4 = gated_uid_program(cfg_fd, CFG_DNS_V4, uid_fd);
    let dns_v6 = gated_uid_program(cfg_fd, CFG_DNS_V6, uid_fd);
    let specs: [(&[u8], &[BpfInsn]); 5] = [
        (b"/sys/fs/bpf/netd_shared/adblocker_uid\0", &uid_insns),
        (b"/sys/fs/bpf/netd_shared/adblocker_dot_v4\0", &dot_v4),
        (b"/sys/fs/bpf/netd_shared/adblocker_dot_v6\0", &dot_v6),
        (b"/sys/fs/bpf/netd_shared/adblocker_dns_v4\0", &dns_v4),
        (b"/sys/fs/bpf/netd_shared/adblocker_dns_v6\0", &dns_v6),
    ];
    for (idx, &(path, insns)) in specs.iter().enumerate() {
        let Ok(prog_fd) = load_socket_filter(insns) else {
            return 20 + idx as i32;
        };
        let pinned = pin_object(path, prog_fd);
        // SAFETY: `prog_fd` is owned by this child and no longer needed once pinned.
        unsafe { libc::close(prog_fd) };
        if pinned.is_err() {
            return 30 + idx as i32;
        }
    }
    let sent = send_two_fds(sock, [uid_fd, cfg_fd]);
    // SAFETY: closing the map fds after sending them over the socket.
    unsafe {
        libc::close(uid_fd);
        libc::close(cfg_fd);
    }
    if sent.is_err() { 40 } else { 0 }
}

fn set_pin_permissions() -> Result<()> {
    for path in ALL_PINS {
        let cpath = CString::new(path).context("pin path")?;
        // SAFETY: `cpath` is NUL-terminated; setting owner root:net_admin and mode 0440.
        let chowned = unsafe { libc::chown(cpath.as_ptr(), 0, AID_NET_ADMIN) };
        if chowned != 0 {
            return Err(io::Error::last_os_error()).with_context(|| format!("chown {path}"));
        }
        // SAFETY: `cpath` is NUL-terminated; 0440 matches netd's own pinned xtbpf files.
        let chmodded = unsafe { libc::chmod(cpath.as_ptr(), 0o440) };
        if chmodded != 0 {
            return Err(io::Error::last_os_error()).with_context(|| format!("chmod {path}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
