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

//! UDP relay for the apps Android routes into the VPN. Apply address
//! rules and QUIC fallback for active apps.
//! Replies must come from the original peer.

use std::collections::{HashMap, VecDeque};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, RwLock, Weak};
use std::time::{Duration, Instant};

use abd_engine::filter::AddressDecision;
use abd_engine::mitm::{Ctx, Origin};
use abd_engine::proxy_config::{ProxyConfig, ProxyMode};
use abd_engine::quic::is_initial;
use tokio::io::AsyncReadExt as _;
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{Notify, Semaphore, mpsc};

use crate::datagram::{Datagram, packet, parse, port_unreachable};
use crate::log::log;
use crate::platform::{Connect, Protect, lookup_owner, protect_socket};
use crate::proxy;

/// Separate relays for ordinary UDP and UDP 443 share the 256-socket budget.
const MAX_PORTS: usize = 128;
const MAX_PEERS_PER_PORT: usize = 64;
const MAX_ADMISSIONS: usize = 512;
const MAX_PENDING_SOCKS5: usize = 16;
const MAX_PENDING_DATAGRAMS: usize = 4;
const ADMISSION_TTL: Duration = Duration::from_secs(2);
const SOCKS5_FALLBACK_BACKOFF: Duration = Duration::from_secs(30);

/// How long a socket is kept with nothing passing either way.
const IDLE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum RouteKind {
    Direct,
    Proxied,
}

type PortKey = (SocketAddr, Option<(SocketAddr, Owner)>, RouteKind);

#[derive(Clone, Eq, PartialEq)]
struct ProxyIdentity {
    mode: ProxyMode,
    host: Option<String>,
    port: u16,
    username: Option<String>,
    password: Option<String>,
}

