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

//! Coordinates per-app certificate store mounts in root mode.
//!
//! All mount discovery, start hints, connection verifications, revocations,
//! and trust-store broadcasts flow through a single per-UID state machine so
//! connection cancellation never aborts a mount and early/late ordering is
//! judged by actual connection observation vs mount commit.

mod broadcast;
mod coord;
mod runner;
mod scheduler;
mod state;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use abd_engine::mitm::Trusting;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use self::broadcast::run_broadcaster;
use self::coord::{Coord, CoordState};
use self::runner::{MOUNT_TIME, MountOps, SystemOps};
use self::scheduler::run_scheduler;
use self::state::{ENSURE_WAIT, SHUTDOWN_TIMEOUT, UidState, Work};
use crate::processes::cgroup::default_roots;

struct Workers {
    scheduler: JoinHandle<()>,
    broadcaster: JoinHandle<()>,
}

pub struct Mounts {
    coord: Arc<Coord>,
    workers: Mutex<Option<Workers>>,
}

struct EnsureRequest {
    generation: u64,
    ensure_seq: u64,
    observed_at_req: u64,
    rx: watch::Receiver<u64>,
}

impl Mounts {
    pub fn new() -> std::io::Result<Self> {
        let program = std::env::current_exe()?;
        let ops = Arc::new(SystemOps::new(
            program,
            default_roots(),
            PathBuf::from("/proc"),
        ));
        Ok(Self::with_ops(ops, Arc::new(|_| {})))
    }

    /// Has `trusting` told of each process given the mounts early as it started,
    /// before its app's connections are decrypted.
    #[must_use]
    pub fn telling(self, trusting: impl Fn(&str) + Send + Sync + 'static) -> Self {
        *self.coord.trusting.lock().unwrap() = Arc::new(trusting);
        self
    }

    pub(crate) fn with_ops(
        ops: Arc<dyn MountOps>,
        trusting: Arc<dyn Fn(&str) + Send + Sync>,
    ) -> Self {
        let (wanted_tx, _) = watch::channel(Arc::new(BTreeSet::new()));
        let (shutdown_tx, _) = watch::channel(false);
        let coord = Arc::new(Coord {
            ops,
            trusting: Mutex::new(trusting),
            inner: Mutex::new(CoordState::new()),
            wake: tokio::sync::Notify::new(),
            broadcast_wake: tokio::sync::Notify::new(),
            shutdown_tx,
            wanted_tx,
        });
        // Workers are started lazily on first operational call so builder
        // chaining (`Mounts::new()?.telling(...)`) never leaks background tasks.
        Self {
            coord,
            workers: Mutex::new(None),
        }
    }

    /// Subscribes to the authorized personal-app UID set for the start watcher.
    pub fn subscribe_wanted(&self) -> watch::Receiver<Arc<BTreeSet<u32>>> {
        self.coord.wanted_tx.subscribe()
    }

    pub fn set_watcher_healthy(&self, healthy: bool) {
        let mut inner = self.coord.inner.lock().unwrap();
        if inner.watcher_healthy != healthy {
            inner.watcher_healthy = healthy;
            inner.watcher_epoch = inner.watcher_epoch.wrapping_add(1);
            if !healthy {
                for state in inner.uids.values_mut() {
                    if let Some(verified) = &mut state.verified {
                        verified.anchor = None;
                    }
                }
            }
        }
    }

    /// Records that a verified captured connection arrived for personal app `uid`.
    pub fn observe_connection(&self, uid: u32) {
        let tick = self.coord.ops.clock_ticks();
        let mut inner = self.coord.inner.lock().unwrap();
        if let Some(state) = inner.uids.get_mut(&uid) {
            state.observe_connection(tick);
        }
    }

