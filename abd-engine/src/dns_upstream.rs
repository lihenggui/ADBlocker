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

//! Encrypted upstream DNS transport (DoT RFC 7858 and DoH RFC 8484).
//!
//! Uses a caller-provided TCP dialer so Root mode preserves per-app UID/fwmark
//! routing with `MARK_BYPASS` and VPN mode dials protected sockets outside the
//! tunnel.

mod pool;

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::Request;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::client::Resumption;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, RootCertStore};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::time::{Instant, timeout_at};
use tokio_rustls::TlsConnector;

use crate::dns;
use crate::dns_config::{DnsConfig, DnsMode, DohTarget};
use crate::mitm::Origin;
use pool::{Idle, Route};

/// Matches Root's total pending DNS capacity so one app's per-UID limit (64)
/// cannot starve other apps' encrypted DNS queries.
const MAX_INFLIGHT: usize = 256;
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_DNS_MESSAGE: usize = 65535;
const DNS_MIME: &str = "application/dns-message";

static INFLIGHT: Semaphore = Semaphore::const_new(MAX_INFLIGHT);

/// One resolver lifetime. A new network, proxy or set of trust roots gets
/// its own client. Only one question at a time uses any given connection.
pub struct Client {
    roots: Arc<RootCertStore>,
    dot: OnceLock<Option<TlsConnector>>,
    doh: OnceLock<Option<TlsConnector>>,
    idle: Idle,
}

impl Client {
    pub fn new(roots: Arc<RootCertStore>) -> Self {
        Self {
            roots,
            dot: OnceLock::new(),
            doh: OnceLock::new(),
            idle: Idle::default(),
        }
    }

    pub async fn query<F, Fut>(
        &self,
        cfg: &Arc<DnsConfig>,
        origin: Origin,
        request: &[u8],
        connect: F,
    ) -> Option<Vec<u8>>
    where
        F: Fn(SocketAddr) -> Fut,
        Fut: Future<Output = io::Result<TcpStream>>,
    {
        if request.len() < dns::HEADER || request.len() > MAX_DNS_MESSAGE {
            return None;
        }
        let _permit = INFLIGHT.try_acquire().ok()?;
        let (host, port, http) = match cfg.mode {
            DnsMode::System => return None,
            DnsMode::Dot => {
                let target = cfg.dot_target().ok()?;
                (target.host, target.port, None)
            }
            DnsMode::Doh => {
                let target = cfg.doh_target().ok()?;
                (target.host.clone(), target.port, Some(target))
            }
        };
        let endpoints = cfg.endpoints(&host, port);
        let name = ServerName::try_from(host).ok()?;
        let connector = if http.is_some() {
            self.doh
                .get_or_init(|| build_connector(self.roots.clone(), &[b"h2", b"http/1.1"]))
        } else {
            self.dot
                .get_or_init(|| build_connector(self.roots.clone(), &[b"dot"]))
        }
        .as_ref()?;
        let (connect, name, http) = (&connect, &name, http.as_ref());
        try_endpoints(&endpoints, |addr, until| async move {
            let route = Route::new(origin, addr, cfg);
            if let Some(mut cached) = self.idle.take(&route) {
                // A server may silently discard an idle connection. Reserve
                // half this address's remaining budget for one fresh dial.
                let now = Instant::now();
                let retry = now + until.saturating_duration_since(now) / 2;
                if let Ok(Some(answer)) = timeout_at(retry, cached.exchange(http, request)).await {
                    self.idle.put(route, cached);
                    return Some(answer);
                }
            }
            let tcp = connect(addr).await.ok()?;
            let _ = tcp.set_nodelay(true);
            let tls = connector.connect(name.clone(), tcp).await.ok()?;
            let mut connection = Connection::open(tls, http.is_some()).await?;
            let answer = connection.exchange(http, request).await?;
            self.idle.put(route, connection);
            Some(answer)
        })
        .await
    }
}

