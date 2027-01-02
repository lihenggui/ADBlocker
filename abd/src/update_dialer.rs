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

//! Root-side client for `abd update --app-dialer`.
//!
//! Connects to the companion app's one-shot abstract `SOCK_SEQPACKET` socket,
//! authenticates the peer by `SO_PEERCRED` before sending the session token,
//! and receives connected TCP sockets via `SCM_RIGHTS`.

#![allow(
    unsafe_code,
    reason = "Unix abstract socket, SO_PEERCRED, SCM_RIGHTS, and stdin polling"
)]

use std::collections::HashMap;
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use abd_engine::update::dialer_wire::{
    Bootstrap, DIAL_RPC_TIMEOUT, DialStatus, HANDSHAKE_ACK, HANDSHAKE_TIMEOUT, MAX_BOOTSTRAP_LINE,
    MAX_IN_FLIGHT, decode_response, encode_handshake, encode_request, parse_bootstrap,
};
use abd_engine::update::{DialError, RequiredDial};
use anyhow::{Context as _, Result, bail, ensure};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc, oneshot};

struct DialRequest {
    id: u32,
    packet: Vec<u8>,
    reply: oneshot::Sender<Result<TcpStream, DialError>>,
}

/// Authenticated connection to the companion app's update dialer.
pub struct Client {
    tx: mpsc::Sender<DialRequest>,
    next_id: AtomicU32,
    permits: Arc<Semaphore>,
}

impl Client {
    /// Connects to `bootstrap.socket_name`, checks `SO_PEERCRED` against
    /// `expected_uid` before transmitting the session token, and starts the
    /// background IPC driver on the current Tokio runtime.
    pub async fn connect(bootstrap: &Bootstrap, expected_uid: u32) -> Result<Arc<Self>> {
        let sock =
            connect_seqpacket(&bootstrap.socket_name).context("connecting to app update dialer")?;
        let peer = peer_uid(sock.as_raw_fd()).context("reading app dialer peer credentials")?;
        ensure!(
            peer == expected_uid,
            "app update dialer peer identity mismatch"
        );
        // SAFETY: `sock` is an `OwnedFd` exclusively owning the non-blocking descriptor.
        let async_sock =
            unsafe { AsyncFd::register(sock) }.context("registering app dialer socket")?;
        tokio::time::timeout(
            HANDSHAKE_TIMEOUT,
            complete_handshake(&async_sock, &bootstrap.token),
        )
        .await
        .map_err(|_| anyhow::anyhow!("app update dialer handshake timed out"))??;

        let (tx, rx) = mpsc::channel(MAX_IN_FLIGHT);
        tokio::spawn(drive_socket(async_sock, rx));
        Ok(Arc::new(Self {
            tx,
            next_id: AtomicU32::new(1),
            permits: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
        }))
    }

    pub fn required_dial(self: &Arc<Self>) -> RequiredDial {
        let client = Arc::clone(self);
        Arc::new(move |host, port| {
            let client = Arc::clone(&client);
            Box::pin(async move { client.dial(&host, port).await })
        })
    }

    async fn dial(&self, host: &str, port: u16) -> Result<TcpStream, DialError> {
        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|_| DialError::Connect(io::Error::other("app dialer closed")))?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let packet = encode_request(id, host, port)
            .ok_or_else(|| DialError::Connect(io::Error::other("invalid dial target")))?;
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(DialRequest {
                id,
                packet,
                reply: reply_tx,
            })
            .await
            .map_err(|_| DialError::Connect(io::Error::other("app dialer disconnected")))?;
        match tokio::time::timeout(DIAL_RPC_TIMEOUT, reply_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(DialError::Connect(io::Error::other(
                "app dialer disconnected",
            ))),
            Err(_) => Err(DialError::Timeout(io::Error::new(
                io::ErrorKind::TimedOut,
                "app dialer timed out",
            ))),
        }
    }
}

/// Reads the single bootstrap line from `fd` without buffering past `\n`.
pub fn read_bootstrap(fd: RawFd) -> Result<Bootstrap> {
    read_bootstrap_with_timeout(fd, HANDSHAKE_TIMEOUT)
}