    /// Delivers a kernel process-start hint for `uid` (and optional `pid`).
    pub fn notify_started(&self, uid: u32, pid: Option<i32>) {
        self.ensure_workers();
        let should_wake = {
            let mut inner = self.coord.inner.lock().unwrap();
            let now = Instant::now();
            let accepted = inner
                .uids
                .get_mut(&uid)
                .is_some_and(|state| state.on_start_event(pid, now));
            accepted && inner.enqueue_uid(uid)
        };
        if should_wake {
            self.coord.wake.notify_one();
        }
    }

    /// Schedules a conservative (late-eligible only) discovery pass when a
    /// newly-watched UID already has a cgroup directory on disk.
    pub fn notify_existing(&self, uid: u32) {
        self.ensure_workers();
        let should_wake = {
            let mut inner = self.coord.inner.lock().unwrap();
            let now = Instant::now();
            let accepted = inner
                .uids
                .get_mut(&uid)
                .is_some_and(|state| state.on_existing(now));
            accepted && inner.enqueue_uid(uid)
        };
        if should_wake {
            self.coord.wake.notify_one();
        }
    }

    /// Records the end of a process session when a watched `uid_<uid>`
    /// directory disappears so prior-session traffic does not stain the next cold start.
    pub fn on_uid_gone(&self, uid: u32) {
        self.ensure_workers();
        let should_wake = {
            let mut inner = self.coord.inner.lock().unwrap();
            let accepted = inner.uids.get_mut(&uid).is_some_and(UidState::on_uid_gone);
            accepted && inner.enqueue_uid(uid)
        };
        if should_wake {
            self.coord.wake.notify_one();
        }
    }

    /// Invalidates cached trust anchors after an inotify overflow or root change
    /// and schedules bounded verification for active UIDs currently on disk.
    pub async fn on_watcher_overflow(&self) {
        self.ensure_workers();
        let wanted = {
            let mut inner = self.coord.inner.lock().unwrap();
            inner.watcher_epoch = inner.watcher_epoch.wrapping_add(1);
            for state in inner.uids.values_mut() {
                state.on_watcher_overflow();
            }
            (*inner.wanted_uids()).clone()
        };
        if wanted.is_empty() {
            return;
        }
        let Some(present) = self.coord.ops.existing_wanted(wanted).await else {
            return;
        };
        let mut should_wake = false;
        {
            let now = Instant::now();
            let mut inner = self.coord.inner.lock().unwrap();
            for uid in present {
                if let Some(state) = inner.uids.get_mut(&uid)
                    && state.grant.is_some()
                {
                    state.bump_liveness();
                    state.arm_conservative_probe(now);
                    should_wake |= inner.enqueue_uid(uid);
                }
            }
        }
        if should_wake {
            self.coord.wake.notify_one();
        }
    }

    /// Whether every process of `uid` that needs the stores has them, coordinating
    /// with the background executor under a single unified deadline.
    pub async fn ensure(&self, uid: u32) -> Trusting {
        self.ensure_workers();
        let deadline = Instant::now() + ENSURE_WAIT;

        if let Some(fast) = self.try_fast_path(uid, deadline).await {
            return fast;
        }

        let Some(mut req) = self.request_ensure(uid) else {
            return Trusting::No;
        };
        loop {
            match self.check_ensure_progress(uid, &req, deadline) {
                EnsureProgress::Done(trusting) => return trusting,
                EnsureProgress::Wait => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Trusting::No;
            }
            match tokio::time::timeout(remaining, req.rx.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => return Trusting::No,
            }
        }
    }

