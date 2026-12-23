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

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use ring::rand::{SecureRandom as _, SystemRandom};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::tcp::{ReadHalf, WriteHalf};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{Notify, mpsc, oneshot, watch};

use super::Handler;
use crate::stack::{Id, MAX_FLOWS, Opened, Read, Stack};

/// How much is passed at a time, and how many such pieces for an app may
/// wait for the socket before no more is taken from the stack.
const PIECE: usize = 16 << 10;
const WAITING: usize = 4;

/// How long the making of the loopback socket for a connection may take.
const PAIR_TIME: Duration = Duration::from_secs(5);

/// Where what the app sends goes. Dropped without `end` having been told,
/// it says that the app's connection is gone.
struct ToSocket {
    data: mpsc::Sender<Bytes>,
    /// For the last of it, once the app has ended its side. It cannot wait
    /// in the stack for room in `data`.
    end: oneshot::Sender<Vec<u8>>,
}

/// The other end of [`ToSocket`].
struct FromStack {
    data: mpsc::Receiver<Bytes>,
    end: oneshot::Receiver<Vec<u8>>,
}

impl ToSocket {
    fn channel(waiting: usize) -> (Self, FromStack) {
        let (data, from_data) = mpsc::channel(waiting);
        let (end, from_end) = oneshot::channel();
        let receiver = FromStack {
            data: from_data,
            end: from_end,
        };
        (Self { data, end }, receiver)
    }
}

/// What the task of a connection tells the stack's task.
pub(super) enum FromSocket {
    /// What is for the app. The sender waits for the flow to take it.
    Data(Id, Bytes),
    /// Nothing more is for the app.
    End(Id),
    /// The connection was refused or broke: the app is to have a reset.
    Reset(Id),
}

/// A connection, as the stack's task holds it.
struct Flow {
    /// None once the app has ended its side.
    to_socket: Option<ToSocket>,
    /// What is for the app and not yet all in the stack.
    pending: Option<Bytes>,
    taken: watch::Sender<()>,
    /// Nothing more is for the app once `pending` is written.
    ending: bool,
    /// The app was told so.
    finished: bool,
}

/// What a connection waits for after a pass over it.
#[derive(Debug, PartialEq, Eq)]
enum Next {
    /// More from the app or the server.
    More,
    /// Room for what the app sent.
    Room,
    /// Nothing: it is no more.
    Gone,
}

type Ticket = [u8; 16];

struct Waiter {
    ticket: Ticket,
    accepted: oneshot::Sender<TcpStream>,
}

struct Pairs {
    address: SocketAddr,
    random: SystemRandom,
    waiting: Mutex<HashMap<SocketAddr, Waiter>>,
}

struct PendingPair<'a> {
    pairs: &'a Pairs,
    peer: SocketAddr,
    ticket: Ticket,
}

impl Drop for PendingPair<'_> {
    fn drop(&mut self) {
        let mut waiting = self.pairs.waiting.lock().unwrap();
        if waiting
            .get(&self.peer)
            .is_some_and(|p| p.ticket == self.ticket)
        {
            waiting.remove(&self.peer);
        }
    }
}

