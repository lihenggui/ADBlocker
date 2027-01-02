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

//! App-side update dialer server exported through JNI for `abd update --app-dialer`.
//!
//! Runs independently of the VPN engine session: listens on a one-shot
//! abstract `SOCK_SEQPACKET` socket, verifies `SO_PEERCRED` and a 256-bit
//! random session token, closes the listener immediately, dials upstream hosts
//! with the shared Happy Eyeballs connector, and sends connected TCP FDs over
//! `SCM_RIGHTS`.

#![allow(
    unsafe_code,
    reason = "Unix abstract SEQPACKET listener, SO_PEERCRED, and SCM_RIGHTS"
)]

use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::sync::Arc;
use std::time::Duration;

use abd_engine::update::connect_tcp;
use abd_engine::update::dialer_wire::{
    ACCEPT_TIMEOUT, DialStatus, HANDSHAKE_ACK, HANDSHAKE_LEN, HANDSHAKE_TIMEOUT, MAX_IN_FLIGHT,
    MAX_REQUEST_LEN, SEND_TIMEOUT, TOKEN_LEN, decode_request, encode_hex, encode_response,
    format_bootstrap, verify_handshake,
};
use anyhow::{Context as _, Result, ensure};
use ring::rand::{SecureRandom as _, SystemRandom};
use tokio::io::unix::AsyncFd;
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc, oneshot};

/// Short wait when shutting down the dialer runtime so a stalled blocking DNS
/// thread cannot stall cancellation.
const SHUTDOWN_GRACE: Duration = Duration::from_millis(100);

pub struct Session {
    bootstrap: String,
    shutdown: Option<oneshot::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Session {
    pub fn open() -> Result<Self> {
        Self::open_with_timeouts(ACCEPT_TIMEOUT, HANDSHAKE_TIMEOUT)
    }

    fn open_with_timeouts(accept_timeout: Duration, handshake_timeout: Duration) -> Result<Self> {
        let rng = SystemRandom::new();
        let mut name_bytes = [0u8; 16];
        let mut token = [0u8; TOKEN_LEN];
        rng.fill(&mut name_bytes)
            .map_err(|_| anyhow::anyhow!("random socket name failed"))?;
        rng.fill(&mut token)
            .map_err(|_| anyhow::anyhow!("random session token failed"))?;
        let socket_name = format!("abd-dial-{}", encode_hex(&name_bytes));
        let listener =
            bind_abstract_seqpacket(&socket_name).context("binding app update dialer socket")?;
        let bootstrap = format_bootstrap(&socket_name, &token);
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let worker = std::thread::Builder::new()
            .name("abd-update-dialer".to_owned())
            .spawn(move || {
                run_worker(
                    listener,
                    token,
                    accept_timeout,
                    handshake_timeout,
                    shutdown_rx,
                );
            })
            .context("starting app update dialer thread")?;
        Ok(Self {
            bootstrap,
            shutdown: Some(shutdown_tx),
            worker: Some(worker),
        })
    }

    pub fn bootstrap(&self) -> &str {
        &self.bootstrap
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct DialReply {
    id: u32,
    status: DialStatus,
    stream: Option<TcpStream>,
}

fn run_worker(
    listener: OwnedFd,
    token: [u8; TOKEN_LEN],
    accept_timeout: Duration,
    handshake_timeout: Duration,
    shutdown: oneshot::Receiver<()>,
) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(MAX_IN_FLIGHT)
        .build()
    else {
        return;
    };
    runtime.block_on(serve_session(
        listener,
        token,
        accept_timeout,
        handshake_timeout,
        shutdown,
    ));
    runtime.shutdown_timeout(SHUTDOWN_GRACE);
}

async fn serve_session(
    listener: OwnedFd,
    token: [u8; TOKEN_LEN],
    accept_timeout: Duration,
    handshake_timeout: Duration,
    mut shutdown: oneshot::Receiver<()>,
) {
    // SAFETY: `listener` is an `OwnedFd` exclusively owning the non-blocking descriptor.
    let Ok(listener) = (unsafe { AsyncFd::register(listener) }) else {
        return;
    };
    let peer = tokio::select! {
        _ = &mut shutdown => None,
        accepted = accept_authenticated(listener, &token, accept_timeout, handshake_timeout) => accepted,
    };
    let Some(sock) = peer else {
        return;
    };
    serve_requests(sock, shutdown).await;
}

async fn accept_authenticated(
    listener: AsyncFd<OwnedFd>,
    token: &[u8; TOKEN_LEN],
    accept_timeout: Duration,
    handshake_timeout: Duration,
) -> Option<AsyncFd<OwnedFd>> {
    let expected = expected_peer_uid();
    let deadline = tokio::time::Instant::now() + accept_timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let Ok(Ok(cli_fd)) = tokio::time::timeout(remaining, accept_one(&listener)).await else {
            return None;
        };
        if peer_uid(cli_fd.as_raw_fd()).ok() != Some(expected) {
            continue;
        }
        // SAFETY: `cli_fd` is an `OwnedFd` exclusively owning the non-blocking descriptor.
        let Ok(sock) = (unsafe { AsyncFd::register(cli_fd) }) else {
            continue;
        };
        let mut hello = [0u8; HANDSHAKE_LEN + 8];
        let Ok(Ok(n)) =
            tokio::time::timeout(handshake_timeout, recv_packet(&sock, &mut hello)).await
        else {
            continue;
        };
        if !verify_handshake(&hello[..n], token) {
            continue;
        }
        // Close the listening socket immediately after authenticating the
        // single authorized root update process.
        drop(listener);
        if matches!(
            tokio::time::timeout(
                SEND_TIMEOUT,
                send_packet_with_fd(&sock, HANDSHAKE_ACK, None)
            )
            .await,
            Ok(Ok(()))
        ) {
            return Some(sock);
        }
        return None;
    }
}

async fn serve_requests(sock: AsyncFd<OwnedFd>, mut shutdown: oneshot::Receiver<()>) {
    let permits = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
    let (reply_tx, mut reply_rx) = mpsc::channel::<DialReply>(MAX_IN_FLIGHT);
    let mut buf = [0u8; MAX_REQUEST_LEN + 16];
    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            reply = reply_rx.recv() => {
                let Some(reply) = reply else { break };
                let payload = encode_response(reply.id, reply.status);
                let fd = reply.stream.as_ref().map(|s| s.as_raw_fd());
                let sent = send_cancellable(&sock, &payload, fd, &mut shutdown).await;
                // Drop the local TCP socket immediately after SCM_RIGHTS handoff.
                drop(reply.stream);
                if !sent {
                    break;
                }
            }
            req = recv_packet(&sock, &mut buf) => {
                let Ok(n) = req else { break };
                if n == 0 {
                    break;
                }
                let Some((id, host, port)) = decode_request(&buf[..n]) else {
                    break;
                };
                let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                    let payload = encode_response(id, DialStatus::Connect);
                    if !send_cancellable(&sock, &payload, None, &mut shutdown).await {
                        break;
                    }
                    continue;
                };
                let tx = reply_tx.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let reply = match connect_tcp(&host, port).await {
                        Ok(stream) => DialReply {
                            id,
                            status: DialStatus::Ok,
                            stream: Some(stream),
                        },
                        Err(err) => DialReply {
                            id,
                            status: DialStatus::from_error(&err),
                            stream: None,
                        },
                    };
                    let _ = tx.send(reply).await;
                });
            }
        }
    }
}

