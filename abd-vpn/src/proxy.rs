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

//! Pure-Rust outbound SOCKS5 (RFC 1928 / RFC 1929, TCP + UDP ASSOCIATE) and
//! HTTP CONNECT proxy client over protected sockets.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use abd_engine::proxy_config::{ProxyConfig, ProxyMode};
use abd_engine::update::Dial;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::platform::Connect;

const RESOLVE_TIME: Duration = Duration::from_secs(3);
const CONNECT_PROXY_TIME: Duration = Duration::from_secs(8);
const HANDSHAKE_TIME: Duration = Duration::from_secs(5);
const MAX_HTTP_HEADER: usize = 8192;
const MAX_PROXY_ADDRS: usize = 8;

const SOCKS_V5: u8 = 0x05;
const AUTH_NONE: u8 = 0x00;
const AUTH_USERPASS: u8 = 0x02;
const AUTH_NO_ACCEPTABLE: u8 = 0xff;
const CMD_CONNECT: u8 = 0x01;
const CMD_UDP_ASSOCIATE: u8 = 0x03;
const ATYP_V4: u8 = 0x01;
const ATYP_DOMAIN: u8 = 0x03;
const ATYP_V6: u8 = 0x04;

/// Active SOCKS5 UDP ASSOCIATE control stream and relay target.
pub(crate) struct Socks5UdpRelay {
    pub(crate) control: TcpStream,
    pub(crate) relay_addr: SocketAddr,
}

/// Wrap `direct` so non-bypassed TCP connections chain through the configured proxy.
pub(crate) fn wrap_connect(direct: Connect, config: Arc<RwLock<Arc<ProxyConfig>>>) -> Connect {
    Arc::new(move |dst: SocketAddr| {
        let direct = direct.clone();
        let config = config.clone();
        Box::pin(async move {
            let cfg = config.read().unwrap().clone();
            if !cfg.is_enabled() || cfg.should_bypass(dst.ip()) {
                return direct(dst).await;
            }
            connect_tcp(&direct, &cfg, dst).await
        })
    })
}

enum Target {
    Address(SocketAddr),
    Name(String, u16),
}

pub(crate) fn dial(direct: Connect, settings: PathBuf) -> Dial {
    Arc::new(move |host, port| {
        let direct = direct.clone();
        let cfg = ProxyConfig::try_load(&settings);
        Box::pin(async move {
            let cfg = cfg.map_err(|_| io::Error::other("the proxy settings cannot be read"))?;
            if !cfg.is_enabled() {
                return Ok(None);
            }
            let dst = match host.trim_matches(['[', ']']).parse::<IpAddr>() {
                Ok(ip) if cfg.should_bypass(ip) => return Ok(None),
                Ok(ip) => Target::Address(SocketAddr::new(ip, port)),
                Err(_) => Target::Name(host, port),
            };
            connect_to(&direct, &cfg, &dst).await.map(Some)
        })
    })
}

pub(crate) async fn connect_tcp(
    direct: &Connect,
    cfg: &ProxyConfig,
    dst: SocketAddr,
) -> io::Result<TcpStream> {
    connect_to(direct, cfg, &Target::Address(dst)).await
}

async fn connect_to(direct: &Connect, cfg: &ProxyConfig, dst: &Target) -> io::Result<TcpStream> {
    let (mut stream, _) = connect_proxy(direct, cfg).await?;
    match cfg.mode {
        ProxyMode::Socks5 => {
            timeout(HANDSHAKE_TIME, socks5_connect(&mut stream, cfg, dst))
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
            Ok(stream)
        }
        ProxyMode::Http => {
            timeout(HANDSHAKE_TIME, http_connect(&mut stream, cfg, dst))
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
            Ok(stream)
        }
        ProxyMode::Off => Ok(stream),
    }
}

pub(crate) async fn associate_udp(
    direct: &Connect,
    cfg: &ProxyConfig,
) -> io::Result<Socks5UdpRelay> {
    let (mut control, proxy_addr) = connect_proxy(direct, cfg).await?;
    let relay_addr = timeout(
        HANDSHAKE_TIME,
        socks5_udp_associate(&mut control, cfg, proxy_addr.ip()),
    )
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    Ok(Socks5UdpRelay {
        control,
        relay_addr,
    })
}

