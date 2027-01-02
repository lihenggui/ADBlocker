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

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use abd_engine::mitm::Trusting;
use tokio::sync::oneshot;

use super::runner::{BoxFuture, MountOps, MountOutcome, UnmountOutcome};
use super::state::{
    ENSURE_WAIT, MAX_ENDED_PROCS_PER_UID, NEW_TIME, SETTLE_TIME, START_BUDGET, Work,
};
use super::*;
use crate::processes::cgroup::{CacheAnchor, DirStamp, Discovery};
use crate::processes::{Namespace, PidReadiness, Process};

fn proc_id(pid: i32, start_ticks: u64) -> Process {
    Process { pid, start_ticks }
}

fn ns_id(ino: u64) -> Namespace {
    Namespace { dev: 1, ino }
}

fn fake_anchor(name: &str) -> CacheAnchor {
    CacheAnchor::from_entries(vec![(
        Arc::from(std::path::Path::new(name)),
        Some(DirStamp {
            dev: 1,
            ino: 100,
            mtime: 1,
            mtime_nsec: 0,
        }),
    )])
}

type Gate = (oneshot::Sender<()>, oneshot::Receiver<()>);

#[derive(Default)]
struct FakeState {
    discoveries: HashMap<u32, VecDeque<Option<Discovery>>>,
    default_discovery: HashMap<u32, Discovery>,
    inspections: HashMap<(u32, i32), VecDeque<PidReadiness>>,
    anchor_valid: bool,
    clock_ticks: Option<u64>,
    mount_outcomes: HashMap<(u32, i32), VecDeque<MountOutcome>>,
    default_mount: Option<MountOutcome>,
    unmount_outcomes: HashMap<(u32, i32), VecDeque<UnmountOutcome>>,
    discover_gates: HashMap<u32, VecDeque<Gate>>,
    anchor_gates: VecDeque<Gate>,
    inspect_gates: HashMap<(u32, i32), VecDeque<Gate>>,
    mount_gates: HashMap<(u32, i32), VecDeque<Gate>>,
    unmount_gates: HashMap<(u32, i32), VecDeque<Gate>>,
    group_gates: HashMap<u32, VecDeque<Gate>>,
    broadcast_gates: VecDeque<Gate>,
    group_members: HashMap<u32, Arc<[String]>>,
    existing_wanted: BTreeSet<u32>,
    mounted_calls: Vec<(u32, Process)>,
    unmounted_calls: Vec<(u32, Process)>,
    broadcast_calls: Vec<String>,
}

struct FakeOps {
    state: Mutex<FakeState>,
    discover_calls: AtomicUsize,
}

impl FakeOps {
    fn new() -> Arc<Self> {
        let state = FakeState {
            anchor_valid: true,
            clock_ticks: Some(0),
            default_mount: Some(MountOutcome::Mounted),
            ..FakeState::default()
        };
        Arc::new(Self {
            state: Mutex::new(state),
            discover_calls: AtomicUsize::new(0),
        })
    }

    fn set_clock_ticks(&self, ticks: Option<u64>) {
        self.state.lock().unwrap().clock_ticks = ticks;
    }

    fn set_ready(&self, uid: u32, procs: Vec<(Process, Namespace)>, anchor: Option<CacheAnchor>) {
        self.state.lock().unwrap().default_discovery.insert(
            uid,
            Discovery {
                ready: procs,
                pending: Vec::new(),
                unknown: Vec::new(),
                complete: true,
                stable: true,
                cache_anchor: anchor,
            },
        );
    }

    fn push_discovery(&self, uid: u32, discovery: Discovery) {
        self.state
            .lock()
            .unwrap()
            .discoveries
            .entry(uid)
            .or_default()
            .push_back(Some(discovery));
    }

    fn push_discovery_timeout(&self, uid: u32) {
        self.state
            .lock()
            .unwrap()
            .discoveries
            .entry(uid)
            .or_default()
            .push_back(None);
    }

    fn push_mount_outcome(&self, uid: u32, pid: i32, outcome: MountOutcome) {
        self.state
            .lock()
            .unwrap()
            .mount_outcomes
            .entry((uid, pid))
            .or_default()
            .push_back(outcome);
    }

    fn push_unmount_outcome(&self, uid: u32, pid: i32, outcome: UnmountOutcome) {
        self.state
            .lock()
            .unwrap()
            .unmount_outcomes
            .entry((uid, pid))
            .or_default()
            .push_back(outcome);
    }

    fn push_inspection(&self, uid: u32, pid: i32, readiness: PidReadiness) {
        self.state
            .lock()
            .unwrap()
            .inspections
            .entry((uid, pid))
            .or_default()
            .push_back(readiness);
    }

