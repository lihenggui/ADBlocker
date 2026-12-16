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

//! Stops the supervisor and the daemon of an installed module, and signals
//! the daemon.
//!
//! A pid file outlives the process it was written for, and its number may
//! by now be another program's. A process is therefore held by a
//! descriptor before anything is asked about it, and signalled through
//! that descriptor only once it is seen to be root's and to be running
//! what the file was written for.

#![allow(unsafe_code, reason = "pidfd system calls")]

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};
use std::{fs, io, io::Read as _, os::unix::fs::MetadataExt as _, path::Path};

use crate::paths::{Module as _, Paths};

/// A process held by a descriptor, so that a signal meant for it cannot
/// reach another process that was given its pid in the meantime.
struct Process(OwnedFd);

// After a reboot a worker thread can have the old PID. Linux 6.6 returns
// EINVAL for it where newer kernels return ENOENT. Invalid PID arguments
// and unsupported flags also give EINVAL, so keep that check local to open.
fn missing_process(pid: i32, flags: libc::c_uint, error: &io::Error) -> bool {
    match error.raw_os_error() {
        Some(libc::ESRCH | libc::ENOENT) => true,
        Some(libc::EINVAL) => pid > 0 && flags == 0,
        _ => false,
    }
}

impl Process {
    fn open(pid: i32) -> io::Result<Option<Self>> {
        let flags: libc::c_uint = 0;
        // SAFETY: a system call on two integers.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, flags) };
        if fd < 0 {
            let error = io::Error::last_os_error();
            if missing_process(pid, flags, &error) {
                return Ok(None);
            }
            return Err(error);
        }
        // SAFETY: just opened, and owned by nothing else.
        Ok(Some(Self(unsafe { OwnedFd::from_raw_fd(fd as i32) })))
    }

    /// A pidfd becomes readable when this process exits, including before it is reaped.
    fn exited(&self, timeout_ms: i32) -> io::Result<bool> {
        let mut pfd = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        poll_until(timeout_ms, |remaining_ms| {
            // SAFETY: `pfd` is one valid pollfd, as the count says.
            if unsafe { libc::poll(&mut pfd, 1, remaining_ms) } < 0 {
                return Err(io::Error::last_os_error());
            }
            if pfd.revents & libc::POLLNVAL != 0 {
                return Err(io::Error::from_raw_os_error(libc::EBADF));
            }
            Ok(pfd.revents & (libc::POLLIN | libc::POLLHUP) != 0)
        })
    }

    /// Send `signal`. A process that has ended in the meantime gets none.
    fn signal(&self, signal: i32) -> io::Result<()> {
        // SAFETY: a system call on a descriptor we own; no siginfo is passed.
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
        if result < 0 {
            let error = io::Error::last_os_error();
            // The process can exit between the identity check and the signal.
            // stop_one still waits for this pidfd to confirm the exit.
            if error.raw_os_error() != Some(libc::ESRCH) {
                return Err(error);
            }
        }
        Ok(())
    }
}

fn poll_until(timeout_ms: i32, mut poll: impl FnMut(i32) -> io::Result<bool>) -> io::Result<bool> {
    let timeout = Duration::from_millis(timeout_ms as u64);
    let started = Instant::now();
    let mut remaining_ms = timeout_ms;
    loop {
        match poll(remaining_ms) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                let remaining = timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Ok(false);
                }
                remaining_ms = remaining.as_nanos().div_ceil(1_000_000) as i32;
            }
            result => return result,
        }
    }
}

/// What a pid file was written for.
#[derive(Clone, Copy)]
enum Program {
    /// `sh <module>/supervise.sh`
    Supervisor,
    /// `<module>/bin/abd run`
    Daemon,
}