async fn connect_proxy(direct: &Connect, cfg: &ProxyConfig) -> io::Result<(TcpStream, SocketAddr)> {
    let addrs = resolve_proxy_addrs(cfg).await?;
    let deadline = tokio::time::Instant::now() + CONNECT_PROXY_TIME;
    let mut last_err = None;
    for addr in addrs {
        let Some(remaining) = deadline.checked_duration_since(tokio::time::Instant::now()) else {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        };
        match timeout(remaining, direct(addr)).await {
            Ok(Ok(stream)) => return Ok((stream, addr)),
            Ok(Err(err)) => last_err = Some(err),
            Err(_) => return Err(io::Error::from(io::ErrorKind::TimedOut)),
        }
    }
    Err(last_err.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::AddrNotAvailable, "proxy host unresolved")
    }))
}

async fn resolve_proxy_addrs(cfg: &ProxyConfig) -> io::Result<Vec<SocketAddr>> {
    let host = cfg
        .host
        .as_deref()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "proxy host missing"))?;
    let trimmed = host.trim_matches(['[', ']']);
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, cfg.port)]);
    }
    let addrs: Vec<SocketAddr> =
        timeout(RESOLVE_TIME, tokio::net::lookup_host((trimmed, cfg.port)))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??
            .take(MAX_PROXY_ADDRS)
            .collect();
    if addrs.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "proxy host unresolved",
        ));
    }
    Ok(addrs)
}

async fn socks5_handshake(stream: &mut TcpStream, cfg: &ProxyConfig) -> io::Result<()> {
    let has_creds = cfg.username.as_deref().is_some_and(|u| !u.is_empty())
        || cfg.password.as_deref().is_some_and(|p| !p.is_empty());
    if has_creds {
        stream
            .write_all(&[SOCKS_V5, 2, AUTH_NONE, AUTH_USERPASS])
            .await?;
    } else {
        stream.write_all(&[SOCKS_V5, 1, AUTH_NONE]).await?;
    }
    let mut reply = [0u8; 2];
    stream.read_exact(&mut reply).await?;
    if reply[0] != SOCKS_V5 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid SOCKS5 greeting",
        ));
    }
    match reply[1] {
        AUTH_NONE => Ok(()),
        AUTH_USERPASS if has_creds => socks5_userpass_auth(stream, cfg).await,
        AUTH_NO_ACCEPTABLE => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "SOCKS5 auth method rejected",
        )),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported SOCKS5 auth method",
        )),
    }
}

async fn socks5_userpass_auth(stream: &mut TcpStream, cfg: &ProxyConfig) -> io::Result<()> {
    let user = cfg.username.as_deref().unwrap_or("").as_bytes();
    let pass = cfg.password.as_deref().unwrap_or("").as_bytes();
    if user.len() > 255 || pass.len() > 255 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "SOCKS5 credentials too long",
        ));
    }
    let mut buf = Vec::with_capacity(3 + user.len() + pass.len());
    buf.push(0x01);
    buf.push(user.len() as u8);
    buf.extend_from_slice(user);
    buf.push(pass.len() as u8);
    buf.extend_from_slice(pass);
    stream.write_all(&buf).await?;
    let mut reply = [0u8; 2];
    stream.read_exact(&mut reply).await?;
    if reply[0] != 0x01 || reply[1] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "SOCKS5 authentication failed",
        ));
    }
    Ok(())
}

