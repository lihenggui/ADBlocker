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

//! Fair per-UID FIFO mount scheduler and single reconciliation executor.
//!
//! Every UID has at most one active reconciliation task at a time. Start
//! events, connection verifications, overflow recoveries, and revocations all
//! converge here so connection cancellation can never abort or lose mount state.

use std::collections::BTreeSet;
use std::sync::Arc;

use tokio::task::JoinSet;
use tokio::time::Instant;

use super::coord::{Coord, resolve_group_members};
use super::runner::MountOutcome;
use super::state::{
    Grant, MAX_HINTS_PER_UID, MAX_INDETERMINATE_PER_UID, MAX_KNOWN_PER_UID, MAX_PROCS_PER_TURN,
    UidState, Verified, Work,
};
use crate::processes::cgroup::Discovery;
use crate::processes::{Namespace, PidReadiness, Process};

const MAX_WORKERS: usize = 4;

/// Main scheduler loop: dispatches per-UID work up to [`MAX_WORKERS`] without
/// keeping any timer armed while idle, and cannot miss a shutdown signal.
pub async fn run_scheduler(coord: Arc<Coord>) {
    let mut workers: JoinSet<u32> = JoinSet::new();
    let mut shutdown_rx = coord.shutdown_tx.subscribe();
    loop {
        // Register wake interest BEFORE locking so concurrent wakeups are never lost.
        let notified = coord.wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let (shutting_down, pending_work, next_deadline) = {
            let mut inner = coord.inner.lock().unwrap();
            inner.promote_due_waiters(Instant::now());
            while workers.len() < MAX_WORKERS {
                let Some(uid) = inner.pop_ready() else {
                    break;
                };
                let coord = coord.clone();
                workers.spawn(async move {
                    reconcile_uid(coord, uid).await;
                    uid
                });
            }
            let pending = !inner.ready_queue.is_empty() || !inner.waiting_uids.is_empty();
            let deadline = inner.earliest_wait();
            (inner.shutting_down, pending, deadline)
        };

        if shutting_down && workers.is_empty() && !pending_work {
            break;
        }

        tokio::select! {
            Some(_) = workers.join_next(), if !workers.is_empty() => {}
            _ = shutdown_rx.changed(), if !shutting_down => {}
            _ = &mut notified => {}
            _ = sleep_optional(next_deadline), if next_deadline.is_some() => {}
        }
    }
}

async fn sleep_optional(deadline: Option<Instant>) {
    if let Some(until) = deadline {
        tokio::time::sleep_until(until).await;
    } else {
        std::future::pending::<()>().await;
    }
}

struct TurnBudget {
    remaining: usize,
    exhausted: bool,
}

impl TurnBudget {
    fn new() -> Self {
        Self {
            remaining: MAX_PROCS_PER_TURN,
            exhausted: false,
        }
    }
}

struct TurnSnapshot {
    grant: Option<Grant>,
    group_generation: u64,
    unmount_batch: Vec<Process>,
    has_pending_unmount: bool,
    pid_hints: Vec<i32>,
    full_scan: bool,
    cold_start_rev: Option<u64>,
}

struct DiscoverSnapshot {
    revision: u64,
    group_generation: u64,
    watcher_epoch: u64,
    watcher_healthy: bool,
    ensure_seq: u64,
    observed: u64,
    cold_start_rev: Option<u64>,
}

enum MountAdmission {
    Proceed,
    Skip,
    BudgetExhausted,
    AbortTurn,
}