    fn gate_discover(&self, uid: u32) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        self.state
            .lock()
            .unwrap()
            .discover_gates
            .entry(uid)
            .or_default()
            .push_back((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    fn gate_anchor(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        self.state
            .lock()
            .unwrap()
            .anchor_gates
            .push_back((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    fn gate_inspect(&self, uid: u32, pid: i32) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        self.state
            .lock()
            .unwrap()
            .inspect_gates
            .entry((uid, pid))
            .or_default()
            .push_back((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    fn gate_mount(&self, uid: u32, pid: i32) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        self.state
            .lock()
            .unwrap()
            .mount_gates
            .entry((uid, pid))
            .or_default()
            .push_back((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    fn gate_unmount(&self, uid: u32, pid: i32) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        self.state
            .lock()
            .unwrap()
            .unmount_gates
            .entry((uid, pid))
            .or_default()
            .push_back((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    fn gate_group_members(&self, uid: u32) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        self.state
            .lock()
            .unwrap()
            .group_gates
            .entry(uid)
            .or_default()
            .push_back((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    fn gate_broadcast(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        self.state
            .lock()
            .unwrap()
            .broadcast_gates
            .push_back((entered_tx, release_rx));
        (entered_rx, release_tx)
    }
}

impl MountOps for FakeOps {
    fn discover(&self, uid: u32, _watcher_healthy: bool) -> BoxFuture<'_, Option<Discovery>> {
        self.discover_calls.fetch_add(1, Ordering::Relaxed);
        let (gate, found) = {
            let mut state = self.state.lock().unwrap();
            let gate = state
                .discover_gates
                .get_mut(&uid)
                .and_then(VecDeque::pop_front);
            let found = if let Some(q) = state.discoveries.get_mut(&uid)
                && let Some(next) = q.pop_front()
            {
                next
            } else if let Some(default) = state.default_discovery.get(&uid) {
                Some(Discovery {
                    ready: default.ready.clone(),
                    pending: default.pending.clone(),
                    unknown: default.unknown.clone(),
                    complete: default.complete,
                    stable: default.stable,
                    cache_anchor: default.cache_anchor.clone(),
                })
            } else {
                Some(Discovery {
                    complete: true,
                    stable: true,
                    ..Discovery::default()
                })
            };
            (gate, found)
        };
        Box::pin(async move {
            if let Some((entered_tx, release_rx)) = gate {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }
            found
        })
    }

    fn inspect_pid(&self, pid: i32, uid: u32) -> BoxFuture<'_, Option<PidReadiness>> {
        let (gate, readiness) = {
            let mut state = self.state.lock().unwrap();
            let gate = state
                .inspect_gates
                .get_mut(&(uid, pid))
                .and_then(VecDeque::pop_front);
            let readiness = state
                .inspections
                .get_mut(&(uid, pid))
                .and_then(VecDeque::pop_front)
                .unwrap_or(PidReadiness::Gone);
            (gate, readiness)
        };
        Box::pin(async move {
            if let Some((entered_tx, release_rx)) = gate {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }
            Some(readiness)
        })
    }

    fn check_anchor(&self, _anchor: CacheAnchor) -> BoxFuture<'_, Option<bool>> {
        let (gate, valid) = {
            let mut state = self.state.lock().unwrap();
            (state.anchor_gates.pop_front(), state.anchor_valid)
        };
        Box::pin(async move {
            if let Some((entered_tx, release_rx)) = gate {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }
            Some(valid)
        })
    }

    fn group_members(&self, uid: u32, _group: String) -> BoxFuture<'_, Option<Arc<[String]>>> {
        let gate = self
            .state
            .lock()
            .unwrap()
            .group_gates
            .get_mut(&uid)
            .and_then(VecDeque::pop_front);
        Box::pin(async move {
            if let Some((entered_tx, release_rx)) = gate {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }
            self.state.lock().unwrap().group_members.get(&uid).cloned()
        })
    }

    fn mount(&self, process: Process, uid: u32) -> BoxFuture<'_, MountOutcome> {
        let gate = self
            .state
            .lock()
            .unwrap()
            .mount_gates
            .get_mut(&(uid, process.pid))
            .and_then(VecDeque::pop_front);
        Box::pin(async move {
            if let Some((entered_tx, release_rx)) = gate {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }
            let mut state = self.state.lock().unwrap();
            state.mounted_calls.push((uid, process));
            state
                .mount_outcomes
                .get_mut(&(uid, process.pid))
                .and_then(VecDeque::pop_front)
                .or(state.default_mount)
                .unwrap_or(MountOutcome::Mounted)
        })
    }

    fn unmount(&self, process: Process, uid: u32) -> BoxFuture<'_, UnmountOutcome> {
        let gate = self
            .state
            .lock()
            .unwrap()
            .unmount_gates
            .get_mut(&(uid, process.pid))
            .and_then(VecDeque::pop_front);
        Box::pin(async move {
            if let Some((entered_tx, release_rx)) = gate {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }
            let mut state = self.state.lock().unwrap();
            state.unmounted_calls.push((uid, process));
            state
                .unmount_outcomes
                .get_mut(&(uid, process.pid))
                .and_then(VecDeque::pop_front)
                .unwrap_or(UnmountOutcome::Absent)
        })
    }

    fn broadcast_package(&self, package: String) -> BoxFuture<'_, ()> {
        let gate = self.state.lock().unwrap().broadcast_gates.pop_front();
        Box::pin(async move {
            if let Some((entered_tx, release_rx)) = gate {
                let _ = entered_tx.send(());
                let _ = release_rx.await;
            }
            self.state.lock().unwrap().broadcast_calls.push(package);
        })
    }

    fn existing_wanted(&self, wanted: BTreeSet<u32>) -> BoxFuture<'_, Option<BTreeSet<u32>>> {
        let existing: BTreeSet<u32> = self
            .state
            .lock()
            .unwrap()
            .existing_wanted
            .intersection(&wanted)
            .copied()
            .collect();
        Box::pin(async move { Some(existing) })
    }

    fn clock_ticks(&self) -> Option<u64> {
        self.state.lock().unwrap().clock_ticks
    }
}

async fn wait_until_idle(mounts: &Mounts, uid: u32) {
    let mut rx = {
        let inner = mounts.coord.inner.lock().unwrap();
        inner.uids.get(&uid).map(UidState::subscribe)
    };
    loop {
        let idle = {
            let inner = mounts.coord.inner.lock().unwrap();
            inner.uids.get(&uid).is_none_or(|s| s.work == Work::Idle)
        };
        if idle {
            return;
        }
        let Some(rx) = rx.as_mut() else {
            return;
        };
        if rx.changed().await.is_err() {
            return;
        }
    }
}

async fn wait_broadcast_idle(mounts: &Mounts, uid: u32) {
    let mut rx = {
        let inner = mounts.coord.inner.lock().unwrap();
        inner.uids.get(&uid).map(UidState::subscribe)
    };
    loop {
        let idle = {
            let inner = mounts.coord.inner.lock().unwrap();
            inner
                .uids
                .get(&uid)
                .is_none_or(|s| s.broadcast_pending.is_none() && s.broadcast_running.is_none())
        };
        if idle {
            return;
        }
        let Some(rx) = rx.as_mut() else {
            return;
        };
        if rx.changed().await.is_err() {
            return;
        }
    }
}

async fn wait_ensure_seq(mounts: &Mounts, uid: u32, min_seq: u64) {
    loop {
        if mounts
            .coord
            .inner
            .lock()
            .unwrap()
            .uids
            .get(&uid)
            .is_some_and(|s| s.ensure_seq >= min_seq)
        {
            return;
        }
        tokio::task::yield_now().await;
    }
}

async fn wait_shutting_down(mounts: &Mounts) {
    let mut rx = mounts.coord.shutdown_tx.subscribe();
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            return;
        }
    }
}

fn new_test_mounts(ops: Arc<FakeOps>, started: Arc<Mutex<Vec<String>>>) -> Mounts {
    Mounts::with_ops(
        ops,
        Arc::new(move |pkg| started.lock().unwrap().push(pkg.to_owned())),
    )
}

#[tokio::test(start_paused = true)]
async fn an_app_not_given_is_never_mounted_in() {
    let ops = FakeOps::new();
    ops.set_ready(10001, vec![(proc_id(10, 1), ns_id(10))], None);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(10002, "com.other".to_owned())])));

    assert_eq!(mounts.ensure(10001).await, Trusting::No);
    mounts.notify_started(10001, Some(10));
    wait_until_idle(&mounts, 10001).await;
    assert!(ops.state.lock().unwrap().mounted_calls.is_empty());
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_uid_that_loses_its_unique_owner_can_no_longer_receive_mounts() {
    let ops = FakeOps::new();
    ops.set_ready(10001, vec![(proc_id(10, 1), ns_id(10))], None);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(10001, "com.shared".to_owned())])));
    assert!(mounts.retain_apps(|_, _| false));
    assert_eq!(mounts.ensure(10001).await, Trusting::No);
    mounts.notify_started(10001, Some(10));
    wait_until_idle(&mounts, 10001).await;
    assert!(ops.state.lock().unwrap().mounted_calls.is_empty());
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn early_start_mount_grants_pin_retry_and_is_trusted_from_the_first_connection() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    assert_eq!(*started.lock().unwrap(), vec!["com.app"]);
    mounts.observe_connection(uid);
    assert_eq!(mounts.ensure(uid).await, Trusting::Yes);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn discovery_snapshot_taken_before_new_process_cannot_satisfy_new_connection() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p = proc_id(10, 1);
    let q = proc_id(20, 2);
    ops.set_ready(uid, vec![(p, ns_id(10))], Some(fake_anchor("cg/1")));
    let mounts = Arc::new(new_test_mounts(
        ops.clone(),
        Arc::new(Mutex::new(Vec::new())),
    ));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    // First mount P so P is known.
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    // Start a discovery pass that only saw [P], paused at discover gate.
    let (d_entered, d_release) = ops.gate_discover(uid);
    ops.push_discovery(
        uid,
        Discovery {
            ready: vec![(p, ns_id(10))],
            complete: true,
            stable: true,
            cache_anchor: None,
            ..Discovery::default()
        },
    );
    mounts.on_watcher_overflow().await;
    // Queue a manual full scan by invalidating groups + calling ensure for an earlier conn.
    mounts.invalidate_groups();
    let m1 = mounts.clone();
    let c1 = tokio::spawn(async move { m1.ensure(uid).await });
    d_entered.await.unwrap();

    // New process Q starts and connects AFTER discovery already snapshotted [P].
    ops.set_ready(
        uid,
        vec![(p, ns_id(10)), (q, ns_id(20))],
        Some(fake_anchor("cg/1")),
    );
    let (q_mount_entered, q_mount_release) = ops.gate_mount(uid, 20);
    mounts.observe_connection(uid);
    let m2 = mounts.clone();
    let c2 = tokio::spawn(async move { m2.ensure(uid).await });
    wait_ensure_seq(&mounts, uid, 2).await;

    // Release the stale [P]-only discovery:
    // - c1 (covered by that discovery) MUST succeed without being starved by c2's dirty bit.
    // - c2 MUST NOT accept it and must wait for Q's follow-up scan & mount.
    d_release.send(()).unwrap();
    assert_eq!(c1.await.unwrap(), Trusting::Yes);
    q_mount_entered.await.unwrap();
    assert!(!c2.is_finished());

    q_mount_release.send(()).unwrap();
    // Q's mount was late (connection arrived before mount), so c2 gets No (settling).
    assert_eq!(c2.await.unwrap(), Trusting::No);
    assert!(ops.state.lock().unwrap().mounted_calls.contains(&(uid, q)));
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_to_off_to_a_never_lets_stale_unmount_leave_verified_true() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p = proc_id(10, 1);
    ops.set_ready(uid, vec![(p, ns_id(10))], Some(fake_anchor("cg/1")));
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    // Revoke -> first unmount fails, second succeeds. Re-grant before unmount completes.
    ops.push_unmount_outcome(uid, 10, UnmountOutcome::StillMounted);
    ops.push_unmount_outcome(uid, 10, UnmountOutcome::Absent);
    mounts.set_apps(Arc::new(BTreeMap::new()));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    // While unmount_pending is still present, ensure MUST return No and NOT mount under new grant.
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert_eq!(ops.state.lock().unwrap().mounted_calls.len(), 1);

    // Advance past 500ms unmount retry: unmount succeeds, then new grant mounts cleanly.
    tokio::time::advance(Duration::from_millis(600)).await;
    wait_until_idle(&mounts, uid).await;
    wait_broadcast_idle(&mounts, uid).await;
    assert_eq!(ops.state.lock().unwrap().unmounted_calls.len(), 2);
    assert_eq!(ops.state.lock().unwrap().mounted_calls.len(), 2);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn twelve_processes_with_first_three_failing_unmount_still_unmount_remaining_nine() {
    let ops = FakeOps::new();
    let uid = 10001;
    let procs: Vec<(Process, Namespace)> = (1..=12)
        .map(|i| (proc_id(i, i as u64), ns_id(i as u64)))
        .collect();
    ops.set_ready(uid, procs.clone(), None);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;
    assert_eq!(ops.state.lock().unwrap().mounted_calls.len(), 12);

    // First 3 processes persistently fail unmount; remaining 9 succeed.
    for pid in 1..=3 {
        for _ in 0..5 {
            ops.push_unmount_outcome(uid, pid, UnmountOutcome::StillMounted);
        }
    }
    mounts.set_apps(Arc::new(BTreeMap::new()));
    let remaining = mounts.release().await;
    assert_eq!(remaining, 3);

    let unmounted: BTreeSet<i32> = ops
        .state
        .lock()
        .unwrap()
        .unmounted_calls
        .iter()
        .map(|(_, p)| p.pid)
        .collect();
    // Every single one of the 12 processes was attempted, and 4..=12 were cleared.
    assert_eq!(unmounted, (1..=12).collect());
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn revoking_mid_pid_hints_stops_spawning_further_mount_helpers() {
    let ops = FakeOps::new();
    let uid = 10001;
    for pid in [10, 11, 12] {
        ops.push_inspection(
            uid,
            pid,
            PidReadiness::Ready {
                process: proc_id(pid, pid as u64),
                namespace: ns_id(pid as u64),
            },
        );
    }
    let (entered_rx, release_tx) = ops.gate_inspect(uid, 10);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, Some(10));
    mounts.notify_started(uid, Some(11));
    mounts.notify_started(uid, Some(12));
    entered_rx.await.unwrap();

    // Revoke while inspecting pid 10 -> zero mount helpers may run for 10, 11, or 12.
    mounts.retain_apps(|_, _| false);
    release_tx.send(()).unwrap();
    wait_until_idle(&mounts, uid).await;
    assert!(ops.state.lock().unwrap().mounted_calls.is_empty());
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn waiting_ensure_across_grant_replacement_returns_no_without_polluting_traffic() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p_old = proc_id(10, 1);
    ops.set_ready(uid, vec![(p_old, ns_id(10))], None);
    let (entered_rx, release_tx) = ops.gate_mount(uid, 10);
    let mounts = Arc::new(new_test_mounts(
        ops.clone(),
        Arc::new(Mutex::new(Vec::new())),
    ));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.old".to_owned())])));

    mounts.observe_connection(uid);
    let m1 = mounts.clone();
    let old_conn = tokio::spawn(async move { m1.ensure(uid).await });
    entered_rx.await.unwrap();

    // Replace grant on same UID while old connection is waiting.
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.new".to_owned())])));
    assert_eq!(old_conn.await.unwrap(), Trusting::No);

    release_tx.send(()).unwrap();
    wait_until_idle(&mounts, uid).await;
    let traffic = mounts.coord.inner.lock().unwrap().uids[&uid].traffic;
    assert_eq!(traffic.observed, 0);
    assert_eq!(traffic.verified, 0);
    mounts.shutdown().await;
}