fn read_bootstrap_with_timeout(fd: RawFd, timeout: Duration) -> Result<Bootstrap> {
    let deadline = Instant::now() + timeout;
    let mut line = Vec::with_capacity(128);
    while line.len() < MAX_BOOTSTRAP_LINE {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(
            !remaining.is_zero(),
            "timed out waiting for app dialer bootstrap"
        );
        let wait_ms = remaining.as_millis().min(i32::MAX as u128) as i32;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid single-element pollfd array.
        let ready = unsafe { libc::poll(&raw mut pfd, 1, wait_ms) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err).context("polling app dialer bootstrap");
        }
        ensure!(ready > 0, "timed out waiting for app dialer bootstrap");
        let mut byte = 0u8;
        // SAFETY: reads one byte from an open descriptor into a valid buffer.
        let n = unsafe { libc::read(fd, (&raw mut byte).cast(), 1) };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err).context("reading app dialer bootstrap");
        }
        ensure!(n > 0, "app dialer bootstrap ended before newline");
        line.push(byte);
        if byte == b'\n' {
            let text = std::str::from_utf8(&line).context("invalid app dialer bootstrap")?;
            return parse_bootstrap(text).context("malformed app dialer bootstrap");
        }
    }
    bail!("app dialer bootstrap exceeded size limit");
}

/// Watches `fd` for EOF without spawning a blocking thread.
///
/// Must be created only after [`read_bootstrap`] finishes reading stdin,
/// because setting `O_NONBLOCK` on a duplicated descriptor updates the shared
/// open file description.
pub struct EofMonitor(AsyncFd<OwnedFd>);

impl EofMonitor {
    pub fn new(fd: RawFd) -> Result<Self> {
        let dup = dup_nonblocking(fd).context("duplicating stdin for cancellation")?;
        // SAFETY: `dup` is an `OwnedFd` exclusively owning the non-blocking descriptor.
        let async_fd = unsafe { AsyncFd::register_with_interest(dup, Interest::READABLE) }
            .context("registering stdin for cancellation")?;
        Ok(Self(async_fd))
    }

    pub async fn wait(self) {
        let mut scratch = [0u8; 64];
        loop {
            let Ok(mut guard) = self.0.readable().await else {
                return;
            };
            // SAFETY: reads from an owned non-blocking fd into a valid stack buffer.
            let n = unsafe {
                libc::read(
                    self.0.as_raw_fd(),
                    scratch.as_mut_ptr().cast(),
                    scratch.len(),
                )
            };
            if n == 0 {
                return;
            }
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::WouldBlock {
                    guard.clear_ready();
                    continue;
                }
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
        }
    }
}

fn dup_nonblocking(fd: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: `F_DUPFD_CLOEXEC` duplicates an open fd with CLOEXEC set.
    let dup = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if dup < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `dup` is a freshly duplicated open descriptor owned by us.
    let owned = unsafe { OwnedFd::from_raw_fd(dup) };
    set_nonblocking(owned.as_raw_fd())?;
    Ok(owned)
}

async fn complete_handshake(sock: &AsyncFd<OwnedFd>, token: &[u8; 32]) -> Result<()> {
    let hello = encode_handshake(token);
    send_packet(sock, &hello)
        .await
        .context("sending app dialer handshake")?;
    let mut buf = [0u8; 16];
    let (n, unexpected_fd) = recv_packet(sock, &mut buf)
        .await
        .context("reading app dialer handshake ack")?;
    ensure!(
        unexpected_fd.is_none(),
        "app update dialer sent unexpected descriptor during handshake"
    );
    ensure!(
        n == HANDSHAKE_ACK.len() && &buf[..n] == HANDSHAKE_ACK,
        "app update dialer rejected handshake"
    );
    Ok(())
}