async fn socks5_connect(stream: &mut TcpStream, cfg: &ProxyConfig, dst: &Target) -> io::Result<()> {
    socks5_handshake(stream, cfg).await?;
    let mut req = Vec::with_capacity(22);
    req.extend_from_slice(&[SOCKS_V5, CMD_CONNECT, 0x00]);
    match dst {
        Target::Address(address) => push_socks5_addr(&mut req, *address),
        Target::Name(host, port) => {
            let length = u8::try_from(host.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
            req.extend_from_slice(&[ATYP_DOMAIN, length]);
            req.extend_from_slice(host.as_bytes());
            req.extend_from_slice(&port.to_be_bytes());
        }
    }
    stream.write_all(&req).await?;
    let _bound = read_socks5_reply(stream).await?;
    Ok(())
}

enum Socks5Addr {
    Socket(SocketAddr),
    Domain(String, u16),
}

async fn socks5_udp_associate(
    stream: &mut TcpStream,
    cfg: &ProxyConfig,
    proxy_ip: IpAddr,
) -> io::Result<SocketAddr> {
    socks5_handshake(stream, cfg).await?;
    let zero = match proxy_ip {
        IpAddr::V4(_) => SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
        IpAddr::V6(_) => SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
    };
    let mut req = Vec::with_capacity(22);
    req.extend_from_slice(&[SOCKS_V5, CMD_UDP_ASSOCIATE, 0x00]);
    push_socks5_addr(&mut req, zero);
    stream.write_all(&req).await?;
    match read_socks5_reply(stream).await? {
        Socks5Addr::Socket(bound) => {
            if bound.port() == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "SOCKS5 UDP relay port is zero",
                ));
            }
            let relay_ip = if bound.ip().is_unspecified() {
                proxy_ip
            } else {
                bound.ip()
            };
            Ok(SocketAddr::new(relay_ip, bound.port()))
        }
        Socks5Addr::Domain(host, port) => {
            if port == 0 || host.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "SOCKS5 UDP relay domain is invalid",
                ));
            }
            let addrs: Vec<SocketAddr> =
                timeout(RESOLVE_TIME, tokio::net::lookup_host((host.as_str(), port)))
                    .await
                    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??
                    .take(MAX_PROXY_ADDRS)
                    .collect();
            addrs
                .iter()
                .copied()
                .find(|a| a.is_ipv4() == proxy_ip.is_ipv4())
                .or_else(|| addrs.into_iter().next())
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::AddrNotAvailable,
                        "SOCKS5 UDP relay domain unresolved",
                    )
                })
        }
    }
}

async fn read_socks5_reply(stream: &mut TcpStream) -> io::Result<Socks5Addr> {
    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await?;
    if head[0] != SOCKS_V5 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid SOCKS5 reply version",
        ));
    }
    if head[1] != 0x00 {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("SOCKS5 request rejected (code {})", head[1]),
        ));
    }
    let addr_kind = head[3];
    match addr_kind {
        ATYP_V4 => {
            let mut octets = [0u8; 4];
            stream.read_exact(&mut octets).await?;
            let mut port = [0u8; 2];
            stream.read_exact(&mut port).await?;
            Ok(Socks5Addr::Socket(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::from(octets)),
                u16::from_be_bytes(port),
            )))
        }
        ATYP_V6 => {
            let mut octets = [0u8; 16];
            stream.read_exact(&mut octets).await?;
            let mut port = [0u8; 2];
            stream.read_exact(&mut port).await?;
            Ok(Socks5Addr::Socket(SocketAddr::new(
                IpAddr::V6(Ipv6Addr::from(octets)),
                u16::from_be_bytes(port),
            )))
        }
        ATYP_DOMAIN => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await?;
            let mut domain = vec![0u8; usize::from(len[0])];
            stream.read_exact(&mut domain).await?;
            let host = String::from_utf8(domain)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid SOCKS5 domain"))?;
            let mut port = [0u8; 2];
            stream.read_exact(&mut port).await?;
            Ok(Socks5Addr::Domain(host, u16::from_be_bytes(port)))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unknown SOCKS5 address type",
        )),
    }
}

fn push_socks5_addr(buf: &mut Vec<u8>, addr: SocketAddr) {
    match addr {
        SocketAddr::V4(v4) => {
            buf.push(ATYP_V4);
            buf.extend_from_slice(&v4.ip().octets());
            buf.extend_from_slice(&v4.port().to_be_bytes());
        }
        SocketAddr::V6(v6) => {
            buf.push(ATYP_V6);
            buf.extend_from_slice(&v6.ip().octets());
            buf.extend_from_slice(&v6.port().to_be_bytes());
        }
    }
}

/// Encapsulate a UDP payload with an RFC 1928 SOCKS5 UDP request header.
pub(crate) fn encode_udp_datagram(dst: SocketAddr, payload: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(22 + payload.len());
    buf.extend_from_slice(&[0x00, 0x00, 0x00]); // RSV=0, FRAG=0
    push_socks5_addr(&mut buf, dst);
    buf.extend_from_slice(payload);
    buf
}