/// An app whose mounts are made and proven by an anchor.
async fn mounted_with_anchor(uid: u32) -> (Arc<FakeOps>, Arc<Mounts>) {
    let ops = FakeOps::new();
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    let mounts = Arc::new(new_test_mounts(ops.clone(), Arc::default()));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;
    (ops, mounts)
}

#[tokio::test(start_paused = true)]
async fn watcher_health_change_during_anchor_check_prevents_stale_fast_path_acceptance() {
    let uid = 10001;
    let (ops, mounts) = mounted_with_anchor(uid).await;

    // Gate fast-path anchor check; degrade watcher while it is in flight.
    let (a_entered, a_release) = ops.gate_anchor();
    let before_discovers = ops.discover_calls.load(Ordering::Relaxed);
    let m1 = mounts.clone();
    let task = tokio::spawn(async move { m1.ensure(uid).await });
    a_entered.await.unwrap();

    mounts.set_watcher_healthy(false);
    a_release.send(()).unwrap();
    assert_eq!(task.await.unwrap(), Trusting::Yes);
    // Must have fallen through to a real discovery instead of trusting stale anchor.
    assert!(ops.discover_calls.load(Ordering::Relaxed) > before_discovers);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn an_anchor_check_that_runs_out_of_time_leaves_the_proof_to_the_next_connection() {
    let uid = 10001;
    let (ops, mounts) = mounted_with_anchor(uid).await;

    // Neither the check nor the scan asked for after it ends.
    let _check = ops.gate_anchor();
    let _scan = ops.gate_discover(uid);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert_eq!(mounts.ensure(uid).await, Trusting::Yes);
}

#[tokio::test(start_paused = true)]
async fn connection_during_settling_followed_by_uid_gone_recovers_early_start() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    // Session 1: late mount via connection, plus another connection during SETTLE_TIME.
    mounts.observe_connection(uid);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    mounts.observe_connection(uid);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert!(started.lock().unwrap().is_empty());

    // App exits -> UidGone triggers empty check -> settles prior session traffic.
    ops.set_ready(uid, vec![], None);
    mounts.on_uid_gone(uid);
    wait_until_idle(&mounts, uid).await;

    // Session 2: cold start -> must be recognized as early and grant pin retry!
    ops.set_ready(
        uid,
        vec![(proc_id(20, 2), ns_id(20))],
        Some(fake_anchor("cg/1")),
    );
    mounts.notify_started(uid, Some(20));
    ops.push_inspection(
        uid,
        20,
        PidReadiness::Ready {
            process: proc_id(20, 2),
            namespace: ns_id(20),
        },
    );
    wait_until_idle(&mounts, uid).await;
    assert_eq!(*started.lock().unwrap(), vec!["com.app"]);
    // The late mount was of a process that is gone.
    tokio::time::advance(SETTLE_TIME).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::Yes);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_late_mount_is_over_once_its_process_is_found_gone() {
    let ops = FakeOps::new();
    let uid = 10001;
    let anchor = || Some(fake_anchor("cg/1"));
    ops.set_ready(uid, vec![(proc_id(10, 1), ns_id(10))], anchor());
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    mounts.observe_connection(uid);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);

    ops.set_ready(uid, vec![], None);
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    let (process, namespace) = (proc_id(20, 2), ns_id(20));
    ops.set_ready(uid, vec![(process, namespace)], anchor());
    ops.push_inspection(uid, 20, PidReadiness::Ready { process, namespace });
    mounts.notify_started(uid, Some(20));
    wait_until_idle(&mounts, uid).await;
    tokio::time::advance(SETTLE_TIME).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::Yes);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn pid_hint_for_new_process_does_not_mark_preexisting_unmounted_process_early() {
    let ops = FakeOps::new();
    let uid = 10001;
    let old_p = proc_id(10, 1);
    ops.push_inspection(uid, 20, PidReadiness::Gone);
    ops.set_ready(uid, vec![(old_p, ns_id(10))], Some(fake_anchor("cg/1")));
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    // PID hint is for pid 20 (which exited); discovery finds preexisting pid 10.
    mounts.notify_started(uid, Some(20));
    wait_until_idle(&mounts, uid).await;
    wait_broadcast_idle(&mounts, uid).await;

    // Preexisting pid 10 must be treated as late (settling, no pin retry).
    assert!(started.lock().unwrap().is_empty());
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn re_grant_during_running_broadcast_still_sends_new_generation_broadcast() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(uid, vec![(proc_id(10, 1), ns_id(10))], None);
    let (b1_entered, b1_release) = ops.gate_broadcast();
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.v1".to_owned())])));

    mounts.notify_started(uid, None);
    b1_entered.await.unwrap();

    // Revoke and re-grant while v1's broadcast is still running.
    mounts.set_apps(Arc::new(BTreeMap::new()));
    mounts.release().await;
    ops.set_ready(uid, vec![(proc_id(20, 2), ns_id(20))], None);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.v2".to_owned())])));
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    b1_release.send(()).unwrap();
    wait_broadcast_idle(&mounts, uid).await;
    assert_eq!(
        ops.state.lock().unwrap().broadcast_calls,
        vec!["com.v1", "com.v2"]
    );
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn saturated_broadcaster_past_two_seconds_never_decrypts_late_mount_early() {
    let ops = FakeOps::new();
    for (uid, pid) in [(10001, 10), (10002, 20), (10003, 30)] {
        ops.set_ready(
            uid,
            vec![(proc_id(pid, pid as u64), ns_id(pid as u64))],
            Some(fake_anchor("cg")),
        );
    }
    let (b1_entered, b1_release) = ops.gate_broadcast();
    let (b2_entered, b2_release) = ops.gate_broadcast();
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([
        (10001, "com.a".to_owned()),
        (10002, "com.b".to_owned()),
        (10003, "com.c".to_owned()),
    ])));

    // Saturate both broadcast workers with 10001 and 10002.
    mounts.notify_started(10001, None);
    mounts.notify_started(10002, None);
    b1_entered.await.unwrap();
    b2_entered.await.unwrap();

    // 10003 does a late mount; its broadcast is queued behind the 2 busy workers.
    mounts.observe_connection(10003);
    assert_eq!(mounts.ensure(10003).await, Trusting::No);
    wait_until_idle(&mounts, 10003).await;

    // Even after 3 seconds (> old 2s limit), 10003 still has not received its broadcast -> No.
    tokio::time::advance(Duration::from_secs(3)).await;
    assert_eq!(mounts.ensure(10003).await, Trusting::No);

    // Release busy workers -> 10003 broadcast completes -> full SETTLE_TIME applies -> then Newly.
    b1_release.send(()).unwrap();
    b2_release.send(()).unwrap();
    wait_broadcast_idle(&mounts, 10003).await;
    assert_eq!(mounts.ensure(10003).await, Trusting::No);

    tokio::time::advance(SETTLE_TIME + Duration::from_millis(10)).await;
    assert_eq!(mounts.ensure(10003).await, Trusting::Newly);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn connection_observed_during_in_flight_mount_triggers_settling_and_skips_pin_retry() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    let (entered_rx, release_tx) = ops.gate_mount(uid, 10);
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = Arc::new(new_test_mounts(ops.clone(), started.clone()));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    entered_rx.await.unwrap();

    mounts.observe_connection(uid);
    let m2 = mounts.clone();
    let ensure_task = tokio::spawn(async move { m2.ensure(uid).await });
    wait_ensure_seq(&mounts, uid, 1).await;

    release_tx.send(()).unwrap();
    assert_eq!(ensure_task.await.unwrap(), Trusting::No);
    assert!(started.lock().unwrap().is_empty());

    wait_broadcast_idle(&mounts, uid).await;
    tokio::time::advance(SETTLE_TIME + Duration::from_millis(50)).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::Newly);
    tokio::time::advance(NEW_TIME).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::Yes);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn connection_timeout_does_not_cancel_mount_and_still_marks_it_late() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    let (entered_rx, release_tx) = ops.gate_mount(uid, 10);
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = Arc::new(new_test_mounts(ops.clone(), started.clone()));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.observe_connection(uid);
    let m2 = mounts.clone();
    let ensure_task = tokio::spawn(async move { m2.ensure(uid).await });
    entered_rx.await.unwrap();

    tokio::time::advance(ENSURE_WAIT + Duration::from_millis(10)).await;
    assert_eq!(ensure_task.await.unwrap(), Trusting::No);

    release_tx.send(()).unwrap();
    wait_until_idle(&mounts, uid).await;
    wait_broadcast_idle(&mounts, uid).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert!(started.lock().unwrap().is_empty());

    tokio::time::advance(SETTLE_TIME + Duration::from_millis(50)).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::Newly);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn ordinary_had_does_not_grant_pin_retry_or_new_time_but_indeterminate_recovery_does() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    ops.push_mount_outcome(uid, 10, MountOutcome::Had);
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;
    assert!(started.lock().unwrap().is_empty());
    assert_eq!(mounts.ensure(uid).await, Trusting::Yes);

    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10)), (proc_id(20, 2), ns_id(20))],
        Some(fake_anchor("cg/1")),
    );
    ops.push_mount_outcome(uid, 20, MountOutcome::Indeterminate);
    ops.push_mount_outcome(uid, 20, MountOutcome::Had);
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::No);

    tokio::time::advance(Duration::from_millis(250)).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert!(started.lock().unwrap().is_empty());

    wait_broadcast_idle(&mounts, uid).await;
    tokio::time::advance(SETTLE_TIME + Duration::from_millis(50)).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::Newly);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn many_concurrent_connections_share_one_mount_per_process() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    let (entered_rx, release_tx) = ops.gate_mount(uid, 10);
    let mounts = Arc::new(new_test_mounts(
        ops.clone(),
        Arc::new(Mutex::new(Vec::new())),
    ));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    let mut tasks = Vec::new();
    for _ in 0..50 {
        mounts.observe_connection(uid);
        let m = mounts.clone();
        tasks.push(tokio::spawn(async move { m.ensure(uid).await }));
    }
    entered_rx.await.unwrap();
    release_tx.send(()).unwrap();
    for task in tasks {
        assert_eq!(task.await.unwrap(), Trusting::No);
    }
    assert_eq!(ops.state.lock().unwrap().mounted_calls.len(), 1);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn pending_pid_hint_retries_without_spawning_helper_until_ready() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p = proc_id(50, 99);
    let ns = ns_id(50);
    ops.push_inspection(uid, 50, PidReadiness::Pending);
    ops.push_inspection(uid, 50, PidReadiness::Pending);
    ops.push_inspection(
        uid,
        50,
        PidReadiness::Ready {
            process: p,
            namespace: ns,
        },
    );
    ops.set_ready(uid, vec![(p, ns)], Some(fake_anchor("cg/1")));
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, Some(50));
    tokio::time::advance(Duration::from_millis(10)).await;
    wait_until_idle(&mounts, uid).await;

    assert_eq!(ops.state.lock().unwrap().mounted_calls, vec![(uid, p)]);
    assert_eq!(*started.lock().unwrap(), vec!["com.app"]);
    assert_eq!(mounts.ensure(uid).await, Trusting::Yes);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn transient_failure_recovers_after_cooldown_and_does_not_block_new_process() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p1 = proc_id(10, 1);
    let p2 = proc_id(20, 2);
    ops.set_ready(uid, vec![(p1, ns_id(10))], Some(fake_anchor("cg/1")));
    ops.push_mount_outcome(uid, 10, MountOutcome::Failed);
    ops.push_mount_outcome(uid, 10, MountOutcome::Mounted);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert_eq!(ops.state.lock().unwrap().mounted_calls.len(), 1);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert_eq!(ops.state.lock().unwrap().mounted_calls.len(), 1);

    ops.set_ready(
        uid,
        vec![(p1, ns_id(10)), (p2, ns_id(20))],
        Some(fake_anchor("cg/1")),
    );
    ops.push_mount_outcome(uid, 20, MountOutcome::Mounted);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert_eq!(ops.state.lock().unwrap().mounted_calls.len(), 2);

    wait_broadcast_idle(&mounts, uid).await;
    tokio::time::advance(SETTLE_TIME + Duration::from_millis(50)).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert_eq!(ops.state.lock().unwrap().mounted_calls.len(), 3);

    wait_broadcast_idle(&mounts, uid).await;
    tokio::time::advance(SETTLE_TIME + Duration::from_millis(50)).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::Newly);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn broadcast_coalesces_dirty_mounts() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    let (b_entered, b_release) = ops.gate_broadcast();
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.first".to_owned())])));

    mounts.notify_started(uid, None);
    b_entered.await.unwrap();

    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10)), (proc_id(11, 2), ns_id(11))],
        Some(fake_anchor("cg/1")),
    );
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    b_release.send(()).unwrap();
    wait_broadcast_idle(&mounts, uid).await;
    assert_eq!(
        ops.state.lock().unwrap().broadcast_calls,
        vec!["com.first", "com.first"]
    );
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn revocation_cancels_queued_broadcast() {
    let ops = FakeOps::new();
    for (uid, pid) in [(10001, 10), (10002, 20), (10003, 30)] {
        ops.set_ready(
            uid,
            vec![(proc_id(pid, pid as u64), ns_id(pid as u64))],
            None,
        );
    }
    let (b1_entered, b1_release) = ops.gate_broadcast();
    let (b2_entered, b2_release) = ops.gate_broadcast();
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([
        (10001, "com.a".to_owned()),
        (10002, "com.b".to_owned()),
        (10003, "com.c".to_owned()),
    ])));

    mounts.notify_started(10001, None);
    mounts.notify_started(10003, None);
    b1_entered.await.unwrap();
    b2_entered.await.unwrap();

    mounts.notify_started(10002, None);
    wait_until_idle(&mounts, 10002).await;
    mounts.retain_apps(|uid, _| uid != 10002);

    b1_release.send(()).unwrap();
    b2_release.send(()).unwrap();
    wait_broadcast_idle(&mounts, 10001).await;
    wait_broadcast_idle(&mounts, 10003).await;
    wait_broadcast_idle(&mounts, 10002).await;
    assert!(
        !ops.state
            .lock()
            .unwrap()
            .broadcast_calls
            .iter()
            .any(|p| p == "com.b")
    );
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn four_busy_workers_serve_other_uids_fairly_once_slot_frees() {
    let ops = FakeOps::new();
    let mut apps = BTreeMap::new();
    let mut releases = Vec::new();
    for i in 1..=5 {
        let uid = 10000 + i;
        let pid = i as i32 * 10;
        ops.set_ready(
            uid,
            vec![(proc_id(pid, i as u64), ns_id(i as u64))],
            Some(fake_anchor("cg")),
        );
        apps.insert(uid, format!("com.app{i}"));
    }
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(apps));

    // Occupy all 4 worker slots with uids 10001..=10004.
    let mut entered = Vec::new();
    for i in 1..=4 {
        let (e, r) = ops.gate_mount(10000 + i, i as i32 * 10);
        entered.push(e);
        releases.push(r);
        mounts.notify_started(10000 + i, None);
    }
    for e in entered {
        e.await.unwrap();
    }

    // Queue uid 10005 behind the 4 busy workers, then free just slot 1.
    mounts.notify_started(10005, None);
    releases.remove(0).send(()).unwrap();
    wait_until_idle(&mounts, 10005).await;
    assert_eq!(mounts.ensure(10005).await, Trusting::Yes);

    for r in releases {
        r.send(()).unwrap();
    }
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn watcher_overflow_invalidates_positive_cache_and_rechecks_present_uids() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    ops.state.lock().unwrap().existing_wanted.insert(uid);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;
    let before = ops.discover_calls.load(Ordering::Relaxed);
    assert_eq!(mounts.ensure(uid).await, Trusting::Yes);
    assert_eq!(ops.discover_calls.load(Ordering::Relaxed), before);

    mounts.on_watcher_overflow().await;
    wait_until_idle(&mounts, uid).await;
    assert!(ops.discover_calls.load(Ordering::Relaxed) > before);
    mounts.shutdown().await;
}