async fn drive_socket(sock: AsyncFd<OwnedFd>, mut rx: mpsc::Receiver<DialRequest>) {
    let mut pending: HashMap<u32, oneshot::Sender<Result<TcpStream, DialError>>> = HashMap::new();
    let mut buf = [0u8; 64];
    loop {
        tokio::select! {
            req = rx.recv() => {
                let Some(req) = req else { break };
                pending.retain(|_, tx| !tx.is_closed());
                if pending.len() >= MAX_IN_FLIGHT {
                    let _ = req.reply.send(Err(DialError::Connect(io::Error::other("app dialer busy"))));
                    continue;
                }
                if send_packet(&sock, &req.packet).await.is_err() {
                    let _ = req.reply.send(Err(DialError::Connect(io::Error::other("app dialer write failed"))));
                    break;
                }
                pending.insert(req.id, req.reply);
            }
            res = recv_packet(&sock, &mut buf) => {
                let Ok((n, fd)) = res else { break };
                if n == 0 {
                    break;
                }
                let Some((id, status)) = decode_response(&buf[..n]) else {
                    break;
                };
                if status != DialStatus::Ok && fd.is_some() {
                    break;
                }
                if let Some(reply) = pending.remove(&id) {
                    let outcome = match (status, fd) {
                        (DialStatus::Ok, Some(fd)) => verify_tcp_stream(fd).map_err(DialError::Connect),
                        (DialStatus::Ok, None) => Err(DialError::Connect(io::Error::other("app dialer sent no socket"))),
                        (other, _) => Err(other.into_error()),
                    };
                    let _ = reply.send(outcome);
                }
            }
        }
    }
}

async fn send_packet(sock: &AsyncFd<OwnedFd>, packet: &[u8]) -> io::Result<()> {
    loop {
        let mut guard = sock.writable().await?;
        // SAFETY: `packet` is a valid slice sent on an owned SEQPACKET fd.
        let n = unsafe {
            libc::send(
                sock.as_raw_fd(),
                packet.as_ptr().cast(),
                packet.len(),
                libc::MSG_NOSIGNAL,
            )
        };
        if n >= 0 {
            if n as usize == packet.len() {
                return Ok(());
            }
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "truncated seqpacket send",
            ));
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::WouldBlock {
            guard.clear_ready();
            continue;
        }
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

async fn recv_packet(
    sock: &AsyncFd<OwnedFd>,
    buf: &mut [u8],
) -> io::Result<(usize, Option<OwnedFd>)> {
    loop {
        let mut guard = sock.readable().await?;
        match try_recv_with_fd(sock.as_raw_fd(), buf) {
            Ok(result) => return Ok(result),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => guard.clear_ready(),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

fn try_recv_with_fd(fd: RawFd, buf: &mut [u8]) -> io::Result<(usize, Option<OwnedFd>)> {
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    // `u64` guarantees alignment for `libc::cmsghdr` on 32- and 64-bit targets.
    let mut cbuf = [0u64; 8];
    // SAFETY: zeroed msghdr initialized with valid aligned stack buffers.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cbuf.as_mut_ptr().cast();
    msg.msg_controllen = size_of_val(&cbuf) as _;
    // SAFETY: `msg` references valid stack buffers for the duration of `recvmsg`.
    let n = unsafe { libc::recvmsg(fd, &raw mut msg, libc::MSG_CMSG_CLOEXEC) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let received_fd = extract_single_fd(&msg);
    if (msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC)) != 0 {
        drop(received_fd);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "truncated app dialer message",
        ));
    }
    Ok((n as usize, received_fd?))
}

fn extract_single_fd(msg: &libc::msghdr) -> io::Result<Option<OwnedFd>> {
    let mut first = None;
    let mut extra = false;
    // SAFETY: iterates over kernel-populated cmsghdr records within `msg_control`.
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let data_len = (*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                let count = data_len / size_of::<RawFd>();
                let ptr = libc::CMSG_DATA(cmsg);
                for i in 0..count {
                    let mut raw: RawFd = -1;
                    std::ptr::copy_nonoverlapping(
                        ptr.add(i * size_of::<RawFd>()),
                        (&raw mut raw).cast(),
                        size_of::<RawFd>(),
                    );
                    if raw >= 0 {
                        let owned = OwnedFd::from_raw_fd(raw);
                        if first.is_none() {
                            first = Some(owned);
                        } else {
                            extra = true;
                        }
                    }
                }
            }
            cmsg = libc::CMSG_NXTHDR(msg, cmsg);
        }
    }
    if extra {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "app dialer sent multiple descriptors",
        ));
    }
    Ok(first)
}