/// Decapsulate an RFC 1928 SOCKS5 UDP reply datagram, rejecting fragmented frames.
pub(crate) fn decode_udp_datagram(packet: &[u8]) -> Option<(SocketAddr, &[u8])> {
    if packet.len() < 4 || packet[0] != 0 || packet[1] != 0 || packet[2] != 0 {
        return None;
    }
    match packet[3] {
        ATYP_V4 => {
            if packet.len() < 10 {
                return None;
            }
            let ip = Ipv4Addr::new(packet[4], packet[5], packet[6], packet[7]);
            let port = u16::from_be_bytes([packet[8], packet[9]]);
            Some((SocketAddr::new(IpAddr::V4(ip), port), &packet[10..]))
        }
        ATYP_V6 => {
            if packet.len() < 22 {
                return None;
            }
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&packet[4..20]);
            let port = u16::from_be_bytes([packet[20], packet[21]]);
            Some((
                SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port),
                &packet[22..],
            ))
        }
        _ => None,
    }
}

async fn http_connect(stream: &mut TcpStream, cfg: &ProxyConfig, dst: &Target) -> io::Result<()> {
    let authority = match dst {
        Target::Address(address) => address.to_string(),
        Target::Name(host, port) => format!("{host}:{port}"),
    };
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if cfg.username.as_deref().is_some_and(|u| !u.is_empty())
        || cfg.password.as_deref().is_some_and(|p| !p.is_empty())
    {
        let creds = format!(
            "{}:{}",
            cfg.username.as_deref().unwrap_or(""),
            cfg.password.as_deref().unwrap_or("")
        );
        req.push_str("Proxy-Authorization: Basic ");
        req.push_str(&base64_encode(creds.as_bytes()));
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await?;

    // Read one byte at a time until "\r\n\r\n" so split headers block cleanly
    // without spinning and tunneled server-first bytes stay unread on the stream.
    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HTTP_HEADER {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP proxy response headers exceed limit",
            ));
        }
        stream.read_exact(&mut byte).await.map_err(|err| {
            if err.kind() == io::ErrorKind::UnexpectedEof {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "HTTP proxy closed during CONNECT",
                )
            } else {
                err
            }
        })?;
        head.push(byte[0]);
    }
    if !is_http_connect_ok(&head) {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            "HTTP CONNECT proxy rejected tunnel",
        ));
    }
    Ok(())
}