fn build_connector(roots: Arc<RootCertStore>, alpn: &[&[u8]]) -> Option<TlsConnector> {
    let mut config = ClientConfig::builder_with_provider(crate::tls::crypto_provider())
        .with_safe_default_protocol_versions()
        .ok()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.resumption = Resumption::in_memory_sessions(128);
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Some(TlsConnector::from(Arc::new(config)))
}

/// Reserve a share of one deadline for every remaining address. A quick
/// failure leaves more time for the next handshake.
async fn try_endpoints<F, Fut>(endpoints: &[SocketAddr], attempt: F) -> Option<Vec<u8>>
where
    F: Fn(SocketAddr, Instant) -> Fut,
    Fut: Future<Output = Option<Vec<u8>>>,
{
    let deadline = Instant::now() + QUERY_TIMEOUT;
    for (index, &addr) in endpoints.iter().enumerate() {
        let now = Instant::now();
        let remaining = deadline.checked_duration_since(now)?;
        if remaining.is_zero() {
            return None;
        }
        let count = (endpoints.len() - index) as u32;
        let until = now + remaining / count;
        if let Ok(Some(reply)) = timeout_at(until, attempt(addr, until)).await {
            return Some(reply);
        }
    }
    None
}

type Tls = tokio_rustls::client::TlsStream<TcpStream>;
type Driver = tokio::task::JoinSet<Result<(), hyper::Error>>;

enum Connection {
    Dot(Box<Tls>),
    Http1(hyper::client::conn::http1::SendRequest<Full<Bytes>>, Driver),
    Http2(hyper::client::conn::http2::SendRequest<Full<Bytes>>, Driver),
}

impl Connection {
    fn closed(&self) -> bool {
        match self {
            // A silent close can only be detected on the next exchange.
            Self::Dot(_) => false,
            Self::Http1(sender, _) => sender.is_closed(),
            Self::Http2(sender, _) => sender.is_closed(),
        }
    }

    async fn open(tls: Tls, http: bool) -> Option<Self> {
        use hyper::client::conn::{http1, http2};
        if !http {
            return Some(Self::Dot(Box::new(tls)));
        }
        // Eviction or cancellation also stops the associated HTTP driver.
        let mut driver = Driver::new();
        if tls.get_ref().1.alpn_protocol() == Some(b"h2") {
            let (sender, conn) = http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
                .await
                .ok()?;
            driver.spawn(conn);
            Some(Self::Http2(sender, driver))
        } else {
            let (sender, conn) = http1::handshake(TokioIo::new(tls)).await.ok()?;
            driver.spawn(conn);
            Some(Self::Http1(sender, driver))
        }
    }

    async fn exchange(&mut self, target: Option<&DohTarget>, request: &[u8]) -> Option<Vec<u8>> {
        let reply = match self {
            Self::Dot(tls) => {
                dns::write_frame(tls, request).await.ok()?;
                dns::read_frame(tls).await.ok()?
            }
            Self::Http1(sender, _driver) => {
                sender.ready().await.ok()?;
                let req = doh_request(target?, request, false)?;
                read_doh_response(sender.send_request(req).await.ok()?).await?
            }
            Self::Http2(sender, _driver) => {
                sender.ready().await.ok()?;
                let req = doh_request(target?, request, true)?;
                read_doh_response(sender.send_request(req).await.ok()?).await?
            }
        };
        dns::is_answer_to(request, &reply).then_some(reply)
    }
}

fn format_authority(host: &str, port: u16) -> String {
    let bracketed = match host.parse::<IpAddr>() {
        Ok(IpAddr::V6(_)) => format!("[{host}]"),
        _ => host.to_owned(),
    };
    if port == 443 {
        bracketed
    } else {
        format!("{bracketed}:{port}")
    }
}

fn doh_request(target: &DohTarget, request: &[u8], is_h2: bool) -> Option<Request<Full<Bytes>>> {
    let authority = format_authority(&target.host, target.port);
    let req = if is_h2 {
        // HTTP/2 needs an absolute URI for :scheme and :authority.
        Request::post(format!("https://{authority}{}", target.path))
    } else {
        Request::post(&target.path).header("host", authority)
    };
    req.header("content-type", DNS_MIME)
        .header("accept", DNS_MIME)
        .body(Full::new(Bytes::copy_from_slice(request)))
        .ok()
}