    fn inspect_fast_path(&self, uid: u32) -> FastPath {
        let mut wake_cleanup = false;
        let outcome = {
            let mut inner = self.coord.inner.lock().unwrap();
            if inner.shutting_down {
                return FastPath::Blocked;
            }
            let now = Instant::now();
            let Some(state) = inner.uids.get(&uid) else {
                return FastPath::Blocked;
            };
            let Some(grant) = state.grant.as_ref() else {
                return FastPath::Blocked;
            };
            if !state.unmount_pending.is_empty() {
                if inner
                    .uids
                    .get_mut(&uid)
                    .is_some_and(|s| s.maybe_rearm_exhausted_on_traffic(now))
                {
                    wake_cleanup = inner.enqueue_uid(uid);
                }
                FastPath::Blocked
            } else {
                let Some(verified) = state.verified.as_ref() else {
                    return FastPath::SlowPath;
                };
                if verified.generation != grant.generation
                    || verified.revision != state.revision
                    || verified.group_generation != inner.group_generation
                    || verified.watcher_epoch != inner.watcher_epoch
                {
                    return FastPath::SlowPath;
                }
                let Some(anchor) = verified.anchor.clone() else {
                    return FastPath::SlowPath;
                };
                FastPath::Check(FastProof {
                    proof_id: verified.proof_id,
                    generation: grant.generation,
                    revision: state.revision,
                    group_gen: inner.group_generation,
                    watcher_epoch: inner.watcher_epoch,
                    anchor,
                    observed: state.traffic.observed,
                })
            }
        };
        if wake_cleanup {
            self.coord.wake.notify_one();
        }
        outcome
    }

    async fn try_fast_path(&self, uid: u32, deadline: Instant) -> Option<Trusting> {
        let proof = match self.inspect_fast_path(uid) {
            FastPath::Blocked => return Some(Trusting::No),
            FastPath::SlowPath => return None,
            FastPath::Check(proof) => proof,
        };

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Some(Trusting::No);
        }
        // Out of time, it says nothing of the proof, which a scan is to confirm.
        let valid = tokio::time::timeout(remaining, self.coord.ops.check_anchor(proof.anchor))
            .await
            .ok()
            .flatten()?;

