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

#[tokio::test]
async fn early_server_bytes_cannot_skip_http_filtering_on_port_80() {
    let rig = rig(Setup {
        rules: "||ads.example^\n",
        domain_only: true,
        https_destination: Some(80),
        server_spoke: Some(Box::new(|_| panic!("server hook consulted on port 80"))),
        ..Setup::default()
    })
    .await;

    let response = plain_response(plain_request(&rig, "/").await).await;
    assert!(response.starts_with("HTTP/1.1 403 "), "{response}");
    assert_eq!(rig.count(Counter::HostsBlocked), 1);
    assert_eq!(rig.dials.load(Relaxed), 0);
}

#[tokio::test]
async fn a_client_hello_started_on_an_alternate_port_takes_precedence_over_a_server_banner() {
    let rig = rig(Setup {
        rules: "||site.test^\n",
        https_destination: Some(8443),
        server_spoke: Some(Box::new(|_| Some(Box::pin(std::future::ready(()))))),
        ..Setup::default()
    })
    .await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (app, delivered) = tokio::join!(
        TcpStream::connect(listener.local_addr().unwrap()),
        listener.accept(),
    );
    let mut app = app.unwrap();
    let (delivered, _) = delivered.unwrap();

    let config = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(RootCertStore::empty())
        .with_no_client_auth();
    let mut tls =
        rustls::ClientConnection::new(Arc::new(config), ServerName::try_from(HOST).unwrap())
            .unwrap();
    let mut hello = Vec::new();
    tls.write_tls(&mut hello).unwrap();

    app.write_all(&hello[..1]).await.unwrap();
    delivered.readable().await.unwrap();
    let connection = tokio::spawn(conduct(rig.ctx.clone(), delivered, rig.origin));
    // Leave the ClientHello incomplete beyond the banner's head start.
    assert!(
        tokio::time::timeout(Duration::from_millis(100), app.read_u8())
            .await
            .is_err()
    );
    app.write_all(&hello[1..]).await.unwrap();
    let error = tokio::time::timeout(Duration::from_millis(500), app.read_u8())
        .await
        .unwrap()
        .unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset);
    connection.await.unwrap().unwrap();
    assert_eq!(rig.count(Counter::HostsBlocked), 1);
    assert_eq!(rig.dials.load(Relaxed), 0);
}