async fn send_cancellable(
    sock: &AsyncFd<OwnedFd>,
    payload: &[u8],
    fd: Option<RawFd>,
    shutdown: &mut oneshot::Receiver<()>,
) -> bool {
    tokio::select! {
        _ = &mut *shutdown => false,
        res = tokio::time::timeout(SEND_TIMEOUT, send_packet_with_fd(sock, payload, fd)) => {
            matches!(res, Ok(Ok(())))
        }
    }
}

fn expected_peer_uid() -> u32 {
    #[cfg(target_os = "android")]
    {
        0
    }
    #[cfg(not(target_os = "android"))]
    {
        // Host JVM and unit tests run unprivileged and connect from the same UID.
        // SAFETY: geteuid cannot fail.
        unsafe { libc::geteuid() }
    }
}

async fn accept_one(listener: &AsyncFd<OwnedFd>) -> io::Result<OwnedFd> {
    loop {
        let mut guard = listener.readable().await?;
        // SAFETY: valid listening fd; null peer address buffers are allowed.
        let raw = unsafe {
            libc::accept4(
                listener.as_raw_fd(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            )
        };
        if raw >= 0 {
            // SAFETY: freshly accepted fd.
            return Ok(unsafe { OwnedFd::from_raw_fd(raw) });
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

async fn recv_packet(sock: &AsyncFd<OwnedFd>, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        let mut guard = sock.readable().await?;
        // SAFETY: `buf` is a valid mutable slice for `recv`.
        let n = unsafe { libc::recv(sock.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
        if n >= 0 {
            return Ok(n as usize);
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

async fn send_packet_with_fd(
    sock: &AsyncFd<OwnedFd>,
    payload: &[u8],
    fd: Option<RawFd>,
) -> io::Result<()> {
    loop {
        let mut guard = sock.writable().await?;
        match try_send_with_fd(sock.as_raw_fd(), payload, fd) {
            Ok(n) if n == payload.len() => return Ok(()),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "truncated seqpacket send",
                ));
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => guard.clear_ready(),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

fn try_send_with_fd(sock: RawFd, payload: &[u8], fd: Option<RawFd>) -> io::Result<usize> {
    let mut iov = libc::iovec {
        iov_base: payload.as_ptr().cast_mut().cast(),
        iov_len: payload.len(),
    };
    // `u64` guarantees alignment for `libc::cmsghdr` on 32- and 64-bit targets.
    let mut cbuf = [0u64; 8];
    // SAFETY: zeroed msghdr initialized with valid aligned stack buffers.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    if let Some(raw_fd) = fd {
        // SAFETY: populating one SCM_RIGHTS fd inside `cbuf`.
        unsafe {
            msg.msg_control = cbuf.as_mut_ptr().cast();
            msg.msg_controllen = libc::CMSG_SPACE(size_of::<RawFd>() as u32) as _;
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(size_of::<RawFd>() as u32) as _;
            std::ptr::copy_nonoverlapping(
                (&raw const raw_fd).cast::<u8>(),
                libc::CMSG_DATA(cmsg),
                size_of::<RawFd>(),
            );
        }
    }
    // SAFETY: `msg` references valid stack buffers for the duration of `sendmsg`.
    let n = unsafe { libc::sendmsg(sock, &msg, libc::MSG_NOSIGNAL) };
    if n < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as usize)
    }
}

fn bind_abstract_seqpacket(name: &str) -> Result<OwnedFd> {
    // SAFETY: creates a non-blocking CLOEXEC Unix SEQPACKET socket.
    let raw = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    ensure!(raw >= 0, "socket: {}", io::Error::last_os_error());
    // SAFETY: freshly created fd.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    let (addr, len) = make_abstract_addr(name)?;
    // SAFETY: `addr` is a valid sockaddr_un with computed `len`.
    let bound = unsafe { libc::bind(fd.as_raw_fd(), (&raw const addr).cast(), len) };
    ensure!(bound == 0, "bind: {}", io::Error::last_os_error());
    // SAFETY: bound listening socket.
    let listening = unsafe { libc::listen(fd.as_raw_fd(), 4) };
    ensure!(listening == 0, "listen: {}", io::Error::last_os_error());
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
    use std::io::{Read as _, Write as _};

    use abd_engine::update::dialer_wire::{
        decode_response, encode_handshake, encode_request, parse_bootstrap,
    };

    use super::*;

    fn connect_test_client(name: &str) -> io::Result<OwnedFd> {
        // SAFETY: creates a blocking CLOEXEC Unix SEQPACKET socket for tests.
        let raw =
            unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC, 0) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: freshly created fd.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let (addr, len) = make_abstract_addr(name)?;
        // SAFETY: valid sockaddr_un.
        if unsafe { libc::connect(fd.as_raw_fd(), (&raw const addr).cast(), len) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(fd)
    }

    fn send_packet_blocking(fd: RawFd, data: &[u8]) -> usize {
        // SAFETY: `data` is a valid slice sent on an open SEQPACKET fd.
        let n = unsafe { libc::send(fd, data.as_ptr().cast(), data.len(), libc::MSG_NOSIGNAL) };
        assert!(n >= 0);
        n as usize
    }

    fn recv_tcp_fd(cli: RawFd) -> (Option<(u32, DialStatus)>, std::net::TcpStream) {
        let mut resp_buf = [0u8; 16];
        let mut iov = libc::iovec {
            iov_base: resp_buf.as_mut_ptr().cast(),
            iov_len: resp_buf.len(),
        };
        let mut cbuf = [0u64; 8];
        // SAFETY: zeroed msghdr with valid aligned stack buffers.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &raw mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr().cast();
        msg.msg_controllen = size_of_val(&cbuf) as _;
        // SAFETY: valid msghdr for recvmsg.
        let rn = unsafe { libc::recvmsg(cli, &raw mut msg, libc::MSG_CMSG_CLOEXEC) };
        let parsed = decode_response(&resp_buf[..rn as usize]);
        let mut raw_fd: RawFd = -1;
        // SAFETY: reading single SCM_RIGHTS fd returned by kernel.
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            assert!(!cmsg.is_null());
            std::ptr::copy_nonoverlapping(
                libc::CMSG_DATA(cmsg),
                (&raw mut raw_fd).cast::<u8>(),
                size_of::<RawFd>(),
            );
        }
        assert!(raw_fd >= 0);
        // SAFETY: received connected TCP fd.
        let stream = std::net::TcpStream::from(unsafe { OwnedFd::from_raw_fd(raw_fd) });
        stream.set_nonblocking(false).unwrap();
        (parsed, stream)
    }

    #[test]
    fn dialer_authenticates_once_dials_tcp_and_closes_listener() {
        let tcp_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let target_port = tcp_listener.local_addr().unwrap().port();
        let echo = std::thread::spawn(move || {
            let (mut conn, _) = tcp_listener.accept().unwrap();
            let mut buf = [0u8; 5];
            conn.read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"hello");
            conn.write_all(b"world").unwrap();
        });

        let session = Session::open().unwrap();
        let bootstrap = parse_bootstrap(session.bootstrap()).unwrap();

        // A wrong token is rejected and leaves the listener alive for the real client.
        let bad = connect_test_client(&bootstrap.socket_name).unwrap();
        let mut bad_token = bootstrap.token;
        bad_token[0] ^= 0xff;
        send_packet_blocking(bad.as_raw_fd(), &encode_handshake(&bad_token));
        let mut ack = [0u8; 8];
        // SAFETY: valid stack slice.
        let bad_n = unsafe { libc::recv(bad.as_raw_fd(), ack.as_mut_ptr().cast(), ack.len(), 0) };
        assert_eq!(bad_n, 0);

        let cli = connect_test_client(&bootstrap.socket_name).unwrap();
        let hello = encode_handshake(&bootstrap.token);
        assert_eq!(send_packet_blocking(cli.as_raw_fd(), &hello), hello.len());
        // SAFETY: valid stack slice.
        let ack_n = unsafe { libc::recv(cli.as_raw_fd(), ack.as_mut_ptr().cast(), ack.len(), 0) };
        assert_eq!(&ack[..ack_n as usize], HANDSHAKE_ACK);

        // Once authenticated, no second client can connect.
        assert!(connect_test_client(&bootstrap.socket_name).is_err());

        let req = encode_request(1, "127.0.0.1", target_port).unwrap();
        assert_eq!(send_packet_blocking(cli.as_raw_fd(), &req), req.len());

        let (parsed, mut stream) = recv_tcp_fd(cli.as_raw_fd());
        assert_eq!(parsed, Some((1, DialStatus::Ok)));
        stream.write_all(b"hello").unwrap();
        let mut reply = [0u8; 5];
        stream.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"world");
        echo.join().unwrap();
        drop(session);
    }

    #[test]
    fn dialer_accepts_delayed_client_beyond_handshake_timeout() {
        let session =
            Session::open_with_timeouts(Duration::from_secs(2), Duration::from_millis(100))
                .unwrap();
        let bootstrap = parse_bootstrap(session.bootstrap()).unwrap();
        // Peer arrives after the per-peer handshake window but within the accept window.
        std::thread::sleep(Duration::from_millis(150));
        let cli = connect_test_client(&bootstrap.socket_name).unwrap();
        let hello = encode_handshake(&bootstrap.token);
        assert_eq!(send_packet_blocking(cli.as_raw_fd(), &hello), hello.len());
        let mut ack = [0u8; 8];
        // SAFETY: valid stack slice.
        let ack_n = unsafe { libc::recv(cli.as_raw_fd(), ack.as_mut_ptr().cast(), ack.len(), 0) };
        assert_eq!(&ack[..ack_n as usize], HANDSHAKE_ACK);
        drop(session);
    }

    #[test]
    fn dialer_shutdown_returns_promptly_when_peer_stops_reading() {
        let session = Session::open().unwrap();
        let bootstrap = parse_bootstrap(session.bootstrap()).unwrap();
        let cli = connect_test_client(&bootstrap.socket_name).unwrap();
        let hello = encode_handshake(&bootstrap.token);
        assert_eq!(send_packet_blocking(cli.as_raw_fd(), &hello), hello.len());
        let mut ack = [0u8; 8];
        // SAFETY: valid stack slice.
        let ack_n = unsafe { libc::recv(cli.as_raw_fd(), ack.as_mut_ptr().cast(), ack.len(), 0) };
        assert_eq!(&ack[..ack_n as usize], HANDSHAKE_ACK);

        // Shrink receive buffer and flood requests without draining to exercise send backpressure.
        let small: libc::c_int = 2048;
        // SAFETY: valid int socket option on an open fd.
        unsafe {
            libc::setsockopt(
                cli.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVBUF,
                (&raw const small).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
        for id in 1..=64 {
            let req = encode_request(id, "127.0.0.1", 1).unwrap();
            let _ = send_packet_blocking(cli.as_raw_fd(), &req);
        }
        std::thread::sleep(Duration::from_millis(50));
        let started = std::time::Instant::now();
        drop(session);
        assert!(started.elapsed() < Duration::from_secs(2));
        drop(cli);
    }
}
