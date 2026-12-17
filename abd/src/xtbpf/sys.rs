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

//! Low-level Linux BPF UAPI definitions, socket-filter bytecode builders,
//! SELinux context transition, and `SCM_RIGHTS` descriptor transfer.

#![allow(
    unsafe_code,
    reason = "BPF syscalls, SELinux context transition, and SCM_RIGHTS fd passing"
)]

use std::io;
use std::os::fd::{FromRawFd as _, OwnedFd, RawFd};
use std::time::Instant;

use anyhow::{Context as _, Result, bail};

const LICENSE_GPL: &[u8] = b"GPL\0";

// Linux BPF UAPI constants.
const BPF_MAP_CREATE: libc::c_long = 0;
const BPF_MAP_UPDATE_ELEM: libc::c_long = 2;
const BPF_MAP_DELETE_ELEM: libc::c_long = 3;
const BPF_PROG_LOAD: libc::c_long = 5;
const BPF_OBJ_PIN: libc::c_long = 6;
pub(super) const BPF_MAP_TYPE_HASH: u32 = 1;
pub(super) const BPF_MAP_TYPE_ARRAY: u32 = 2;
const BPF_PROG_TYPE_SOCKET_FILTER: u32 = 1;
const BPF_ANY: u64 = 0;

const BPF_FUNC_MAP_LOOKUP_ELEM: i32 = 1;
const BPF_FUNC_GET_SOCKET_UID: i32 = 47;

const BPF_LD: u8 = 0x00;
const BPF_LDX: u8 = 0x01;
const BPF_ST: u8 = 0x02;
const BPF_STX: u8 = 0x03;
pub(super) const BPF_JMP: u8 = 0x05;
const BPF_ALU64: u8 = 0x07;
const BPF_W: u8 = 0x00;
const BPF_DW: u8 = 0x18;
const BPF_IMM: u8 = 0x00;
const BPF_MEM: u8 = 0x60;
pub(super) const BPF_K: u8 = 0x00;
const BPF_X: u8 = 0x08;
const BPF_ADD: u8 = 0x00;
const BPF_MOV: u8 = 0xb0;
pub(super) const BPF_JEQ: u8 = 0x10;
const BPF_CALL: u8 = 0x80;
pub(super) const BPF_EXIT: u8 = 0x90;
const BPF_PSEUDO_MAP_FD: u8 = 1;

const R0: u8 = 0;
const R1: u8 = 1;
const R2: u8 = 2;
const R6: u8 = 6;
const R10: u8 = 10;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BpfInsn {
    pub(super) code: u8,
    regs: u8,
    pub(super) off: i16,
    imm: i32,
}

impl BpfInsn {
    const fn raw(code: u8, dst: u8, src: u8, off: i16, imm: i32) -> Self {
        Self {
            code,
            regs: ((src & 0x0f) << 4) | (dst & 0x0f),
            off,
            imm,
        }
    }
}

#[repr(C)]
struct MapCreateAttr {
    map_type: u32,
    key_size: u32,
    value_size: u32,
    max_entries: u32,
}

#[repr(C)]
struct MapElemAttr {
    map_fd: u32,
    pad: u32,
    key: u64,
    value: u64,
    flags: u64,
}

#[repr(C)]
struct ProgLoadAttr {
    prog_type: u32,
    insn_cnt: u32,
    insns: u64,
    license: u64,
}

#[repr(C)]
struct ObjPinAttr {
    pathname: u64,
    bpf_fd: u32,
    file_flags: u32,
}

