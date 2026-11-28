// Copyright (C) 2026 Mercury Li
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License version 3 as
// published by the Free Software Foundation.
//
// This program is distributed in the hope that it will be useful, but
// WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.

use super::*;
use abd_engine::stats::{Counter, Snapshot};
use tokio::time::timeout;

const BANNER: &[u8] = b"SSH-2.0-test-server\r\n";
const WAIT: Duration = Duration::from_millis(500);
const ALTERNATE_TLS: &str = "93.184.216.34:8443";

#[tokio::test]
async fn a_server_first_banner_is_forwarded_promptly_and_intact_on_the_preconnected_socket() {
    let mut rig = rig_with_banner(CHOSEN, Way::Reached, |_| {}, BANNER).await;
    let handle = rig.app.connect("93.184.216.34:2222");
    let mut received = Vec::new();
    timeout(
        WAIT,
        rig.app.until(|app| {
            received.extend(app.read(handle));
            received.len() >= BANNER.len()
        }),
    )
    .await
    .expect("the banner should arrive before the client sends any bytes");
    assert_eq!(received, BANNER);

    let reply = b"SSH-2.0-test-client\r\n";
    rig.app.socket(handle).send_slice(reply).unwrap();
    timeout(
        WAIT,
        rig.app.until(|_| !rig.received.lock().unwrap().is_empty()),
    )
    .await
    .unwrap();
    assert_eq!(*rig.received.lock().unwrap(), [reply.to_vec()]);
    assert_eq!(rig.connects.load(Relaxed), 1);
    assert!(rig.engine.ready.lock().unwrap().is_empty());
}

async fn blocked_tls_after_early_server_bytes(server: &str, delay_client: bool) {
    let mut rig = rig_with_banner(CHOSEN, Way::Reached, |_| {}, BANNER).await;
    let hello = hello("blocked.test");
    let handle = rig.app.connect(server);
    rig.app.until(|app| app.socket(handle).may_send()).await;
    if delay_client {
        // The server has already sent its banner. Port 443 must wait for the client.
        assert!(
            timeout(
                Duration::from_millis(100),
                rig.app.until(|app| !app.read(handle).is_empty()),
            )
            .await
            .is_err()
        );
    }
    rig.app.socket(handle).send_slice(&hello).unwrap();
    timeout(
        WAIT,
        rig.app.until(|app| {
            assert!(app.read(handle).is_empty());
            app.socket(handle).state() == tcp::State::Closed
        }),
    )
    .await
    .unwrap();
    let stats = rig.engine.paths().stats();
    rig.engine
        .ctx
        .services
        .stats
        .finish_writing(&stats)
        .unwrap();
    let snapshot = Snapshot::read(&stats, clock::now()).unwrap();
    assert_eq!(snapshot.totals[Counter::HostsBlocked as usize], 1);
    timeout(
        WAIT,
        rig.app.until(|_| !rig.received.lock().unwrap().is_empty()),
    )
    .await
    .unwrap();
    assert_eq!(*rig.received.lock().unwrap(), [Vec::<u8>::new()]);
    assert_eq!(rig.connects.load(Relaxed), 1);
    assert!(rig.engine.ready.lock().unwrap().is_empty());
}

#[tokio::test]
async fn early_server_bytes_on_port_443_do_not_prevent_a_domain_block() {
    blocked_tls_after_early_server_bytes(SERVER, true).await;
}

#[tokio::test]
async fn an_immediate_client_hello_on_an_alternate_port_is_still_blocked() {
    blocked_tls_after_early_server_bytes(ALTERNATE_TLS, false).await;
}

#[tokio::test]
async fn client_first_passthrough_on_an_alternate_port_reuses_the_preconnected_socket() {
    let mut rig = rig_with(CHOSEN, Way::Reached).await;
    let sent = hello("allowed.test");
    let reply = timeout(WAIT, answered_on(&mut rig, ALTERNATE_TLS, &sent))
        .await
        .unwrap();
    assert_eq!(reply, b"pong");
    assert_eq!(*rig.received.lock().unwrap(), [sent]);
    assert_eq!(rig.connects.load(Relaxed), 1);
    assert!(rig.engine.ready.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_server_eof_or_reset_does_not_count_as_payload() {
    for reset in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (peer, _) = listener.accept().await.unwrap();
        if reset {
            socket2::SockRef::from(&peer)
                .set_linger(Some(Duration::ZERO))
                .unwrap();
        }
        drop(peer);
        upstream.readable().await.unwrap();

        let ready = Ready::default();
        let origin = Origin::of("93.184.216.34:2222".parse().unwrap(), 1, Some(UID)).unwrap();
        ready
            .lock()
            .unwrap()
            .insert(origin.mark(), Arc::new(upstream));
        let spoke = server_spoke(ready.clone())(origin).unwrap();
        assert!(timeout(Duration::from_millis(50), spoke).await.is_err());

        let unexpected_dial = Arc::new(|_| panic!("the pre-connected socket must be reused"));
        assert!(dial(unexpected_dial, ready)(origin).await.is_ok());
    }
}