#[test]
fn invalidating_group_members_also_invalidates_mount_validation() {
    let ops = FakeOps::new();
    let mounts = new_test_mounts(ops, Arc::new(Mutex::new(Vec::new())));
    let uid = 10_000;
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "@example".to_owned())])));
    {
        let mut inner = mounts.coord.inner.lock().unwrap();
        inner.group_members.insert(
            uid,
            (
                "@example".to_owned(),
                Arc::from(["com.example.app".to_owned()]),
            ),
        );
        let group_gen = inner.group_generation;
        let epoch = inner.watcher_epoch;
        let state = inner.uids.get_mut(&uid).unwrap();
        state.verified = Some(super::state::Verified {
            proof_id: 1,
            generation: state.grant.as_ref().unwrap().generation,
            revision: state.revision,
            group_generation: group_gen,
            watcher_epoch: epoch,
            covered_ensure_seq: 0,
            covered_observation: 0,
            anchor: Some(fake_anchor("cg/1")),
        });
    }
    let before_gen = mounts.coord.inner.lock().unwrap().group_generation;
    mounts.invalidate_groups();
    let inner = mounts.coord.inner.lock().unwrap();
    assert!(inner.group_members.is_empty());
    assert_eq!(inner.group_generation, before_gen.wrapping_add(1));
    assert!(inner.uids[&uid].verified.is_none());
}