fn take_turn_snapshot(coord: &Coord, uid: u32, now: Instant) -> Option<TurnSnapshot> {
    let mut inner = coord.inner.lock().unwrap();
    let shutting_down = inner.shutting_down;
    let group_generation = inner.group_generation;
    let state = inner.uids.get_mut(&uid)?;
    state.dirty = false;

    let unmount_batch = state.select_unmount_batch(now, MAX_PROCS_PER_TURN);
    let has_pending_unmount = !state.unmount_pending.is_empty();
    if shutting_down {
        state.pid_hints.clear();
        state.full_scan = false;
        state.running_full_scan = false;
        if unmount_batch.is_empty() {
            return None;
        }
        return Some(TurnSnapshot {
            grant: None,
            group_generation,
            unmount_batch,
            has_pending_unmount,
            pid_hints: Vec::new(),
            full_scan: false,
            cold_start_rev: None,
        });
    }
    let pid_hints: Vec<i32> = if state.grant.is_some() && !has_pending_unmount && !state.full_scan {
        std::mem::take(&mut state.pid_hints).into_iter().collect()
    } else {
        state.pid_hints.clear();
        Vec::new()
    };
    let full_scan = state.full_scan || pid_hints.is_empty();
    state.full_scan = false;
    state.running_full_scan = state.grant.is_some() && !has_pending_unmount && full_scan;

    Some(TurnSnapshot {
        grant: state.grant.clone(),
        group_generation,
        unmount_batch,
        has_pending_unmount,
        pid_hints,
        full_scan,
        cold_start_rev: state.cold_start.map(|cs| cs.revision),
    })
}

async fn reconcile_uid(coord: Arc<Coord>, uid: u32) {
    let Some(snap) = take_turn_snapshot(&coord, uid, Instant::now()) else {
        finish_turn(&coord, uid, false, None);
        return;
    };

    // 1. Cleanup revoked/replaced mounts first; never mount or verify under a
    // new grant while prior mounts for this UID are still pending cleanup.
    if let Some(requeue_for_grant) = run_cleanup_phase(&coord, uid, &snap).await {
        finish_turn(&coord, uid, requeue_for_grant, None);
        return;
    }

    let Some(grant) = snap.grant.as_ref() else {
        finish_turn(&coord, uid, false, None);
        return;
    };

    // 2. Shared UIDs require confirmed membership for the active group generation.
    if grant.identity.starts_with('@') {
        let resolved = resolve_group_members(&coord, uid, grant.identity.to_string()).await;
        if resolved.is_none_or(|(generation, _)| generation != snap.group_generation) {
            finish_turn(&coord, uid, false, None);
            return;
        }
    }

    // 3. Fast hint probe for `pid_<pid>` events with shared budget & admission.
    let mut budget = TurnBudget::new();
    let mut notified_start = false;
    if !snap.full_scan && !snap.pid_hints.is_empty() {
        match probe_hints(&coord, uid, grant, &snap, &mut budget, &mut notified_start).await {
            HintOutcome::WaitPending(pending_hints) => {
                let wait_until = requeue_pending_hints(&coord, uid, pending_hints);
                finish_turn(&coord, uid, false, wait_until);
                return;
            }
            HintOutcome::AbortTurn => {
                finish_turn(&coord, uid, false, None);
                return;
            }
            HintOutcome::RunDiscovery => {}
        }
    }

    // 4. Capture the exact observation boundary immediately before `discover()`.
    let Some(disc_snap) = begin_discover(&coord, uid, grant.generation, snap.group_generation)
    else {
        finish_turn(&coord, uid, false, None);
        return;
    };
    let Some(discovery) = coord.ops.discover(uid, disc_snap.watcher_healthy).await else {
        clear_cold_start(&coord, uid, grant.generation, disc_snap.cold_start_rev);
        finish_turn(&coord, uid, false, None);
        return;
    };
    settle_ended_session(&coord, uid, grant.generation, &disc_snap, &discovery);
    let (gone, aborted) = mount_discovered(
        &coord,
        uid,
        grant,
        &disc_snap,
        &discovery,
        &mut budget,
        &mut notified_start,
    )
    .await;
    if aborted {
        finish_turn(&coord, uid, false, None);
        return;
    }

    // 5. Commit verification proof (or pending backoff) atomically.
    let wait_until = finalize_discovery(&coord, uid, grant, &disc_snap, discovery, &gone, &budget);
    finish_turn(&coord, uid, budget.exhausted, wait_until);
}