fn is_http_connect_ok(head: &[u8]) -> bool {
    let Some(line_end) = head.windows(2).position(|w| w == b"\r\n") else {
        return false;
    };
    let Ok(status_line) = std::str::from_utf8(&head[..line_end]) else {
        return false;
    };
    let mut parts = status_line.split(' ');
    let version = parts.next().unwrap_or("");
    let code = parts.next().unwrap_or("");
    matches!(version, "HTTP/1.1" | "HTTP/1.0")
        && code.len() == 3
        && code.bytes().all(|b| b.is_ascii_digit())
        && code.parse::<u16>().is_ok_and(|c| (200..=299).contains(&c))
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::{TcpListener, UdpSocket};

    fn local_direct() -> Connect {
        Arc::new(|dst: SocketAddr| Box::pin(TcpStream::connect(dst)))
    }

    #[test]
    fn encodes_and_decodes_socks5_udp_datagrams() {
        let v4: SocketAddr = "1.1.1.1:53".parse().unwrap();
        let encoded = encode_udp_datagram(v4, b"hello");
        assert_eq!(
            decode_udp_datagram(&encoded),
            Some((v4, b"hello".as_slice()))
        );

        let v6: SocketAddr = "[2606:4700:4700::1111]:443".parse().unwrap();
        let encoded6 = encode_udp_datagram(v6, b"world");
        assert_eq!(
            decode_udp_datagram(&encoded6),
            Some((v6, b"world".as_slice()))
        );

        let mut fragmented = encoded.clone();
        fragmented[2] = 1;
        assert_eq!(decode_udp_datagram(&fragmented), None);
    }

    #[tokio::test]
    async fn socks5_connect_authenticates_and_tunnels_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut g = [0u8; 4];
            sock.read_exact(&mut g).await.unwrap();
            assert_eq!(g, [SOCKS_V5, 2, AUTH_NONE, AUTH_USERPASS]);
            sock.write_all(&[SOCKS_V5, AUTH_USERPASS]).await.unwrap();

            let mut auth = [0u8; 12];
            sock.read_exact(&mut auth).await.unwrap();
            assert_eq!(&auth, b"\x01\x03bob\x06secret");
            sock.write_all(&[0x01, 0x00]).await.unwrap();

            let mut req = [0u8; 10];
            sock.read_exact(&mut req).await.unwrap();
            assert_eq!(req[0..4], [SOCKS_V5, CMD_CONNECT, 0x00, ATYP_V4]);
            sock.write_all(&[SOCKS_V5, 0x00, 0x00, ATYP_V4, 127, 0, 0, 1, 0, 80])
                .await
                .unwrap();

            let mut ping = [0u8; 4];
            sock.read_exact(&mut ping).await.unwrap();
            assert_eq!(&ping, b"ping");
            sock.write_all(b"pong").await.unwrap();
        });

        let cfg = ProxyConfig {
            mode: ProxyMode::Socks5,
            host: Some("127.0.0.1".into()),
            port: proxy_addr.port(),
            username: Some("bob".into()),
            password: Some("secret".into()),
            ..ProxyConfig::default()
        };
        let mut stream = connect_tcp(&local_direct(), &cfg, "93.184.216.34:443".parse().unwrap())
            .await
            .unwrap();
        stream.write_all(b"ping").await.unwrap();
        let mut reply = [0u8; 4];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"pong");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn a_list_download_leaves_its_host_name_to_the_proxy() {
        for mode in [ProxyMode::Socks5, ProxyMode::Http] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let cfg = ProxyConfig {
                mode,
                host: Some("127.0.0.1".into()),
                port: listener.local_addr().unwrap().port(),
                ..ProxyConfig::default()
            };
            let server = tokio::spawn(async move {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut asked = vec![0u8; 256];
                if mode == ProxyMode::Socks5 {
                    sock.read_exact(&mut asked[..3]).await.unwrap();
                    sock.write_all(&[SOCKS_V5, AUTH_NONE]).await.unwrap();
                }
                let read = sock.read(&mut asked).await.unwrap();
                asked.truncate(read);
                let answer: &[u8] = if mode == ProxyMode::Socks5 {
                    &[SOCKS_V5, 0, 0, ATYP_V4, 0, 0, 0, 0, 0, 0]
                } else {
                    b"HTTP/1.1 200 OK\r\n\r\n"
                };
                sock.write_all(answer).await.unwrap();
                asked
            });
            let settings = tempfile::NamedTempFile::new().unwrap();
            cfg.save(settings.path()).unwrap();
            let dial = dial(local_direct(), settings.path().to_owned());
            let stream = dial("lists.example".to_owned(), 8443).await.unwrap();
            assert!(stream.is_some());
            let asked = server.await.unwrap();
            if mode == ProxyMode::Socks5 {
                let mut request = vec![SOCKS_V5, CMD_CONNECT, 0, ATYP_DOMAIN, 13];
                request.extend_from_slice(b"lists.example");
                request.extend_from_slice(&8443u16.to_be_bytes());
                assert_eq!(asked, request);
            } else {
                assert!(asked.starts_with(b"CONNECT lists.example:8443 HTTP/1.1\r\n"));
            }
        }
    }

    #[tokio::test]
    async fn a_list_download_follows_the_proxy_settings_as_they_change() {
        let settings = tempfile::NamedTempFile::new().unwrap();
        let dial = dial(local_direct(), settings.path().to_owned());
        let ask = |host: &str| dial(host.to_owned(), 443);
        assert!(ask("lists.example").await.unwrap().is_none());

        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let cfg = ProxyConfig {
            mode: ProxyMode::Socks5,
            host: Some("127.0.0.1".into()),
            port,
            ..ProxyConfig::default()
        };
        cfg.save(settings.path()).unwrap();
        assert!(ask("lists.example").await.is_err());
        assert!(ask("93.184.216.34").await.is_err());
        assert!(ask("127.0.0.1").await.unwrap().is_none());

        std::fs::write(settings.path(), "bypass 192.168.10.0/99\n").unwrap();
        let error = ask("lists.example").await.unwrap_err().to_string();
        assert!(!error.contains("192.168"), "{error}");
    }

    #[tokio::test]
    async fn socks5_udp_associate_substitutes_unspecified_relay_ip() {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = tcp.local_addr().unwrap().port();
        let udp_port = udp.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            let (mut sock, _) = tcp.accept().await.unwrap();
            let mut g = [0u8; 3];
            sock.read_exact(&mut g).await.unwrap();
            sock.write_all(&[SOCKS_V5, AUTH_NONE]).await.unwrap();
            let mut req = [0u8; 10];
            sock.read_exact(&mut req).await.unwrap();
            assert_eq!(req[1], CMD_UDP_ASSOCIATE);
            let mut rep = vec![SOCKS_V5, 0x00, 0x00, ATYP_V4, 0, 0, 0, 0];
            rep.extend_from_slice(&udp_port.to_be_bytes());
            sock.write_all(&rep).await.unwrap();
            let _ = sock.read(&mut [0u8; 1]).await;
        });

        let cfg = ProxyConfig {
            mode: ProxyMode::Socks5,
            host: Some("127.0.0.1".into()),
            port: proxy_port,
            ..ProxyConfig::default()
        };
        let relay = associate_udp(&local_direct(), &cfg).await.unwrap();
        assert_eq!(
            relay.relay_addr,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), udp_port)
        );
        drop(relay);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn http_connect_sends_basic_auth_and_preserves_pipelined_payload() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let n = sock.read(&mut buf).await.unwrap();
            let text = std::str::from_utf8(&buf[..n]).unwrap();
            assert!(text.starts_with("CONNECT 93.184.216.34:443 HTTP/1.1\r\n"));
            assert!(text.contains("Proxy-Authorization: Basic Ym9iOnNlY3JldA==\r\n"));
            sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\nFIRST")
                .await
                .unwrap();
        });

        let cfg = ProxyConfig {
            mode: ProxyMode::Http,
            host: Some("127.0.0.1".into()),
            port: proxy_addr.port(),
            username: Some("bob".into()),
            password: Some("secret".into()),
            ..ProxyConfig::default()
        };
        let mut stream = connect_tcp(&local_direct(), &cfg, "93.184.216.34:443".parse().unwrap())
            .await
            .unwrap();
        let mut first = [0u8; 5];
        stream.read_exact(&mut first).await.unwrap();
        assert_eq!(&first, b"FIRST");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn http_connect_waits_for_split_headers_and_validates_three_digit_2xx() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 256];
            let _ = sock.read(&mut buf).await.unwrap();
            sock.write_all(b"HTTP/1.1 200 ").await.unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
            sock.write_all(b"OK\r\nX-Test: 1\r\n\r\nHELLO")
                .await
                .unwrap();
        });

        let cfg = ProxyConfig {
            mode: ProxyMode::Http,
            host: Some("127.0.0.1".into()),
            port: proxy_addr.port(),
            ..ProxyConfig::default()
        };
        let mut stream = connect_tcp(&local_direct(), &cfg, "93.184.216.34:443".parse().unwrap())
            .await
            .unwrap();
        let mut payload = [0u8; 5];
        stream.read_exact(&mut payload).await.unwrap();
        assert_eq!(&payload, b"HELLO");
        server.await.unwrap();

        assert!(is_http_connect_ok(b"HTTP/1.1 200 OK\r\n\r\n"));
        assert!(is_http_connect_ok(b"HTTP/1.0 204\r\n\r\n"));
        assert!(!is_http_connect_ok(b"HTTP/1.1 2000 OK\r\n\r\n"));
        assert!(!is_http_connect_ok(b"HTTP/1.1 407 Auth Required\r\n\r\n"));
    }

    #[tokio::test]
    async fn socks5_udp_associate_resolves_domain_relay_address() {
        let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = tcp.local_addr().unwrap().port();
        let udp_port: u16 = 54321;

        let server = tokio::spawn(async move {
            let (mut sock, _) = tcp.accept().await.unwrap();
            let mut g = [0u8; 3];
            sock.read_exact(&mut g).await.unwrap();
            sock.write_all(&[SOCKS_V5, AUTH_NONE]).await.unwrap();
            let mut req = [0u8; 10];
            sock.read_exact(&mut req).await.unwrap();
            let domain = b"localhost";
            let mut rep = vec![SOCKS_V5, 0x00, 0x00, ATYP_DOMAIN, domain.len() as u8];
            rep.extend_from_slice(domain);
            rep.extend_from_slice(&udp_port.to_be_bytes());
            sock.write_all(&rep).await.unwrap();
            let _ = sock.read(&mut [0u8; 1]).await;
        });

        let cfg = ProxyConfig {
            mode: ProxyMode::Socks5,
            host: Some("127.0.0.1".into()),
            port: proxy_port,
            ..ProxyConfig::default()
        };
        let relay = associate_udp(&local_direct(), &cfg).await.unwrap();
        assert_eq!(relay.relay_addr.port(), udp_port);
        assert!(relay.relay_addr.ip().is_loopback());
        drop(relay);
        server.await.unwrap();
    }
}