fn verify_tcp_stream(fd: OwnedFd) -> io::Result<TcpStream> {
    let raw = fd.as_raw_fd();
    let sock_type = getsockopt_i32(raw, libc::SOL_SOCKET, libc::SO_TYPE)?;
    let domain = getsockopt_i32(raw, libc::SOL_SOCKET, libc::SO_DOMAIN)?;
    let protocol = getsockopt_i32(raw, libc::SOL_SOCKET, libc::SO_PROTOCOL)?;
    if sock_type != libc::SOCK_STREAM
        || (domain != libc::AF_INET && domain != libc::AF_INET6)
        || (protocol != libc::IPPROTO_TCP && protocol != 0)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "received descriptor is not a TCP socket",
        ));
    }
    // SAFETY: zeroed sockaddr_storage is valid.
    let mut peer: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
    let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    // SAFETY: `peer` is a valid sockaddr_storage with matching `len`.
    if unsafe { libc::getpeername(raw, (&raw mut peer).cast(), &raw mut len) } != 0 {
        return Err(io::Error::last_os_error());
    }
    set_nonblocking(raw)?;
    let std_stream = std::net::TcpStream::from(fd);
    TcpStream::from_std(std_stream)
}

fn getsockopt_i32(fd: RawFd, level: i32, opt: i32) -> io::Result<i32> {
    let mut val: i32 = 0;
    let mut len = size_of::<i32>() as libc::socklen_t;
    // SAFETY: `val` is a stack i32 with matching `len`.
    let r = unsafe { libc::getsockopt(fd, level, opt, (&raw mut val).cast(), &raw mut len) };
    if r == 0 {
        Ok(val)
    } else {
        Err(io::Error::last_os_error())
    }
}

fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    // SAFETY: standard fcntl get/set on a valid fd.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: preserves existing flags and enables `O_NONBLOCK`.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn connect_seqpacket(name: &str) -> io::Result<OwnedFd> {
    // SAFETY: creates a non-blocking CLOEXEC Unix SEQPACKET socket.
    let raw = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a newly created open fd.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let (addr, len) = make_abstract_addr(name)?;
    // SAFETY: `addr` is a valid sockaddr_un with computed length `len`.
    let r = unsafe { libc::connect(fd.as_raw_fd(), (&raw const addr).cast(), len) };
    if r < 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINPROGRESS) {
            return Err(err);
        }
    }
    Ok(fd)
}