/// Runs any pending unmounts. Returns `Some(requeue)` when the turn should end
/// after cleanup rather than mounting under a grant in the same pass.
async fn run_cleanup_phase(coord: &Coord, uid: u32, snap: &TurnSnapshot) -> Option<bool> {
    if !snap.unmount_batch.is_empty() {
        run_unmount_batch(coord, uid, &snap.unmount_batch).await;
    }
    let (cleanup_remaining, has_grant) = {
        let inner = coord.inner.lock().unwrap();
        inner.uids.get(&uid).map_or((false, false), |s| {
            (!s.unmount_pending.is_empty(), s.grant.is_some())
        })
    };
    if cleanup_remaining || snap.has_pending_unmount {
        Some(!cleanup_remaining && has_grant)
    } else {
        None
    }
}

async fn run_unmount_batch(coord: &Coord, uid: u32, batch: &[Process]) {
    for &proc in batch {
        let liveness_before = {
            let inner = coord.inner.lock().unwrap();
            inner.uids.get(&uid).map_or(0, |s| s.liveness_epoch)
        };
        let outcome = coord.ops.unmount(proc, uid).await;
        let mut inner = coord.inner.lock().unwrap();
        if let Some(state) = inner.uids.get_mut(&uid) {
            state.commit_unmount(proc, outcome, liveness_before, Instant::now());
        }
    }
}

enum HintOutcome {
    WaitPending(Vec<i32>),
    RunDiscovery,
    AbortTurn,
}

async fn probe_hints(
    coord: &Coord,
    uid: u32,
    grant: &Grant,
    snap: &TurnSnapshot,
    budget: &mut TurnBudget,
    notified_start: &mut bool,
) -> HintOutcome {
    let mut pending = Vec::new();
    let mut mounted_any = false;
    for &pid in &snap.pid_hints {
        if !grant_is_live(coord, uid, grant.generation, snap.group_generation) {
            return HintOutcome::AbortTurn;
        }
        match coord.ops.inspect_pid(pid, uid).await {
            Some(PidReadiness::Pending) => pending.push(pid),
            Some(PidReadiness::Ready { process, namespace }) => {
                match admit_mount(
                    coord,
                    uid,
                    grant.generation,
                    snap.group_generation,
                    process,
                    namespace,
                    budget,
                ) {
                    MountAdmission::Proceed => {
                        let outcome = try_mount_one(
                            coord,
                            uid,
                            grant,
                            snap.cold_start_rev,
                            process,
                            namespace,
                            notified_start,
                        )
                        .await;
                        if matches!(outcome, MountOutcome::Mounted | MountOutcome::Had) {
                            mounted_any = true;
                        }
                    }
                    MountAdmission::Skip => {}
                    MountAdmission::BudgetExhausted => return HintOutcome::RunDiscovery,
                    MountAdmission::AbortTurn => return HintOutcome::AbortTurn,
                }
            }
            Some(PidReadiness::Gone | PidReadiness::NativeZygote) => {}
            Some(PidReadiness::Unknown) | None => return HintOutcome::RunDiscovery,
        }
    }
    if !mounted_any && !pending.is_empty() {
        HintOutcome::WaitPending(pending)
    } else {
        HintOutcome::RunDiscovery
    }
}

fn grant_is_live(coord: &Coord, uid: u32, work_gen: u64, group_gen: u64) -> bool {
    let inner = coord.inner.lock().unwrap();
    !inner.shutting_down
        && inner.group_generation == group_gen
        && inner.uids.get(&uid).is_some_and(|s| {
            s.unmount_pending.is_empty() && s.grant.as_ref().map(|g| g.generation) == Some(work_gen)
        })
}

fn begin_discover(
    coord: &Coord,
    uid: u32,
    work_gen: u64,
    group_gen: u64,
) -> Option<DiscoverSnapshot> {
    let mut inner = coord.inner.lock().unwrap();
    if inner.shutting_down || inner.group_generation != group_gen {
        return None;
    }
    let watcher_epoch = inner.watcher_epoch;
    let watcher_healthy = inner.watcher_healthy;
    let state = inner.uids.get_mut(&uid)?;
    if !state.unmount_pending.is_empty()
        || state.grant.as_ref().map(|g| g.generation) != Some(work_gen)
    {
        return None;
    }
    state.running_full_scan = true;
    state.discover_in_progress = true;
    Some(DiscoverSnapshot {
        revision: state.revision,
        group_generation: group_gen,
        watcher_epoch,
        watcher_healthy,
        ensure_seq: state.ensure_seq,
        observed: state.traffic.observed,
        cold_start_rev: state.cold_start.map(|cs| cs.revision),
    })
}