#[tokio::test(start_paused = true)]
async fn shutdown_waits_for_running_helper_and_rejects_subsequent_work() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(uid, vec![(proc_id(10, 1), ns_id(10))], None);
    let (entered_rx, release_tx) = ops.gate_mount(uid, 10);
    let mounts = Arc::new(new_test_mounts(
        ops.clone(),
        Arc::new(Mutex::new(Vec::new())),
    ));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    entered_rx.await.unwrap();

    let m2 = mounts.clone();
    let shutdown_task = tokio::spawn(async move { m2.shutdown().await });
    wait_shutting_down(&mounts).await;
    assert!(!shutdown_task.is_finished());

    release_tx.send(()).unwrap();
    shutdown_task.await.unwrap();
    assert_eq!(ops.state.lock().unwrap().mounted_calls.len(), 1);

    // Work submitted after shutdown is ignored and does not respawn workers.
    mounts.notify_started(uid, None);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert!(mounts.workers.lock().unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn shutdown_timeout_with_only_broadcaster_blocked_does_not_panic() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(uid, vec![(proc_id(10, 1), ns_id(10))], None);
    let (b_entered, _b_never_released) = ops.gate_broadcast();
    let mounts = new_test_mounts(ops, Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;
    b_entered.await.unwrap();

    // Scheduler finishes immediately; broadcaster stays blocked past SHUTDOWN_TIMEOUT.
    // Must abort cleanly without polling a completed JoinHandle.
    mounts.shutdown().await;
    assert!(mounts.workers.lock().unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn release_waits_for_in_flight_mount_of_revoked_app_and_unmounts_it() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p = proc_id(10, 1);
    ops.set_ready(uid, vec![(p, ns_id(10))], None);
    let (entered_rx, release_tx) = ops.gate_mount(uid, 10);
    let mounts = Arc::new(new_test_mounts(
        ops.clone(),
        Arc::new(Mutex::new(Vec::new())),
    ));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    entered_rx.await.unwrap();

    // Revoke while mount helper is still running; unmount_pending is still empty.
    mounts.set_apps(Arc::new(BTreeMap::new()));
    let m2 = mounts.clone();
    let rel_task = tokio::spawn(async move { m2.release().await });
    while mounts
        .coord
        .inner
        .lock()
        .unwrap()
        .uids
        .get(&uid)
        .is_some_and(|s| s.waiter_count() == 0)
    {
        tokio::task::yield_now().await;
    }
    assert!(!rel_task.is_finished());

    release_tx.send(()).unwrap();
    assert_eq!(rel_task.await.unwrap(), 0);
    assert_eq!(ops.state.lock().unwrap().unmounted_calls, vec![(uid, p)]);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn exhausted_unmount_retries_recover_when_old_process_exits_and_app_re_granted() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p_old = proc_id(10, 1);
    let p_new = proc_id(20, 2);
    ops.set_ready(uid, vec![(p_old, ns_id(10))], None);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    // 3 unmount failures exhaust automatic retries.
    for _ in 0..3 {
        ops.push_unmount_outcome(uid, 10, UnmountOutcome::StillMounted);
    }
    mounts.set_apps(Arc::new(BTreeMap::new()));
    assert_eq!(mounts.release().await, 1);

    // Old process exits (next unmount returns Gone) and app is re-selected with p_new.
    ops.push_unmount_outcome(uid, 10, UnmountOutcome::Gone);
    ops.set_ready(uid, vec![(p_new, ns_id(20))], Some(fake_anchor("cg/1")));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    wait_until_idle(&mounts, uid).await;
    wait_broadcast_idle(&mounts, uid).await;
    tokio::time::advance(SETTLE_TIME + Duration::from_millis(50)).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::Newly);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn rapid_uid_gone_and_started_in_same_batch_recovers_early_start() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    // Session 1: late mount + extra connection during settle -> observed > verified.
    mounts.observe_connection(uid);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    mounts.observe_connection(uid);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);

    // Rapid restart: UidGone followed immediately by Started(None) with NO empty scan in between.
    ops.set_ready(
        uid,
        vec![(proc_id(20, 2), ns_id(20))],
        Some(fake_anchor("cg/1")),
    );
    mounts.on_uid_gone(uid);
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;
    assert_eq!(*started.lock().unwrap(), vec!["com.app"]);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn expired_cold_start_does_not_mark_later_existing_scan_early() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(uid, vec![(proc_id(10, 1), ns_id(10))], None);
    let (d_entered, d_release) = ops.gate_discover(uid);
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    // Start event begins discovery, then start_deadline expires before mount runs.
    mounts.notify_started(uid, None);
    d_entered.await.unwrap();
    tokio::time::advance(Duration::from_secs(3)).await;
    d_release.send(()).unwrap();
    wait_until_idle(&mounts, uid).await;
    assert!(started.lock().unwrap().is_empty());
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn existing_notification_retries_pending_process_as_late() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p = proc_id(30, 3);
    ops.push_discovery(
        uid,
        Discovery {
            pending: vec![30],
            complete: true,
            stable: true,
            ..Discovery::default()
        },
    );
    ops.set_ready(uid, vec![(p, ns_id(30))], Some(fake_anchor("cg/1")));
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_existing(uid);
    tokio::time::advance(Duration::from_millis(10)).await;
    wait_until_idle(&mounts, uid).await;
    assert_eq!(ops.state.lock().unwrap().mounted_calls, vec![(uid, p)]);
    assert!(started.lock().unwrap().is_empty());
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn group_generation_change_reschedules_in_flight_start() {
    let ops = FakeOps::new();
    let uid1 = 10001;
    let uid2 = 10002;
    let p1 = proc_id(10, 1);
    ops.set_ready(uid1, vec![(p1, ns_id(10))], Some(fake_anchor("cg/1")));
    let (d_entered, d_release) = ops.gate_discover(uid1);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid1, "com.a".to_owned())])));

    mounts.notify_started(uid1, None);
    d_entered.await.unwrap();
    // Unrelated app added -> bumps group_generation while uid1's start is in flight.
    mounts.set_apps(Arc::new(BTreeMap::from([
        (uid1, "com.a".to_owned()),
        (uid2, "com.b".to_owned()),
    ])));
    d_release.send(()).unwrap();
    wait_until_idle(&mounts, uid1).await;
    assert_eq!(ops.state.lock().unwrap().mounted_calls, vec![(uid1, p1)]);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn group_invalidation_mid_broadcast_re_resolves_shared_uid_members() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.state
        .lock()
        .unwrap()
        .group_members
        .insert(uid, Arc::from(["com.m1".to_owned(), "com.m2".to_owned()]));
    ops.set_ready(uid, vec![(proc_id(10, 1), ns_id(10))], None);
    let (b1_entered, b1_release) = ops.gate_broadcast();
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "@group".to_owned())])));

    mounts.notify_started(uid, None);
    b1_entered.await.unwrap();

    // Membership changes while broadcasting com.m1 -> com.m2 must be skipped and
    // a fresh broadcast sent for the new member list [com.m1, com.m3].
    ops.state
        .lock()
        .unwrap()
        .group_members
        .insert(uid, Arc::from(["com.m1".to_owned(), "com.m3".to_owned()]));
    mounts.invalidate_groups();
    b1_release.send(()).unwrap();
    wait_broadcast_idle(&mounts, uid).await;

    let sent = ops.state.lock().unwrap().broadcast_calls.clone();
    assert!(!sent.iter().any(|p| p == "com.m2"));
    assert!(sent.iter().any(|p| p == "com.m3"));
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_while_idle_never_misses_wakeup() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(uid, vec![], None);
    let mounts = new_test_mounts(ops, Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    // Run one turn to completion so both workers are demonstrably parked idle.
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;
    let remaining = tokio::time::timeout(Duration::from_millis(100), mounts.shutdown())
        .await
        .expect("idle shutdown must not hang");
    assert_eq!(remaining, 0);
}

