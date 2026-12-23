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

//! The virtual resolver and plain DNS to an app's own server.

pub(crate) mod direct;
mod stream;
mod upstream;
pub(crate) use stream::stream;

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;

use abd_engine::dns::{self, HEADER, Question};
use abd_engine::dns_config::DnsMode;
use abd_engine::dns_upstream;
use abd_engine::mitm::{Ctx, Origin};
use abd_engine::proxy_config::ProxyConfig;
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::datagram;
use crate::platform::{Connect, Platform, Protect, platform_call};
use upstream::UdpResolver;

const VIRTUAL_V4: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 120, 38, 2));
const VIRTUAL_V6: IpAddr = IpAddr::V6(Ipv6Addr::new(0xfd8b, 0x5f3a, 0x9c21, 0, 0, 0, 0, 2));

const DNS: u16 = 53;
const DOT: u16 = 853;
pub(crate) const MAX_PENDING: usize = 64;
const RESOLVER_TIME: Duration = Duration::from_secs(1);
const PROXIED_RESOLVER_TIME: Duration = Duration::from_secs(3);
const TCP_LIFETIME: Duration = Duration::from_secs(30);
const MAX_TCP_CLIENTS: usize = 32;
const BLOCKED_TTL: u32 = 0;
const IPV4_UDP_HEADERS: usize = 20 + 8;
const IPV6_UDP_HEADERS: usize = 40 + 8;

struct Encrypted {
    proxy: Weak<ProxyConfig>,
    client: Arc<dns_upstream::Client>,
}

pub(crate) struct Resolver {
    encrypted: Mutex<Option<Encrypted>>,
    upstream: RwLock<Arc<[UdpResolver]>>,
    ctx: Arc<Ctx>,
    platform: Arc<dyn Platform>,
    connect: Connect,
    protect: Protect,
    proxy_cfg: Arc<RwLock<Arc<ProxyConfig>>>,
}

impl Resolver {
    pub(crate) fn new(
        upstream: Vec<SocketAddr>,
        ctx: Arc<Ctx>,
        platform: Arc<dyn Platform>,
        connect: Connect,
        protect: Protect,
        proxy_cfg: Arc<RwLock<Arc<ProxyConfig>>>,
    ) -> Option<Arc<Self>> {
        let servers = Self::valid_servers(upstream);
        (!servers.is_empty()).then(|| {
            Arc::new(Self {
                encrypted: Mutex::default(),
                upstream: RwLock::new(servers.into_iter().map(UdpResolver::new).collect()),
                ctx,
                platform,
                connect,
                protect,
                proxy_cfg,
            })
        })
    }

    pub(crate) fn set_upstream(&self, upstream: Vec<SocketAddr>) -> bool {
        let servers = Self::valid_servers(upstream);
        if servers.is_empty() {
            return false;
        }
        let mut current = self.upstream.write().unwrap();
        if !current
            .iter()
            .map(|server| server.address)
            .eq(servers.iter().copied())
        {
            *current = servers.into_iter().map(UdpResolver::new).collect();
            *self.encrypted.lock().unwrap() = None;
        }
        true
    }

    // A tunnel belongs to one underlying network. Within it, changing the
    // proxy or the resolver set also retires previously connected sockets.
    fn encrypted_client(&self) -> Arc<dns_upstream::Client> {
        let mut slot = self.encrypted.lock().unwrap();
        let proxy = Arc::downgrade(&self.proxy_cfg.read().unwrap());
        if let Some(active) = slot.as_ref()
            && active.proxy.ptr_eq(&proxy)
        {
            return active.client.clone();
        }
        let client = Arc::new(dns_upstream::Client::new(self.ctx.system_roots()));
        *slot = Some(Encrypted {
            proxy,
            client: client.clone(),
        });
        client
    }