/// Builds a `SOCKET_FILTER` that returns 1 iff `sk->sk_uid` is present in `uid_map`.
pub(super) fn uid_program(uid_map_fd: RawFd) -> [BpfInsn; 10] {
    [
        BpfInsn::raw(BPF_JMP | BPF_CALL, 0, 0, 0, BPF_FUNC_GET_SOCKET_UID),
        BpfInsn::raw(BPF_STX | BPF_W | BPF_MEM, R10, R0, -4, 0),
        BpfInsn::raw(
            BPF_LD | BPF_DW | BPF_IMM,
            R1,
            BPF_PSEUDO_MAP_FD,
            0,
            uid_map_fd,
        ),
        BpfInsn::raw(0, 0, 0, 0, 0),
        BpfInsn::raw(BPF_ALU64 | BPF_MOV | BPF_X, R2, R10, 0, 0),
        BpfInsn::raw(BPF_ALU64 | BPF_ADD | BPF_K, R2, 0, 0, -4),
        BpfInsn::raw(BPF_JMP | BPF_CALL, 0, 0, 0, BPF_FUNC_MAP_LOOKUP_ELEM),
        BpfInsn::raw(BPF_JMP | BPF_JEQ | BPF_K, R0, 0, 1, 0),
        BpfInsn::raw(BPF_ALU64 | BPF_MOV | BPF_K, R0, 0, 0, 1),
        BpfInsn::raw(BPF_JMP | BPF_EXIT, 0, 0, 0, 0),
    ]
}

/// Builds a `SOCKET_FILTER` that returns 1 iff `cfg_map[slot] != 0` and
/// `sk->sk_uid` is present in `uid_map`.
pub(super) fn gated_uid_program(cfg_map_fd: RawFd, slot: u32, uid_map_fd: RawFd) -> [BpfInsn; 21] {
    [
        BpfInsn::raw(BPF_ALU64 | BPF_MOV | BPF_X, R6, R1, 0, 0),
        BpfInsn::raw(BPF_ST | BPF_W | BPF_MEM, R10, 0, -8, slot as i32),
        BpfInsn::raw(
            BPF_LD | BPF_DW | BPF_IMM,
            R1,
            BPF_PSEUDO_MAP_FD,
            0,
            cfg_map_fd,
        ),
        BpfInsn::raw(0, 0, 0, 0, 0),
        BpfInsn::raw(BPF_ALU64 | BPF_MOV | BPF_X, R2, R10, 0, 0),
        BpfInsn::raw(BPF_ALU64 | BPF_ADD | BPF_K, R2, 0, 0, -8),
        BpfInsn::raw(BPF_JMP | BPF_CALL, 0, 0, 0, BPF_FUNC_MAP_LOOKUP_ELEM),
        BpfInsn::raw(BPF_JMP | BPF_JEQ | BPF_K, R0, 0, 12, 0),
        BpfInsn::raw(BPF_LDX | BPF_W | BPF_MEM, R0, R0, 0, 0),
        BpfInsn::raw(BPF_JMP | BPF_JEQ | BPF_K, R0, 0, 10, 0),
        BpfInsn::raw(BPF_ALU64 | BPF_MOV | BPF_X, R1, R6, 0, 0),
        BpfInsn::raw(BPF_JMP | BPF_CALL, 0, 0, 0, BPF_FUNC_GET_SOCKET_UID),
        BpfInsn::raw(BPF_STX | BPF_W | BPF_MEM, R10, R0, -4, 0),
        BpfInsn::raw(
            BPF_LD | BPF_DW | BPF_IMM,
            R1,
            BPF_PSEUDO_MAP_FD,
            0,
            uid_map_fd,
        ),
        BpfInsn::raw(0, 0, 0, 0, 0),
        BpfInsn::raw(BPF_ALU64 | BPF_MOV | BPF_X, R2, R10, 0, 0),
        BpfInsn::raw(BPF_ALU64 | BPF_ADD | BPF_K, R2, 0, 0, -4),
        BpfInsn::raw(BPF_JMP | BPF_CALL, 0, 0, 0, BPF_FUNC_MAP_LOOKUP_ELEM),
        BpfInsn::raw(BPF_JMP | BPF_JEQ | BPF_K, R0, 0, 1, 0),
        BpfInsn::raw(BPF_ALU64 | BPF_MOV | BPF_K, R0, 0, 0, 1),
        BpfInsn::raw(BPF_JMP | BPF_EXIT, 0, 0, 0, 0),
    ]
}

