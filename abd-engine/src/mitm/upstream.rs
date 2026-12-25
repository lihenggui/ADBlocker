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

use std::collections::BTreeSet;
use std::future::Future;
use std::net::{IpAddr, Ipv6Addr};
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use anyhow::{Context as _, Result};
use bytes::Bytes;
use http_body_util::Full;
use hyper::body::{Body, Frame, Incoming, SizeHint};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, mpsc};

use super::{Ctx, Origin};
use crate::encoding::PrefixBody;
use crate::relay;

/// What a connection can tell the main loop.
pub enum Event {
    /// Several IPv6 connections in a row found no way to their server, or
    /// no answer from different networks.
    /// That is how a network without IPv6 looks, and also an app
    /// connecting to addresses it knows lead nowhere: for the main loop
    /// to find out which.
    V6Suspect,
}

/// Connections in a row that found no way, or /64 networks in a row that
/// did not answer, with no success between, before IPv6 is doubted.
const V6_FAILURES: u32 = 3;

#[derive(Default)]
pub struct Ipv6Health {
    /// IPv6 connections in a row that found no way to the server.
    failures: AtomicU32,
    silent: std::sync::Mutex<BTreeSet<u64>>,
    successes: AtomicU32,
    /// An IPv6 server that was reached, to try again when it seems none can.
    reached: std::sync::Mutex<Option<Origin>>,
    events: Option<mpsc::UnboundedSender<Event>>,
}

impl Ipv6Health {
    pub fn new(events: mpsc::UnboundedSender<Event>) -> Self {
        Self {
            events: Some(events),
            ..Self::default()
        }
    }

    pub fn last_reached(&self) -> Option<Origin> {
        *self.reached.lock().unwrap()
    }

    pub fn reset(&self) {
        self.failures.store(0, Relaxed);
        self.silent.lock().unwrap().clear();
    }

    pub fn successes(&self) -> u32 {
        self.successes.load(Relaxed)
    }

    fn timed_out(&self, ip: Ipv6Addr) -> bool {
        let mut silent = self.silent.lock().unwrap();
        silent.len() < V6_FAILURES as usize
            && silent.insert((ip.to_bits() >> 64) as u64)
            && silent.len() == V6_FAILURES as usize
    }

    fn observed(&self, origin: Origin, result: &std::io::Result<TcpStream>) {
        let Some(events) = &self.events else { return };
        let IpAddr::V6(ip) = origin.dst.ip() else {
            return;
        };
        let suspect = match result {
            Ok(_) => {
                self.reset();
                *self.reached.lock().unwrap() = Some(origin);
                self.successes.fetch_add(1, Relaxed);
                false
            }
            Err(e) if no_way(e) => self.failures.fetch_add(1, Relaxed) + 1 == V6_FAILURES,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => self.timed_out(ip),
            // A server that refuses says nothing about the network.
            Err(_) => false,
        };
        if suspect {
            let _ = events.send(Event::V6Suspect);
        }
    }
}

/// How long either side may take over its handshake with us.
pub(super) const HANDSHAKE_TIME: Duration = Duration::from_secs(15);

/// How long one direction of a connection handed on may go on after the
/// other has ended. Without an end to it, a server that never closes
/// would keep the connection of an app long gone.
pub(super) const LINGER_TIME: Duration = Duration::from_secs(120);

/// Whether a connection failed for want of any way to its destination,
/// rather than at the destination.
pub(super) fn no_way(e: &std::io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(libc::ENETUNREACH | libc::EHOSTUNREACH)
    )
}

/// Connects to the server; if that fails, resets the app's connection, the
/// nearest thing left to the error its own connect() would have returned.
///
/// An accepted connection cannot be un-accepted. Where the network has an
/// IPv6 route that leads nowhere, the app sees its connection made and then
/// reset, and does not fall back to IPv4 as it does when connect() itself
/// fails: the main loop is told when it looks like that.
pub(super) async fn connect(ctx: &Ctx, app: &TcpStream, origin: Origin) -> Result<TcpStream> {
    let r = dial(ctx, origin).await;
    if r.is_err() {
        reset(app);
    }
    r.context("connect")
}

/// Has the connection end with a reset when it is closed: the app fails at
/// once instead of waiting.
pub(super) fn reset(app: &TcpStream) {
    // Without it the connection still ends when it is dropped, with an
    // orderly close the app fails on all the same: nothing to do about it.
    let _ = socket2::SockRef::from(app).set_linger(Some(Duration::ZERO));
}

pub(super) async fn dial(ctx: &Ctx, origin: Origin) -> std::io::Result<TcpStream> {
    let result = (ctx.hooks.dial)(origin).await;
    ctx.ipv6.observed(origin, &result);
    result
}