    fn valid_servers(upstream: Vec<SocketAddr>) -> Vec<SocketAddr> {
        let mut servers = Vec::new();
        for addr in upstream {
            if addr.port() == DNS
                && !Self::virtual_address(addr)
                && !addr.ip().is_unspecified()
                && !addr.ip().is_multicast()
                && !servers.contains(&addr)
            {
                servers.push(addr);
            }
        }
        servers
    }

    fn virtual_address(addr: SocketAddr) -> bool {
        matches!(addr.ip(), VIRTUAL_V4 | VIRTUAL_V6)
    }

    pub(crate) fn answers(addr: SocketAddr) -> bool {
        addr.port() == DNS && Self::virtual_address(addr)
    }

    pub(crate) fn refuses(addr: SocketAddr) -> bool {
        addr.port() == DOT && Self::virtual_address(addr)
    }

    /// Waits for a slot: without its app, a query would miss the rules and
    /// the encrypted resolver.
    async fn owner(&self, protocol: i32, app: SocketAddr, server: SocketAddr) -> Option<Origin> {
        static LOOKUPS: Semaphore = Semaphore::const_new(8);
        let platform = self.platform.clone();
        let uid = platform_call(&LOOKUPS, move || platform.owner(protocol, app, server)).await;
        Origin::of(server, 0, uid)
    }

    async fn upstream_tcp(
        &self,
        target: SocketAddr,
        request: &[u8],
        matches: impl Fn(&[u8]) -> bool,
    ) -> Option<Vec<u8>> {
        let mut socket = (self.connect)(target).await.ok()?;
        dns::write_frame(&mut socket, request).await.ok()?;
        let answer = frame(&mut socket).await.ok()?;
        matches(&answer).then_some(answer)
    }

    /// Tries encrypted upstream DNS for active filtered apps when configured,
    /// or each system resolver in turn.
    async fn forward(
        &self,
        request: &[u8],
        udp_mtu: Option<usize>,
        question: &Question<'_>,
        filtered: Option<Origin>,
    ) -> Option<Vec<u8>> {
        if let Some(origin) = filtered {
            let cfg = self.ctx.dns_config();
            if cfg.mode != DnsMode::System {
                let connect = self.connect.clone();
                return match self
                    .encrypted_client()
                    .query(&cfg, origin, request, move |addr| (connect)(addr))
                    .await
                {
                    Some(answer) => Some(answer),
                    None => dns::servfail(request),
                };
            }
        }
        // An update can drop the old sockets once their queries have finished.
        let upstream = self.upstream.read().unwrap().clone();
        let proxy = self.proxy_cfg.read().unwrap().clone();
        for target in upstream.iter() {
            let proxied = proxy.is_enabled() && !proxy.should_bypass(target.address.ip());
            if proxied {
                if let Ok(Some(answer)) = timeout(
                    PROXIED_RESOLVER_TIME,
                    self.upstream_tcp(target.address, request, |answer| question.matches(answer)),
                )
                .await
                {
                    return Some(answer);
                }
                // The opt-in direct UDP fallback covers ordinary datagrams
                // only. A proxy failure must not expose a DNS question.
                continue;
            }
            let forwarded = timeout(RESOLVER_TIME, async {
                if let Some(mtu) = udp_mtu {
                    target
                        .query(self.protect.clone(), request, question, mtu)
                        .await
                } else {
                    self.upstream_tcp(target.address, request, |answer| question.matches(answer))
                        .await
                }
            })
            .await;
            if let Ok(Some(answer)) = forwarded {
                return Some(answer);
            }
        }
        None
    }