pub(super) fn setcon(ctx: &[u8]) -> io::Result<()> {
    let path = b"/proc/self/attr/current\0";
    // SAFETY: `path` is NUL-terminated; opening our own SELinux attr file.
    let fd = unsafe { libc::open(path.as_ptr().cast(), libc::O_WRONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `ctx` is valid for its full length including trailing NUL.
    let written = unsafe { libc::write(fd, ctx.as_ptr().cast(), ctx.len()) };
    let err = io::Error::last_os_error();
    // SAFETY: closing the descriptor opened above.
    unsafe { libc::close(fd) };
    if written < 0 { Err(err) } else { Ok(()) }
}

fn bpf_syscall<T>(cmd: libc::c_long, attr: &T) -> io::Result<i32> {
    // SAFETY: `attr` is a `#[repr(C)]` BPF attribute struct whose size is passed accurately.
    let r = unsafe {
        libc::syscall(
            libc::SYS_bpf,
            cmd,
            std::ptr::from_ref(attr),
            size_of::<T>() as u32,
        )
    };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r as i32)
    }
}

pub(super) fn create_map(
    map_type: u32,
    key_size: u32,
    value_size: u32,
    max_entries: u32,
) -> io::Result<RawFd> {
    let attr = MapCreateAttr {
        map_type,
        key_size,
        value_size,
        max_entries,
    };
    bpf_syscall(BPF_MAP_CREATE, &attr)
}

pub(super) fn load_socket_filter(insns: &[BpfInsn]) -> io::Result<RawFd> {
    let attr = ProgLoadAttr {
        prog_type: BPF_PROG_TYPE_SOCKET_FILTER,
        insn_cnt: insns.len() as u32,
        insns: insns.as_ptr() as u64,
        license: LICENSE_GPL.as_ptr() as u64,
    };
    bpf_syscall(BPF_PROG_LOAD, &attr)
}

pub(super) fn pin_object(path_nul: &[u8], fd: RawFd) -> io::Result<()> {
    let attr = ObjPinAttr {
        pathname: path_nul.as_ptr() as u64,
        bpf_fd: fd as u32,
        file_flags: 0,
    };
    bpf_syscall(BPF_OBJ_PIN, &attr).map(drop)
}

pub(super) fn map_update_u8(map_fd: RawFd, key: u32, val: u8) -> io::Result<()> {
    let attr = MapElemAttr {
        map_fd: map_fd as u32,
        pad: 0,
        key: std::ptr::from_ref(&key) as u64,
        value: std::ptr::from_ref(&val) as u64,
        flags: BPF_ANY,
    };
    bpf_syscall(BPF_MAP_UPDATE_ELEM, &attr).map(drop)
}

pub(super) fn map_update_u32(map_fd: RawFd, key: u32, val: u32) -> io::Result<()> {
    let attr = MapElemAttr {
        map_fd: map_fd as u32,
        pad: 0,
        key: std::ptr::from_ref(&key) as u64,
        value: std::ptr::from_ref(&val) as u64,
        flags: BPF_ANY,
    };
    bpf_syscall(BPF_MAP_UPDATE_ELEM, &attr).map(drop)
}

pub(super) fn map_delete_u32(map_fd: RawFd, key: u32) -> io::Result<()> {
    let attr = MapElemAttr {
        map_fd: map_fd as u32,
        pad: 0,
        key: std::ptr::from_ref(&key) as u64,
        value: 0,
        flags: 0,
    };
    match bpf_syscall(BPF_MAP_DELETE_ELEM, &attr) {
        Ok(_) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(()),
        Err(e) => Err(e),
    }
}

pub(super) fn wait_readable(fd: RawFd, deadline: Instant) -> io::Result<()> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "timed out"));
        }
        let timeout_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid 1-element `pollfd` array.
        let n = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
        if n > 0 {
            return Ok(());
        }
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "timed out"));
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