#[tokio::test(start_paused = true)]
async fn shutdown_drains_stale_in_flight_mount_and_unmounts_within_budget() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p = proc_id(10, 1);
    ops.set_ready(uid, vec![(p, ns_id(10))], None);
    let (m_entered, m_release) = ops.gate_mount(uid, 10);
    let mounts = Arc::new(new_test_mounts(
        ops.clone(),
        Arc::new(Mutex::new(Vec::new())),
    ));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    m_entered.await.unwrap();
    // Revoke while the mount helper is still running, then begin shutdown.
    mounts.set_apps(Arc::new(BTreeMap::new()));
    let m2 = mounts.clone();
    let shutdown_task = tokio::spawn(async move { m2.shutdown().await });
    wait_shutting_down(&mounts).await;

    m_release.send(()).unwrap();
    assert_eq!(shutdown_task.await.unwrap(), 0);
    assert_eq!(ops.state.lock().unwrap().unmounted_calls, vec![(uid, p)]);
}

#[tokio::test(start_paused = true)]
async fn delayed_uid_gone_after_new_session_connection_keeps_new_session_late() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_clock_ticks(Some(100));
    ops.set_ready(
        uid,
        vec![(proc_id(10, 50), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    // Session 1 mounts and settles.
    mounts.observe_connection(uid);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);

    // New process Q starts at tick 200 and sends a connection at tick 205 BEFORE
    // the delayed `UidGone` for the old session arrives.
    ops.set_ready(
        uid,
        vec![(proc_id(20, 200), ns_id(20))],
        Some(fake_anchor("cg/2")),
    );
    ops.set_clock_ticks(Some(205));
    mounts.observe_connection(uid);
    mounts.on_uid_gone(uid);
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    // Q's connection must NOT be swallowed by the delayed UidGone -> stays late.
    assert!(started.lock().unwrap().is_empty());
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn new_pid_start_event_does_not_resurrect_expired_early_pid() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p_old = proc_id(10, 100);
    let p_new = proc_id(20, 200);
    ops.push_inspection(
        uid,
        10,
        PidReadiness::Ready {
            process: p_old,
            namespace: ns_id(10),
        },
    );
    ops.push_mount_outcome(uid, 10, MountOutcome::Failed);
    ops.set_ready(uid, vec![(p_old, ns_id(10))], None);
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    // First PID fails to mount; advance past START_BUDGET + failure cooldown.
    mounts.notify_started(uid, Some(10));
    wait_until_idle(&mounts, uid).await;
    assert!(started.lock().unwrap().is_empty());

    tokio::time::advance(START_BUDGET + Duration::from_secs(1)).await;
    // A second PID starts later, but only p_old is discovered and retried now.
    ops.push_inspection(uid, 20, PidReadiness::Gone);
    ops.set_ready(uid, vec![(p_old, ns_id(10)), (p_new, ns_id(20))], None);
    ops.push_mount_outcome(uid, 10, MountOutcome::Mounted);
    ops.push_mount_outcome(uid, 20, MountOutcome::Gone);
    mounts.notify_started(uid, Some(20));
    wait_until_idle(&mounts, uid).await;

    // p_old's original early window expired and must not be resurrected by pid 20.
    assert!(started.lock().unwrap().is_empty());
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn start_event_during_final_unmount_attempt_grants_bounded_recheck() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p_old = proc_id(10, 1);
    let p_new = proc_id(20, 2);
    ops.set_ready(uid, vec![(p_old, ns_id(10))], None);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    // First two unmount attempts fail; gate the third (final) attempt.
    ops.push_unmount_outcome(uid, 10, UnmountOutcome::StillMounted);
    ops.push_unmount_outcome(uid, 10, UnmountOutcome::StillMounted);
    ops.push_unmount_outcome(uid, 10, UnmountOutcome::StillMounted);
    ops.push_unmount_outcome(uid, 10, UnmountOutcome::Gone);
    let (_g1_e, g1_r) = ops.gate_unmount(uid, 10);
    let (_g2_e, g2_r) = ops.gate_unmount(uid, 10);
    let (g3_entered, g3_release) = ops.gate_unmount(uid, 10);
    let _ = g1_r.send(());
    let _ = g2_r.send(());

    mounts.set_apps(Arc::new(BTreeMap::new()));
    g3_entered.await.unwrap();
    // Re-grant and emit a start event WHILE attempt #3 is still in flight.
    ops.set_ready(uid, vec![(p_new, ns_id(20))], Some(fake_anchor("cg/1")));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    mounts.notify_started(uid, None);

    // Attempt #3 fails, but the concurrent liveness event grants one recheck -> Gone.
    g3_release.send(()).unwrap();
    wait_until_idle(&mounts, uid).await;
    assert_eq!(
        ops.state.lock().unwrap().mounted_calls.last(),
        Some(&(uid, p_new))
    );
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_blocks_cached_fast_path_without_invalidating_start_event() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(
        uid,
        vec![(proc_id(10, 1), ns_id(10))],
        Some(fake_anchor("cg/1")),
    );
    let mounts = new_test_mounts(ops, Arc::new(Mutex::new(Vec::new())));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;
    assert_eq!(mounts.ensure(uid).await, Trusting::Yes);

    // Shutdown directly while cached anchor proof is valid (no notify_started).
    assert_eq!(mounts.shutdown().await, 0);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
}

#[tokio::test(start_paused = true)]
async fn group_change_during_last_member_broadcast_requeues_new_member() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.state
        .lock()
        .unwrap()
        .group_members
        .insert(uid, Arc::from(["com.only".to_owned()]));
    ops.set_ready(uid, vec![(proc_id(10, 1), ns_id(10))], None);
    let (b_entered, b_release) = ops.gate_broadcast();
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "@group".to_owned())])));

    mounts.notify_started(uid, None);
    b_entered.await.unwrap();

    // Membership expands while broadcasting the sole member [com.only].
    ops.state.lock().unwrap().group_members.insert(
        uid,
        Arc::from(["com.only".to_owned(), "com.added".to_owned()]),
    );
    mounts.invalidate_groups();
    b_release.send(()).unwrap();
    wait_broadcast_idle(&mounts, uid).await;

    let sent = ops.state.lock().unwrap().broadcast_calls.clone();
    assert!(sent.iter().any(|p| p == "com.added"));
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn watcher_overflow_recovery_probes_pending_processes() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p = proc_id(40, 400);
    ops.state.lock().unwrap().existing_wanted.insert(uid);
    ops.push_discovery(
        uid,
        Discovery {
            pending: vec![40],
            complete: true,
            stable: true,
            ..Discovery::default()
        },
    );
    ops.set_ready(uid, vec![(p, ns_id(40))], Some(fake_anchor("cg/1")));
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.on_watcher_overflow().await;
    tokio::time::advance(Duration::from_millis(10)).await;
    wait_until_idle(&mounts, uid).await;
    assert_eq!(ops.state.lock().unwrap().mounted_calls, vec![(uid, p)]);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn stale_discovery_timeout_does_not_clear_newer_cold_start() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p = proc_id(50, 500);
    ops.push_discovery_timeout(uid);
    ops.set_ready(uid, vec![(p, ns_id(50))], Some(fake_anchor("cg/1")));
    let (d_entered, d_release) = ops.gate_discover(uid);
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    d_entered.await.unwrap();
    // A second Started(None) arrives before the first discovery times out.
    mounts.notify_started(uid, None);
    d_release.send(()).unwrap();
    wait_until_idle(&mounts, uid).await;

    assert_eq!(*started.lock().unwrap(), vec!["com.app"]);
    mounts.shutdown().await;
}