    async fn answer(
        &self,
        app: SocketAddr,
        server: SocketAddr,
        request: &[u8],
        udp_payload: Option<usize>,
    ) -> Option<Vec<u8>> {
        let Some(question) = Question::parse(request, false) else {
            // What cannot be judged is refused at once: forwarding it would
            // let a crafted message carry a blocked name past the rules,
            // and silence would only make the app wait for its timeout.
            // Android's own resolver never sends such a message.
            return dns::refusal(request);
        };
        let protocol = if udp_payload.is_some() {
            libc::IPPROTO_UDP
        } else {
            libc::IPPROTO_TCP
        };
        let filtered = self.owner(protocol, app, server).await.filter(|origin| {
            self.ctx
                .selection
                .apps
                .read()
                .unwrap()
                .contains_key(&origin.uid())
        });
        let transport = if udp_payload.is_some() {
            dns::DnsTransport::Udp
        } else {
            dns::DnsTransport::Tcp
        };
        let lookup = filtered
            .map(|origin| dns::Lookup::start(Some(&self.ctx), origin.uid(), request, transport));
        if let Some(origin) = filtered
            && let Some(answer) =
                dns::blocked_answer(&self.ctx, origin.uid(), &question, BLOCKED_TTL)
        {
            if let Some(lookup) = lookup {
                lookup.finish(dns::DnsOutcome::Blocked, &answer);
            }
            return Some(answer);
        }
        let headers = if app.is_ipv4() {
            IPV4_UDP_HEADERS
        } else {
            IPV6_UDP_HEADERS
        };
        let answer = self
            .forward(
                request,
                udp_payload.map(|payload| payload + headers),
                &question,
                filtered,
            )
            .await?;
        if let Some(origin) = filtered
            && let Some(blocked) =
                dns::filter_reply(&self.ctx, origin.uid(), &question, &answer, BLOCKED_TTL)
        {
            if let Some(lookup) = lookup {
                lookup.finish(dns::DnsOutcome::AliasBlocked, &blocked);
            }
            return Some(blocked);
        }
        // A resolver (especially DoH) can return a larger message than the TUN
        // or the client's advertised EDNS UDP payload size. Signal truncation so
        // the client can retry over TCP.
        let udp_limit = udp_payload.map(|max| max.min(dns::edns_udp_size(request)));
        let answer = if udp_limit.is_some_and(|max| answer.len() > max) {
            question.local_answer(BLOCKED_TTL, true)
        } else {
            answer
        };
        if let Some(lookup) = lookup {
            lookup.finish(dns::DnsOutcome::Reply, &answer);
        }
        Some(answer)
    }

    pub(crate) async fn udp(
        self: Arc<Self>,
        mut queries: mpsc::Receiver<Vec<u8>>,
        replies: mpsc::Sender<Vec<u8>>,
        mtu: usize,
    ) {
        let mut pending = JoinSet::new();
        loop {
            tokio::select! {
                Some(_) = pending.join_next(), if !pending.is_empty() => {}
                next = queries.recv(), if pending.len() < MAX_PENDING => {
                    let Some(packet) = next else { return };
                    let (resolver, replies) = (self.clone(), replies.clone());
                    pending.spawn(async move {
                        let Some(query) = datagram::parse(&packet) else { return };
                        let headers = if query.app.is_ipv4() { IPV4_UDP_HEADERS } else { IPV6_UDP_HEADERS };
                        if let Some(answer) = resolver.answer(
                            query.app, query.server, query.payload, Some(mtu.saturating_sub(headers)),
                        ).await
                            && let Some(reply) = datagram::packet(query.server, query.app, &answer, mtu)
                        {
                            let _ = replies.try_send(reply);
                        }
                    });
                }
            }
        }
    }

    pub(crate) async fn tcp(&self, mut stream: TcpStream, app: SocketAddr, server: SocketAddr) {
        static TCP_CLIENTS: Semaphore = Semaphore::const_new(MAX_TCP_CLIENTS);
        let Ok(_slot) = TCP_CLIENTS.try_acquire() else {
            return;
        };
        let _ = timeout(TCP_LIFETIME, async {
            while let Ok(request) = frame(&mut stream).await {
                let Some(answer) = self.answer(app, server, &request, None).await else {
                    break;
                };
                if dns::write_frame(&mut stream, &answer).await.is_err() {
                    break;
                }
            }
        })
        .await;
    }
}

