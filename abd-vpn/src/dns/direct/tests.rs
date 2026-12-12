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

use super::*;
use abd_engine::proxy_config::{ProxyConfig, ProxyMode};
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

const QUERY: &[u8] = b"\xab\xcd\x01\0\0\x01\0\0\0\0\0\0\x04site\x04test\0\0\x01\0\x01";

fn direct(config: ProxyConfig, protect: Protect) -> Direct {
    let mut policy = Policy::test(Some(10001));
    policy.proxy_cfg = Some(Arc::new(RwLock::new(Arc::new(config))));
    policy.direct_connect = Some(Arc::new(|addr| Box::pin(TcpStream::connect(addr))));
    Direct {
        policy,
        protect,
        slots: Limits::with_capacity(4),
        replies: mpsc::channel(1).0,
        ordinary: mpsc::channel(1).0,
        mtu: 1500,
    }
}

fn proxied(port: u16) -> ProxyConfig {
    ProxyConfig {
        mode: ProxyMode::Http,
        host: Some("127.0.0.1".into()),
        port,
        udp_direct_fallback: true,
        ..ProxyConfig::default()
    }
}

#[tokio::test]
async fn bypassed_queries_use_the_protected_original_socket_and_ignore_unrelated_answers() {
    let upstream = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = upstream.local_addr().unwrap();
    let mut cfg = proxied(443);
    cfg.bypass.push("127.0.0.0/8".into());
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let direct = direct(
        cfg,
        Arc::new(move |_| {
            count.fetch_add(1, Ordering::Relaxed);
            true
        }),
    );
    let responder = tokio::spawn(async move {
        let mut b = [0u8; 512];
        let (n, peer) = upstream.recv_from(&mut b).await.unwrap();
        assert_eq!(&b[..n], QUERY);
        b[2] = 0x81;
        b[0] ^= 1;
        upstream.send_to(&b[..n], peer).await.unwrap();
        b[0] ^= 1;
        b[13] = b'x';
        upstream.send_to(&b[..n], peer).await.unwrap();
        b[13] = b's';
        upstream.send_to(&b[..n], peer).await.unwrap();
    });
    let question = Question::parse(QUERY, false).unwrap();
    let answer = direct.forward(addr, QUERY, &question).await.unwrap();
    assert!(question.matches(&answer));
    responder.await.unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn failed_dns_proxy_never_uses_the_direct_udp_fallback() {
    let upstream = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = upstream.local_addr().unwrap();
    let mut direct = direct(proxied(8080), Arc::new(|_| panic!("direct attempt")));
    direct.policy.direct_connect = Some(Arc::new(|addr| {
        assert_eq!(addr.port(), 8080);
        Box::pin(async { Err(std::io::ErrorKind::ConnectionRefused.into()) })
    }));
    let question = Question::parse(QUERY, false).unwrap();
    assert!(direct.forward(addr, QUERY, &question).await.is_none());
    assert!(upstream.try_recv(&mut [0; 512]).is_err());
}

async fn proxy_request(listener: TcpListener) -> (TcpStream, Vec<u8>) {
    let (mut s, _) = listener.accept().await.unwrap();
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        headers.push(s.read_u8().await.unwrap());
    }
    assert!(headers.starts_with(b"CONNECT 192.0.2.7:53 "));
    s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
    let mut query = dns::read_frame(&mut s).await.unwrap();
    assert_eq!(query, QUERY);
    query[2] |= 0x80;
    (s, query)
}

#[tokio::test]
async fn a_proxy_carries_the_question_over_tcp_to_the_original_destination() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let direct = direct(
        proxied(listener.local_addr().unwrap().port()),
        Arc::new(|_| panic!("direct attempt")),
    );
    let responder = tokio::spawn(async move {
        let (mut s, reply) = proxy_request(listener).await;
        dns::write_frame(&mut s, &reply).await.unwrap();
    });
    let question = Question::parse(QUERY, false).unwrap();
    let answer = direct
        .forward("192.0.2.7:53".parse().unwrap(), QUERY, &question)
        .await
        .unwrap();
    assert!(question.matches(&answer));
    responder.await.unwrap();
}

#[tokio::test]
async fn no_protected_socket_means_no_answer_or_unprotected_retry() {
    let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let direct = direct(ProxyConfig::default(), Arc::new(|_| false));
    let q = Question::parse(QUERY, false).unwrap();
    assert!(
        timeout(
            Duration::from_secs(2),
            direct.forward(s.local_addr().unwrap(), QUERY, &q)
        )
        .await
        .unwrap()
        .is_none()
    );
    assert!(s.try_recv(&mut [0; 512]).is_err());
}