fn peer_uid(fd: RawFd) -> io::Result<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` is a valid ucred with matching `len`.
    let r = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &raw mut len,
        )
    };
    if r == 0 {
        Ok(cred.uid)
    } else {
        Err(io::Error::last_os_error())
    }
}

fn make_abstract_addr(name: &str) -> io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    let bytes = name.as_bytes();
    // SAFETY: zeroed sockaddr_un is valid.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || 1 + bytes.len() > addr.sun_path.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid abstract socket name",
        ));
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    addr.sun_path[0] = 0;
    for (slot, &b) in addr.sun_path[1..1 + bytes.len()].iter_mut().zip(bytes) {
        *slot = b as libc::c_char;
    }
    let len =
        (std::mem::offset_of!(libc::sockaddr_un, sun_path) + 1 + bytes.len()) as libc::socklen_t;
    Ok((addr, len))
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use abd_engine::update::dialer_wire::{
        TOKEN_LEN, decode_request, encode_response, format_bootstrap, verify_handshake,
    };
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    fn bind_test_listener(name: &str) -> OwnedFd {
        // SAFETY: test listener socket.
        let raw =
            unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) };
        assert!(raw >= 0);
        // SAFETY: newly created fd.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let (addr, len) = make_abstract_addr(name).unwrap();
        // SAFETY: `addr` is a valid sockaddr_un with computed `len`.
        let bound = unsafe { libc::bind(fd.as_raw_fd(), (&raw const addr).cast(), len) };
        assert_eq!(bound, 0);
        // SAFETY: valid bound listener fd.
        let listening = unsafe { libc::listen(fd.as_raw_fd(), 4) };
        assert_eq!(listening, 0);
        fd
    }

    fn send_with_fds(sock: RawFd, payload: &[u8], fds: &[RawFd]) {
        let mut iov = libc::iovec {
            iov_base: payload.as_ptr().cast_mut().cast(),
            iov_len: payload.len(),
        };
        let mut cbuf = [0u64; 8];
        // SAFETY: zeroed msghdr initialized with valid aligned buffers.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &raw mut iov;
        msg.msg_iovlen = 1;
        if !fds.is_empty() {
            let bytes = size_of_val(fds);
            // SAFETY: populating SCM_RIGHTS control buffer for `fds`.
            unsafe {
                msg.msg_control = cbuf.as_mut_ptr().cast();
                msg.msg_controllen = libc::CMSG_SPACE(bytes as u32) as _;
                let cmsg = libc::CMSG_FIRSTHDR(&msg);
                (*cmsg).cmsg_level = libc::SOL_SOCKET;
                (*cmsg).cmsg_type = libc::SCM_RIGHTS;
                (*cmsg).cmsg_len = libc::CMSG_LEN(bytes as u32) as _;
                std::ptr::copy_nonoverlapping(
                    fds.as_ptr().cast::<u8>(),
                    libc::CMSG_DATA(cmsg),
                    bytes,
                );
            }
        }
        // SAFETY: `msg` points to valid buffers for `sendmsg`.
        let n = unsafe { libc::sendmsg(sock, &msg, libc::MSG_NOSIGNAL) };
        assert_eq!(n as usize, payload.len());
    }

    fn send_with_fd(sock: RawFd, payload: &[u8], fd: Option<RawFd>) {
        match fd {
            Some(raw) => send_with_fds(sock, payload, &[raw]),
            None => send_with_fds(sock, payload, &[]),
        }
    }

    #[tokio::test]
    async fn app_dialer_client_passes_connected_tcp_fd_and_maps_errors() {
        let tcp_server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = tcp_server.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut conn, _) = tcp_server.accept().await.unwrap();
            let mut buf = [0u8; 4];
            conn.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"ping");
            conn.write_all(b"pong").await.unwrap();
        });

        let name = format!("abd-client-test-{}-ok", std::process::id());
        let token = [0x5a; TOKEN_LEN];
        let listener = bind_test_listener(&name);
        // SAFETY: geteuid cannot fail.
        let my_uid = unsafe { libc::geteuid() };

        let server = std::thread::spawn(move || {
            // SAFETY: valid listening socket.
            let cli = unsafe {
                libc::accept4(
                    listener.as_raw_fd(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_CLOEXEC,
                )
            };
            assert!(cli >= 0);
            // SAFETY: freshly accepted fd.
            let cli = unsafe { OwnedFd::from_raw_fd(cli) };
            let mut hello = [0u8; 64];
            // SAFETY: valid stack buffer.
            let n =
                unsafe { libc::recv(cli.as_raw_fd(), hello.as_mut_ptr().cast(), hello.len(), 0) };
            assert!(verify_handshake(&hello[..n as usize], &token));
            send_with_fd(cli.as_raw_fd(), HANDSHAKE_ACK, None);

            let mut req_buf = [0u8; 512];
            for _ in 0..2 {
                // SAFETY: valid stack buffer.
                let n = unsafe {
                    libc::recv(
                        cli.as_raw_fd(),
                        req_buf.as_mut_ptr().cast(),
                        req_buf.len(),
                        0,
                    )
                };
                assert!(n > 0);
                let (id, host, port) = decode_request(&req_buf[..n as usize]).unwrap();
                if host == "127.0.0.1" {
                    let stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
                    let resp = encode_response(id, DialStatus::Ok);
                    send_with_fd(cli.as_raw_fd(), &resp, Some(stream.as_raw_fd()));
                } else {
                    let resp = encode_response(id, DialStatus::Dns);
                    send_with_fd(cli.as_raw_fd(), &resp, None);
                }
            }
        });

        let bootstrap = Bootstrap {
            socket_name: name,
            token,
        };
        let client = Client::connect(&bootstrap, my_uid).await.unwrap();
        let dial = client.required_dial();

        let mut stream = dial("127.0.0.1".into(), target_port).await.unwrap();
        stream.write_all(b"ping").await.unwrap();
        let mut reply = [0u8; 4];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"pong");

        let dns_err = dial("nxdomain.invalid".into(), 443).await.unwrap_err();
        assert!(matches!(dns_err, DialError::Dns(_)));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn app_dialer_rejects_mismatched_peer_uid_before_sending_token() {
        let name = format!("abd-client-test-{}-uid", std::process::id());
        let token = [0x99; TOKEN_LEN];
        let listener = bind_test_listener(&name);
        // SAFETY: geteuid cannot fail.
        let wrong_uid = unsafe { libc::geteuid() }.wrapping_add(1);

        let server = std::thread::spawn(move || {
            // SAFETY: valid listening socket.
            let cli = unsafe {
                libc::accept4(
                    listener.as_raw_fd(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_CLOEXEC,
                )
            };
            assert!(cli >= 0);
            // SAFETY: accepted fd.
            let cli = unsafe { OwnedFd::from_raw_fd(cli) };
            let mut buf = [0u8; 64];
            // SAFETY: valid stack buffer.
            let n = unsafe { libc::recv(cli.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
            assert_eq!(n, 0, "token must never be sent to an unverified peer");
        });

        let bootstrap = Bootstrap {
            socket_name: name,
            token,
        };
        assert!(Client::connect(&bootstrap, wrong_uid).await.is_err());
        server.join().unwrap();
    }

    #[tokio::test]
    async fn bootstrap_reader_and_eof_waiter_preserve_open_stdin() {
        let mut fds = [0 as RawFd; 2];
        // SAFETY: valid 2-element pipe fd array.
        assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
        // SAFETY: freshly created pipe fds.
        let (read_end, write_end) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        let token = [0x11; TOKEN_LEN];
        let line = format_bootstrap("abd-dialer-0123456789abcdef", &token);
        let mut writer = std::fs::File::from(write_end);
        writer.write_all(line.as_bytes()).unwrap();
        writer.flush().unwrap();

        let parsed =
            read_bootstrap_with_timeout(read_end.as_raw_fd(), Duration::from_secs(2)).unwrap();
        assert_eq!(parsed.token, token);

        let monitor = EofMonitor::new(read_end.as_raw_fd()).unwrap();
        let eof = tokio::spawn(monitor.wait());
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!eof.is_finished());
        drop(writer);
        tokio::time::timeout(Duration::from_secs(2), eof)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn app_dialer_client_handles_out_of_order_replies_and_rejects_unexpected_fds() {
        let tcp_server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = tcp_server.local_addr().unwrap().port();
        tokio::spawn(async move {
            let _ = tcp_server.accept().await;
        });

        let name = format!("abd-client-test-{}-ooo", std::process::id());
        let token = [0x33; TOKEN_LEN];
        let listener = bind_test_listener(&name);
        // SAFETY: geteuid cannot fail.
        let my_uid = unsafe { libc::geteuid() };

        let server = std::thread::spawn(move || {
            // SAFETY: valid listening socket.
            let cli = unsafe {
                libc::accept4(
                    listener.as_raw_fd(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_CLOEXEC,
                )
            };
            assert!(cli >= 0);
            // SAFETY: freshly accepted fd.
            let cli = unsafe { OwnedFd::from_raw_fd(cli) };
            let mut hello = [0u8; 64];
            // SAFETY: valid stack buffer.
            let n =
                unsafe { libc::recv(cli.as_raw_fd(), hello.as_mut_ptr().cast(), hello.len(), 0) };
            assert!(verify_handshake(&hello[..n as usize], &token));
            send_with_fd(cli.as_raw_fd(), HANDSHAKE_ACK, None);

            let mut req1 = [0u8; 512];
            let mut req2 = [0u8; 512];
            // SAFETY: valid stack buffers.
            let n1 =
                unsafe { libc::recv(cli.as_raw_fd(), req1.as_mut_ptr().cast(), req1.len(), 0) };
            // SAFETY: valid stack buffers.
            let n2 =
                unsafe { libc::recv(cli.as_raw_fd(), req2.as_mut_ptr().cast(), req2.len(), 0) };
            let (id1, _, p1) = decode_request(&req1[..n1 as usize]).unwrap();
            let (id2, _, _) = decode_request(&req2[..n2 as usize]).unwrap();
            // Reply out of order: id2 fails with Timeout, then id1 succeeds with TCP fd.
            send_with_fd(
                cli.as_raw_fd(),
                &encode_response(id2, DialStatus::Timeout),
                None,
            );
            let stream = std::net::TcpStream::connect(("127.0.0.1", p1)).unwrap();
            send_with_fd(
                cli.as_raw_fd(),
                &encode_response(id1, DialStatus::Ok),
                Some(stream.as_raw_fd()),
            );

            // Third request receives an unexpected fd on an error frame; client must drop session.
            let mut req3 = [0u8; 512];
            // SAFETY: valid stack buffer.
            let n3 =
                unsafe { libc::recv(cli.as_raw_fd(), req3.as_mut_ptr().cast(), req3.len(), 0) };
            if n3 > 0 {
                let (id3, _, _) = decode_request(&req3[..n3 as usize]).unwrap();
                send_with_fd(
                    cli.as_raw_fd(),
                    &encode_response(id3, DialStatus::Connect),
                    Some(stream.as_raw_fd()),
                );
            }
        });

        let client = Client::connect(
            &Bootstrap {
                socket_name: name,
                token,
            },
            my_uid,
        )
        .await
        .unwrap();
        let dial = client.required_dial();
        let (r1, r2) = tokio::join!(
            dial("127.0.0.1".into(), target_port),
            dial("slow.invalid".into(), 443),
        );
        assert!(r1.is_ok());
        assert!(matches!(r2.unwrap_err(), DialError::Timeout(_)));

        let r3 = dial("bad.invalid".into(), 443).await;
        assert!(matches!(r3.unwrap_err(), DialError::Connect(_)));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn app_dialer_rejects_multiple_descriptors_on_handshake_ack() {
        let name = format!("abd-client-test-{}-multifd", std::process::id());
        let token = [0x77; TOKEN_LEN];
        let listener = bind_test_listener(&name);
        // SAFETY: geteuid cannot fail.
        let my_uid = unsafe { libc::geteuid() };

        let server = std::thread::spawn(move || {
            // SAFETY: valid listening socket.
            let cli = unsafe {
                libc::accept4(
                    listener.as_raw_fd(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_CLOEXEC,
                )
            };
            assert!(cli >= 0);
            // SAFETY: accepted fd.
            let cli = unsafe { OwnedFd::from_raw_fd(cli) };
            let mut hello = [0u8; 64];
            // SAFETY: valid stack buffer.
            let n =
                unsafe { libc::recv(cli.as_raw_fd(), hello.as_mut_ptr().cast(), hello.len(), 0) };
            assert!(verify_handshake(&hello[..n as usize], &token));
            let mut pair = [0 as RawFd; 2];
            // SAFETY: valid 2-element pipe array.
            let pipe_rc = unsafe { libc::pipe2(pair.as_mut_ptr(), libc::O_CLOEXEC) };
            assert_eq!(pipe_rc, 0);
            // SAFETY: newly created pipe fds.
            let (_r, _w) =
                unsafe { (OwnedFd::from_raw_fd(pair[0]), OwnedFd::from_raw_fd(pair[1])) };
            send_with_fds(cli.as_raw_fd(), HANDSHAKE_ACK, &pair);
        });

        let err = Client::connect(
            &Bootstrap {
                socket_name: name,
                token,
            },
            my_uid,
        )
        .await;
        assert!(err.is_err());
        server.join().unwrap();
    }
}