/// A stream message of at least a header: anything shorter ends the
/// connection.
async fn frame(socket: &mut TcpStream) -> io::Result<Vec<u8>> {
    let bytes = dns::read_frame(socket).await?;
    if bytes.len() < HEADER {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::RawFd;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    #[derive(Default)]
    pub(super) struct Device {
        protected: AtomicUsize,
        owner_time: Duration,
    }

    impl Platform for Device {
        fn owner(&self, _: i32, _: SocketAddr, _: SocketAddr) -> Option<u32> {
            std::thread::sleep(self.owner_time);
            Some(10001)
        }
        fn uid_of(&self, _: &str) -> Option<u32> {
            Some(10001)
        }
        fn ca_installed(&self) -> bool {
            false
        }
        fn protect(&self, _: RawFd) -> bool {
            self.protected.fetch_add(1, Relaxed);
            false
        }
    }

    #[tokio::test]
    async fn a_shared_dns_socket_matches_both_id_and_question_and_keeps_the_client_ids() {
        use tokio::net::UdpSocket;

        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let upstream = UdpResolver::new(server.local_addr().unwrap());
        let protects = Arc::new(AtomicUsize::new(0));
        let calls = protects.clone();
        let protect: Protect = Arc::new(move |_| {
            calls.fetch_add(1, Relaxed);
            true
        });
        let first = query(1);
        let second = query(28);
        let first_question = Question::parse(&first, false).unwrap();
        let second_question = Question::parse(&second, false).unwrap();
        let serve = async {
            let mut buffer = [0; 1500];
            let (n, first_peer) = server.recv_from(&mut buffer).await.unwrap();
            let mut one = buffer[..n].to_vec();
            let (n, second_peer) = server.recv_from(&mut buffer).await.unwrap();
            let mut two = buffer[..n].to_vec();
            assert_eq!(first_peer, second_peer);
            assert_ne!(one[..2], two[..2]);
            one[2] |= 0x80;
            two[2] |= 0x80;

            // Matching a transaction number alone could misdeliver this
            // reply and consume the slot for the real answer.
            let mut wrong = one.clone();
            wrong[HEADER + 1] = b'x';
            server.send_to(&wrong, first_peer).await.unwrap();
            server.send_to(&two, first_peer).await.unwrap();
            server.send_to(&one, first_peer).await.unwrap();
        };
        let (one, two, ()) = timeout(RESOLVER_TIME, async {
            tokio::join!(
                upstream.query(protect.clone(), &first, &first_question, 1500),
                upstream.query(protect.clone(), &second, &second_question, 1500),
                serve,
            )
        })
        .await
        .unwrap();
        assert!(first_question.matches(&one.unwrap()));
        assert!(second_question.matches(&two.unwrap()));
        assert_eq!(protects.load(Relaxed), 1);
    }

    type Kept = (Arc<crate::engine::Engine>, tempfile::TempDir);

    /// An app before a tunnel whose engine has these rules, and what is to
    /// be kept meanwhile.
    fn tunnelled(rules: &str, device: Arc<Device>) -> (crate::fake::App, Kept) {
        let dir = tempfile::tempdir().unwrap();
        let paths = abd_engine::paths::Paths::new(dir.path());
        std::fs::create_dir_all(paths.rules()).unwrap();
        std::fs::write(paths.rules().join("list.txt"), rules).unwrap();
        std::fs::write(paths.apps(), "com.app\n").unwrap();
        let engine =
            crate::engine::Engine::open(dir.path(), rustls::RootCertStore::empty(), device)
                .unwrap();
        let resolver = engine.dns(vec!["192.0.2.53:53".parse().unwrap()]).unwrap();

        let (client, tun) = crate::fake::app_and_channels();
        tokio::spawn(crate::tunnel::run(
            tun,
            crate::tunnel::Config {
                mtu: crate::fake::MTU,
                handler: engine.handler(),
                reach: Some(engine.reach()),
                protect: engine.protect(),
                policy: engine.udp_policy(),
                dns: Some(resolver),
            },
        ));
        (client, (engine, dir))
    }

    #[tokio::test]
    async fn virtual_dns_uses_host_rules_even_when_an_address_rule_blocks_its_endpoint() {
        let device = Arc::new(Device::default());
        let rules = "||ads.example^\n10.120.38.2:53$network\n";
        let (mut client, _kept) = tunnelled(rules, device.clone());
        let mtu = crate::fake::MTU;
        let request = query(1);
        let app = "10.120.38.1:30000".parse().unwrap();
        let destination = SocketAddr::new(VIRTUAL_V4, DNS);
        client
            .send(datagram::packet(app, destination, &request, mtu).unwrap())
            .await;
        let reply = client.given().await.unwrap();
        let reply = datagram::parse(&reply).expect("DNS answer over UDP");
        assert_eq!(reply.app, destination);
        assert_eq!(reply.server, app);
        let local = Question::parse(&request, false)
            .unwrap()
            .local_answer(BLOCKED_TTL, false);
        assert_eq!(reply.payload, local);
        assert_eq!(device.protected.load(Relaxed), 0);
    }

    #[tokio::test]
    async fn queries_beyond_the_lookup_slots_are_judged_as_their_apps() {
        let device = Device {
            owner_time: Duration::from_millis(5),
            ..Device::default()
        };
        let (mut client, _kept) = tunnelled("||ads.example^\n", Arc::new(device));
        let request = query(1);
        let local = Question::parse(&request, false)
            .unwrap()
            .local_answer(BLOCKED_TTL, false);
        let direct = "192.0.2.53:53".parse().unwrap();
        for server in [SocketAddr::new(VIRTUAL_V4, DNS), direct] {
            for port in 30000..30012 {
                let app = SocketAddr::new([10, 120, 38, 1].into(), port);
                let packet = datagram::packet(app, server, &request, crate::fake::MTU);
                client.send(packet.unwrap()).await;
            }
            for _ in 0..12 {
                let reply = client.given().await.expect("an answer to each query");
                assert_eq!(datagram::parse(&reply).unwrap().payload, local);
            }
        }
    }

    fn query(kind: u16) -> Vec<u8> {
        let mut bytes = b"\x12\x34\x01\0\0\x01\0\0\0\0\0\0\x03AdS\x07example\0".to_vec();
        bytes.extend_from_slice(&kind.to_be_bytes());
        bytes.extend_from_slice(&[0, 1]);
        bytes
    }

    #[tokio::test]
    async fn new_queries_use_the_replacement_while_pending_queries_keep_their_resolvers() {
        use std::sync::Mutex;
        use tokio::sync::Notify;

        let first = "192.0.2.53:53".parse().unwrap();
        let fallback = "[2001:db8::53%4]:53".parse().unwrap();
        let replacement = "198.51.100.53:53".parse().unwrap();
        let invalid = "10.120.38.2:53".parse().unwrap();
        let entered = Arc::new(Notify::new());
        let resume = Arc::new(Notify::new());
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let connect: Connect = {
            let (entered, resume, attempts) = (entered.clone(), resume.clone(), attempts.clone());
            Arc::new(move |address| {
                attempts.lock().unwrap().push(address);
                let (entered, resume) = (entered.clone(), resume.clone());
                Box::pin(async move {
                    if address == first {
                        entered.notify_one();
                        resume.notified().await;
                    }
                    Err(io::ErrorKind::ConnectionRefused.into())
                })
            })
        };
        let dir = tempfile::tempdir().unwrap();
        let engine = crate::engine::Engine::open_with(
            dir.path(),
            rustls::RootCertStore::empty(),
            Arc::new(Device::default()),
            connect,
        )
        .unwrap();
        let resolver = engine.dns(vec![first, fallback]).unwrap();
        let before = resolver.upstream.read().unwrap().clone();
        assert!(!resolver.set_upstream(vec![invalid]));
        assert!(resolver.set_upstream(vec![first, first, invalid, fallback]));
        assert!(Arc::ptr_eq(&before, &resolver.upstream.read().unwrap()));

        let query = query(1);
        let question = Question::parse(&query, false).unwrap();
        let old_query = resolver.forward(&query, None, &question, None);
        let swap = async {
            entered.notified().await;
            assert!(resolver.set_upstream(vec![replacement]));
            assert!(!Arc::ptr_eq(&before, &resolver.upstream.read().unwrap()));
            assert!(
                resolver
                    .forward(&query, None, &question, None)
                    .await
                    .is_none()
            );
            resume.notify_one();
        };
        let (answer, ()) = timeout(RESOLVER_TIME, async { tokio::join!(old_query, swap) })
            .await
            .unwrap();
        assert!(answer.is_none());
        assert_eq!(*attempts.lock().unwrap(), [first, replacement, fallback]);
    }

    #[tokio::test]
    async fn changing_the_proxy_or_resolvers_retires_the_encrypted_client() {
        let dir = tempfile::tempdir().unwrap();
        let connect: Connect = Arc::new(|_| Box::pin(async { unreachable!() }));
        let engine = crate::engine::Engine::open_with(
            dir.path(),
            rustls::RootCertStore::empty(),
            Arc::new(Device::default()),
            connect,
        )
        .unwrap();
        let dns = engine.dns(vec!["192.0.2.1:53".parse().unwrap()]).unwrap();
        let original = dns.encrypted_client();
        assert!(Arc::ptr_eq(&original, &dns.encrypted_client()));
        assert!(dns.set_upstream(vec!["192.0.2.2:53".parse().unwrap()]));
        let changed = dns.encrypted_client();
        assert!(!Arc::ptr_eq(&original, &changed));
        *dns.proxy_cfg.write().unwrap() = Arc::new(ProxyConfig {
            mode: abd_engine::proxy_config::ProxyMode::Socks5,
            host: Some("127.0.0.1".into()),
            port: 1080,
            ..Default::default()
        });
        assert!(!Arc::ptr_eq(&changed, &dns.encrypted_client()));
    }

    #[tokio::test]
    async fn only_an_active_attributed_query_is_blocked_and_upstream_failure_tries_the_next_server()
    {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

        struct Device(AtomicU32);
        impl Platform for Device {
            fn owner(&self, _: i32, _: SocketAddr, _: SocketAddr) -> Option<u32> {
                Some(self.0.load(Relaxed))
            }
            fn uid_of(&self, package: &str) -> Option<u32> {
                (package == "com.app").then_some(10001)
            }
            fn ca_installed(&self) -> bool {
                false
            }
            fn protect(&self, _: RawFd) -> bool {
                true
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let paths = abd_engine::paths::Paths::new(dir.path());
        std::fs::create_dir_all(paths.rules()).unwrap();
        std::fs::write(paths.rules().join("list.txt"), "||ads.example^\n").unwrap();
        std::fs::write(paths.apps(), "com.app\n").unwrap();
        let lookups = Arc::new(Mutex::new(Vec::new()));
        let connect: Connect = {
            let lookups = lookups.clone();
            Arc::new(move |addr| {
                lookups.lock().unwrap().push(addr);
                Box::pin(async { Err(io::ErrorKind::ConnectionRefused.into()) })
            })
        };
        let device = Arc::new(Device(AtomicU32::new(10001)));
        let engine = crate::engine::Engine::open_with(
            dir.path(),
            rustls::RootCertStore::empty(),
            device.clone(),
            connect,
        )
        .unwrap();
        let upstream: Vec<SocketAddr> = ["192.0.2.53:53", "[2001:db8::53]:53"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        let dns = engine.dns(upstream.clone()).unwrap();
        let app = "10.120.38.1:30000".parse().unwrap();
        let server = SocketAddr::new(VIRTUAL_V4, DNS);
        let query = query(1);

        let blocked = dns.answer(app, server, &query, None).await.unwrap();
        assert_eq!(blocked[7], 1);
        assert_eq!(&blocked[blocked.len() - 10..blocked.len() - 6], &[0; 4]);
        assert_eq!(&blocked[blocked.len() - 4..], &[0; 4]);
        assert!(lookups.lock().unwrap().is_empty());

        for (uid, trust) in [(10002, false), (10001, true)] {
            device.0.store(uid, Relaxed);
            if trust {
                abd_engine::allow::Allow::edit(&paths.allow(), "ads.example", true).unwrap();
                engine.reload();
            }
            assert!(dns.answer(app, server, &query, None).await.is_none());
            assert_eq!(std::mem::take(&mut *lookups.lock().unwrap()), upstream);
        }

        // A message that cannot be judged is refused at once, not forwarded:
        // a second question must not carry a blocked name upstream.
        let mut two = query.clone();
        two[5] = 2;
        let refused = dns.answer(app, server, &two, None).await.unwrap();
        assert_eq!(refused.len(), HEADER);
        assert_eq!(&refused[..2], &two[..2]);
        assert_eq!(refused[2] & 0x80, 0x80);
        assert_eq!(refused[3] & 0xf, 1);
        let mut notify = query.clone();
        notify[2] |= 0x20;
        let refused = dns.answer(app, server, &notify, None).await.unwrap();
        assert_eq!(refused[3] & 0xf, 4);
        assert!(lookups.lock().unwrap().is_empty());
        assert!(
            dns.answer(app, server, &two[..HEADER - 1], None)
                .await
                .is_none()
        );
        assert!(lookups.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn proxied_dns_stays_on_proxy_tcp_regardless_of_the_udp_fallback_setting() {
        for fallback in [false, true] {
            check_proxied_dns_failure(fallback).await;
        }
    }

    async fn check_proxied_dns_failure(udp_direct_fallback: bool) {
        use std::sync::Mutex;

        let dir = tempfile::tempdir().unwrap();
        let paths = abd_engine::paths::Paths::new(dir.path());
        abd_engine::proxy_config::ProxyConfig {
            mode: abd_engine::proxy_config::ProxyMode::Socks5,
            host: Some("127.0.0.1".into()),
            port: 1080,
            udp_direct_fallback,
            ..Default::default()
        }
        .save(&paths.proxy())
        .unwrap();

        let dialed = Arc::new(Mutex::new(Vec::new()));
        let dialed_ref = dialed.clone();
        let connect: Connect = Arc::new(move |addr| {
            dialed_ref.lock().unwrap().push(addr);
            Box::pin(async { Err(io::ErrorKind::ConnectionRefused.into()) })
        });
        let device = Arc::new(Device::default());
        let engine = crate::engine::Engine::open_with(
            dir.path(),
            rustls::RootCertStore::empty(),
            device.clone(),
            connect,
        )
        .unwrap();
        let dns = engine.dns(vec!["1.1.1.1:53".parse().unwrap()]).unwrap();
        let request = query(1);
        let question = Question::parse(&request, false).unwrap();
        assert!(
            dns.forward(&request, Some(1400), &question, None)
                .await
                .is_none()
        );
        // Proxy connect tried TCP to the proxy endpoint (127.0.0.1:1080) and never opened a direct UDP socket.
        assert_eq!(
            *dialed.lock().unwrap(),
            vec!["127.0.0.1:1080".parse().unwrap()]
        );
        assert_eq!(device.protected.load(Relaxed), 0);
    }
}
