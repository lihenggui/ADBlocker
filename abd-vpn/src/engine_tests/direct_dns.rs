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
use crate::fake::app_and_channels;
use crate::tunnel::{self, Config};
use abd_engine::dns::{self, Question};

const ASK: &[u8] = b"\xab\xcd\x01\0\0\x01\0\0\0\0\0\0\x07blocked\x04test\0\0\x01\0\x01";
const SERVER_53: &str = "192.0.2.53:53";

#[tokio::test]
async fn direct_udp_is_filtered_without_a_virtual_resolver_and_preserves_endpoints() {
    let rig = rig(CHOSEN).await;
    let engine = &rig.engine;
    let (mut app, tun) = app_and_channels();
    tokio::spawn(tunnel::run(
        tun,
        Config {
            mtu: 1500,
            handler: engine.handler(),
            reach: Some(engine.reach()),
            protect: engine.protect(),
            policy: engine.udp_policy(),
            dns: None,
        },
    ));
    for (source, server) in [
        ("10.0.0.3:2200", SERVER_53),
        ("[2001:db8::3]:2200", "[2001:db8::53]:53"),
    ] {
        let source = source.parse().unwrap();
        let server = server.parse().unwrap();
        app.send(crate::datagram::packet(source, server, ASK, 1500).unwrap())
            .await;
        let bytes = app.given().await.unwrap();
        let reply = crate::datagram::parse(&bytes).unwrap();
        assert_eq!(reply.app, server);
        assert_eq!(reply.server, source);
        assert_eq!(
            reply.payload,
            Question::parse(ASK, false).unwrap().local_answer(0, false)
        );
    }
}

#[tokio::test]
async fn a_preconnected_direct_tcp_query_gets_the_local_answer_without_reaching_its_server() {
    let mut rig = rig_with(CHOSEN, Way::Reached).await;
    let handle = rig.app.connect(SERVER_53);
    rig.app.until(|app| app.socket(handle).may_send()).await;
    let mut data = Vec::new();
    dns::write_frame(&mut data, ASK).await.unwrap();
    rig.app.socket(handle).send_slice(&data[..1]).unwrap();
    rig.app.socket(handle).send_slice(&data[1..]).unwrap();
    let expected = Question::parse(ASK, false).unwrap().local_answer(0, false);
    let mut got = Vec::new();
    rig.app
        .until(|app| {
            got.extend(app.read(handle));
            got.len() >= expected.len() + 2
        })
        .await;
    assert_eq!(
        dns::read_frame(&mut got.as_slice()).await.unwrap(),
        expected
    );
    assert!(rig.received.lock().unwrap().iter().all(Vec::is_empty));
}

#[tokio::test]
async fn opaque_tcp_on_port_53_is_spliced_with_its_original_prefix() {
    let mut rig = rig_with(CHOSEN, Way::Reached).await;
    assert_eq!(
        answered_on(&mut rig, SERVER_53, b"\0\x03abc").await,
        b"pong"
    );
    assert_eq!(rig.received.lock().unwrap()[0], b"\0\x03abc");
}

#[tokio::test]
async fn direct_tcp_rechecks_the_same_package_after_a_pause_and_filters_cnames() {
    let rig = rig(CHOSEN).await;
    let ctx = rig.engine.ctx.clone();
    let origin = Origin::of(SERVER_53.parse().unwrap(), 0, Some(UID)).unwrap();
    let (mut client, app) = pair().await;
    let (backend, mut upstream) = pair().await;
    let task = tokio::spawn(crate::dns::stream(
        ctx.clone(),
        origin,
        "com.app".into(),
        app,
        backend,
    ));
    dns::write_frame(&mut client, ASK).await.unwrap();
    let blocked = Question::parse(ASK, false).unwrap().local_answer(0, false);
    assert_eq!(dns::read_frame(&mut client).await.unwrap(), blocked);
    let original = ctx.selection.apps.read().unwrap().clone();
    *ctx.selection.apps.write().unwrap() = Arc::default();
    dns::write_frame(&mut client, ASK).await.unwrap();
    assert_eq!(dns::read_frame(&mut upstream).await.unwrap(), ASK);
    let mut forwarded = ASK.to_vec();
    forwarded[2] = 0x81;
    dns::write_frame(&mut upstream, &forwarded).await.unwrap();
    assert_eq!(dns::read_frame(&mut client).await.unwrap(), forwarded);
    *ctx.selection.apps.write().unwrap() = original;
    let mut second = ASK.to_vec();
    second[13..20].copy_from_slice(b"allowed");
    dns::write_frame(&mut client, &second).await.unwrap();
    assert_eq!(dns::read_frame(&mut upstream).await.unwrap(), second);
    let mut reply = second.clone();
    reply[2] = 0x81;
    reply[7] = 1;
    reply.extend_from_slice(b"\xc0\x0c\0\x05\0\x01\0\0\0\x3c\0\x0e\x07blocked\x04test\0");
    dns::write_frame(&mut upstream, &reply).await.unwrap();
    assert_eq!(
        dns::read_frame(&mut client).await.unwrap(),
        Question::parse(&second, false)
            .unwrap()
            .local_answer(0, false)
    );
    dns::write_frame(&mut client, &second).await.unwrap();
    dns::read_frame(&mut upstream).await.unwrap();
    reply[0] ^= 1;
    dns::write_frame(&mut upstream, &reply).await.unwrap();
    assert!(task.await.unwrap().is_err());
}

async fn pair() -> (TcpStream, TcpStream) {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let socket = TcpStream::connect(server.local_addr().unwrap())
        .await
        .unwrap();
    (socket, server.accept().await.unwrap().0)
}

#[tokio::test(start_paused = true)]
async fn an_idle_preconnection_still_filters_its_first_lookup() {
    let rig = rig(CHOSEN).await;
    let origin = Origin::of(SERVER_53.parse().unwrap(), 0, Some(UID)).unwrap();
    let (mut client, app) = pair().await;
    let (backend, _upstream) = pair().await;
    let task = tokio::spawn(crate::dns::stream(
        rig.engine.ctx.clone(),
        origin,
        "com.app".into(),
        app,
        backend,
    ));
    tokio::task::yield_now().await;
    tokio::time::advance(std::time::Duration::from_secs(5)).await;
    tokio::task::yield_now().await;
    dns::write_frame(&mut client, ASK).await.unwrap();
    let expected = Question::parse(ASK, false).unwrap().local_answer(0, false);
    assert_eq!(dns::read_frame(&mut client).await.unwrap(), expected);
    task.abort();
}