async fn read_doh_response(resp: hyper::Response<hyper::body::Incoming>) -> Option<Vec<u8>> {
    if resp.status() != hyper::StatusCode::OK {
        return None;
    }
    let collected = Limited::new(resp.into_body(), MAX_DNS_MESSAGE)
        .collect()
        .await
        .ok()?;
    Some(collected.to_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::PrivateKeyDer;
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    fn origin(uid: u32, mark: u32) -> Origin {
        Origin::of("192.0.2.53:53".parse().unwrap(), mark, Some(uid)).unwrap()
    }

    fn config(mode: DnsMode, server: String, addr: SocketAddr) -> Arc<DnsConfig> {
        Arc::new(DnsConfig {
            mode,
            server: Some(server),
            bootstrap: vec![addr.ip()],
            ..Default::default()
        })
    }

    fn sample_query() -> Vec<u8> {
        let mut bytes = b"\x12\x34\x01\0\0\x01\0\0\0\0\0\0\x03www\x07example\0".to_vec();
        bytes.extend_from_slice(&[0, 1, 0, 1]);
        bytes
    }

    fn test_tls(host: &str) -> (TlsAcceptor, Arc<RootCertStore>) {
        test_tls_with_alpn(
            host,
            vec![b"dot".to_vec(), b"h2".to_vec(), b"http/1.1".to_vec()],
        )
    }

    fn test_tls_with_alpn(host: &str, alpn: Vec<Vec<u8>>) -> (TlsAcceptor, Arc<RootCertStore>) {
        let certified = rcgen::generate_simple_self_signed(vec![host.to_owned()]).unwrap();
        let cert = certified.cert.der().clone();
        let key = PrivateKeyDer::try_from(certified.signing_key.serialize_der()).unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert.clone()).unwrap();
        let mut server_cfg =
            rustls::ServerConfig::builder_with_provider(crate::tls::crypto_provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert], key)
                .unwrap();
        server_cfg.alpn_protocols = alpn;
        (TlsAcceptor::from(Arc::new(server_cfg)), Arc::new(roots))
    }

    #[tokio::test]
    async fn dot_query_round_trips_over_verified_tls() {
        let (acceptor, roots) = test_tls("dns.example");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut tls = acceptor.accept(tcp).await.unwrap();
            for _ in 0..2 {
                let req = dns::read_frame(&mut tls).await.unwrap();
                let q = dns::Question::parse(&req, false).unwrap();
                let ans = q.local_answer(30, false);
                dns::write_frame(&mut tls, &ans).await.unwrap();
            }
        });
        let cfg = config(DnsMode::Dot, format!("dns.example:{}", addr.port()), addr);
        let client = Client::new(roots);
        for id in 1..=2 {
            let mut req = sample_query();
            req[0] = id;
            let ans = client
                .query(&cfg, origin(10001, 0), &req, TcpStream::connect)
                .await
                .unwrap();
            assert!(dns::is_answer_to(&req, &ans));
        }
        server.await.unwrap();
    }

    #[tokio::test]
    async fn doh_reuses_verified_http_connections_with_the_expected_authority() {
        check_doh(true).await;
        check_doh(false).await;
    }

    async fn check_doh(h2: bool) {
        use hyper::service::service_fn;
        let alpn = if h2 {
            b"h2".to_vec()
        } else {
            b"http/1.1".to_vec()
        };
        let (acceptor, roots) = test_tls_with_alpn("doh.example", vec![alpn]);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected_authority = format!("doh.example:{}", addr.port());
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let tls = acceptor.accept(tcp).await.unwrap();
            let expected = expected_authority.clone();
            let service = service_fn(move |req: Request<hyper::body::Incoming>| {
                let expected = expected.clone();
                async move {
                    if h2 {
                        assert_eq!(req.uri().scheme_str(), Some("https"));
                        assert_eq!(
                            req.uri().authority().map(|a| a.as_str()),
                            Some(expected.as_str())
                        );
                    } else {
                        assert_eq!(req.headers()["host"], expected);
                    }
                    assert_eq!(req.uri().path(), "/dns-query");
                    let body = req.into_body().collect().await.unwrap().to_bytes();
                    let q = dns::Question::parse(&body, false).unwrap();
                    let ans = q.local_answer(30, false);
                    Ok::<_, hyper::Error>(
                        hyper::Response::builder()
                            .status(200)
                            .header("content-type", DNS_MIME)
                            .body(Full::new(Bytes::from(ans)))
                            .unwrap(),
                    )
                }
            });
            if h2 {
                let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tls), service)
                    .await;
            } else {
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(tls), service)
                    .await;
            }
        });
        let cfg = config(
            DnsMode::Doh,
            format!("https://doh.example:{}/dns-query", addr.port()),
            addr,
        );
        let client = Client::new(roots);
        for id in 1..=2 {
            let mut req = sample_query();
            req[0] = id;
            let ans = client
                .query(&cfg, origin(10001, 0), &req, TcpStream::connect)
                .await
                .unwrap();
            assert!(dns::is_answer_to(&req, &ans));
        }
        server.abort();
    }

    async fn dot_server(close: bool) -> (tokio::task::JoinHandle<()>, Client, Arc<DnsConfig>) {
        let (acceptor, roots) = test_tls("dns.example");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut sessions = tokio::task::JoinSet::new();
            loop {
                let (tcp, _) = listener.accept().await.unwrap();
                let acceptor = acceptor.clone();
                sessions.spawn(async move {
                    let mut tls = acceptor.accept(tcp).await.unwrap();
                    while let Ok(req) = dns::read_frame(&mut tls).await {
                        let q = dns::Question::parse(&req, false).unwrap();
                        dns::write_frame(&mut tls, &q.local_answer(30, false))
                            .await
                            .unwrap();
                        if close {
                            break;
                        }
                    }
                });
            }
        });
        let cfg = config(DnsMode::Dot, format!("dns.example:{}", addr.port()), addr);
        (server, Client::new(roots), cfg)
    }

    #[tokio::test]
    async fn encrypted_connections_are_exclusive_to_the_uid_mark_and_config_generation() {
        let (server, client, cfg) = dot_server(false).await;
        let replacement = Arc::new((*cfg).clone());
        let other = Origin::of("192.0.2.54:53".parse().unwrap(), 1, Some(10001)).unwrap();
        let dials = std::cell::Cell::new(0);
        let connect = |addr: SocketAddr| {
            dials.set(dials.get() + 1);
            TcpStream::connect(addr)
        };
        for (config, owner, expected) in [
            (&cfg, origin(10001, 1), 1),
            (&cfg, origin(10001, 1), 1),
            (&cfg, origin(10002, 1), 2),
            (&cfg, origin(10001, 2), 3),
            (&replacement, origin(10001, 1), 4),
            (&cfg, other, 5),
            (&cfg, origin(10001, 1), 5),
        ] {
            let req = sample_query();
            let response = client.query(config, owner, &req, connect).await.unwrap();
            assert!(dns::is_answer_to(&req, &response));
            assert_eq!(dials.get(), expected);
        }
        server.abort();
    }

    #[tokio::test]
    async fn a_silent_cached_session_leaves_half_the_budget_for_a_fresh_dial() {
        let (acceptor, roots) = test_tls("dns.example");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut tls = acceptor.accept(tcp).await.unwrap();
            let req = dns::read_frame(&mut tls).await.unwrap();
            let answer = dns::Question::parse(&req, false)
                .unwrap()
                .local_answer(30, false);
            dns::write_frame(&mut tls, &answer).await.unwrap();
            tls
        });
        let cfg = config(DnsMode::Dot, format!("dns.example:{}", addr.port()), addr);
        let owner = origin(10001, 0);
        let client = Client::new(roots);
        let req = sample_query();
        client
            .query(&cfg, owner, &req, TcpStream::connect)
            .await
            .unwrap();
        // Keep the server socket open without reading the second question.
        let held = server.await.unwrap();
        tokio::time::pause();
        let retried = std::cell::Cell::new(None);
        let query = client.query(&cfg, owner, &req, |target| {
            retried.set(Some((target, Instant::now())));
            std::future::ready(Err(io::ErrorKind::ConnectionRefused.into()))
        });
        // Pausing after real TLS I/O can land between timer ticks. Use the
        // same virtual clock for both the reference deadline and the retry.
        let (reply, halfway) = tokio::join!(query, async {
            tokio::time::sleep(QUERY_TIMEOUT / 2).await;
            Instant::now()
        });
        assert!(reply.is_none());
        assert_eq!(retried.get(), Some((addr, halfway)));
        drop(held);
    }

    #[tokio::test]
    async fn expired_or_closed_connections_are_replaced_on_the_same_endpoint() {
        for close in [true, false] {
            let (server, client, cfg) = dot_server(close).await;
            let dials = std::cell::Cell::new(0);
            let connect = |addr: SocketAddr| {
                dials.set(dials.get() + 1);
                TcpStream::connect(addr)
            };
            let req = sample_query();
            for attempt in 1..=2 {
                let answer = client
                    .query(&cfg, origin(10001, 1), &req, connect)
                    .await
                    .unwrap();
                assert!(dns::is_answer_to(&req, &answer));
                assert_eq!(dials.get(), attempt);
                if !close {
                    tokio::time::pause();
                    tokio::time::advance(Duration::from_secs(11)).await;
                    tokio::task::yield_now().await;
                    assert_eq!(client.idle.len(), 0);
                    tokio::time::resume();
                }
            }
            server.abort();
        }
    }

    #[tokio::test]
    async fn idle_connections_are_capped_even_with_many_distinct_owners() {
        let (server, client, cfg) = dot_server(false).await;
        for uid in 10001..=10020 {
            client
                .query(&cfg, origin(uid, 1), &sample_query(), TcpStream::connect)
                .await
                .unwrap();
        }
        assert_eq!(client.idle.len(), 16);
        server.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn all_bootstrap_attempts_share_one_encrypted_query_deadline() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (_, roots) = test_tls("dns.example");
        for mode in [DnsMode::Doh, DnsMode::Dot] {
            let cfg = DnsConfig {
                mode,
                server: Some(
                    if mode == DnsMode::Dot {
                        "dns.example"
                    } else {
                        "https://dns.example/dns-query"
                    }
                    .to_owned(),
                ),
                bootstrap: (1..=4).map(|x| IpAddr::from([192, 0, 2, x])).collect(),
                ..Default::default()
            };
            cfg.validate().unwrap();
            let calls = AtomicUsize::new(0);
            let start = tokio::time::Instant::now();
            let reply = Client::new(roots.clone())
                .query(&Arc::new(cfg), origin(10001, 0), &sample_query(), |_| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    std::future::pending()
                })
                .await;
            assert!(reply.is_none());
            assert_eq!(calls.load(Ordering::Relaxed), 4);
            assert_eq!(start.elapsed(), QUERY_TIMEOUT, "{mode:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_address_leaves_time_for_a_working_resolver() {
        let first = SocketAddr::from(([192, 0, 2, 1], 443));
        let second = SocketAddr::from(([192, 0, 2, 2], 443));
        let start = Instant::now();
        let result = try_endpoints(&[first, second], |addr, _| async move {
            if addr == first {
                std::future::pending().await
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            Some(vec![1])
        })
        .await;
        assert_eq!(result, Some(vec![1]));
        assert_eq!(
            start.elapsed(),
            QUERY_TIMEOUT / 2 + Duration::from_millis(100)
        );
    }
}
