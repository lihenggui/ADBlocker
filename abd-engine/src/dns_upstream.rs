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

use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};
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
use crate::dns_config::{DnsConfig, DnsMode, DohTarget, DotTarget};

/// Matches Root's total pending DNS capacity so one app's per-UID limit (64)
/// cannot starve other apps' encrypted DNS queries.
const MAX_INFLIGHT: usize = 256;
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_DNS_MESSAGE: usize = 65535;
const DNS_MIME: &str = "application/dns-message";

static INFLIGHT: Semaphore = Semaphore::const_new(MAX_INFLIGHT);

struct CachedConnector {
    roots_ptr: usize,
    dot: TlsConnector,
    doh: TlsConnector,
}

static TLS_CACHE: OnceLock<Mutex<Option<CachedConnector>>> = OnceLock::new();

/// Forwards a wire-format DNS query over DoT or DoH when configured.
/// Returns `None` in `System` mode or if no encrypted endpoint answers in time.
pub async fn query<F, Fut>(
    cfg: &DnsConfig,
    roots: Arc<RootCertStore>,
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
    match cfg.mode {
        DnsMode::System => None,
        DnsMode::Dot => {
            let target = cfg.dot_target().ok()?;
            let endpoints = cfg.endpoints(&target.host, target.port);
            query_dot(&target, &endpoints, roots, request, connect).await
        }
        DnsMode::Doh => {
            let target = cfg.doh_target().ok()?;
            let endpoints = cfg.endpoints(&target.host, target.port);
            query_doh(&target, &endpoints, roots, request, connect).await
        }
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

fn tls_connector(roots: Arc<RootCertStore>, is_doh: bool) -> Option<TlsConnector> {
    let ptr = Arc::as_ptr(&roots) as usize;
    let cache = TLS_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap();
    if let Some(entry) = guard.as_ref()
        && entry.roots_ptr == ptr
    {
        return Some(if is_doh {
            entry.doh.clone()
        } else {
            entry.dot.clone()
        });
    }
    let dot = build_connector(roots.clone(), &[b"dot"])?;
    let doh = build_connector(roots, &[b"h2", b"http/1.1"])?;
    let selected = if is_doh { doh.clone() } else { dot.clone() };
    *guard = Some(CachedConnector {
        roots_ptr: ptr,
        dot,
        doh,
    });
    Some(selected)
}

/// Reserve a share of one deadline for every remaining address. A quick
/// failure leaves more time for the next handshake.
async fn try_endpoints<F, Fut>(endpoints: &[SocketAddr], attempt: F) -> Option<Vec<u8>>
where
    F: Fn(SocketAddr) -> Fut,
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
        if let Ok(Some(reply)) = timeout_at(now + remaining / count, attempt(addr)).await {
            return Some(reply);
        }
    }
    None
}

async fn query_dot<F, Fut>(
    target: &DotTarget,
    endpoints: &[SocketAddr],
    roots: Arc<RootCertStore>,
    request: &[u8],
    connect: F,
) -> Option<Vec<u8>>
where
    F: Fn(SocketAddr) -> Fut,
    Fut: Future<Output = io::Result<TcpStream>>,
{
    let connector = tls_connector(roots, false)?;
    let server_name = ServerName::try_from(target.host.clone()).ok()?;
    let (connect, connector, server_name) = (&connect, &connector, &server_name);
    try_endpoints(endpoints, |addr| async move {
        let tcp = connect(addr).await.ok()?;
        let _ = tcp.set_nodelay(true);
        let mut tls = connector.connect(server_name.clone(), tcp).await.ok()?;
        dns::write_frame(&mut tls, request).await.ok()?;
        let reply = dns::read_frame(&mut tls).await.ok()?;
        dns::is_answer_to(request, &reply).then_some(reply)
    })
    .await
}