fn admit_mount(
    coord: &Coord,
    uid: u32,
    work_gen: u64,
    group_gen: u64,
    process: Process,
    namespace: Namespace,
    budget: &mut TurnBudget,
) -> MountAdmission {
    let mut inner = coord.inner.lock().unwrap();
    if inner.shutting_down || inner.group_generation != group_gen {
        return MountAdmission::AbortTurn;
    }
    let Some(state) = inner.uids.get_mut(&uid) else {
        return MountAdmission::AbortTurn;
    };
    if !state.unmount_pending.is_empty()
        || state.grant.as_ref().map(|g| g.generation) != Some(work_gen)
    {
        return MountAdmission::AbortTurn;
    }
    if state.known.get(&process) == Some(&namespace) {
        return MountAdmission::Skip;
    }
    let at_capacity = state.known.len() >= MAX_KNOWN_PER_UID
        || (state.indeterminate.len() >= MAX_INDETERMINATE_PER_UID
            && !state.indeterminate.contains_key(&process));
    if at_capacity || state.is_cooling_down(process, namespace, Instant::now()) {
        return MountAdmission::Skip;
    }
    if budget.remaining == 0 {
        budget.exhausted = true;
        return MountAdmission::BudgetExhausted;
    }
    budget.remaining -= 1;
    state.in_flight_mount = Some((work_gen, process));
    MountAdmission::Proceed
}

async fn mount_discovered(
    coord: &Coord,
    uid: u32,
    grant: &Grant,
    snap: &DiscoverSnapshot,
    discovery: &Discovery,
    budget: &mut TurnBudget,
    notified_start: &mut bool,
) -> (BTreeSet<Process>, bool) {
    let mut gone = BTreeSet::new();
    for &(process, namespace) in &discovery.ready {
        match admit_mount(
            coord,
            uid,
            grant.generation,
            snap.group_generation,
            process,
            namespace,
            budget,
        ) {
            MountAdmission::Proceed => {
                let outcome = try_mount_one(
                    coord,
                    uid,
                    grant,
                    snap.cold_start_rev,
                    process,
                    namespace,
                    notified_start,
                )
                .await;
                if outcome == MountOutcome::Gone {
                    gone.insert(process);
                }
            }
            MountAdmission::Skip => {}
            MountAdmission::BudgetExhausted => break,
            MountAdmission::AbortTurn => return (gone, true),
        }
    }
    (gone, false)
}

async fn try_mount_one(
    coord: &Coord,
    uid: u32,
    grant: &Grant,
    cold_start_rev: Option<u64>,
    process: Process,
    namespace: Namespace,
    notified_start: &mut bool,
) -> MountOutcome {
    let outcome = coord.ops.mount(process, uid).await;
    let commit = {
        let mut inner = coord.inner.lock().unwrap();
        let Some(state) = inner.uids.get_mut(&uid) else {
            return outcome;
        };
        let commit = state.commit_mount(
            grant.generation,
            cold_start_rev,
            process,
            namespace,
            outcome,
            Instant::now(),
        );
        if commit.queue_broadcast {
            inner.enqueue_broadcast(uid);
        }
        commit
    };
    if commit.queue_broadcast {
        coord.broadcast_wake.notify_one();
    }
    if commit.grant_early_retry && !*notified_start {
        *notified_start = true;
        coord.notify_early_start(&grant.identity);
    }
    outcome
}

fn clear_cold_start(coord: &Coord, uid: u32, work_gen: u64, cold_start_rev: Option<u64>) {
    let Some(rev) = cold_start_rev else {
        return;
    };
    let mut inner = coord.inner.lock().unwrap();
    if let Some(state) = inner.uids.get_mut(&uid)
        && state.grant.as_ref().map(|g| g.generation) == Some(work_gen)
        && state.cold_start.is_some_and(|cs| cs.revision == rev)
    {
        state.cold_start = None;
    }
}