/// Hands a connection on untouched.
pub(super) async fn splice(ctx: &Ctx, app: TcpStream, origin: Origin) -> Result<()> {
    let up = connect(ctx, &app, origin).await?;
    relay::join(app, up, LINGER_TIME).await;
    Ok(())
}

/// How long the app is given to take what was already on its way to it
/// when the server's side ended.
const DRAIN_TIME: Duration = Duration::from_secs(30);

/// Serves the app's side of a decrypted connection until it ends, and
/// says whether it ended of itself.
///
/// When the server's side ends first, so does the app's, which must not be
/// left sending on a connection whose other half is gone; but not before
/// it has what the server sent last. A server that ends the connection
/// with its answer is seen to end before that answer has been passed on.
pub(super) async fn carry<C: Future>(
    conn: C,
    upstream: impl Future,
    finish: impl FnOnce(Pin<&mut C>),
) -> bool {
    tokio::pin!(conn);
    tokio::select! {
        biased;
        _ = conn.as_mut() => return true,
        _ = upstream => {}
    }
    finish(conn.as_mut());
    let _ = tokio::time::timeout(DRAIN_TIME, conn).await;
    false
}

pub(super) enum ReqBody {
    Incoming(Incoming),
    Full(Full<Bytes>),
    Prefix(PrefixBody<Incoming>),
}

impl Body for ReqBody {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<Option<std::result::Result<Frame<Self::Data>, Self::Error>>> {
        match self.get_mut() {
            Self::Incoming(body) => Pin::new(body).poll_frame(cx),
            Self::Full(body) => Pin::new(body)
                .poll_frame(cx)
                .map(|opt| opt.map(|res| res.map_err(|never| match never {}))),
            Self::Prefix(body) => Pin::new(body).poll_frame(cx),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Self::Incoming(body) => body.is_end_stream(),
            Self::Full(body) => body.is_end_stream(),
            Self::Prefix(body) => body.is_end_stream(),
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            Self::Incoming(body) => body.size_hint(),
            Self::Full(body) => body.size_hint(),
            Self::Prefix(body) => body.size_hint(),
        }
    }
}

pub(super) enum Upstream {
    H1(Mutex<hyper::client::conn::http1::SendRequest<ReqBody>>),
    H2(hyper::client::conn::http2::SendRequest<ReqBody>),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn health() -> (Ipv6Health, mpsc::UnboundedReceiver<Event>) {
        let (events, suspects) = mpsc::unbounded_channel();
        (Ipv6Health::new(events), suspects)
    }

    fn timed_out(health: &Ipv6Health, server: &str) {
        let origin = Origin::of(server.parse().unwrap(), 0x64, Some(10145)).unwrap();
        health.observed(origin, &Err(std::io::ErrorKind::TimedOut.into()));
    }

    async fn answered(health: &Ipv6Health) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).await;
        let origin = Origin::of("[2001:db8:f::1]:443".parse().unwrap(), 0x64, Some(10145));
        health.observed(origin.unwrap(), &stream);
    }

    #[test]
    fn ipv6_is_doubted_once_three_networks_in_a_row_do_not_answer() {
        let (health, mut suspects) = health();
        timed_out(&health, "[2001:db8:1::1]:443");
        timed_out(&health, "[2001:db8:2::1]:443");
        assert!(suspects.try_recv().is_err());
        timed_out(&health, "[2001:db8:3::1]:443");
        timed_out(&health, "[2001:db8:4::1]:443");
        assert!(suspects.try_recv().is_ok());
        assert!(suspects.try_recv().is_err());
    }

    #[test]
    fn one_silent_network_or_ipv4_does_not_cast_doubt_on_ipv6() {
        let (health, mut suspects) = health();
        for server in [
            "[2001:db8:1::1]:443",
            "[2001:db8:1::2]:443",
            "[2001:db8:1::3]:80",
            "192.0.2.1:443",
            "198.51.100.1:443",
            "203.0.113.1:443",
        ] {
            timed_out(&health, server);
        }
        assert!(suspects.try_recv().is_err());
    }

    #[tokio::test]
    async fn an_answer_over_ipv6_clears_the_doubt() {
        let (health, mut suspects) = health();
        for server in ["[2001:db8:1::1]:443", "[2001:db8:2::1]:443"] {
            timed_out(&health, server);
        }
        answered(&health).await;
        assert_eq!(health.successes(), 1);
        timed_out(&health, "[2001:db8:3::1]:443");
        timed_out(&health, "[2001:db8:4::1]:443");
        assert!(suspects.try_recv().is_err());
        timed_out(&health, "[2001:db8:5::1]:443");
        assert!(suspects.try_recv().is_ok());
    }
}