async fn query_doh<F, Fut>(
    target: &DohTarget,
    endpoints: &[SocketAddr],
    roots: Arc<RootCertStore>,
    request: &[u8],
    connect: F,
) -> Option<Vec<u8>>
where
    F: Fn(SocketAddr) -> Fut,
    Fut: Future<Output = io::Result<TcpStream>>,
{
    let connector = tls_connector(roots, true)?;
    let server_name = ServerName::try_from(target.host.clone()).ok()?;
    let (connect, connector, server_name) = (&connect, &connector, &server_name);
    try_endpoints(endpoints, |addr| async move {
        let tcp = connect(addr).await.ok()?;
        let _ = tcp.set_nodelay(true);
        let tls = connector.connect(server_name.clone(), tcp).await.ok()?;
        let is_h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2");
        let reply = send_doh_request(tls, target, request, is_h2).await?;
        dns::is_answer_to(request, &reply).then_some(reply)
    })
    .await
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

async fn send_doh_request(
    tls: tokio_rustls::client::TlsStream<TcpStream>,
    target: &DohTarget,
    request: &[u8],
    is_h2: bool,
) -> Option<Vec<u8>> {
    // Dropping a timed-out exchange must also stop its HTTP driver.
    let mut driver = tokio::task::JoinSet::new();
    let authority = format_authority(&target.host, target.port);
    if is_h2 {
        // HTTP/2 requires a full HTTPS URI so hyper populates :scheme=https and :authority.
        let uri = format!("https://{authority}{}", target.path);
        let req = Request::post(uri)
            .header("content-type", DNS_MIME)
            .header("accept", DNS_MIME)
            .body(Full::new(Bytes::copy_from_slice(request)))
            .ok()?;
        let (mut sender, conn) =
            hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(tls))
                .await
                .ok()?;
        driver.spawn(conn);
        read_doh_response(sender.send_request(req).await.ok()?).await
    } else {
        let req = Request::post(&target.path)
            .header("host", &authority)
            .header("content-type", DNS_MIME)
            .header("accept", DNS_MIME)
            .body(Full::new(Bytes::copy_from_slice(request)))
            .ok()?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .ok()?;
        driver.spawn(conn);
        read_doh_response(sender.send_request(req).await.ok()?).await
    }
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

    fn sample_query() -> Vec<u8> {
        let mut bytes = b"\x12\x34\x01\0\0\x01\0\0\0\0\0\0\x03www\x07example\0".to_vec();
        bytes.extend_from_slice(&[0, 1, 0, 1]);
        bytes
    }

    fn test_tls(host: &str) -> (TlsAcceptor, Arc<RootCertStore>) {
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
        server_cfg.alpn_protocols = vec![b"dot".to_vec(), b"h2".to_vec(), b"http/1.1".to_vec()];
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
            let req = dns::read_frame(&mut tls).await.unwrap();
            let q = dns::Question::parse(&req, false).unwrap();
            let ans = q.local_answer(30, false);
            dns::write_frame(&mut tls, &ans).await.unwrap();
        });
        let target = DotTarget {
            host: "dns.example".into(),
            port: addr.port(),
        };
        let req = sample_query();
        let ans = query_dot(&target, &[addr], roots, &req, TcpStream::connect)
            .await
            .unwrap();
        assert!(dns::is_answer_to(&req, &ans));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn doh_query_round_trips_over_verified_https_with_valid_h2_authority() {
        use hyper::service::service_fn;
        let (acceptor, roots) = test_tls("doh.example");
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
                    assert_eq!(req.uri().scheme_str(), Some("https"));
                    assert_eq!(
                        req.uri().authority().map(|a| a.as_str()),
                        Some(expected.as_str())
                    );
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
            let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                .serve_connection(TokioIo::new(tls), service)
                .await;
        });
        let target = DohTarget {
            host: "doh.example".into(),
            port: addr.port(),
            path: "/dns-query".into(),
        };
        let req = sample_query();
        let ans = query_doh(&target, &[addr], roots, &req, TcpStream::connect)
            .await
            .unwrap();
        assert!(dns::is_answer_to(&req, &ans));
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
            let reply = query(&cfg, roots.clone(), &sample_query(), |_| {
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
        let result = try_endpoints(&[first, second], |addr| async move {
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
