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

//! Shared TCP connection setup and transport selection for list updates.

use std::collections::HashSet;
use std::fmt;
use std::future::{Future, poll_fn};
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use tokio::net::TcpStream;

use crate::protocol_types::Failure;

/// Bounds DNS resolution plus TCP connect so one stalled address cannot consume
/// the whole transfer budget.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(250);
const MAX_CONNECT_ADDRS: usize = 8;
const MAX_PARALLEL_CONNECTS: usize = 4;

/// Optional outbound proxy dialer. Returning `Ok(None)` falls back to a direct
/// TCP connection for destinations that bypass the proxy.
pub type Dial = Arc<
    dyn Fn(String, u16) -> Pin<Box<dyn Future<Output = io::Result<Option<TcpStream>>> + Send>>
        + Send
        + Sync,
>;

/// Mandatory outbound dialer. Failures never fall back to a direct connection.
pub type RequiredDial = Arc<
    dyn Fn(String, u16) -> Pin<Box<dyn Future<Output = Result<TcpStream, DialError>> + Send>>
        + Send
        + Sync,
>;

#[derive(Clone, Default)]
pub enum Transport {
    #[default]
    Direct,
    OptionalProxy(Dial),
    Required(RequiredDial),
}

#[derive(Debug)]
pub enum DialError {
    Dns(io::Error),
    Timeout(io::Error),
    Connect(io::Error),
}

impl DialError {
    pub fn failure(&self) -> Failure {
        match self {
            Self::Dns(_) => Failure::Dns,
            Self::Timeout(_) => Failure::Timeout,
            Self::Connect(_) => Failure::Connect,
        }
    }

    pub fn from_connect(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::TimedOut {
            Self::Timeout(error)
        } else {
            Self::Connect(error)
        }
    }
}

impl fmt::Display for DialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dns(e) | Self::Timeout(e) | Self::Connect(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for DialError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Dns(e) | Self::Timeout(e) | Self::Connect(e) => Some(e),
        }
    }
}

/// Interleaves address families starting with the resolver's preferred family
/// so a blackholed family does not starve the other behind OS SYN timeouts.
pub(crate) fn interleave_addrs(addrs: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let mut seen = HashSet::new();
    let mut primary = Vec::new();
    let mut secondary = Vec::new();
    let mut first_is_v6 = None;
    for addr in addrs {
        if !seen.insert(addr) {
            continue;
        }
        let prefer_v6 = *first_is_v6.get_or_insert(addr.is_ipv6());
        if addr.is_ipv6() == prefer_v6 {
            primary.push(addr);
        } else {
            secondary.push(addr);
        }
    }
    let mut ordered = Vec::with_capacity((primary.len() + secondary.len()).min(MAX_CONNECT_ADDRS));
    let (mut first, mut other) = (primary.into_iter(), secondary.into_iter());
    while ordered.len() < MAX_CONNECT_ADDRS {
        let before = ordered.len();
        if let Some(a) = first.next() {
            ordered.push(a);
        }
        if ordered.len() < MAX_CONNECT_ADDRS
            && let Some(a) = other.next()
        {
            ordered.push(a);
        }
        if ordered.len() == before {
            break;
        }
    }
    ordered
}

pub(crate) async fn connect_happy_eyeballs<T, C, F>(
    addrs: &[SocketAddr],
    stagger: Duration,
    attempt_timeout: Duration,
    dial: C,
) -> io::Result<T>
where
    C: Fn(SocketAddr) -> F,
    F: Future<Output = io::Result<T>> + Send,
{
    type DialFuture<'a, T> = Pin<Box<dyn Future<Output = io::Result<T>> + Send + 'a>>;
    let start_attempt = |addr| -> DialFuture<'_, T> {
        let fut = dial(addr);
        Box::pin(async move {
            match tokio::time::timeout(attempt_timeout, fut).await {
                Ok(result) => result,
                Err(_) => Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "connect attempt timed out",
                )),
            }
        })
    };
    let mut next = 0;
    let mut active: Vec<DialFuture<'_, T>> = Vec::new();
    let mut last_err = None;
    let mut timer: Option<Pin<Box<tokio::time::Sleep>>> = None;

    while next < addrs.len() || !active.is_empty() {
        if active.is_empty() && next < addrs.len() {
            active.push(start_attempt(addrs[next]));
            next += 1;
            timer = (next < addrs.len()).then(|| Box::pin(tokio::time::sleep(stagger)));
        }
        let step = poll_fn(|cx| {
            for (index, fut) in active.iter_mut().enumerate() {
                if let Poll::Ready(result) = fut.as_mut().poll(cx) {
                    return Poll::Ready(Some((index, result)));
                }
            }
            if active.len() < MAX_PARALLEL_CONNECTS
                && next < addrs.len()
                && let Some(sleep) = timer.as_mut()
                && sleep.as_mut().poll(cx).is_ready()
            {
                return Poll::Ready(None);
            }
            Poll::Pending
        })
        .await;
        match step {
            Some((_, Ok(stream))) => return Ok(stream),
            Some((index, Err(err))) => {
                drop(active.swap_remove(index));
                last_err = Some(err);
                if next < addrs.len() && active.len() < MAX_PARALLEL_CONNECTS {
                    active.push(start_attempt(addrs[next]));
                    next += 1;
                    timer = (next < addrs.len()).then(|| Box::pin(tokio::time::sleep(stagger)));
                }
            }
            None => {
                active.push(start_attempt(addrs[next]));
                next += 1;
                timer = (next < addrs.len()).then(|| Box::pin(tokio::time::sleep(stagger)));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "no addresses")))
}

/// Resolves `host:port` and establishes a TCP stream using Happy Eyeballs.
pub async fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, DialError> {
    let connect = async {
        let resolved = tokio::net::lookup_host((host, port))
            .await
            .map_err(DialError::Dns)?;
        let addrs = interleave_addrs(resolved);
        connect_happy_eyeballs(
            &addrs,
            HAPPY_EYEBALLS_DELAY,
            ATTEMPT_TIMEOUT,
            TcpStream::connect,
        )
        .await
        .map_err(DialError::from_connect)
    };
    tokio::time::timeout(CONNECT_TIMEOUT, connect)
        .await
        .unwrap_or_else(|_| {
            Err(DialError::Timeout(io::Error::new(
                io::ErrorKind::TimedOut,
                "connect timed out",
            )))
        })
}