/// Settles prior-session traffic once a clean discovery for the current state
/// revision confirms all processes from the ended session have exited AND every
/// ended-session observation strictly predates the earliest live process.
fn settle_ended_session(
    coord: &Coord,
    uid: u32,
    work_gen: u64,
    snap: &DiscoverSnapshot,
    discovery: &Discovery,
) {
    if !discovery.complete
        || !discovery.stable
        || !discovery.pending.is_empty()
        || !discovery.unknown.is_empty()
    {
        return;
    }
    let mut inner = coord.inner.lock().unwrap();
    if inner.shutting_down || inner.group_generation != snap.group_generation {
        return;
    }
    let Some(state) = inner.uids.get_mut(&uid) else {
        return;
    };
    if state.grant.as_ref().map(|g| g.generation) != Some(work_gen)
        || state.revision != snap.revision
    {
        return;
    }
    let Some(ended) = state.session_ended else {
        return;
    };
    let live: BTreeSet<Process> = discovery.ready.iter().map(|(p, _)| *p).collect();
    if !state.ended_session_procs.is_disjoint(&live) {
        return;
    }
    // Every process that may have read the old roots has ended.
    if state.newly_until == ended.newly_until {
        state.newly_until = None;
    }
    let min_live_start = discovery.ready.iter().map(|(p, _)| p.start_ticks).min();
    let provably_earlier = match min_live_start {
        None => true,
        Some(min_start) => {
            ended.observed == state.traffic.verified
                || ended
                    .last_observed_tick
                    .is_some_and(|obs_tick| obs_tick < min_start)
        }
    };
    if provably_earlier {
        state.traffic.verified = state
            .traffic
            .verified
            .max(ended.observed.min(snap.observed));
    }
    state.session_ended = None;
    state.ended_session_procs.clear();
}

fn requeue_pending_hints(coord: &Coord, uid: u32, pending_hints: Vec<i32>) -> Option<Instant> {
    let now = Instant::now();
    let mut inner = coord.inner.lock().unwrap();
    let state = inner.uids.get_mut(&uid)?;
    let deadline = state.probe_deadline?;
    if now >= deadline {
        state.prune_expired_early(now);
        state.probe_deadline = None;
        state.pending_step = 0;
        return None;
    }
    if state.full_scan || state.pid_hints.len() + pending_hints.len() > MAX_HINTS_PER_UID {
        state.pid_hints.clear();
        state.full_scan = true;
    } else {
        for pid in pending_hints {
            state.pid_hints.insert(pid);
        }
    }
    let delay = state.next_pending_delay();
    Some((now + delay).min(deadline))
}