#[test]
fn udp_replies_exceeding_either_the_client_limit_or_tunnel_mtu_request_a_tcp_retry() {
    let mut direct = direct(ProxyConfig::default(), Arc::new(|_| true));
    let app = "[2001:db8::1]:3000".parse().unwrap();
    let peer = "[2001:db8::2]:53".parse().unwrap();
    let packet = datagram::packet(app, peer, QUERY, 1500).unwrap();
    let d = datagram::parse(&packet).unwrap();
    let q = Question::parse(QUERY, false).unwrap();
    assert_eq!(direct.fit(&d, &q, vec![0; 512]).len(), 512);
    let retry = q.local_answer(0, true);
    assert_eq!(direct.fit(&d, &q, vec![0; 513]), retry);
    direct.mtu = 512;
    assert_eq!(direct.fit(&d, &q, vec![0; 512]), retry);
}

fn engine(dir: &std::path::Path, rules: &str) -> Arc<crate::engine::Engine> {
    let paths = abd_engine::paths::Paths::new(dir);
    std::fs::create_dir_all(paths.rules()).unwrap();
    std::fs::write(paths.apps(), "com.app\n").unwrap();
    std::fs::write(paths.user_rules(), rules).unwrap();
    crate::engine::Engine::open(
        dir,
        rustls::RootCertStore::empty(),
        Arc::new(crate::dns::tests::Device::default()),
    )
    .unwrap()
}

#[tokio::test]
async fn direct_udp_checks_the_address_before_the_name_and_preserves_opaque_and_paused_datagrams() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(
        dir.path(),
        "||site.test^\n192.0.2.1:53$network\n@@192.0.2.2:53$network\n",
    );
    let attempts = Arc::new(AtomicUsize::new(0));
    let count = attempts.clone();
    let mut d = direct(
        ProxyConfig::default(),
        Arc::new(move |_| {
            count.fetch_add(1, Ordering::Relaxed);
            false
        }),
    );
    d.policy = engine.udp_policy();
    let (tx, mut replies) = mpsc::channel(4);
    d.replies = tx;
    let (tx, mut ordinary) = mpsc::channel(4);
    d.ordinary = tx;
    let packet = |last, payload: &[u8]| {
        let app = "10.0.0.2:20000".parse().unwrap();
        datagram::packet(app, ([192, 0, 2, last], 53).into(), payload, 1500).unwrap()
    };
    d.handle(packet(1, QUERY)).await;
    assert_eq!(attempts.load(Ordering::Relaxed), 0);
    d.handle(packet(2, QUERY)).await;
    assert_eq!(attempts.load(Ordering::Relaxed), 1);
    assert!(replies.try_recv().is_err());
    assert!(ordinary.try_recv().is_err());
    d.handle(packet(3, QUERY)).await;
    let bytes = replies.try_recv().unwrap();
    assert_eq!(
        datagram::parse(&bytes).unwrap().payload,
        Question::parse(QUERY, false)
            .unwrap()
            .local_answer(0, false)
    );
    d.handle(packet(3, b"opaque")).await;
    assert_eq!(ordinary.try_recv().unwrap(), packet(3, b"opaque"));
    let until = abd_engine::clock::now() + 600;
    std::fs::write(engine.paths().pauses(), format!("{until} com.app\n")).unwrap();
    engine.apply();
    d.handle(packet(1, QUERY)).await;
    assert_eq!(ordinary.try_recv().unwrap(), packet(1, QUERY));
    d.policy.lookup = Arc::new(|_, _| None);
    d.handle(packet(3, QUERY)).await;
    assert!(ordinary.try_recv().is_err());
    assert!(replies.try_recv().is_err());
    assert_eq!(attempts.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn an_in_flight_answer_cannot_follow_a_removed_and_readded_app() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(dir.path(), "");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut d = direct(
        proxied(listener.local_addr().unwrap().port()),
        Arc::new(|_| panic!("direct attempt")),
    );
    d.policy = Policy {
        direct_connect: d.policy.direct_connect,
        proxy_cfg: d.policy.proxy_cfg,
        ..engine.udp_policy()
    };
    let (tx, mut replies) = mpsc::channel(1);
    d.replies = tx;
    let app = "10.0.0.2:20000".parse().unwrap();
    let target = "192.0.2.7:53".parse().unwrap();
    let packet = datagram::packet(app, target, QUERY, 1500).unwrap();
    let responder = async {
        let (mut stream, reply) = proxy_request(listener).await;
        for apps in ["", "com.app\n"] {
            std::fs::write(engine.paths().apps(), apps).unwrap();
            engine.apply();
        }
        dns::write_frame(&mut stream, &reply).await.unwrap();
    };
    timeout(Duration::from_secs(3), async {
        tokio::join!(d.handle(packet), responder)
    })
    .await
    .unwrap();
    assert!(replies.try_recv().is_err());
}