impl ProxyIdentity {
    fn of(cfg: &ProxyConfig) -> Self {
        Self {
            mode: cfg.mode,
            host: cfg.host.clone(),
            port: cfg.port,
            username: cfg.username.clone(),
            password: cfg.password.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Admission {
    pub uid: u32,
    pub epoch: u64,
    pub generation: u64,
    pub filter: bool,
}

type Owner = (u32, u64);

impl Admission {
    fn owner(self) -> Owner {
        (self.uid, self.epoch)
    }
}

type Lookup = Arc<dyn Fn(SocketAddr, SocketAddr) -> Option<Admission> + Send + Sync>;

#[derive(Clone)]
pub struct Policy {
    pub lookup: Lookup,
    pub current: Arc<dyn Fn(Admission) -> bool + Send + Sync>,
    pub(crate) ctx: Option<Arc<Ctx>>,
    pub(crate) proxy_cfg: Option<Arc<RwLock<Arc<ProxyConfig>>>>,
    pub(crate) direct_connect: Option<Connect>,
}

#[cfg(test)]
impl Policy {
    pub fn test(uid: Option<u32>) -> Self {
        Self {
            lookup: Arc::new(move |_, _| {
                uid.map(|uid| Admission {
                    uid,
                    epoch: 1,
                    generation: 0,
                    filter: true,
                })
            }),
            current: Arc::new(|_| true),
            ctx: None,
            proxy_cfg: None,
            direct_connect: None,
        }
    }
}

impl Policy {
    fn proxy_config(&self) -> Option<Arc<ProxyConfig>> {
        self.proxy_cfg
            .as_ref()
            .map(|cfg| cfg.read().unwrap().clone())
    }

    fn has_address_rules(&self) -> bool {
        self.ctx.as_ref().is_some_and(|ctx| ctx.has_address_rules())
    }

    fn address_decision(&self, admission: Admission, peer: SocketAddr) -> AddressDecision {
        self.ctx
            .as_ref()
            .zip(Origin::of(peer, 0, Some(admission.uid)))
            .map_or(AddressDecision::NoMatch, |(ctx, origin)| {
                ctx.address_decision(origin)
            })
    }

    async fn admission(&self, app: SocketAddr, peer: SocketAddr) -> Option<Admission> {
        static LOOKUPS: Semaphore = Semaphore::const_new(4);
        let lookup = self.lookup.clone();
        lookup_owner(&LOOKUPS, move || lookup(app, peer))
            .await
            .filter(|&admission| (self.current)(admission))
    }
}

/// A socket of ours for one port of an app, and for one kind of address.
struct Port {
    /// Recent destinations for a shared, unconnected UDP socket.
    peers: VecDeque<SocketAddr>,
    /// The answer task owns the socket so it closes even if the relay is busy.
    socket: Weak<UdpSocket>,
    /// SOCKS5 UDP relay destination when proxying UDP; `None` for direct UDP.
    relay: Option<SocketAddr>,
    /// Proxy identity (endpoint and credentials) so any change reopens cleanly.
    proxy_tag: Option<ProxyIdentity>,
    /// When something last passed, in milliseconds since `Forwarder::started`.
    used: Arc<AtomicU64>,
    task: tokio::task::AbortHandle,
    /// Whether its task still takes the answers.
    open: Arc<AtomicBool>,
}

impl Drop for Port {
    fn drop(&mut self) {
        self.open.store(false, Relaxed);
        self.task.abort();
    }
}

pub struct Reply {
    open: Arc<AtomicBool>,
    packet: Vec<u8>,
    owner: Option<Owner>,
    route: RouteKind,
}

struct CachedAdmission {
    admission: Admission,
    expires: Instant,
}

struct PendingSocks5 {
    id: ProxyIdentity,
    datagrams: VecDeque<(SocketAddr, Vec<u8>)>,
}

struct Socks5Ready {
    key: PortKey,
    id: ProxyIdentity,
    fallback: bool,
    result: std::io::Result<proxy::Socks5UdpRelay>,
}

struct AnswerTarget {
    app: SocketAddr,
    owner: Option<Owner>,
    route: RouteKind,
    expected_peer: Option<SocketAddr>,
}

pub struct Forwarder {
    admissions: HashMap<(SocketAddr, SocketAddr), CachedAdmission>,
    ports: HashMap<PortKey, Port>,
    pending_socks5: HashMap<PortKey, PendingSocks5>,
    socks5_tx: mpsc::Sender<Socks5Ready>,
    socks5_rx: Option<mpsc::Receiver<Socks5Ready>>,
    socks5_backoff: Option<(ProxyIdentity, Instant)>,
    /// The packets for the apps, for whoever has the VPN's descriptor.
    back: mpsc::Sender<Reply>,
    protect: Protect,
    policy: Policy,
    mtu: usize,
    started: tokio::time::Instant,
    closed: Arc<Notify>,
    // One bucket per relay, shared by all sockets in that relay.
    refusal_tokens: u32,
    last_refill: Instant,
    /// Whether a socket that could not be opened has been told of.
    told_open_failure: bool,
}

impl Forwarder {
    pub fn new(back: mpsc::Sender<Reply>, protect: Protect, policy: Policy, mtu: usize) -> Self {
        let (socks5_tx, socks5_rx) = mpsc::channel(32);
        Self {
            admissions: HashMap::new(),
            ports: HashMap::new(),
            pending_socks5: HashMap::new(),
            socks5_tx,
            socks5_rx: Some(socks5_rx),
            socks5_backoff: None,
            back,
            protect,
            policy,
            mtu,
            started: tokio::time::Instant::now(),
            closed: Arc::new(Notify::new()),
            refusal_tokens: 32,
            last_refill: Instant::now(),
            told_open_failure: false,
        }
    }

    fn take_socks5_rx(&mut self) -> mpsc::Receiver<Socks5Ready> {
        self.socks5_rx
            .take()
            .expect("SOCKS5 receiver taken once by relay")
    }

    fn in_socks5_backoff(&mut self, id: &ProxyIdentity) -> bool {
        if let Some((failed, until)) = &self.socks5_backoff {
            if failed == id && Instant::now() < *until {
                return true;
            }
            self.socks5_backoff = None;
        }
        false
    }

    fn record_open_failure(&mut self, error: &std::io::Error) {
        if !std::mem::replace(&mut self.told_open_failure, true) {
            log(&format!("udp: a socket could not be opened: {error}"));
        }
    }

    async fn open_direct_port(
        &mut self,
        app: SocketAddr,
        server: SocketAddr,
        owner: Option<Owner>,
    ) -> std::io::Result<&mut Port> {
        let key = (app, owner.map(|o| (server, o)), RouteKind::Direct);
        if self.ports.get(&key).is_some_and(|p| !p.open.load(Relaxed)) {
            self.ports.remove(&key);
        }
        if !self.ports.contains_key(&key) {
            self.make_room();
            let port = self.bind_direct(app, server, owner).await?;
            self.ports.insert(key, port);
        }
        Ok(self.ports.get_mut(&key).expect("open direct UDP port"))
    }

    fn make_room(&mut self) {
        if self.ports.len() >= MAX_PORTS {
            self.reap_closed();
        }
        // Still full: the one unused for longest makes room. Its
        // task ends when it finds itself closed.
        if self.ports.len() >= MAX_PORTS {
            let oldest = self
                .ports
                .iter()
                .min_by_key(|(_, port)| port.used.load(Relaxed))
                .map(|(key, _)| *key);
            if let Some(key) = oldest {
                self.ports.remove(&key);
            }
        }
    }

    async fn bind_direct(
        &self,
        app: SocketAddr,
        server: SocketAddr,
        owner: Option<Owner>,
    ) -> std::io::Result<Port> {
        let any: SocketAddr = if server.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let socket = std::net::UdpSocket::bind(any)?;
        socket.set_nonblocking(true)?;
        let socket = protect_socket(self.protect.clone(), socket).await?;
        if owner.is_some() {
            socket.connect(server)?;
        }
        let socket = Arc::new(UdpSocket::from_std(socket)?);
        let target = AnswerTarget {
            app,
            owner,
            route: RouteKind::Direct,
            expected_peer: owner.map(|_| server),
        };
        Ok(self.spawn_port(socket, target, None, None, None))
    }

    async fn bind_socks5(
        &self,
        key: PortKey,
        relay: proxy::Socks5UdpRelay,
        id: ProxyIdentity,
    ) -> std::io::Result<Port> {
        let any: SocketAddr = if relay.relay_addr.is_ipv4() {
            (Ipv4Addr::UNSPECIFIED, 0).into()
        } else {
            (Ipv6Addr::UNSPECIFIED, 0).into()
        };
        let socket = std::net::UdpSocket::bind(any)?;
        socket.set_nonblocking(true)?;
        let socket = protect_socket(self.protect.clone(), socket).await?;
        socket.connect(relay.relay_addr)?;
        let socket = Arc::new(UdpSocket::from_std(socket)?);
        let target = AnswerTarget {
            app: key.0,
            owner: key.1.map(|(_, o)| o),
            route: RouteKind::Proxied,
            expected_peer: key.1.map(|(peer, _)| peer),
        };
        Ok(self.spawn_port(
            socket,
            target,
            Some(relay.relay_addr),
            Some(relay.control),
            Some(id),
        ))
    }

    fn spawn_port(
        &self,
        socket: Arc<UdpSocket>,
        target: AnswerTarget,
        relay: Option<SocketAddr>,
        control: Option<TcpStream>,
        proxy_tag: Option<ProxyIdentity>,
    ) -> Port {
        let upstream = Arc::downgrade(&socket);
        let used = Arc::new(AtomicU64::new(self.started.elapsed().as_millis() as u64));
        let open = Arc::new(AtomicBool::new(true));
        let closed = self.closed.clone();
        let receiving = answers(
            socket,
            used.clone(),
            open.clone(),
            target,
            self.back.clone(),
            self.mtu,
            self.started,
            control,
        );
        let task = tokio::spawn(async move {
            receiving.await;
            closed.notify_one();
        });
        Port {
            peers: VecDeque::new(),
            socket: upstream,
            relay,
            proxy_tag,
            used,
            open,
            task: task.abort_handle(),
        }
    }

    fn reap_closed(&mut self) {
        self.ports.retain(|_, port| port.open.load(Relaxed));
    }

    fn cached(&self, app: SocketAddr, peer: SocketAddr, now: Instant) -> Option<Admission> {
        let entry = self.admissions.get(&(app, peer))?;
        (entry.expires > now && (self.policy.current)(entry.admission)).then_some(entry.admission)
    }

    async fn admission(&mut self, app: SocketAddr, peer: SocketAddr) -> Option<Admission> {
        if let Some(current) = self.cached(app, peer, Instant::now()) {
            return Some(current);
        }
        let key = (app, peer);
        self.admissions.remove(&key);
        let admission = self.policy.admission(app, peer).await?;
        if self.admissions.len() >= MAX_ADMISSIONS {
            let oldest = self
                .admissions
                .iter()
                .min_by_key(|(_, entry)| entry.expires)
                .map(|(key, _)| *key);
            if let Some(oldest) = oldest {
                self.admissions.remove(&oldest);
            }
        }
        self.admissions.insert(
            key,
            CachedAdmission {
                admission,
                expires: Instant::now() + ADMISSION_TTL,
            },
        );
        Some(admission)
    }

    // Allow a burst of 32 ICMP replies and refill one slot every 16 ms.
    fn can_refuse(&mut self) -> bool {
        const TICK: Duration = Duration::from_millis(16);
        let now = Instant::now();
        let refill =
            (now.duration_since(self.last_refill).as_nanos() / TICK.as_nanos()).min(32) as u32;
        if refill != 0 {
            self.last_refill = now;
            self.refusal_tokens = (self.refusal_tokens + refill).min(32);
        }
        if let Some(left) = self.refusal_tokens.checked_sub(1) {
            self.refusal_tokens = left;
            true
        } else {
            false
        }
    }

    /// Returns true when a refused datagram needs an immediate error in the TUN.
    pub async fn send(&mut self, datagram: &Datagram<'_>) -> bool {
        let web = datagram.server.port() == 443;
        let initial = is_initial(datagram.payload);
        if !web && !initial && !self.policy.has_address_rules() {
            self.forward(datagram, None).await;
            return false;
        }
        let Some(admission) = self.admission(datagram.app, datagram.server).await else {
            self.forward(datagram, None).await;
            return false;
        };
        if admission.filter {
            match self.policy.address_decision(admission, datagram.server) {
                // Keep dropping traffic to a blocked peer when the budget
                // for synthesizing an ICMP reply is exhausted.
                AddressDecision::Block => return self.can_refuse(),
                AddressDecision::NoMatch if initial && self.can_refuse() => return true,
                _ => {}
            }
        }
        self.forward(datagram, web.then(|| admission.owner())).await;
        false
    }

    async fn forward(&mut self, datagram: &Datagram<'_>, owner: Option<Owner>) {
        let proxy_cfg = self.policy.proxy_config();
        let active_proxy = proxy_cfg
            .as_deref()
            .filter(|cfg| cfg.is_enabled() && !cfg.should_bypass(datagram.server.ip()));
        match active_proxy {
            Some(cfg) if cfg.mode == ProxyMode::Socks5 => {
                let id = ProxyIdentity::of(cfg);
                if self.in_socks5_backoff(&id) {
                    if cfg.udp_direct_fallback {
                        self.send_direct(datagram.app, owner, datagram.server, datagram.payload)
                            .await;
                    }
                    return;
                }
                let key = (
                    datagram.app,
                    owner.map(|o| (datagram.server, o)),
                    RouteKind::Proxied,
                );
                let now = self.started.elapsed().as_millis() as u64;
                if let Some(port) = self.ports.get_mut(&key)
                    && port.open.load(Relaxed)
                    && port.proxy_tag.as_ref() == Some(&id)
                {
                    write_to_port(port, now, owner, datagram.server, datagram.payload);
                    return;
                }
                self.ports.remove(&key);
                self.queue_socks5(key, datagram, cfg, id);
            }
            Some(cfg) if cfg.mode == ProxyMode::Http => {
                if cfg.udp_direct_fallback {
                    self.send_direct(datagram.app, owner, datagram.server, datagram.payload)
                        .await;
                }
            }
            _ => {
                self.send_direct(datagram.app, owner, datagram.server, datagram.payload)
                    .await;
            }
        }
    }

    fn queue_socks5(
        &mut self,
        key: PortKey,
        datagram: &Datagram<'_>,
        cfg: &ProxyConfig,
        id: ProxyIdentity,
    ) {
        if let Some(pending) = self.pending_socks5.get_mut(&key)
            && pending.id == id
        {
            if pending.datagrams.len() >= MAX_PENDING_DATAGRAMS {
                pending.datagrams.pop_front();
            }
            pending
                .datagrams
                .push_back((datagram.server, datagram.payload.to_vec()));
            return;
        }
        if !self.pending_socks5.contains_key(&key)
            && self.pending_socks5.len() >= MAX_PENDING_SOCKS5
        {
            return;
        }
        let Some(direct) = self.policy.direct_connect.clone() else {
            return;
        };
        let mut datagrams = VecDeque::with_capacity(MAX_PENDING_DATAGRAMS);
        datagrams.push_back((datagram.server, datagram.payload.to_vec()));
        self.pending_socks5.insert(
            key,
            PendingSocks5 {
                id: id.clone(),
                datagrams,
            },
        );
        let cfg = cfg.clone();
        let tx = self.socks5_tx.clone();
        tokio::spawn(async move {
            let result = proxy::associate_udp(&direct, &cfg).await;
            let _ = tx
                .send(Socks5Ready {
                    key,
                    id,
                    fallback: cfg.udp_direct_fallback,
                    result,
                })
                .await;
        });
    }

    async fn finish_socks5(&mut self, ready: Socks5Ready) {
        let Some(pending) = self.pending_socks5.get(&ready.key) else {
            return;
        };
        if pending.id != ready.id {
            return;
        }
        let pending = self.pending_socks5.remove(&ready.key).unwrap();
        let owner = ready.key.1.map(|(_, o)| o);
        let opened = match ready.result {
            Ok(relay) => self.bind_socks5(ready.key, relay, ready.id.clone()).await,
            Err(err) => Err(err),
        };
        match opened {
            Ok(mut port) => {
                self.make_room();
                let now = self.started.elapsed().as_millis() as u64;
                for (server, payload) in pending.datagrams {
                    write_to_port(&mut port, now, owner, server, &payload);
                }
                self.ports.insert(ready.key, port);
            }
            Err(error) => {
                if ready.fallback {
                    self.socks5_backoff =
                        Some((ready.id, Instant::now() + SOCKS5_FALLBACK_BACKOFF));
                    for (server, payload) in pending.datagrams {
                        self.send_direct(ready.key.0, owner, server, &payload).await;
                    }
                } else {
                    self.record_open_failure(&error);
                }
            }
        }
    }

    async fn send_direct(
        &mut self,
        app: SocketAddr,
        owner: Option<Owner>,
        server: SocketAddr,
        payload: &[u8],
    ) {
        let now = self.started.elapsed().as_millis() as u64;
        let port = match self.open_direct_port(app, server, owner).await {
            Ok(port) => port,
            Err(error) => {
                self.record_open_failure(&error);
                return;
            }
        };
        write_to_port(port, now, owner, server, payload);
    }

    /// The app port may have changed hands while its reply waited for TUN.
    pub async fn deliver(&mut self, reply: Reply) -> Option<Vec<u8>> {
        if !reply.open.load(Relaxed) {
            return None;
        }
        let packet = parse(&reply.packet)?;
        if let Some(owner) = reply.owner {
            // A server may answer after the app has been quiet for longer
            // than the cache keeps the binding: ask Android again then,
            // rather than lose a reply the app is still waiting for.
            if self.admission(packet.server, packet.app).await?.owner() != owner {
                return None;
            }
        } else if !self
            .ports
            .get(&(packet.server, None, reply.route))?
            .peers
            .contains(&packet.app)
        {
            return None;
        }
        Some(reply.packet)
    }

    /// How many sockets are held.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.ports.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.ports.is_empty()
    }
}

fn write_to_port(
    port: &mut Port,
    now: u64,
    owner: Option<Owner>,
    server: SocketAddr,
    payload: &[u8],
) {
    let Some(socket) = port.socket.upgrade() else {
        return;
    };
    port.used.fetch_max(now, Relaxed);
    // Try the nonblocking syscall even before Tokio sees the first
    // writable event for a newly registered socket.
    let socket = socket2::SockRef::from(&*socket);
    let sent = if port.relay.is_some() {
        let wrapped = proxy::encode_udp_datagram(server, payload);
        socket.send(&wrapped).is_ok()
    } else if owner.is_some() {
        let _ = socket.send(payload);
        false
    } else {
        socket.send_to(payload, &server.into()).is_ok()
    };
    if sent && owner.is_none() {
        // Ordinary UDP can use one local port with several peers, as
        // in ICE. Keep its external port stable and admit only replies
        // from destinations the app has actually contacted.
        if let Some(i) = port.peers.iter().position(|p| *p == server) {
            port.peers.remove(i);
        } else if port.peers.len() == MAX_PEERS_PER_PORT {
            port.peers.pop_front();
        }
        port.peers.push_back(server);
    }
}

pub type Outbound = Vec<u8>;

/// Android owner lookups run outside the TUN reader. Bound both queues so a
/// busy UDP app or a stalled system service cannot stall TCP or grow memory.
pub async fn relay(
    mut outbound: mpsc::Receiver<Outbound>,
    to_tun: mpsc::Sender<Vec<u8>>,
    policy: Policy,
    protect: Protect,
    mtu: usize,
) {
    let (to_relay, mut replies) = mpsc::channel(256);
    let mut forwarder = Forwarder::new(to_relay, protect, policy, mtu);
    let mut socks5_rx = forwarder.take_socks5_rx();
    let closed = forwarder.closed.clone();
    loop {
        tokio::select! {
            sent = outbound.recv() => {
                let Some(packet) = sent else { return };
                if let Some(datagram) = parse(&packet)
                    && forwarder.send(&datagram).await
                    && let Some(error) = port_unreachable(&packet, mtu)
                {
                    let _ = to_tun.try_send(error);
                }
            }
            Some(ready) = socks5_rx.recv() => forwarder.finish_socks5(ready).await,
            () = closed.notified() => forwarder.reap_closed(),
            Some(reply) = replies.recv() => {
                if let Some(packet) = forwarder.deliver(reply).await {
                    let _ = to_tun.try_send(packet);
                }
            }
        }
    }
}

/// Gives the answers that come to a socket back to the app, until the
/// socket has been idle for long enough or was closed to make room.
#[allow(clippy::too_many_arguments)]
async fn answers(
    socket: Arc<UdpSocket>,
    used: Arc<AtomicU64>,
    open: Arc<AtomicBool>,
    target: AnswerTarget,
    back: mpsc::Sender<Reply>,
    mtu: usize,
    started: tokio::time::Instant,
    mut control: Option<TcpStream>,
) {
    let proxied = control.is_some();
    let mut buf = vec![0u8; mtu + if proxied { 32 } else { 0 }];
    let mut ctrl_byte = [0u8; 1];
    while open.load(Relaxed) {
        let deadline = || started + Duration::from_millis(used.load(Relaxed)) + IDLE;
        let received = if let Some(stream) = control.as_mut() {
            tokio::select! {
                res = tokio::time::timeout_at(deadline(), socket.recv_from(&mut buf)) => res,
                _ = stream.read(&mut ctrl_byte) => break,
            }
        } else {
            tokio::time::timeout_at(deadline(), socket.recv_from(&mut buf)).await
        };
        match received {
            Ok(Ok((n, from))) => {
                used.fetch_max(started.elapsed().as_millis() as u64, Relaxed);
                let (peer, payload) = if proxied {
                    let Some(decoded) = proxy::decode_udp_datagram(&buf[..n]) else {
                        continue;
                    };
                    if target.expected_peer.is_some_and(|want| decoded.0 != want) {
                        continue;
                    }
                    decoded
                } else {
                    (from, &buf[..n])
                };
                // An answer longer than a packet may be is dropped: the
                // app asked with one that was not.
                if let Some(packet) = packet(peer, target.app, payload, mtu) {
                    // Dropped if the apps are not taking what they are
                    // given: nothing waits on a datagram.
                    let _ = back.try_send(Reply {
                        packet,
                        owner: target.owner,
                        route: target.route,
                        open: open.clone(),
                    });
                }
            }
            Ok(Err(_)) => break,
            Err(_) => {
                if tokio::time::Instant::now() >= deadline() {
                    break;
                }
            }
        }
    }
    open.store(false, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use smoltcp::wire::{Icmpv4Packet, Icmpv6Packet, IpProtocol, Ipv4Packet, Ipv6Packet};

    const MTU: usize = 1500;

    #[tokio::test(start_paused = true)]
    async fn an_idle_port_releases_its_fd_and_is_removed_without_another_datagram() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (back, _) = mpsc::channel(1);
        let mut forwarder = Forwarder::new(back, Arc::new(|_| true), Policy::test(None), MTU);
        let query = Datagram {
            app: "10.0.0.2:3070".parse().unwrap(),
            server: server.local_addr().unwrap(),
            payload: b"query",
        };
        forwarder.send(&query).await;
        let mut bytes = [0; 32];
        let (n, address) = server.recv_from(&mut bytes).await.unwrap();
        assert_eq!(&bytes[..n], b"query");
        let weak = forwarder.ports.values().next().unwrap().socket.clone();
        assert!(weak.upgrade().is_some());

        tokio::time::advance(IDLE - Duration::from_secs(1)).await;
        assert!(weak.upgrade().is_some());
        tokio::time::advance(Duration::from_secs(1)).await;
        forwarder.closed.notified().await;
        forwarder.reap_closed();

        assert!(forwarder.ports.is_empty());
        assert!(weak.upgrade().is_none());
        std::net::UdpSocket::bind(address).unwrap();
    }

    #[test]
    fn port_unreachable_quotes_the_original_udp_header_and_has_valid_checksums() {
        let payload = [0; 1200];
        let original = packet(
            "10.0.0.2:60000".parse().unwrap(),
            "192.0.2.1:443".parse().unwrap(),
            &payload,
            1500,
        )
        .unwrap();
        let response = port_unreachable(&original, 1500).unwrap();
        let ip = Ipv4Packet::new_checked(&response).unwrap();
        assert!(ip.verify_checksum());
        assert_eq!(ip.next_header(), IpProtocol::Icmp);
        assert_eq!(ip.src_addr().octets(), [192, 0, 2, 1]);
        assert_eq!(ip.dst_addr().octets(), [10, 0, 0, 2]);
        let icmp = Icmpv4Packet::new_checked(ip.payload()).unwrap();
        assert!(icmp.verify_checksum());
        assert_eq!(&ip.payload()[..2], &[3, 3]);
        assert_eq!(&ip.payload()[8..], &original[..28]);

        let original = packet(
            "[fd00::2]:60000".parse().unwrap(),
            "[2001:db8::1]:14443".parse().unwrap(),
            &payload,
            1500,
        )
        .unwrap();
        let response = port_unreachable(&original, 1500).unwrap();
        let ip = Ipv6Packet::new_checked(&response).unwrap();
        assert_eq!(ip.next_header(), IpProtocol::Icmpv6);
        assert_eq!(ip.src_addr(), "2001:db8::1".parse::<Ipv6Addr>().unwrap());
        assert_eq!(ip.dst_addr(), "fd00::2".parse::<Ipv6Addr>().unwrap());
        let icmp = Icmpv6Packet::new_checked(ip.payload()).unwrap();
        assert!(icmp.verify_checksum(&ip.src_addr(), &ip.dst_addr()));
        assert_eq!(&ip.payload()[..2], &[1, 4]);
        assert_eq!(&ip.payload()[8..], &original[..1232]);
        assert_eq!(response.len(), 1280);
    }

    #[tokio::test]
    async fn only_selected_initials_get_refused_on_web_and_alternative_ports() {
        let initial = include_bytes!("../../testdata/quic/aioquic-v2-initial.bin");
        let paused: Lookup = Arc::new(|_, _| {
            Some(Admission {
                uid: 10001,
                epoch: 1,
                generation: 0,
                filter: false,
            })
        });
        let selected = Policy::test(Some(10001)).lookup;
        let unselected = Policy::test(None).lookup;
        for port in [443, 14443] {
            for (lookup, refused) in [
                (selected.clone(), true),
                (unselected.clone(), false),
                (paused.clone(), false),
            ] {
                let (back, _) = mpsc::channel(4);
                let policy = Policy {
                    lookup,
                    current: Arc::new(|_| true),
                    ctx: None,
                    proxy_cfg: None,
                    direct_connect: None,
                };
                // Passed on, as far as asking for a socket to send it by.
                let passed = Arc::new(AtomicBool::new(false));
                let asked = passed.clone();
                let protect: Protect = Arc::new(move |_| {
                    asked.store(true, Relaxed);
                    false
                });
                let mut forwarder = Forwarder::new(back, protect, policy, 1500);
                let datagram = Datagram {
                    app: "10.0.0.2:60000".parse().unwrap(),
                    server: SocketAddr::from(([192, 0, 2, 1], port)),
                    payload: initial,
                };
                assert_eq!(forwarder.send(&datagram).await, refused, "{port}");
                assert_eq!(passed.load(Relaxed), !refused, "{port}");
                assert!(forwarder.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn a_bound_reply_needs_no_lookup_and_only_its_current_owner_receives_it() {
        use std::sync::atomic::AtomicUsize;
        let calls = Arc::new(AtomicUsize::new(0));
        let generation = Arc::new(AtomicU64::new(1));
        let epoch = Arc::new(AtomicU64::new(1));
        let mut policy = Policy::test(None);
        policy.lookup = {
            let (calls, generation, epoch) = (calls.clone(), generation.clone(), epoch.clone());
            Arc::new(move |_, _| {
                calls.fetch_add(1, Relaxed);
                Some(Admission {
                    uid: 10001,
                    epoch: epoch.load(Relaxed),
                    generation: generation.load(Relaxed),
                    filter: true,
                })
            })
        };
        policy.current = {
            let (generation, epoch) = (generation.clone(), epoch.clone());
            Arc::new(move |admission| {
                admission.generation == generation.load(Relaxed)
                    && admission.epoch == epoch.load(Relaxed)
            })
        };
        let (back, _) = mpsc::channel(1);
        let mut forwarder = Forwarder::new(back, Arc::new(|_| false), policy, 1500);
        let app = "10.0.0.2:60000".parse().unwrap();
        let peer = "192.0.2.1:443".parse().unwrap();
        let reply = |owner| Reply {
            packet: packet(peer, app, b"reply", 1500).unwrap(),
            open: Arc::new(AtomicBool::new(true)),
            owner: Some(owner),
            route: RouteKind::Direct,
        };
        let first = forwarder.admission(app, peer).await.unwrap();
        assert_eq!(forwarder.admission(app, peer).await, Some(first));
        assert!(forwarder.deliver(reply(first.owner())).await.is_some());
        assert_eq!(calls.load(Relaxed), 1);

        // A new selection asks Android again; the same app keeps its replies.
        generation.store(2, Relaxed);
        assert!(forwarder.deliver(reply(first.owner())).await.is_some());
        assert_eq!(calls.load(Relaxed), 2);

        // A recycled UID is a different owner and gets nothing.
        epoch.store(2, Relaxed);
        assert!(forwarder.deliver(reply(first.owner())).await.is_none());
        assert_eq!(calls.load(Relaxed), 3);

        // An expired binding is looked up again instead of losing the reply.
        let current = forwarder.admission(app, peer).await.unwrap();
        forwarder.admissions.get_mut(&(app, peer)).unwrap().expires = Instant::now();
        assert!(forwarder.deliver(reply(current.owner())).await.is_some());
        assert_eq!(calls.load(Relaxed), 4);
    }

    #[tokio::test]
    async fn a_reply_for_an_app_that_lost_its_port_is_discarded() {
        let (back, _) = mpsc::channel(1);
        let mut f = Forwarder::new(back, Arc::new(|_| true), Policy::test(Some(10002)), MTU);
        let packet = packet(
            "192.0.2.1:443".parse().unwrap(),
            "10.0.0.2:1000".parse().unwrap(),
            b"old reply",
            MTU,
        )
        .unwrap();
        assert!(
            f.deliver(Reply {
                packet,
                open: Arc::new(AtomicBool::new(true)),
                owner: Some((10001, 1)),
                route: RouteKind::Direct,
            })
            .await
            .is_none()
        );
    }

    #[tokio::test]
    async fn a_stalled_owner_lookup_expires_while_the_runtime_can_still_make_progress() {
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        let policy = Policy {
            lookup: Arc::new(move |_, _| {
                let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(3));
                Some(Admission {
                    uid: 10001,
                    epoch: 1,
                    generation: 1,
                    filter: true,
                })
            }),
            current: Arc::new(|_| true),
            ctx: None,
            proxy_cfg: None,
            direct_connect: None,
        };
        let owner = policy
            .admission(
                "10.0.0.2:50000".parse().unwrap(),
                "192.0.2.1:443".parse().unwrap(),
            )
            .await;
        release.send(()).unwrap();
        assert!(owner.is_none());
    }

    /// A forwarder, a server that answers in capitals, and where the
    /// packets for the apps come out.
    async fn forwarder() -> (Forwarder, SocketAddr, mpsc::Receiver<Reply>) {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let at = server.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok((n, from)) = server.recv_from(&mut buf).await {
                let _ = server.send_to(&buf[..n].to_ascii_uppercase(), from).await;
            }
        });
        let (back, packets) = mpsc::channel(64);
        (
            Forwarder::new(back, Arc::new(|_| true), Policy::test(Some(10001)), MTU),
            at,
            packets,
        )
    }

    #[tokio::test]
    async fn a_datagram_without_a_socket_is_dropped_and_the_next_tries_again() {
        let (_, server, _) = forwarder().await;
        let protects = Arc::new(AtomicBool::new(false));
        let protected = protects.clone();
        let (back, mut packets) = mpsc::channel(64);
        let protect: Protect = Arc::new(move |_| protected.load(Relaxed));
        let mut forwarder = Forwarder::new(back, protect, Policy::test(Some(10001)), MTU);
        let app: SocketAddr = "10.0.0.2:5353".parse().unwrap();
        let datagram = Datagram {
            app,
            server,
            payload: b"a question",
        };
        for _ in 0..2 {
            assert!(!forwarder.send(&datagram).await);
            assert!(forwarder.is_empty());
            assert!(forwarder.told_open_failure);
        }
        protects.store(true, Relaxed);
        forwarder.send(&datagram).await;
        let bytes = forwarder
            .deliver(packets.recv().await.unwrap())
            .await
            .unwrap();
        assert_eq!(parse(&bytes).unwrap().payload, b"A QUESTION");
    }

    #[tokio::test]
    async fn an_answer_comes_back_to_the_app_as_from_where_it_sent_to() {
        let (mut forwarder, server, mut packets) = forwarder().await;
        let app: SocketAddr = "10.0.0.2:5353".parse().unwrap();
        forwarder
            .send(&Datagram {
                app,
                server,
                payload: b"a question",
            })
            .await;
        let bytes = forwarder
            .deliver(packets.recv().await.unwrap())
            .await
            .unwrap();
        let answer = parse(&bytes).unwrap();
        // As a packet the app would have sent, the ends the other way.
        assert_eq!(answer.app, server);
        assert_eq!(answer.server, app);
        assert_eq!(answer.payload, b"A QUESTION");

        // The same socket for the same port of the app.
        forwarder
            .send(&Datagram {
                app,
                server,
                payload: b"again",
            })
            .await;
        assert_eq!(
            parse(
                &forwarder
                    .deliver(packets.recv().await.unwrap())
                    .await
                    .unwrap()
            )
            .unwrap()
            .payload,
            b"AGAIN"
        );
        assert_eq!(forwarder.len(), 1);
    }

    #[tokio::test]
    async fn ordinary_udp_keeps_its_source_port_and_accepts_only_contacted_peers() {
        let (back, mut replies) = mpsc::channel(4);
        let mut relay = Forwarder::new(back, Arc::new(|_| true), Policy::test(None), MTU);
        let app = "10.0.0.2:45321".parse().unwrap();
        let first = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let second = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut observed = Vec::new();
        for peer in [&first, &second] {
            relay
                .send(&Datagram {
                    app,
                    server: peer.local_addr().unwrap(),
                    payload: b"q",
                })
                .await;
            let (_, from) =
                tokio::time::timeout(Duration::from_secs(1), peer.recv_from(&mut [0; 8]))
                    .await
                    .unwrap()
                    .unwrap();
            observed.push(from);
        }
        assert_eq!(observed[0], observed[1]);
        for (peer, allowed) in [(&stranger, false), (&first, true), (&second, true)] {
            peer.send_to(b"r", observed[0]).await.unwrap();
            let reply = tokio::time::timeout(Duration::from_secs(1), replies.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(relay.deliver(reply).await.is_some(), allowed);
        }
    }

    #[tokio::test]
    async fn no_more_sockets_are_held_than_the_bound() {
        let (mut forwarder, server, mut packets) = forwarder().await;
        for port in 0..MAX_PORTS as u16 + 20 {
            forwarder
                .send(&Datagram {
                    app: SocketAddr::new("10.0.0.2".parse().unwrap(), 10_000 + port),
                    server,
                    payload: b"x",
                })
                .await;
            assert!(forwarder.len() <= MAX_PORTS);
        }
        // More answers came than are held for the apps at a time, and
        // those are dropped. With them out of the way, the newest port
        // still has its socket, and the answer to what it sends next.
        while tokio::time::timeout(Duration::from_millis(200), packets.recv())
            .await
            .is_ok()
        {}
        let newest = SocketAddr::new("10.0.0.2".parse().unwrap(), 10_000 + MAX_PORTS as u16 + 19);
        forwarder
            .send(&Datagram {
                app: newest,
                server,
                payload: b"last",
            })
            .await;
        let bytes = forwarder
            .deliver(packets.recv().await.unwrap())
            .await
            .unwrap();
        let answer = parse(&bytes).unwrap();
        assert_eq!(
            (answer.server, answer.payload),
            (newest, b"LAST".as_slice())
        );
        assert!(forwarder.len() <= MAX_PORTS);
    }

    #[tokio::test]
    async fn a_socket_that_cannot_be_kept_out_of_the_vpn_is_not_used() {
        let (back, mut packets) = mpsc::channel(4);
        let mut forwarder =
            Forwarder::new(back, Arc::new(|_| false), Policy::test(Some(10001)), MTU);
        forwarder
            .send(&Datagram {
                app: "10.0.0.2:5353".parse().unwrap(),
                server: "127.0.0.1:9".parse().unwrap(),
                payload: b"x",
            })
            .await;
        assert!(forwarder.is_empty());
        assert!(packets.try_recv().is_err());
    }

    #[tokio::test]
    async fn socks5_setup_does_not_block_direct_udp_and_backoff_reuses_direct_port() {
        let lan = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let lan_addr = lan.local_addr().unwrap();

        // Proxy dialer that stalls until released, then fails so fallback engages.
        let gate = Arc::new(Notify::new());
        let gate_ref = gate.clone();
        let dial_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let dial_count_ref = dial_count.clone();
        let direct_connect: Connect = Arc::new(move |_| {
            dial_count_ref.fetch_add(1, Relaxed);
            let gate = gate_ref.clone();
            Box::pin(async move {
                gate.notified().await;
                Err(std::io::ErrorKind::ConnectionRefused.into())
            })
        });
        let proxy_cfg = Arc::new(RwLock::new(Arc::new(ProxyConfig {
            mode: ProxyMode::Socks5,
            host: Some("127.0.0.1".into()),
            port: 1080,
            udp_direct_fallback: true,
            ..ProxyConfig::default()
        })));
        let policy = Policy {
            lookup: Policy::test(None).lookup,
            current: Arc::new(|_| true),
            ctx: None,
            proxy_cfg: Some(proxy_cfg),
            direct_connect: Some(direct_connect),
        };
        let (back, _replies) = mpsc::channel(8);
        let mut forwarder = Forwarder::new(back, Arc::new(|_| true), policy, MTU);
        let mut socks5_rx = forwarder.take_socks5_rx();

        let app: SocketAddr = "10.0.0.2:41000".parse().unwrap();
        // Public peer queues SOCKS5 association without blocking.
        forwarder
            .send(&Datagram {
                app,
                server: "198.51.100.7:5000".parse().unwrap(),
                payload: b"pub1",
            })
            .await;
        assert_eq!(forwarder.pending_socks5.len(), 1);

        // Bypassed LAN peer on the same app port is forwarded immediately while SOCKS5 is pending.
        forwarder
            .send(&Datagram {
                app,
                server: lan_addr,
                payload: b"lan",
            })
            .await;
        let mut buf = [0u8; 16];
        let (n, _) = tokio::time::timeout(Duration::from_secs(1), lan.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&buf[..n], b"lan");

        // Release SOCKS5 dial failure -> fallback engages backoff, so a second public datagram does not re-dial.
        gate.notify_one();
        let ready = socks5_rx.recv().await.unwrap();
        forwarder.finish_socks5(ready).await;
        assert_eq!(dial_count.load(Relaxed), 1);
        forwarder
            .send(&Datagram {
                app,
                server: "198.51.100.7:5000".parse().unwrap(),
                payload: b"pub2",
            })
            .await;
        assert_eq!(dial_count.load(Relaxed), 1);
    }
}
