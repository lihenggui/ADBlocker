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

#![allow(unsafe_code, reason = "forked test helpers exercise raw syscalls")]

use super::*;

fn verify_jumps_land_on_exit(insns: &[BpfInsn]) {
    let exit_idx = insns.len() - 1;
    assert_eq!(insns[exit_idx].code, BPF_JMP | BPF_EXIT);
    for (idx, insn) in insns.iter().enumerate() {
        if insn.code == (BPF_JMP | BPF_JEQ | BPF_K) {
            let target = (idx as isize + 1 + insn.off as isize) as usize;
            assert_eq!(target, exit_idx, "jump at {idx} missed exit");
        }
    }
}

#[test]
fn uid_program_jumps_land_on_exit() {
    let insns = uid_program(3);
    assert_eq!(insns.len(), 10);
    verify_jumps_land_on_exit(&insns);
}

#[test]
fn gated_uid_program_jumps_land_on_exit() {
    for slot in [CFG_DOT_V4, CFG_DOT_V6, CFG_DNS_V4, CFG_DNS_V6] {
        let insns = gated_uid_program(4, slot, 3);
        assert_eq!(insns.len(), 21);
        verify_jumps_land_on_exit(&insns);
    }
}

#[test]
fn sync_uids_removes_obsolete_entries_before_inserting_into_a_full_map() {
    let mut active = BTreeSet::from([10001, 10002]);
    let kernel = std::cell::RefCell::new(active.clone());
    let capacity = 2usize;
    let wanted = BTreeSet::from([10002, 10003]);
    sync_uid_set(
        &mut active,
        &wanted,
        |uid| {
            kernel.borrow_mut().remove(&uid);
            Ok(())
        },
        |uid| {
            let mut map = kernel.borrow_mut();
            if !map.contains(&uid) && map.len() >= capacity {
                return Err(io::Error::from_raw_os_error(libc::E2BIG));
            }
            map.insert(uid);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(active, wanted);
    assert_eq!(*kernel.borrow(), wanted);
}

#[test]
fn sync_uids_keeps_active_uids_in_sync_after_partial_failure() {
    // Partial insert failure after deletion: active_uids matches kernel.
    let mut active = BTreeSet::from([10001]);
    let kernel = std::cell::RefCell::new(active.clone());
    let capacity = 2usize;
    let err = sync_uid_set(
        &mut active,
        &BTreeSet::from([10002, 10003, 10004]),
        |uid| {
            kernel.borrow_mut().remove(&uid);
            Ok(())
        },
        |uid| {
            let mut map = kernel.borrow_mut();
            if !map.contains(&uid) && map.len() >= capacity {
                return Err(io::Error::from_raw_os_error(libc::E2BIG));
            }
            map.insert(uid);
            Ok(())
        },
    );
    assert!(err.is_err());
    assert_eq!(active, BTreeSet::from([10002, 10003]));
    assert_eq!(active, *kernel.borrow());

    // Partial delete failure: only successfully removed entries leave active_uids.
    let mut active = BTreeSet::from([10001, 10002, 10003]);
    let kernel = std::cell::RefCell::new(active.clone());
    let err = sync_uid_set(
        &mut active,
        &BTreeSet::new(),
        |uid| {
            if uid == 10002 {
                return Err(io::Error::from_raw_os_error(libc::EIO));
            }
            kernel.borrow_mut().remove(&uid);
            Ok(())
        },
        |_| Ok(()),
    );
    assert!(err.is_err());
    assert_eq!(active, BTreeSet::from([10002, 10003]));
    assert_eq!(active, *kernel.borrow());
}

#[test]
fn permanent_error_matches_only_bpf_map_errors_and_excludes_e2big() {
    for errno in [
        libc::EPERM,
        libc::EACCES,
        libc::EBADF,
        libc::EROFS,
        libc::EOPNOTSUPP,
        libc::EINVAL,
    ] {
        let err = map_error(io::Error::from_raw_os_error(errno)).context("updating xt_bpf map");
        assert!(
            is_permanent_error(&err),
            "BPF map errno {errno} should be permanent"
        );
        // Unwrapped non-BPF io::Error (e.g. netlink or quota gate) must not match.
        let non_bpf: anyhow::Error = Err::<(), _>(io::Error::from_raw_os_error(errno))
            .context("adding DNS fwmark rule")
            .unwrap_err();
        assert!(
            !is_permanent_error(&non_bpf),
            "non-BPF errno {errno} must not be classified as BPF rejection"
        );
    }
    for errno in [libc::E2BIG, libc::EIO, libc::EAGAIN] {
        let err = map_error(io::Error::from_raw_os_error(errno)).context("updating xt_bpf map");
        assert!(
            !is_permanent_error(&err),
            "errno {errno} should not be permanent"
        );
    }
}

fn sleep_raw_secs(secs: libc::time_t) {
    let req = libc::timespec {
        tv_sec: secs,
        tv_nsec: 0,
    };
    // SAFETY: async-signal-safe raw sleep inside forked test child.
    unsafe { libc::nanosleep(&raw const req, std::ptr::null_mut()) };
}

#[test]
fn loader_returns_descriptors_on_clean_exit() {
    let _guard = crate::test_forks::forking();
    let mut cleaned = false;
    let (read_fd, write_fd) = run_loader_with(
        Duration::from_secs(2),
        |sock| {
            let mut pipe_fds = [-1i32; 2];
            // SAFETY: raw syscall inside forked test child.
            if unsafe { libc::pipe(pipe_fds.as_mut_ptr()) } != 0 {
                return 1;
            }
            let sent = send_two_fds(sock, pipe_fds);
            // SAFETY: closing child's copies after sending.
            unsafe {
                libc::close(pipe_fds[0]);
                libc::close(pipe_fds[1]);
            }
            if sent.is_ok() { 0 } else { 2 }
        },
        || cleaned = true,
    )
    .unwrap();
    assert!(!cleaned);
    for fd in [read_fd.as_raw_fd(), write_fd.as_raw_fd()] {
        // SAFETY: querying close-on-exec flag of a valid descriptor owned by this test.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert!(flags >= 0 && (flags & libc::FD_CLOEXEC) != 0);
    }
    let byte = [0x5au8];
    // SAFETY: `write_fd` is a valid pipe write end returned by the helper.
    let wrote = unsafe { libc::write(write_fd.as_raw_fd(), byte.as_ptr().cast(), 1) };
    assert_eq!(wrote, 1);
    let mut got = [0u8; 1];
    // SAFETY: `read_fd` is the matching pipe read end returned by the helper.
    let read = unsafe { libc::read(read_fd.as_raw_fd(), got.as_mut_ptr().cast(), 1) };
    assert_eq!(read, 1);
    assert_eq!(got, byte);
}

#[test]
fn loader_reports_child_exit_code_when_socket_closes_early() {
    let _guard = crate::test_forks::forking();
    let mut cleaned = false;
    let err = run_loader_with(Duration::from_secs(2), |_sock| 23, || cleaned = true).unwrap_err();
    assert!(cleaned);
    let rendered = format!("{err:#}");
    assert!(
        rendered.contains("code 23"),
        "expected child exit code in error: {rendered}"
    );
}

#[test]
fn loader_bounds_wait_before_sending_descriptors() {
    let _guard = crate::test_forks::forking();
    let start = Instant::now();
    let mut cleaned = false;
    let err = run_loader_with(
        Duration::from_millis(100),
        |_sock| {
            sleep_raw_secs(10);
            0
        },
        || cleaned = true,
    )
    .unwrap_err();
    assert!(cleaned);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(format!("{err:#}").contains("timed out"));
    // Verify no unreaped child process remains.
    let mut status: libc::c_int = 0;
    // SAFETY: non-blocking wait for any leftover child under `test_forks::forking()` guard.
    let leftover = unsafe { libc::waitpid(-1, &raw mut status, libc::WNOHANG) };
    assert_eq!(leftover, -1);
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

#[test]
fn loader_bounds_wait_after_sending_descriptors() {
    let _guard = crate::test_forks::forking();
    let start = Instant::now();
    let mut cleaned = false;
    let err = run_loader_with(
        Duration::from_millis(100),
        |sock| {
            let mut pipe_fds = [-1i32; 2];
            // SAFETY: raw syscall inside forked test child.
            if unsafe { libc::pipe(pipe_fds.as_mut_ptr()) } != 0 {
                return 1;
            }
            let sent = send_two_fds(sock, pipe_fds);
            // SAFETY: closing child's copies after sending.
            unsafe {
                libc::close(pipe_fds[0]);
                libc::close(pipe_fds[1]);
            }
            if sent.is_err() {
                return 77;
            }
            sleep_raw_secs(10);
            0
        },
        || cleaned = true,
    )
    .unwrap_err();
    assert!(cleaned);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(format!("{err:#}").contains("timed out"));
    let mut status: libc::c_int = 0;
    // SAFETY: non-blocking wait for any leftover child under `test_forks::forking()` guard.
    let leftover = unsafe { libc::waitpid(-1, &raw mut status, libc::WNOHANG) };
    assert_eq!(leftover, -1);
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

fn send_fds(sock: RawFd, fds: &[RawFd]) -> io::Result<()> {
    let mut byte = [b'B'; 1];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let payload_len = std::mem::size_of_val(fds);
    // SAFETY: computing CMSG buffer size for `fds`.
    let cmsg_space = unsafe { libc::CMSG_SPACE(payload_len as u32) } as usize;
    let mut cbuf = vec![0u64; cmsg_space.div_ceil(8)];
    // SAFETY: zero-initializing `msghdr`.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cbuf.as_mut_ptr().cast();
    msg.msg_controllen = cmsg_space as _;
    // SAFETY: populating `SCM_RIGHTS` with `fds`.
    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&raw const msg);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(payload_len as u32) as _;
        std::ptr::copy_nonoverlapping(
            fds.as_ptr().cast::<u8>(),
            libc::CMSG_DATA(cmsg),
            payload_len,
        );
    }
    // SAFETY: `msg` and its pointed buffers stay alive across `sendmsg`.
    let sent = unsafe { libc::sendmsg(sock, &raw const msg, 0) };
    if sent < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[test]
fn recv_two_fds_rejects_partial_and_truncated_transfers_without_leaking_fds() {
    let _guard = crate::test_forks::forking();
    for send_count in [1usize, 3usize] {
        let mut sv = [-1i32; 2];
        // SAFETY: `sv` is a valid 2-element array for `socketpair`.
        let rc = unsafe {
            libc::socketpair(
                libc::AF_UNIX,
                libc::SOCK_STREAM | libc::SOCK_CLOEXEC,
                0,
                sv.as_mut_ptr(),
            )
        };
        assert_eq!(rc, 0);
        // SAFETY: both descriptors were returned by `socketpair`.
        let (rx, tx) = unsafe { (OwnedFd::from_raw_fd(sv[0]), OwnedFd::from_raw_fd(sv[1])) };
        let mut pipe_fds = [-1i32; 2];
        // SAFETY: creating a temporary non-blocking pipe to detect any leaked write-end copy.
        let prc = unsafe { libc::pipe2(pipe_fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) };
        assert_eq!(prc, 0);
        // SAFETY: wrapping pipe fds for RAII cleanup.
        let (p0, p1) = unsafe {
            (
                OwnedFd::from_raw_fd(pipe_fds[0]),
                OwnedFd::from_raw_fd(pipe_fds[1]),
            )
        };
        let payload = vec![p1.as_raw_fd(); send_count];
        send_fds(tx.as_raw_fd(), &payload).unwrap();
        // Drop the local write end so only the copies in the socket buffer remain.
        drop(p1);
        let err =
            recv_two_fds(rx.as_raw_fd(), Instant::now() + Duration::from_secs(1)).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("invalid map descriptors"),
            "unexpected err: {msg}"
        );
        if send_count == 3 {
            assert!(msg.contains("truncated=true"), "expected MSG_CTRUNC: {msg}");
        }
        // If every received write-end fd was closed, reading the non-blocking read end hits EOF (0).
        let mut byte = [0u8; 1];
        // SAFETY: `p0` is a valid non-blocking pipe read end owned by this test.
        let n = unsafe { libc::read(p0.as_raw_fd(), byte.as_mut_ptr().cast(), 1) };
        assert_eq!(
            n, 0,
            "received write-end fd leaked on validation failure (count={send_count})"
        );
    }
}

#[test]
fn remove_pin_paths_ignores_missing_and_reports_other_errors() {
    let dir = tempfile::tempdir().unwrap();
    let existing = dir.path().join("pin_a");
    let missing = dir.path().join("pin_missing");
    let blocker_dir = dir.path().join("pin_dir");
    std::fs::write(&existing, b"pin").unwrap();
    std::fs::create_dir(&blocker_dir).unwrap();
    std::fs::write(blocker_dir.join("child"), b"x").unwrap();

    let paths = [
        existing.to_str().unwrap(),
        missing.to_str().unwrap(),
        blocker_dir.to_str().unwrap(),
    ];
    let err = remove_pin_paths(&paths).unwrap_err();
    assert!(!existing.exists(), "removable pins must still be deleted");
    assert!(format!("{err:#}").contains("pin_dir"));

    std::fs::remove_dir_all(&blocker_dir).unwrap();
    remove_pin_paths(&paths).unwrap();
}