pub(super) fn send_two_fds(sock: RawFd, fds: [RawFd; 2]) -> io::Result<()> {
    let mut byte = [b'B'; 1];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    // SAFETY: computing CMSG buffer size for two `RawFd` values.
    let cmsg_space = unsafe { libc::CMSG_SPACE(size_of::<[RawFd; 2]>() as u32) } as usize;
    let mut cbuf = [0u64; 8];
    if cmsg_space > size_of_val(&cbuf) {
        return Err(io::Error::from_raw_os_error(libc::ENOMEM));
    }
    // SAFETY: zero-initializing `msghdr` is valid for all target platforms.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cbuf.as_mut_ptr().cast();
    msg.msg_controllen = cmsg_space as _;
    // SAFETY: `msg` has a properly sized `msg_control` buffer for one `SCM_RIGHTS` cmsg.
    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&raw const msg);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(size_of::<[RawFd; 2]>() as u32) as _;
        std::ptr::copy_nonoverlapping(
            fds.as_ptr().cast::<u8>(),
            libc::CMSG_DATA(cmsg),
            size_of::<[RawFd; 2]>(),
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

pub(super) fn recv_two_fds(sock: RawFd, deadline: Instant) -> Result<(OwnedFd, OwnedFd)> {
    let mut byte = [0u8; 1];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    // SAFETY: computing CMSG buffer size for two `RawFd` values.
    let cmsg_space = unsafe { libc::CMSG_SPACE(size_of::<[RawFd; 2]>() as u32) } as usize;
    let mut cbuf = [0u64; 8];
    if cmsg_space > size_of_val(&cbuf) {
        bail!("control buffer too small");
    }
    // SAFETY: zero-initializing `msghdr` is valid for all target platforms.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cbuf.as_mut_ptr().cast();
    let n = loop {
        wait_readable(sock, deadline).context("waiting for bpfloader map descriptors")?;
        msg.msg_controllen = cmsg_space as _;
        // SAFETY: `msg` and its buffers are valid; `MSG_CMSG_CLOEXEC` marks received fds
        // close-on-exec and `MSG_DONTWAIT` guards against spurious `poll` wakeups.
        let n = unsafe {
            libc::recvmsg(
                sock,
                &raw mut msg,
                libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT,
            )
        };
        if n < 0 {
            let err = io::Error::last_os_error();
            if matches!(
                err.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ) {
                continue;
            }
            return Err(err).context("recvmsg map descriptors");
        }
        break n;
    };
    if n == 0 {
        bail!("bpfloader helper closed socket without sending map descriptors");
    }
    let mut fds = Vec::new();
    // SAFETY: iterating valid control messages in `msg`; every received fd is
    // immediately wrapped in `OwnedFd` so validation failures cannot leak fds.
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&raw const msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let header_len = libc::CMSG_LEN(0) as usize;
                let data_len = ((*cmsg).cmsg_len as usize).saturating_sub(header_len);
                let count = data_len / size_of::<RawFd>();
                let data = libc::CMSG_DATA(cmsg);
                for idx in 0..count {
                    let mut fd: RawFd = -1;
                    std::ptr::copy_nonoverlapping(
                        data.add(idx * size_of::<RawFd>()),
                        (&raw mut fd).cast::<u8>(),
                        size_of::<RawFd>(),
                    );
                    if fd >= 0 {
                        fds.push(OwnedFd::from_raw_fd(fd));
                    }
                }
            }
            cmsg = libc::CMSG_NXTHDR(&raw const msg, cmsg);
        }
    }
    if (msg.msg_flags & libc::MSG_CTRUNC) != 0 || fds.len() != 2 {
        bail!(
            "bpfloader helper returned invalid map descriptors (count={}, truncated={})",
            fds.len(),
            (msg.msg_flags & libc::MSG_CTRUNC) != 0
        );
    }
    let mut iter = fds.into_iter();
    Ok((iter.next().unwrap(), iter.next().unwrap()))
}

pub(super) fn pidfd_open(pid: libc::pid_t) -> io::Result<OwnedFd> {
    // SAFETY: `pid` is the live or un-reaped child we forked; `pidfd_open` is
    // available on GKI 5.10+ (and already required by `lifecycle.rs`).
    let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0 as libc::c_uint) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a valid descriptor returned by `pidfd_open`.
    Ok(unsafe { OwnedFd::from_raw_fd(raw as RawFd) })
}

pub(super) fn pidfd_send_signal(pidfd: RawFd, sig: libc::c_int) -> io::Result<()> {
    // SAFETY: sending `sig` to the process referenced by `pidfd` with null `siginfo_t`.
    let r = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            pidfd,
            sig,
            std::ptr::null::<libc::siginfo_t>(),
            0 as libc::c_uint,
        )
    };
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