#[test]
fn ended_session_procs_is_capped_and_falls_back_conservatively() {
    let mut state = UidState::new();
    let mut next_gen = 0;
    state.apply_grant(Some(Arc::from("com.app")), &mut next_gen);
    for pid in 1..=(MAX_ENDED_PROCS_PER_UID as i32 + 1) {
        state.ended_session_procs.insert(proc_id(pid, pid as u64));
    }
    state.known.insert(proc_id(9999, 9999), ns_id(1));
    assert!(state.on_uid_gone());
    assert!(state.session_ended.is_none());
    assert!(state.ended_session_procs.is_empty());
}

#[tokio::test(start_paused = true)]
async fn stale_empty_discovery_does_not_settle_delayed_uid_gone_for_new_session() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_clock_ticks(Some(100));
    ops.set_ready(uid, vec![(proc_id(10, 50), ns_id(10))], None);
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.observe_connection(uid);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);

    // Block an empty discovery S1 while Q starts, sends traffic at tick 205,
    // and delayed UidGone + Started(None) arrive.
    ops.push_discovery(
        uid,
        Discovery {
            complete: true,
            stable: true,
            ..Discovery::default()
        },
    );
    let (d1_entered, d1_release) = ops.gate_discover(uid);
    mounts.notify_existing(uid);
    d1_entered.await.unwrap();

    ops.set_ready(uid, vec![(proc_id(20, 200), ns_id(20))], None);
    ops.set_clock_ticks(Some(205));
    mounts.observe_connection(uid);
    mounts.on_uid_gone(uid);
    mounts.notify_started(uid, None);

    d1_release.send(()).unwrap();
    wait_until_idle(&mounts, uid).await;

    // Stale empty scan S1 must not settle Q's connection -> Q stays late.
    assert!(started.lock().unwrap().is_empty());
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn watcher_overflow_recovery_rearms_exhausted_unmount_for_present_uid() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p_old = proc_id(10, 1);
    let p_new = proc_id(20, 2);
    ops.set_ready(uid, vec![(p_old, ns_id(10))], None);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    for _ in 0..3 {
        ops.push_unmount_outcome(uid, 10, UnmountOutcome::StillMounted);
    }
    mounts.set_apps(Arc::new(BTreeMap::new()));
    assert_eq!(mounts.release().await, 1);

    // Re-grant while unmount still fails once more to re-exhaust.
    ops.push_unmount_outcome(uid, 10, UnmountOutcome::StillMounted);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    wait_until_idle(&mounts, uid).await;

    // Old process exits and new process starts during an inotify overflow.
    ops.state.lock().unwrap().existing_wanted.insert(uid);
    ops.push_unmount_outcome(uid, 10, UnmountOutcome::Gone);
    ops.set_ready(uid, vec![(p_new, ns_id(20))], None);
    mounts.on_watcher_overflow().await;
    wait_until_idle(&mounts, uid).await;

    assert_eq!(
        ops.state.lock().unwrap().mounted_calls.last(),
        Some(&(uid, p_new))
    );
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn group_change_during_member_resolution_requeues_broadcast() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.state
        .lock()
        .unwrap()
        .group_members
        .insert(uid, Arc::from(["com.old".to_owned()]));
    ops.set_ready(uid, vec![(proc_id(10, 1), ns_id(10))], None);
    let (m_entered, m_release) = ops.gate_mount(uid, 10);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "@group".to_owned())])));

    // Scheduler resolves @group into cache, then pauses on the mount gate.
    mounts.notify_started(uid, None);
    m_entered.await.unwrap();

    // Evict cache and gate the broadcaster's upcoming member resolution.
    mounts.coord.inner.lock().unwrap().group_members.clear();
    let (res_entered, res_release) = ops.gate_group_members(uid);
    m_release.send(()).unwrap();
    res_entered.await.unwrap();

    // Group membership changes mid-resolution -> resolver returns None,
    // finish_broadcast detects generation change and re-queues for com.new.
    ops.state
        .lock()
        .unwrap()
        .group_members
        .insert(uid, Arc::from(["com.new".to_owned()]));
    mounts.invalidate_groups();
    res_release.send(()).unwrap();
    wait_broadcast_idle(&mounts, uid).await;

    let sent = ops.state.lock().unwrap().broadcast_calls.clone();
    assert!(sent.iter().any(|p| p == "com.new"));
    assert!(!sent.iter().any(|p| p == "com.old"));
    mounts.shutdown().await;
}