impl Pairs {
    async fn connect(&self) -> io::Result<(TcpStream, TcpStream)> {
        let socket = TcpSocket::new_v4()?;
        socket.bind((Ipv4Addr::LOCALHOST, 0).into())?;
        let peer = socket.local_addr()?;
        let mut ticket = [0; 16];
        self.random
            .fill(&mut ticket)
            .map_err(|_| io::Error::other("loopback ticket"))?;
        let (accepted, incoming) = oneshot::channel();
        {
            let mut waiting = self.waiting.lock().unwrap();
            if waiting.len() >= MAX_FLOWS {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            waiting.insert(peer, Waiter { ticket, accepted });
        }
        let _pending = PendingPair {
            pairs: self,
            peer,
            ticket,
        };
        let mut ours = socket.connect(self.address).await?;
        ours.set_nodelay(true)?;
        ours.write_all(&ticket).await?;
        let mut theirs = incoming
            .await
            .map_err(|_| io::ErrorKind::ConnectionAborted)?;
        // A stale connection may still be in the listener backlog when
        // its peer port is reused. Only our live socket has this ticket.
        let mut received = [0; 16];
        theirs.read_exact(&mut received).await?;
        if received != ticket {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        theirs.set_nodelay(true)?;
        Ok((ours, theirs))
    }

    fn accept(&self, stream: TcpStream, peer: SocketAddr) {
        if let Some(waiter) = self.waiting.lock().unwrap().remove(&peer) {
            // Cancellation drops the recipient, and then this socket too.
            let _ = waiter.accepted.send(stream);
        }
    }
}

async fn accept_pairs(listener: TcpListener, pairs: Arc<Pairs>) {
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => pairs.accept(stream, peer),
            // Resource exhaustion must not stop the established flows.
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
}

/// Why a connection stopped before both of its halves had ended.
enum Broken {
    /// The app reset it, or the tunnel ended.
    App,
    /// Its socket failed.
    Socket,
    /// The stack's task is gone.
    Stack,
}

/// Passes one connection between its socket and the stack's task, until
/// both sides have ended it or either has broken it. Neither direction
/// waits for the other: a server may answer before it reads.
async fn carry(
    opened: Opened,
    handler: Handler,
    from_stack: FromStack,
    to_stack: mpsc::Sender<FromSocket>,
    room: Arc<Notify>,
    pairs: Arc<Pairs>,
    taken: watch::Receiver<()>,
) {
    let id = opened.id;
    let Ok(Ok((mut ours, theirs))) = tokio::time::timeout(PAIR_TIME, pairs.connect()).await else {
        let _ = to_stack.send(FromSocket::Reset(id)).await;
        return;
    };
    handler(theirs, opened.app, opened.server);
    let (read, write) = ours.split();
    // What the server takes at once is passed on before a reset is seen.
    let ended = tokio::try_join!(
        biased;
        upload(from_stack, write, &room),
        download(id, read, &to_stack, taken),
    );
    match ended {
        Ok(_) | Err(Broken::Stack) => {}
        // If this fails the stack is gone, and the app's connection with it.
        Err(Broken::Socket) => {
            let _ = to_stack.send(FromSocket::Reset(id)).await;
        }
        // The socket is to be reset too. If this fails it is only closed.
        Err(Broken::App) => {
            let _ = socket2::SockRef::from(&ours).set_linger(Some(Duration::ZERO));
        }
    }
}

/// Passes on what the app sends, until it has sent all it will.
async fn upload(
    from_stack: FromStack,
    mut socket: WriteHalf<'_>,
    room: &Notify,
) -> Result<(), Broken> {
    let FromStack { mut data, end } = from_stack;
    let pass_on = async {
        while let Some(bytes) = data.recv().await {
            let wrote = socket.write_all(&bytes).await;
            wrote.map_err(|_| Broken::Socket)?;
            // There is room for another piece.
            room.notify_one();
        }
        Ok(())
    };
    // A write can wait for the server for ever, and the app may give up
    // meanwhile. What the socket has room for is passed on before that.
    let ((), rest) = tokio::try_join!(
        biased;
        pass_on,
        async { end.await.map_err(|_| Broken::App) },
    )?;
    let wrote = socket.write_all(&rest).await;
    wrote.map_err(|_| Broken::Socket)?;
    // If this fails the server has closed the socket already.
    let _ = socket.shutdown().await;
    Ok(())
}

/// Passes on what is for the app, until there is no more or the app is gone.
async fn download(
    id: Id,
    mut socket: ReadHalf<'_>,
    to_stack: &mpsc::Sender<FromSocket>,
    mut taken: watch::Receiver<()>,
) -> Result<(), Broken> {
    let mut buf = vec![0u8; PIECE];
    loop {
        let n = tokio::select! {
            // First, as an end read here would leave a blocked upload to itself.
            biased;
            Err(_) = taken.changed() => return Err(Broken::App),
            read = socket.read(&mut buf) => read.map_err(|_| Broken::Socket)?,
        };
        let said = if n == 0 {
            FromSocket::End(id)
        } else {
            FromSocket::Data(id, Bytes::copy_from_slice(&buf[..n]))
        };
        to_stack.send(said).await.map_err(|_| Broken::Stack)?;
        // No more is read until the stack has this: the app may be slower
        // than the server.
        if n == 0 {
            return Ok(());
        }
        taken.changed().await.map_err(|_| Broken::App)?;
    }
}

impl Flow {
    fn write_to_app(&mut self, id: Id, stack: &mut Stack, bytes: Bytes) -> bool {
        let wrote = stack.write(id, &bytes);
        if wrote < bytes.len() && stack.open(id) {
            self.pending = Some(bytes.slice(wrote..));
        } else {
            self.taken.send_replace(());
        }
        wrote > 0
    }

    fn pump(&mut self, id: Id, stack: &mut Stack, piece: &mut [u8], moved: &mut bool) -> Next {
        // What is for the app, as far as the stack has room.
        if let Some(bytes) = self.pending.take() {
            *moved |= self.write_to_app(id, stack, bytes);
        }
        if self.ending && self.pending.is_none() && !self.finished {
            stack.finish(id);
            self.finished = true;
            *moved = true;
        }
        let next = self.pass_on(id, stack, piece, moved);
        if next == Next::Gone {
            // Its task failed, which the app must not take for a clean end.
            stack.reset(id);
            *moved = true;
        }
        // Kept until the stack has let go of it. A task that is still
        // passing on what the app sent last has all of it already.
        if stack.has(id) { next } else { Next::Gone }
    }

    /// Passes on what the app sent, as far as the socket has room.
    fn pass_on(&mut self, id: Id, stack: &mut Stack, piece: &mut [u8], moved: &mut bool) -> Next {
        let Some(to_socket) = self.to_socket.take() else {
            return Next::More;
        };
        if let Some(rest) = stack.rest(id) {
            *moved = true;
            let sent = to_socket.end.send(rest);
            return if sent.is_ok() { Next::More } else { Next::Gone };
        }
        let to_socket = self.to_socket.insert(to_socket);
        loop {
            let place = match to_socket.data.try_reserve() {
                Ok(place) => place,
                Err(TrySendError::Full(())) => return Next::Room,
                Err(TrySendError::Closed(())) => return Next::Gone,
            };
            match stack.read(id, piece) {
                Read::Data(n) => place.send(Bytes::copy_from_slice(&piece[..n])),
                Read::Wait | Read::End => return Next::More,
            }
            *moved = true;
        }
    }
}

pub(super) struct Flows {
    active: HashMap<Id, Flow>,
    pairs: Arc<Pairs>,
    accepting: tokio::task::AbortHandle,
    handler: Handler,
    to_stack: mpsc::Sender<FromSocket>,
    pub(super) room: Arc<Notify>,
    stalled: HashSet<Id>,
    changed: HashSet<Id>,
    piece: Vec<u8>,
}

impl Drop for Flows {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

impl Flows {
    pub(super) async fn new(handler: Handler) -> io::Result<(Self, mpsc::Receiver<FromSocket>)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let pairs = Arc::new(Pairs {
            address: listener.local_addr()?,
            random: SystemRandom::new(),
            waiting: Mutex::default(),
        });
        let accepting = tokio::spawn(accept_pairs(listener, pairs.clone())).abort_handle();
        let (to_stack, from_sockets) = mpsc::channel(64);
        let flows = Self {
            active: HashMap::new(),
            pairs,
            accepting,
            handler,
            to_stack,
            room: Arc::new(Notify::new()),
            stalled: HashSet::new(),
            changed: HashSet::new(),
            piece: vec![0u8; PIECE],
        };
        Ok((flows, from_sockets))
    }

    pub(super) fn on_socket(&mut self, stack: &mut Stack, said: FromSocket) {
        match said {
            FromSocket::Data(id, bytes) => {
                if let Some(flow) = self.active.get_mut(&id) {
                    debug_assert!(flow.pending.is_none());
                    // Before the next egress pass, which then sends them.
                    flow.write_to_app(id, stack, bytes);
                }
            }
            FromSocket::End(id) => {
                if let Some(flow) = self.active.get_mut(&id) {
                    flow.ending = true;
                    stack.changed(id);
                }
            }
            FromSocket::Reset(id) => {
                stack.reset(id);
                self.active.remove(&id);
                self.stalled.remove(&id);
            }
        }
    }

    pub(super) fn socket_room(&mut self, stack: &mut Stack) {
        for id in self.stalled.drain() {
            stack.changed(id);
        }
    }

    pub(super) fn pump(&mut self, stack: &mut Stack) -> bool {
        while let Some(opened) = stack.opened() {
            self.open(opened);
        }
        let mut moved = false;
        stack.take_changes(&mut self.changed);
        for id in self.changed.drain() {
            if let Some(flow) = self.active.get_mut(&id) {
                let next = flow.pump(id, stack, &mut self.piece, &mut moved);
                if next == Next::Room {
                    self.stalled.insert(id);
                } else {
                    self.stalled.remove(&id);
                }
                if next == Next::Gone {
                    self.active.remove(&id);
                }
            }
        }
        moved
    }

    fn open(&mut self, opened: Opened) {
        let (to_socket, from_stack) = ToSocket::channel(WAITING);
        let (ready, taken) = watch::channel(());
        self.active.insert(
            opened.id,
            Flow {
                to_socket: Some(to_socket),
                pending: None,
                taken: ready,
                ending: false,
                finished: false,
            },
        );
        let (handler, to_stack, room) = (
            self.handler.clone(),
            self.to_stack.clone(),
            self.room.clone(),
        );
        tokio::spawn(carry(
            opened,
            handler,
            from_stack,
            to_stack,
            room,
            self.pairs.clone(),
            taken,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{App, Channels, MTU, app_and_channels};
    use crate::tunnel::Tun;
    use smoltcp::iface::SocketHandle;
    use smoltcp::socket::tcp;
    use smoltcp::wire::{Ipv4Packet, TcpPacket};

    #[tokio::test]
    async fn one_listener_routes_live_pairs_and_closes_unregistered_connections() {
        let (flows, _) = Flows::new(Arc::new(|_, _, _| unreachable!()))
            .await
            .unwrap();
        tokio::time::timeout(PAIR_TIME, async {
            let mut stranger = TcpStream::connect(flows.pairs.address).await.unwrap();
            let (first, second) = tokio::join!(flows.pairs.connect(), flows.pairs.connect());
            let (mut first, mut first_peer) = first.unwrap();
            let (mut second, mut second_peer) = second.unwrap();
            assert_eq!(
                first_peer.local_addr().unwrap(),
                second_peer.local_addr().unwrap()
            );
            first.write_all(b"A").await.unwrap();
            second.write_all(b"B").await.unwrap();
            assert_eq!(first_peer.read_u8().await.unwrap(), b'A');
            assert_eq!(second_peer.read_u8().await.unwrap(), b'B');
            assert_eq!(stranger.read(&mut [0]).await.unwrap(), 0);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_loopback_connection_with_the_wrong_ticket_cannot_carry_a_flow() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let pairs = Pairs {
            address: listener.local_addr().unwrap(),
            random: SystemRandom::new(),
            waiting: Mutex::default(),
        };
        let substitute = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut stranger = TcpStream::connect(substitute.local_addr().unwrap())
            .await
            .unwrap();
        let (wrong, _) = substitute.accept().await.unwrap();
        stranger.write_all(&[0; 16]).await.unwrap();
        // Deliver a stream other than the one for this peer, as if a stale
        // connection from the same ephemeral port were still in the backlog.
        let dispatch = async {
            let (actual, peer) = listener.accept().await.unwrap();
            pairs.accept(wrong, peer);
            actual
        };
        let (result, _actual) =
            tokio::time::timeout(PAIR_TIME, async { tokio::join!(pairs.connect(), dispatch) })
                .await
                .unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert!(pairs.waiting.lock().unwrap().is_empty());
    }

    /// Lets packets pass between an app and the stack until `done` says so.
    async fn exchange(
        app: &mut App,
        tun: &mut Channels,
        stack: &mut Stack,
        done: impl FnMut(&mut App) -> bool,
    ) {
        let mut packet = [0; MTU];
        let serve = async {
            loop {
                stack.poll();
                while let Some(reply) = stack.transmit() {
                    tun.send(&reply).unwrap();
                    stack.recycle(reply);
                }
                let n = tun.recv(&mut packet).await.unwrap();
                stack.receive(&packet[..n]);
            }
        };
        tokio::select! {
            () = app.until(done) => {}
            () = serve => {}
        }
    }

    async fn established() -> (App, SocketHandle, Channels, Stack, Id) {
        let (mut app, mut tun) = app_and_channels();
        let handle = app.connect("93.184.216.34:443");
        let mut stack = Stack::new(MTU);
        let handshake = async {
            let mut packet = [0; MTU];
            loop {
                let n = tun.recv(&mut packet).await.unwrap();
                stack.receive(&packet[..n]);
                stack.poll();
                while let Some(reply) = stack.transmit() {
                    tun.send(&reply).unwrap();
                    stack.recycle(reply);
                }
                if let Some(opened) = stack.opened() {
                    return opened.id;
                }
            }
        };
        let (_, id) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(app.until(|app| app.socket(handle).may_send()), handshake)
        })
        .await
        .unwrap();

        (app, handle, tun, stack, id)
    }

    #[tokio::test]
    async fn socket_data_is_queued_before_egress_but_a_full_stack_still_stalls_the_reader() {
        let (_, _, _, mut stack, id) = established().await;
        let (mut flows, _) = Flows::new(Arc::new(|_, _, _| unreachable!()))
            .await
            .unwrap();
        let (to_socket, _receiver) = ToSocket::channel(1);
        let (taken, mut reader) = watch::channel(());
        flows.active.insert(
            id,
            Flow {
                to_socket: Some(to_socket),
                pending: None,
                taken,
                ending: false,
                finished: false,
            },
        );

        let piece = Bytes::from_static(&[1; PIECE]);
        flows.on_socket(&mut stack, FromSocket::Data(id, piece.clone()));
        assert!(reader.has_changed().unwrap());
        reader.borrow_and_update();
        stack.poll();
        assert!(stack.transmit().is_some());

        // Without ACKs the window must eventually fill and withhold the next read.
        for _ in 0..16 {
            flows.on_socket(&mut stack, FromSocket::Data(id, piece.clone()));
            if !reader.has_changed().unwrap() {
                assert!(flows.active[&id].pending.is_some());
                assert!(!flows.pump(&mut stack));
                assert!(!reader.has_changed().unwrap());
                return;
            }
            reader.borrow_and_update();
        }
        panic!("the socket reader was never backpressured");
    }

    #[tokio::test]
    async fn the_last_an_app_sent_outlives_a_connection_both_sides_ended() {
        const SENT: usize = 3 * PIECE;
        let (mut app, handle, mut tun, mut stack, id) = established().await;
        let (mut flows, _) = Flows::new(Arc::new(|_, _, _| unreachable!()))
            .await
            .unwrap();
        // There is no room for more data.
        let (to_socket, mut receiver) = ToSocket::channel(1);
        to_socket.data.try_send(Bytes::new()).unwrap();
        let (taken, _) = watch::channel(());
        flows.active.insert(
            id,
            Flow {
                to_socket: Some(to_socket),
                pending: None,
                taken,
                ending: false,
                finished: false,
            },
        );
        app.socket(handle).send_slice(&[1; SENT]).unwrap();
        app.socket(handle).close();
        let acked = |app: &mut App| app.socket(handle).state() == tcp::State::FinWait2;
        exchange(&mut app, &mut tun, &mut stack, acked).await;

        flows.on_socket(&mut stack, FromSocket::End(id));
        flows.pump(&mut stack);
        // Once more after the app has seen our end, for its answer to arrive.
        let mut passes = 0;
        let ended = |app: &mut App| {
            passes += usize::from(app.socket(handle).state() == tcp::State::TimeWait);
            passes == 2
        };
        exchange(&mut app, &mut tun, &mut stack, ended).await;
        assert!(!stack.has(id));

        assert_eq!(receiver.end.try_recv().unwrap(), [1; SENT]);
    }

    #[tokio::test]
    async fn an_end_that_the_task_no_longer_takes_resets_the_connection() {
        let (mut app, handle, mut tun, mut stack, id) = established().await;
        let (mut flows, _) = Flows::new(Arc::new(|_, _, _| unreachable!()))
            .await
            .unwrap();
        let (to_socket, receiver) = ToSocket::channel(1);
        drop(receiver);
        let (taken, _) = watch::channel(());
        flows.active.insert(
            id,
            Flow {
                to_socket: Some(to_socket),
                pending: None,
                taken,
                ending: true,
                finished: false,
            },
        );
        app.socket(handle).close();
        let acked = |app: &mut App| app.socket(handle).state() == tcp::State::FinWait2;
        exchange(&mut app, &mut tun, &mut stack, acked).await;

        flows.pump(&mut stack);
        let reset = |app: &mut App| app.socket(handle).state() == tcp::State::Closed;
        exchange(&mut app, &mut tun, &mut stack, reset).await;
        assert!(!stack.has(id));
        assert!(flows.active.is_empty());
    }

    #[tokio::test]
    async fn a_closed_full_flow_receiver_resets_the_connection() {
        let (_, _, _, mut stack, id) = established().await;
        let (mut flows, _) = Flows::new(Arc::new(|_, _, _| unreachable!()))
            .await
            .unwrap();
        let (to_socket, mut receiver) = ToSocket::channel(1);
        to_socket
            .data
            .try_send(Bytes::from_static(b"queued"))
            .unwrap();
        receiver.data.close();
        let (taken, _) = watch::channel(());
        flows.active.insert(
            id,
            Flow {
                to_socket: Some(to_socket),
                pending: None,
                taken,
                ending: false,
                finished: false,
            },
        );
        flows.stalled.insert(id);

        assert!(flows.pump(&mut stack));
        assert!(!flows.active.contains_key(&id));
        assert!(!flows.stalled.contains(&id));
        stack.poll();
        assert!(!stack.has(id));
        let reset = stack.transmit().unwrap();
        let ip = Ipv4Packet::new_checked(reset.as_slice()).unwrap();
        assert!(TcpPacket::new_checked(ip.payload()).unwrap().rst());
    }
}