fn pid_text(file: &Path) -> io::Result<String> {
    match fs::symlink_metadata(file) {
        Ok(metadata) if metadata.is_file() => {
            if metadata.len() > 32 {
                return Ok(String::new());
            }
            abd_engine::files::read_text(file, 32)
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "PID file is not a regular file",
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// The supervisor may be scheduled after its child. Do not start capture
/// until the PID file names this process in full.
pub fn await_pid(paths: &Paths) -> io::Result<()> {
    wait_for_pid(&paths.pid(), std::process::id(), Duration::from_secs(3))
}

fn wait_for_pid(file: &Path, pid: u32, timeout: Duration) -> io::Result<()> {
    let expected = format!("{pid}\n");
    let deadline = Instant::now() + timeout;
    loop {
        if pid_text(file)? == expected {
            return Ok(());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "daemon PID was not published",
            ));
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

fn published_pid(text: &str) -> Option<i32> {
    // A short write can leave digits that name a different process.
    text.strip_suffix('\n')?
        .trim()
        .parse()
        .ok()
        .filter(|pid| *pid > 1)
}

// Keep a fixed operation name separate from the underlying error. Only the
// operation and an error code or kind belong in the exported service log.
#[derive(Debug)]
struct StopError {
    operation: &'static str,
    source: io::Error,
}

fn at(operation: &'static str) -> impl FnOnce(io::Error) -> StopError {
    move |source| StopError { operation, source }
}

impl StopError {
    fn diagnostic(&self) -> String {
        let reason = match self.source.raw_os_error() {
            Some(code) => format!("errno={code}"),
            None => format!("{:?}", self.source.kind()),
        };
        format!("{} ({reason})", self.operation)
    }
}

/// The process a pid file names, if it still is what the file was written
/// for. A file that is missing or holds no pid names nothing.
fn held(file: &Path, program: Program) -> Result<Option<(i32, Process)>, StopError> {
    let text = pid_text(file).map_err(at("reading PID file"))?;
    let Some(pid) = published_pid(&text) else {
        return Ok(None);
    };
    let Some(process) = Process::open(pid).map_err(at("pidfd_open"))? else {
        return Ok(None);
    };
    let dir = Path::new("/proc").join(pid.to_string());
    let read = || -> io::Result<bool> {
        if process.exited(0)? || dir.metadata()?.uid() != 0 {
            return Ok(false);
        }
        let mut cmdline = Vec::new();
        fs::File::open(dir.join("cmdline"))?
            .take(8192)
            .read_to_end(&mut cmdline)?;
        Ok(matches_command(&cmdline, program))
    };
    match read() {
        Ok(true) => Ok(Some((pid, process))),
        Ok(false) => Ok(None),
        // Gone while it was being looked at.
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => Ok(None),
        Err(e) => Err(at("checking process identity")(e)),
    }
}

/// Stops the supervisor, then the daemon. The supervisor first: it stops
/// the daemon itself and waits while it removes its rules, and would
/// restart one stopped behind its back.
/// Append only the failure details safe for the module's service log.
pub fn stop(paths: &Paths, report: &mut String) -> anyhow::Result<()> {
    let mut attempt = |program| {
        let (file, name) = match program {
            Program::Supervisor => (paths.supervisor_pid(), "supervisor"),
            Program::Daemon => (paths.pid(), "daemon"),
        };
        stop_one(&file, program).map_err(|error| {
            if !report.is_empty() {
                report.push_str(", ");
            }
            report.push_str(&format!("{name} {}", error.diagnostic()));
            anyhow::Error::new(error.source)
                .context(error.operation)
                .context(format!("stopping the {name}"))
        })
    };
    let supervisor = attempt(Program::Supervisor);
    // A bad supervisor record must not prevent stopping a known daemon.
    let daemon = attempt(Program::Daemon);
    supervisor.and(daemon)
}

fn stop_one(file: &Path, program: Program) -> Result<(), StopError> {
    if let Some((_, process)) = held(file, program)? {
        process
            .signal(libc::SIGTERM)
            .map_err(at("sending SIGTERM"))?;
        if !process.exited(5000).map_err(at("waiting after SIGTERM"))? {
            process
                .signal(libc::SIGKILL)
                .map_err(at("sending SIGKILL"))?;
            if !process.exited(1000).map_err(at("waiting after SIGKILL"))? {
                return Err(at("waiting after SIGKILL")(io::ErrorKind::TimedOut.into()));
            }
        }
    }
    // The supervisor may already have removed its child's pid file.
    if let Err(e) = fs::remove_file(file)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(at("removing PID file")(e));
    }
    Ok(())
}

/// The pid of the running daemon, if one runs. Signals nothing.
pub fn daemon(paths: &Paths) -> Option<i32> {
    held(&paths.pid(), Program::Daemon)
        .ok()?
        .map(|(pid, _)| pid)
}

/// Asks a running daemon to read its lists and apps again. Does nothing
/// without one.
pub fn reload(paths: &Paths) {
    if let Ok(Some((_, daemon))) = held(&paths.pid(), Program::Daemon) {
        // It can fail only for a daemon that ended since it was found,
        // and the next one reads everything as it starts.
        let _ = daemon.signal(libc::SIGHUP);
    }
}

/// Whether a command line is that of `program`, in whichever directory the
/// module is: a root manager may run a newly installed module's scripts
/// from another path than the one the running daemon was started from.
fn matches_command(cmdline: &[u8], program: Program) -> bool {
    let mut args = cmdline.split(|b| *b == 0);
    let command = args.next().unwrap_or_default();
    let argument = args.next().unwrap_or_default();
    let name = |path: &[u8]| -> Vec<u8> {
        path.rsplit(|b| *b == b'/')
            .next()
            .unwrap_or_default()
            .to_vec()
    };
    match program {
        Program::Daemon => command.ends_with(b"/bin/abd") && argument == b"run",
        Program::Supervisor => {
            let is_shell = |name: &[u8]| matches!(name, b"sh" | b"ash" | b"mksh");
            let script = |path: &[u8]| path.ends_with(b"/supervise.sh");
            let program = name(command);
            if matches!(program.as_slice(), b"busybox" | b"toybox") {
                is_shell(argument) && args.next().is_some_and(script)
            } else {
                is_shell(&program) && script(argument)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interrupted_poll_retries_only_for_the_time_left() {
        let mut calls = 0;
        let exited = poll_until(2000, |remaining_ms| {
            calls += 1;
            if calls == 1 {
                assert_eq!(remaining_ms, 2000);
                std::thread::sleep(Duration::from_millis(10));
                Err(io::Error::from_raw_os_error(libc::EINTR))
            } else {
                assert!((1..=1990).contains(&remaining_ms));
                Ok(true)
            }
        });
        assert!(exited.unwrap());
        assert_eq!(calls, 2);
        assert!(!poll_until(0, |_| Err(io::ErrorKind::Interrupted.into())).unwrap());
    }

    #[test]
    fn recognizes_the_supervisor_from_android_or_the_root_manager_shell() {
        let is = |cmdline: &[u8]| matches_command(cmdline, Program::Supervisor);
        assert!(is(
            b"/system/bin/sh\0/data/adb/modules/adblocker/supervise.sh\0"
        ));
        assert!(is(
            b"/data/adb/magisk/busybox\0ash\0/data/adb/modules/adblocker/supervise.sh\0"
        ));
        // Installed by the app, without a root manager (module/direct.sh).
        assert!(is(
            b"/system/bin/sh\0/data/adb/adblocker_direct/supervise.sh\0"
        ));
        assert!(!is(b"sh\0-c\0/data/adb/modules/adblocker/supervise.sh\0"));
        assert!(!is(b"log\0/data/adb/modules/adblocker/supervise.sh\0"));
        assert!(!is(b"/system/bin/sh\0/sdcard/supervise.sh.txt\0"));
    }

    #[test]
    fn recognizes_the_daemon_only_as_it_is_run() {
        let is = |cmdline: &[u8]| matches_command(cmdline, Program::Daemon);
        assert!(is(b"/data/adb/modules/adblocker/bin/abd\0run\0"));
        assert!(is(b"/data/adb/modules_update/adblocker/bin/abd\0run\0"));
        assert!(is(b"/data/adb/adblocker_direct/bin/abd\0run\0"));
        assert!(!is(b"/data/adb/modules/adblocker/bin/abd\0update\0"));
        assert!(!is(b"abd\0run\0"));
        assert!(!is(b"/data/local/tmp/abd\0run\0"));
    }

    #[test]
    fn a_pid_file_that_names_nothing_stops_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("abd.pid");
        assert!(held(&file, Program::Daemon).unwrap().is_none());
        for text in ["", "garbage\n", "-5\n", "1\n", "99999999\n"] {
            fs::write(&file, text).unwrap();
            assert!(held(&file, Program::Daemon).unwrap().is_none(), "{text:?}");
        }
    }

    #[test]
    fn capture_waits_for_the_complete_pid_written_for_this_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("abd.pid");
        let pid = std::process::id();
        assert_eq!(published_pid("1234"), None);
        assert_eq!(published_pid("1234\n"), Some(1234));
        for text in [String::new(), format!("{pid}"), format!("{}\n", pid + 1)] {
            fs::write(&file, text).unwrap();
            let error = wait_for_pid(&file, pid, Duration::ZERO).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        }
        fs::write(&file, format!("{pid}\n")).unwrap();
        wait_for_pid(&file, pid, Duration::ZERO).unwrap();
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        let error = wait_for_pid(&file, pid, Duration::ZERO).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_supervisor_pid_file_error_does_not_skip_daemon_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        fs::create_dir(paths.supervisor_pid()).unwrap();
        fs::write(paths.pid(), format!("{}\n", i32::MAX)).unwrap();

        let mut report = String::new();
        assert!(stop(&paths, &mut report).is_err());
        assert_eq!(report, "supervisor reading PID file (InvalidData)");
        assert!(!paths.pid().exists());
    }

    #[test]
    fn stop_reports_both_failures_without_including_file_contents() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        fs::create_dir(paths.supervisor_pid()).unwrap();
        fs::write(paths.pid(), b"private-output\xff").unwrap();
        let mut report = String::new();
        assert!(stop(&paths, &mut report).is_err());
        assert_eq!(
            report,
            "supervisor reading PID file (InvalidData), daemon reading PID file (Other)"
        );
    }

    #[test]
    fn stop_diagnostics_keep_the_os_code_and_omit_error_text() {
        let denied = at("pidfd_open")(io::Error::from_raw_os_error(libc::EACCES));
        assert_eq!(denied.diagnostic(), "pidfd_open (errno=13)");
        let private = at("checking process identity")(io::Error::other("private-output"));
        assert_eq!(private.diagnostic(), "checking process identity (Other)");
    }

    #[test]
    fn a_process_that_exits_just_before_the_stop_signal_is_already_stopped() {
        let _guard = crate::test_forks::forking();
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let process = Process::open(child.id() as i32).unwrap().unwrap();
        child.wait().unwrap();
        process.signal(libc::SIGTERM).unwrap();
        assert!(process.exited(0).unwrap());
    }

    #[test]
    fn only_a_valid_pidfd_request_can_identify_a_stale_pid() {
        let missing =
            |pid, flags, code| missing_process(pid, flags, &io::Error::from_raw_os_error(code));
        for code in [libc::ESRCH, libc::ENOENT, libc::EINVAL] {
            assert!(missing(42, 0, code));
        }
        assert!(!missing(0, 0, libc::EINVAL));
        assert!(!missing(42, 1, libc::EINVAL));
        for code in [libc::EPERM, libc::ENOSYS, libc::EMFILE] {
            assert!(!missing(42, 0, code));
        }
    }

    #[test]
    fn pids_reused_by_a_live_worker_thread_do_not_prevent_startup() {
        std::thread::spawn(|| {
            let task = fs::read_link("/proc/thread-self").unwrap();
            let tid = task.file_name().unwrap().to_str().unwrap();
            assert_ne!(tid, std::process::id().to_string());
            let dir = tempfile::tempdir().unwrap();
            let paths = Paths::new(dir.path());
            let record = format!("{tid}\n");
            fs::write(paths.pid(), &record).unwrap();
            fs::write(paths.supervisor_pid(), &record).unwrap();

            assert_eq!(daemon(&paths), None);
            reload(&paths);
            let mut report = String::new();
            stop(&paths, &mut report).unwrap();
            assert!(report.is_empty());
            assert!(!paths.pid().exists() && !paths.supervisor_pid().exists());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn a_process_that_is_not_the_daemon_is_never_signalled() {
        // This test process: alive, not root's daemon, and named in the file.
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path());
        let pid = format!("{}\n", std::process::id());
        fs::write(paths.pid(), &pid).unwrap();
        fs::write(paths.supervisor_pid(), &pid).unwrap();
        reload(&paths);
        assert_eq!(daemon(&paths), None);
        let mut report = String::new();
        stop(&paths, &mut report).unwrap();
        assert!(report.is_empty());
        assert!(!paths.pid().exists() && !paths.supervisor_pid().exists());
    }
}