#[test]
fn remaining_revoked_mounts_deduplicates_indeterminate_in_flight_process() {
    let mut state = UidState::new();
    let mut next_gen = 0;
    let p = proc_id(10, 1);
    state.apply_grant(Some(Arc::from("com.app")), &mut next_gen);
    state.indeterminate.insert(p, Some(ns_id(10)));
    state.in_flight_mount = Some((1, p));
    state.apply_grant(None, &mut next_gen);
    assert_eq!(state.remaining_revoked_mounts(), 1);
}

#[tokio::test(start_paused = true)]
async fn traffic_rearms_exhausted_unmount_when_watcher_is_unavailable() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p_old = proc_id(10, 1);
    let p_new = proc_id(20, 2);
    ops.set_ready(uid, vec![(p_old, ns_id(10))], None);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    for _ in 0..4 {
        ops.push_unmount_outcome(uid, 10, UnmountOutcome::StillMounted);
    }
    mounts.set_apps(Arc::new(BTreeMap::new()));
    assert_eq!(mounts.release().await, 1);

    // Re-grant; extra retry on re-grant also fails so cleanup is exhausted with no watcher.
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    wait_until_idle(&mounts, uid).await;

    // Old process exits and new process starts with NO watcher events.
    ops.push_unmount_outcome(uid, 10, UnmountOutcome::Gone);
    ops.set_ready(uid, vec![(p_new, ns_id(20))], None);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    wait_until_idle(&mounts, uid).await;

    // Coalesced traffic probe discovered old proc is gone and mounted p_new.
    assert_eq!(
        ops.state.lock().unwrap().mounted_calls.last(),
        Some(&(uid, p_new))
    );
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn ensure_during_settle_still_discovers_and_mounts_new_process() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p1 = proc_id(10, 1);
    let p2 = proc_id(20, 2);
    ops.set_ready(uid, vec![(p1, ns_id(10))], None);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    // Late mount enters SETTLE_TIME.
    mounts.observe_connection(uid);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    wait_broadcast_idle(&mounts, uid).await;

    // Second process p2 starts during settle without a watcher hint; its connection
    // must still trigger discovery+mount while returning Trusting::No during settle.
    ops.set_ready(uid, vec![(p1, ns_id(10)), (p2, ns_id(20))], None);
    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    assert_eq!(
        ops.state.lock().unwrap().mounted_calls.last(),
        Some(&(uid, p2))
    );
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn continuous_start_events_do_not_starve_tail_of_unmount_queue() {
    let ops = FakeOps::new();
    let uid = 10001;
    let procs: Vec<(Process, Namespace)> = (1..=9)
        .map(|i| (proc_id(i, i as u64), ns_id(i as u64)))
        .collect();
    ops.set_ready(uid, procs.clone(), None);
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    mounts.notify_started(uid, None);
    wait_until_idle(&mounts, uid).await;

    // Exhaust all 9 processes' unmount retries (3 failures each).
    for i in 1..=9 {
        for _ in 0..3 {
            ops.push_unmount_outcome(uid, i, UnmountOutcome::StillMounted);
        }
    }
    mounts.set_apps(Arc::new(BTreeMap::new()));
    assert_eq!(mounts.release().await, 9);

    // Re-grant arms all 9 at attempts=2. First 7 fail; gate #8 and inject Started
    // while #8 is in flight so #1..#8 all re-arm; #9 must still run on the next turn.
    for i in 1..=8 {
        ops.push_unmount_outcome(uid, i, UnmountOutcome::StillMounted);
    }
    ops.push_unmount_outcome(uid, 9, UnmountOutcome::Gone);
    let (g8_entered, g8_release) = ops.gate_unmount(uid, 8);
    let (g9_entered, g9_release) = ops.gate_unmount(uid, 9);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));
    g8_entered.await.unwrap();
    mounts.notify_started(uid, None);
    // Process 9 must be scheduled FIRST on the very next turn ahead of re-armed #1..#8.
    let calls_before_rearm = ops.state.lock().unwrap().unmounted_calls.len();
    g8_release.send(()).unwrap();

    tokio::time::timeout(Duration::from_secs(1), g9_entered)
        .await
        .expect("tail unmount #9 must not be starved")
        .unwrap();
    // Only #8's in-flight completion happened before #9 started; none of re-armed #1..#8 ran first.
    assert_eq!(
        ops.state.lock().unwrap().unmounted_calls.len(),
        calls_before_rearm + 1
    );
    g9_release.send(()).unwrap();
    wait_until_idle(&mounts, uid).await;
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn group_invalidation_preserves_unrelated_app_cold_start_eligibility() {
    let ops = FakeOps::new();
    let uid = 10001;
    let p = proc_id(10, 100);
    ops.set_ready(uid, vec![(p, ns_id(10))], Some(fake_anchor("cg/1")));
    let (d_entered, d_release) = ops.gate_discover(uid);
    let started = Arc::new(Mutex::new(Vec::new()));
    let mounts = new_test_mounts(ops.clone(), started.clone());
    mounts.set_watcher_healthy(true);
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    mounts.notify_started(uid, None);
    d_entered.await.unwrap();
    // Package update elsewhere bumps group_generation while com.app is cold-starting.
    mounts.invalidate_groups();
    d_release.send(()).unwrap();
    wait_until_idle(&mounts, uid).await;

    assert_eq!(*started.lock().unwrap(), vec!["com.app"]);
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn repeated_revoke_and_regrant_never_duplicates_broadcast_queue_entries() {
    let ops = FakeOps::new();
    let uid1 = 10001;
    let uid2 = 10002;
    let uid3 = 10003;
    ops.set_ready(uid1, vec![(proc_id(1, 1), ns_id(1))], None);
    ops.set_ready(uid2, vec![(proc_id(2, 2), ns_id(2))], None);
    ops.set_ready(uid3, vec![(proc_id(3, 3), ns_id(3))], None);
    let (b1_e, b1_r) = ops.gate_broadcast();
    let (b2_e, b2_r) = ops.gate_broadcast();
    let mounts = new_test_mounts(ops.clone(), Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([
        (uid1, "com.a".to_owned()),
        (uid2, "com.b".to_owned()),
        (uid3, "com.c".to_owned()),
    ])));

    // Fill both broadcaster workers with uid1 and uid2.
    mounts.notify_started(uid1, None);
    mounts.notify_started(uid2, None);
    b1_e.await.unwrap();
    b2_e.await.unwrap();

    // Repeatedly queue, revoke, and re-grant uid3 while both workers are busy.
    for _ in 0..5 {
        mounts.notify_started(uid3, None);
        wait_until_idle(&mounts, uid3).await;
        mounts.set_apps(Arc::new(BTreeMap::from([
            (uid1, "com.a".to_owned()),
            (uid2, "com.b".to_owned()),
        ])));
        assert_eq!(mounts.release().await, 0);
        mounts.set_apps(Arc::new(BTreeMap::from([
            (uid1, "com.a".to_owned()),
            (uid2, "com.b".to_owned()),
            (uid3, "com.c".to_owned()),
        ])));
    }
    let q_len = mounts.coord.inner.lock().unwrap().broadcast_queue.len();
    assert!(q_len <= 1, "expected deduplicated queue, got {q_len}");

    let _ = b1_r.send(());
    let _ = b2_r.send(());
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn telling_builder_does_not_leak_background_workers() {
    let ops = FakeOps::new();
    let mounts = Mounts::with_ops(ops, Arc::new(|_| {}));
    assert!(mounts.workers.lock().unwrap().is_none());
    let mounts = mounts.telling(|_| {});
    assert!(mounts.workers.lock().unwrap().is_none());
    mounts.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn empty_process_set_is_never_trusted() {
    let ops = FakeOps::new();
    let uid = 10001;
    ops.set_ready(uid, vec![], None);
    let mounts = new_test_mounts(ops, Arc::new(Mutex::new(Vec::new())));
    mounts.set_apps(Arc::new(BTreeMap::from([(uid, "com.app".to_owned())])));

    assert_eq!(mounts.ensure(uid).await, Trusting::No);
    mounts.shutdown().await;
}