fn finalize_discovery(
    coord: &Coord,
    uid: u32,
    grant: &Grant,
    snap: &DiscoverSnapshot,
    discovery: Discovery,
    gone: &BTreeSet<Process>,
    budget: &TurnBudget,
) -> Option<Instant> {
    let now = Instant::now();
    let mut inner = coord.inner.lock().unwrap();
    let group_gen = inner.group_generation;
    let watcher_epoch = inner.watcher_epoch;
    let next_proof = inner.next_proof_id.wrapping_add(1).max(1);
    if inner.shutting_down {
        return None;
    }
    let state = inner.uids.get_mut(&uid)?;
    if !state.unmount_pending.is_empty()
        || state.grant.as_ref().map(|g| g.generation) != Some(grant.generation)
    {
        return None;
    }

    let live_ready: Vec<(Process, Namespace)> = discovery
        .ready
        .into_iter()
        .filter(|(proc, _)| !gone.contains(proc))
        .collect();
    let clean_scan = discovery.complete
        && discovery.stable
        && discovery.pending.is_empty()
        && discovery.unknown.is_empty();
    let same_epoch = state.revision == snap.revision && group_gen == snap.group_generation;
    if clean_scan && same_epoch {
        prune_exited(state, &live_ready);
    }

    let stable = same_epoch && !budget.exhausted;
    if clean_scan
        && stable
        && !live_ready.is_empty()
        && live_ready
            .iter()
            .all(|(proc, ns)| state.known.get(proc) == Some(ns))
    {
        // Publish proof for waiters up to `snap.ensure_seq` even if newer traffic
        // marked `dirty` for a follow-up scan; omit the anchor when `dirty` so
        // new connections do not bypass the follow-up scan.
        let anchor = (!state.dirty && watcher_epoch == snap.watcher_epoch)
            .then_some(discovery.cache_anchor)
            .flatten();
        state.verified = Some(Verified {
            proof_id: next_proof,
            generation: grant.generation,
            revision: snap.revision,
            group_generation: snap.group_generation,
            watcher_epoch,
            covered_ensure_seq: snap.ensure_seq,
            covered_observation: snap.observed,
            anchor,
        });
        state.traffic.verified = state.traffic.verified.max(snap.observed);
        state.early_pids.clear();
        state.cold_start = None;
        state.probe_deadline = None;
        state.pending_step = 0;
        inner.next_proof_id = next_proof;
        return None;
    }

    let confirmed_empty = clean_scan && live_ready.is_empty();
    if confirmed_empty && stable && !state.dirty {
        state.verified = None;
        state.traffic.verified = state.traffic.verified.max(snap.observed);
        state.session_ended = None;
        state.ended_session_procs.clear();
        state.newly_until = None;
    }
    next_probe_deadline(state, &discovery.pending, confirmed_empty, now)
}

fn prune_exited(state: &mut UidState, live_ready: &[(Process, Namespace)]) {
    let live_pairs: BTreeSet<(Process, Namespace)> = live_ready.iter().copied().collect();
    let live_procs: BTreeSet<Process> = live_ready.iter().map(|(p, _)| *p).collect();
    state
        .known
        .retain(|proc, ns| live_pairs.contains(&(*proc, *ns)));
    state.failed_procs.retain(|key, _| live_pairs.contains(key));
    state
        .indeterminate
        .retain(|proc, _| live_procs.contains(proc));
    state
        .ended_session_procs
        .retain(|proc| live_procs.contains(proc));
}

fn next_probe_deadline(
    state: &mut UidState,
    pending: &[i32],
    confirmed_empty: bool,
    now: Instant,
) -> Option<Instant> {
    state.prune_expired_early(now);
    let has_active_probe = state.probe_deadline.is_some_and(|deadline| now < deadline);
    let needs_probe = !pending.is_empty() || (confirmed_empty && has_active_probe);
    if needs_probe
        && let Some(deadline) = state.probe_deadline
        && now < deadline
    {
        let delay = state.next_pending_delay();
        return Some((now + delay).min(deadline));
    }
    if state.probe_deadline.is_some_and(|deadline| now >= deadline) {
        state.probe_deadline = None;
        state.pending_step = 0;
    }
    None
}

fn finish_turn(coord: &Coord, uid: u32, more_work: bool, wait_until: Option<Instant>) {
    let mut should_wake = false;
    {
        let mut inner = coord.inner.lock().unwrap();
        let shutting_down = inner.shutting_down;
        if let Some(state) = inner.uids.get_mut(&uid) {
            state.in_flight_mount = None;
            state.running_full_scan = false;
            state.discover_in_progress = false;
            let now = Instant::now();
            let unmount_ready = state.has_due_unmount(now);
            let unmount_wait = state.earliest_unmount_retry();

            if unmount_ready || (!shutting_down && (state.dirty || more_work)) {
                state.work = Work::Queued;
                inner.ready_queue.push_back(uid);
                should_wake = true;
            } else if let Some(until) = if shutting_down {
                unmount_wait
            } else {
                earliest(wait_until, unmount_wait)
            } {
                state.work = Work::Waiting { until };
                inner.waiting_uids.insert(uid);
                should_wake = true;
            } else {
                state.work = Work::Idle;
            }
            if let Some(state) = inner.uids.get_mut(&uid) {
                state.notify_waiters();
            }
        }
        inner.prune_idle_uids();
    }
    if should_wake {
        coord.wake.notify_one();
    }
}

fn earliest(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}