        let mut inner = self.coord.inner.lock().unwrap();
        if inner.shutting_down {
            return Some(Trusting::No);
        }
        let group_now = inner.group_generation;
        let epoch_now = inner.watcher_epoch;
        let state = inner.uids.get_mut(&uid)?;
        let now = Instant::now();
        if state.grant.as_ref().map(|g| g.generation) != Some(proof.generation) {
            return Some(Trusting::No);
        }
        let same_proof = state.verified.as_ref().is_some_and(|v| {
            v.proof_id == proof.proof_id
                && v.generation == proof.generation
                && v.revision == proof.revision
                && v.group_generation == group_now
                && v.watcher_epoch == epoch_now
        });
        if valid && same_proof && group_now == proof.group_gen && epoch_now == proof.watcher_epoch {
            if !state.unmount_pending.is_empty() {
                return Some(Trusting::No);
            }
            state.traffic.verified = state.traffic.verified.max(proof.observed);
            return Some(state.trusting_now(now));
        }
        // Only clear the exact proof we checked so a newer concurrent proof survives.
        if state
            .verified
            .as_ref()
            .is_some_and(|v| v.proof_id == proof.proof_id)
        {
            state.verified = None;
        }
        None
    }

    fn request_ensure(&self, uid: u32) -> Option<EnsureRequest> {
        let (req, should_wake) = {
            let mut inner = self.coord.inner.lock().unwrap();
            if inner.shutting_down {
                return None;
            }
            let state = inner.uids.get_mut(&uid)?;
            let generation = state.grant.as_ref()?.generation;
            let rx = state.subscribe();
            state.ensure_seq = state.ensure_seq.wrapping_add(1).max(1);
            let ensure_seq = state.ensure_seq;
            let observed_at_req = state.traffic.observed;

            // Only share an in-flight full scan that has NOT already taken its
            // discovery snapshot; otherwise request a follow-up scan so a
            // newly-started process behind this connection cannot be skipped.
            let covered_by_pending_scan = (state.work == Work::Queued && state.full_scan)
                || (state.work == Work::Running
                    && state.running_full_scan
                    && !state.discover_in_progress);
            let wake = if covered_by_pending_scan {
                false
            } else {
                state.full_scan = true;
                state.pid_hints.clear();
                inner.enqueue_uid(uid)
            };
            (
                EnsureRequest {
                    generation,
                    ensure_seq,
                    observed_at_req,
                    rx,
                },
                wake,
            )
        };
        if should_wake {
            self.coord.wake.notify_one();
        }
        Some(req)
    }

    fn check_ensure_progress(
        &self,
        uid: u32,
        req: &EnsureRequest,
        deadline: Instant,
    ) -> EnsureProgress {
        let mut inner = self.coord.inner.lock().unwrap();
        if inner.shutting_down {
            return EnsureProgress::Done(Trusting::No);
        }
        let group_gen = inner.group_generation;
        let Some(state) = inner.uids.get_mut(&uid) else {
            return EnsureProgress::Done(Trusting::No);
        };
        // Reject immediately if authorization changed or was revoked while waiting.
        let Some(grant) = state
            .grant
            .as_ref()
            .filter(|g| g.generation == req.generation)
        else {
            return EnsureProgress::Done(Trusting::No);
        };
        let now = Instant::now();
        if state.unmount_pending.is_empty()
            && let Some(verified) = &state.verified
            && verified.generation == grant.generation
            && verified.revision == state.revision
            && verified.group_generation == group_gen
            && verified.covered_ensure_seq >= req.ensure_seq
        {
            state.traffic.verified = state
                .traffic
                .verified
                .max(req.observed_at_req.min(verified.covered_observation));
            return EnsureProgress::Done(state.trusting_now(now));
        }
        match state.work {
            Work::Idle => EnsureProgress::Done(Trusting::No),
            Work::Waiting { until } if until >= deadline => EnsureProgress::Done(Trusting::No),
            Work::Queued | Work::Running | Work::Waiting { .. } => EnsureProgress::Wait,
        }
    }

    /// Sets the personal apps authorized for HTTPS inspection mounts.
    pub fn set_apps(&self, apps: Arc<BTreeMap<u32, String>>) {
        let mut should_wake = false;
        let wanted = {
            let mut inner = self.coord.inner.lock().unwrap();
            let mut changed = false;
            let existing: Vec<u32> = inner.uids.keys().copied().collect();
            for uid in existing {
                let target = apps.get(&uid).map(|name| Arc::<str>::from(name.as_str()));
                let mut next_gen = inner.next_generation;
                let grant_change = inner
                    .uids
                    .get_mut(&uid)
                    .map(|s| s.apply_grant(target, &mut next_gen));
                inner.next_generation = next_gen;
                if let Some(change) = grant_change {
                    changed |= change.changed;
                    if change.needs_cleanup {
                        should_wake |= inner.enqueue_uid(uid);
                    }
                }
            }
            for (&uid, name) in apps.iter() {
                if inner.uids.contains_key(&uid) {
                    continue;
                }
                let mut next_gen = inner.next_generation;
                let mut state = UidState::new();
                let _ = state.apply_grant(Some(Arc::from(name.as_str())), &mut next_gen);
                inner.next_generation = next_gen;
                inner.uids.insert(uid, state);
                changed = true;
            }
            if changed {
                inner.group_generation = inner.group_generation.wrapping_add(1);
                inner.group_members.clear();
                let active_uids: Vec<u32> = inner
                    .uids
                    .iter()
                    .filter_map(|(&uid, state)| {
                        let reschedule = state.grant.is_some()
                            && (state.work != Work::Idle
                                || !state.early_pids.is_empty()
                                || state.cold_start.is_some()
                                || state.probe_deadline.is_some());
                        reschedule.then_some(uid)
                    })
                    .collect();
                for state in inner.uids.values_mut() {
                    state.verified = None;
                }
                for uid in active_uids {
                    if let Some(state) = inner.uids.get_mut(&uid) {
                        state.full_scan = true;
                    }
                    should_wake |= inner.enqueue_uid(uid);
                }
                inner.prune_idle_uids();
            }
            inner.wanted_uids()
        };
        let _ = self.coord.wanted_tx.send(wanted);
        if should_wake {
            self.ensure_workers();
            self.coord.wake.notify_one();
        }
    }

    pub fn invalidate_groups(&self) {
        let should_wake = {
            let mut inner = self.coord.inner.lock().unwrap();
            inner.group_generation = inner.group_generation.wrapping_add(1);
            inner.group_members.clear();
            let active_uids: Vec<u32> = inner
                .uids
                .iter()
                .filter_map(|(&uid, state)| {
                    let reschedule = state.grant.is_some()
                        && (state.work != Work::Idle
                            || !state.early_pids.is_empty()
                            || state.cold_start.is_some()
                            || state.probe_deadline.is_some());
                    reschedule.then_some(uid)
                })
                .collect();
            for state in inner.uids.values_mut() {
                state.on_group_invalidation();
            }
            let mut wake = false;
            for uid in active_uids {
                if let Some(state) = inner.uids.get_mut(&uid) {
                    state.full_scan = true;
                }
                wake |= inner.enqueue_uid(uid);
            }
            wake
        };
        if should_wake {
            self.ensure_workers();
            self.coord.wake.notify_one();
        }
    }

    pub fn has_groups(&self) -> bool {
        self.coord.inner.lock().unwrap().uids.values().any(|state| {
            state
                .grant
                .as_ref()
                .is_some_and(|g| g.identity.starts_with('@'))
        })
    }

    /// Immediately revokes mounting when a UID no longer belongs to its chosen identity.
    pub fn retain_apps(&self, mut keep: impl FnMut(u32, &str) -> bool) -> bool {
        let mut removed_any = false;
        let mut should_wake = false;
        let wanted = {
            let mut inner = self.coord.inner.lock().unwrap();
            let uids: Vec<u32> = inner.uids.keys().copied().collect();
            for uid in uids {
                let revoke = inner
                    .uids
                    .get(&uid)
                    .and_then(|s| s.grant.as_ref())
                    .is_some_and(|g| !keep(uid, &g.identity));
                if revoke {
                    removed_any = true;
                    let mut next_gen = inner.next_generation;
                    let needs_cleanup = inner
                        .uids
                        .get_mut(&uid)
                        .is_some_and(|s| s.apply_grant(None, &mut next_gen).needs_cleanup);
                    inner.next_generation = next_gen;
                    if needs_cleanup {
                        should_wake |= inner.enqueue_uid(uid);
                    }
                }
            }
            inner.prune_idle_uids();
            inner.wanted_uids()
        };
        if removed_any {
            let _ = self.coord.wanted_tx.send(wanted);
        }
        if should_wake {
            self.ensure_workers();
            self.coord.wake.notify_one();
        }
        removed_any
    }

    /// Triggers and waits (bounded) for pending unmounts and stale in-flight
    /// mounts to settle. Returns the number of processes not confirmed unmounted.
    pub async fn release(&self) -> usize {
        self.ensure_workers();
        let waiters: Vec<(u32, watch::Receiver<u64>)> = {
            let mut inner = self.coord.inner.lock().unwrap();
            let mut should_wake = false;
            let mut waiters = Vec::new();
            let uids: Vec<u32> = inner.uids.keys().copied().collect();
            for uid in uids {
                let needs_release = inner.uids.get(&uid).is_some_and(|s| {
                    !s.unmount_pending.is_empty()
                        || s.has_stale_in_flight_mount()
                        || (s.grant.is_none() && s.work != Work::Idle)
                });
                if needs_release {
                    if let Some(state) = inner.uids.get_mut(&uid) {
                        state.reset_unmount_retries();
                        waiters.push((uid, state.subscribe()));
                    }
                    should_wake |= inner.enqueue_uid(uid);
                }
            }
            if should_wake {
                self.coord.wake.notify_one();
            }
            waiters
        };

        let deadline = Instant::now() + MOUNT_TIME;
        for (uid, mut rx) in waiters {
            loop {
                let done = {
                    let inner = self.coord.inner.lock().unwrap();
                    inner.uids.get(&uid).is_none_or(|s| {
                        !s.has_stale_in_flight_mount()
                            && (s.unmount_pending.is_empty()
                                || (!s.has_retryable_unmount() && s.work == Work::Idle))
                            && (s.grant.is_some() || s.work == Work::Idle)
                    })
                };
                if done {
                    break;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                if tokio::time::timeout(remaining, rx.changed()).await.is_err() {
                    break;
                }
            }
        }
        // Receivers are dropped above so `can_prune_entry` sees zero waiters.
        let mut inner = self.coord.inner.lock().unwrap();
        inner.prune_idle_uids();
        inner
            .uids
            .values()
            .map(UidState::remaining_revoked_mounts)
            .sum()
    }

    /// Stops accepting new mount/broadcast work, drains pending and stale
    /// unmount cleanup within [`SHUTDOWN_TIMEOUT`], and returns the number of
    /// revoked mounts that remained uncleaned if the timeout expired.
    pub async fn shutdown(&self) -> usize {
        {
            let now = Instant::now();
            let mut inner = self.coord.inner.lock().unwrap();
            inner.shutting_down = true;
            inner.ready_queue.clear();
            inner.waiting_uids.clear();
            inner.broadcast_queue.clear();
            inner.broadcast_queued.clear();
            let mut cleanup_ready = Vec::new();
            let mut cleanup_waiting = Vec::new();
            for (&uid, state) in &mut inner.uids {
                state.verified = None;
                state.early_pids.clear();
                state.cold_start = None;
                state.probe_deadline = None;
                state.pid_hints.clear();
                state.full_scan = false;
                state.cancel_broadcast();
                if state.work != Work::Running {
                    if state.has_due_unmount(now) {
                        state.work = Work::Queued;
                        cleanup_ready.push(uid);
                    } else if let Some(until) = state.earliest_unmount_retry() {
                        state.work = Work::Waiting { until };
                        cleanup_waiting.push(uid);
                    } else {
                        state.work = Work::Idle;
                    }
                }
                state.notify_waiters();
            }
            for uid in cleanup_ready {
                inner.ready_queue.push_back(uid);
            }
            for uid in cleanup_waiting {
                inner.waiting_uids.insert(uid);
            }
        }
        let _ = self.coord.shutdown_tx.send(true);
        self.coord.wake.notify_waiters();
        self.coord.broadcast_wake.notify_waiters();

        let workers = self.workers.lock().unwrap().take();
        if let Some(workers) = workers {
            let sched_abort = workers.scheduler.abort_handle();
            let bcast_abort = workers.broadcaster.abort_handle();
            let join_both = async {
                let _ = tokio::join!(workers.scheduler, workers.broadcaster);
            };
            tokio::pin!(join_both);
            if tokio::time::timeout(SHUTDOWN_TIMEOUT, &mut join_both)
                .await
                .is_err()
            {
                sched_abort.abort();
                bcast_abort.abort();
                join_both.await;
            }
        }
        let mut inner = self.coord.inner.lock().unwrap();
        inner.prune_idle_uids();
        inner
            .uids
            .values()
            .map(UidState::remaining_revoked_mounts)
            .sum()
    }

    fn ensure_workers(&self) {
        if self.coord.inner.lock().unwrap().shutting_down {
            return;
        }
        let mut guard = self.workers.lock().unwrap();
        if guard.is_some() || self.coord.inner.lock().unwrap().shutting_down {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let scheduler = handle.spawn(run_scheduler(self.coord.clone()));
        let broadcaster = handle.spawn(run_broadcaster(self.coord.clone()));
        *guard = Some(Workers {
            scheduler,
            broadcaster,
        });
    }
}

enum FastPath {
    Blocked,
    SlowPath,
    Check(FastProof),
}

struct FastProof {
    proof_id: u64,
    generation: u64,
    revision: u64,
    group_gen: u64,
    watcher_epoch: u64,
    anchor: crate::processes::cgroup::CacheAnchor,
    observed: u64,
}

enum EnsureProgress {
    Done(Trusting),
    Wait,
}
