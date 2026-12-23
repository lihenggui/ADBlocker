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

//! Non-blocking UDP transmit and reply-reader task shared by direct and
//! SOCKS5-proxied UDP ports.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use tokio::io::AsyncReadExt as _;
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::mpsc;

use super::{AnswerTarget, IDLE, MAX_PEERS_PER_PORT, Owner, Port, Reply};
use crate::datagram::packet;
use crate::proxy;

pub(super) fn write_to_port(
    port: &mut Port,
    now: u64,
    owner: Option<Owner>,
    server: SocketAddr,
    payload: &[u8],
) {
    let Some(socket) = port.socket.upgrade() else {
        return;
    };
    port.used.fetch_max(now, Relaxed);
    // Try the nonblocking syscall even before Tokio sees the first
    // writable event for a newly registered socket.
    let socket = socket2::SockRef::from(&*socket);
    let sent = if port.relay.is_some() {
        let wrapped = proxy::encode_udp_datagram(server, payload);
        socket.send(&wrapped).is_ok()
    } else if owner.is_some() {
        let _ = socket.send(payload);
        false
    } else {
        socket.send_to(payload, &server.into()).is_ok()
    };
    if sent && owner.is_none() {
        // Ordinary UDP can use one local port with several peers, as
        // in ICE. Keep its external port stable and admit only replies
        // from destinations the app has actually contacted.
        if let Some(i) = port.peers.iter().position(|p| *p == server) {
            port.peers.remove(i);
        } else if port.peers.len() == MAX_PEERS_PER_PORT {
            port.peers.pop_front();
        }
        port.peers.push_back(server);
    }
}

/// Gives the answers that come to a socket back to the app, until the
/// socket has been idle for long enough or was closed to make room.
#[expect(
    clippy::too_many_arguments,
    reason = "the task that receives owns each of them"
)]
pub(super) async fn answers(
    socket: Arc<UdpSocket>,
    used: Arc<AtomicU64>,
    open: Arc<AtomicBool>,
    target: AnswerTarget,
    back: mpsc::Sender<Reply>,
    mtu: usize,
    started: tokio::time::Instant,
    mut control: Option<TcpStream>,
) {
    let proxied = control.is_some();
    let mut buf = vec![0u8; mtu + if proxied { 32 } else { 0 }];
    let mut ctrl_byte = [0u8; 1];
    while open.load(Relaxed) {
        let deadline = || started + Duration::from_millis(used.load(Relaxed)) + IDLE;
        let received = if let Some(stream) = control.as_mut() {
            tokio::select! {
                res = tokio::time::timeout_at(deadline(), socket.recv_from(&mut buf)) => res,
                _ = stream.read(&mut ctrl_byte) => break,
            }
        } else {
            tokio::time::timeout_at(deadline(), socket.recv_from(&mut buf)).await
        };
        match received {
            Ok(Ok((n, from))) => {
                used.fetch_max(started.elapsed().as_millis() as u64, Relaxed);
                let (peer, payload) = if proxied {
                    let Some(decoded) = proxy::decode_udp_datagram(&buf[..n]) else {
                        continue;
                    };
                    if target.expected_peer.is_some_and(|want| decoded.0 != want) {
                        continue;
                    }
                    decoded
                } else {
                    (from, &buf[..n])
                };
                // An answer longer than a packet may be is dropped: the
                // app asked with one that was not.
                if let Some(packet) = packet(peer, target.app, payload, mtu) {
                    // Dropped if the apps are not taking what they are
                    // given: nothing waits on a datagram.
                    let _ = back.try_send(Reply {
                        packet,
                        owner: target.owner,
                        route: target.route,
                        open: open.clone(),
                    });
                }
            }
            Ok(Err(_)) => break,
            Err(_) => {
                if tokio::time::Instant::now() >= deadline() {
                    break;
                }
            }
        }
    }
    open.store(false, Relaxed);
}
