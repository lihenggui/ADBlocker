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

//! Pure per-UID trust state machine without I/O.
//!
//! Separates authorization (`Grant`), actual mounted processes (`known`),
//! verified trust proof (`Verified`), and connection observation order
//! (`Traffic`) so start events, connections, revocations, and retries all
//! converge on one consistent state per UID.

mod types;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use abd_engine::mitm::Trusting;
use tokio::sync::watch;
use tokio::time::Instant;

pub use self::types::*;
use super::runner::{MountOutcome, UnmountOutcome};
use crate::processes::{Namespace, Process};

struct VersionChannel(watch::Sender<u64>);

impl Default for VersionChannel {
    fn default() -> Self {
        Self(watch::channel(0).0)
    }
}

#[derive(Default)]
pub struct UidState {
    pub grant: Option<Grant>,
    pub revision: u64,
    pub known: BTreeMap<Process, Namespace>,
    pub indeterminate: BTreeMap<Process, Option<Namespace>>,
    pub unmount_pending: BTreeMap<Process, PendingUnmount>,
    pub unmount_order: u64,
    pub liveness_epoch: u64,
    pub last_cleanup_probe: Option<Instant>,
    pub in_flight_mount: Option<(u64, Process)>,
    pub verified: Option<Verified>,
    pub traffic: Traffic,
    pub session_ended: Option<EndedSession>,
    pub ended_session_procs: BTreeSet<Process>,
    pub ensure_seq: u64,
    pub discover_in_progress: bool,
    pub newly_until: Option<Instant>,
    pub settle_until: Option<Instant>,
    pub work: Work,
    pub running_full_scan: bool,
    pub dirty: bool,
    pub pid_hints: BTreeSet<i32>,
    pub full_scan: bool,
    pub early_pids: BTreeMap<i32, Instant>,
    pub cold_start: Option<ColdStart>,
    pub probe_deadline: Option<Instant>,
    pub pending_step: usize,
    pub failed_procs: BTreeMap<(Process, Namespace), FailureCooldown>,
    pub uid_fail_window_start: Option<Instant>,
    pub uid_fail_count: u32,
    pub broadcast_pending: Option<PendingBroadcast>,
    pub broadcast_running: Option<RunningBroadcast>,
    pub state_version: u64,
    version_tx: VersionChannel,
}

impl UidState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.version_tx.0.subscribe()
    }

    #[cfg(test)]
    pub fn waiter_count(&self) -> usize {
        self.version_tx.0.receiver_count()
    }

    pub fn notify_waiters(&mut self) {
        self.state_version = self.state_version.wrapping_add(1);
        let _ = self.version_tx.0.send(self.state_version);
    }

    pub fn is_settling(&self, now: Instant) -> bool {
        let cur_gen = self.grant.as_ref().map(|g| g.generation);
        let late_broadcast_pending = self
            .broadcast_pending
            .is_some_and(|b| b.late && Some(b.generation) == cur_gen)
            || self
                .broadcast_running
                .is_some_and(|b| b.late && Some(b.generation) == cur_gen);
        late_broadcast_pending || self.settle_until.is_some_and(|until| now < until)
    }

    pub fn trusting_now(&self, now: Instant) -> Trusting {
        if self.grant.is_none() || !self.unmount_pending.is_empty() || self.is_settling(now) {
            return Trusting::No;
        }
        if self.newly_until.is_some_and(|until| now < until) {
            Trusting::Newly
        } else {
            Trusting::Yes
        }
    }

    pub fn extend_newly(&mut self, until: Instant) {
        self.newly_until = Some(self.newly_until.map_or(until, |cur| cur.max(until)));
    }

    pub fn extend_settle(&mut self, until: Instant) {
        self.settle_until = Some(self.settle_until.map_or(until, |cur| cur.max(until)));
    }

    pub fn apply_grant(
        &mut self,
        identity: Option<Arc<str>>,
        next_generation: &mut u64,
    ) -> GrantChange {
        let same = match (&self.grant, &identity) {
            (Some(cur), Some(new_id)) => cur.identity == *new_id,
            (None, None) => true,
            _ => false,
        };
        if same {
            return GrantChange {
                changed: false,
                needs_cleanup: false,
            };
        }
        self.reset_grant_state();
        self.move_mounts_to_cleanup();
        self.grant = identity.map(|identity| {
            *next_generation = next_generation.wrapping_add(1).max(1);
            Grant {
                identity,
                generation: *next_generation,
            }
        });
        if self.grant.is_some() {
            self.bump_liveness();
        }
        self.notify_waiters();
        GrantChange {
            changed: true,
            needs_cleanup: !self.unmount_pending.is_empty() || self.has_stale_in_flight_mount(),
        }
    }

    fn reset_grant_state(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.verified = None;
        self.early_pids.clear();
        self.cold_start = None;
        self.probe_deadline = None;
        self.pending_step = 0;
        self.pid_hints.clear();
        self.full_scan = false;
        self.failed_procs.clear();
        self.uid_fail_window_start = None;
        self.uid_fail_count = 0;
        self.newly_until = None;
        self.settle_until = None;
        self.traffic = Traffic::default();
        self.session_ended = None;
        self.ended_session_procs.clear();
        self.cancel_broadcast();
    }

    fn next_unmount_order(&mut self) -> u64 {
        self.unmount_order = self.unmount_order.wrapping_add(1);
        self.unmount_order
    }

    fn queue_unmount(&mut self, proc: Process) {
        let order = self.next_unmount_order();
        self.unmount_pending.insert(
            proc,
            PendingUnmount {
                order,
                ..PendingUnmount::default()
            },
        );
    }

    fn move_mounts_to_cleanup(&mut self) {
        let pending: Vec<Process> = std::mem::take(&mut self.known)
            .into_keys()
            .chain(
                std::mem::take(&mut self.indeterminate)
                    .into_iter()
                    .filter_map(|(proc, ns)| ns.map(|_| proc)),
            )
            .collect();
        for proc in pending {
            self.queue_unmount(proc);
        }
    }

    pub fn observe_connection(&mut self, tick: Option<u64>) {
        if self.grant.is_none() {
            return;
        }
        let had_unverified = self.traffic.observed != self.traffic.verified;
        self.traffic.observed = self.traffic.observed.wrapping_add(1);
        self.traffic.last_observed_tick =
            if had_unverified && self.traffic.last_observed_tick.is_none() {
                // Keep unknown tick sticky while unverified observations exist.
                None
            } else {
                match (had_unverified, self.traffic.last_observed_tick, tick) {
                    (true, Some(cur), Some(now_tick)) => Some(cur.max(now_tick)),
                    (_, _, now_tick) => now_tick,
                }
            };
    }

    pub fn prune_expired_early(&mut self, now: Instant) {
        self.early_pids.retain(|_, deadline| now < *deadline);
        if self.cold_start.is_some_and(|cs| now >= cs.deadline) {
            self.cold_start = None;
        }
    }

    pub fn on_start_event(&mut self, pid: Option<i32>, now: Instant) -> bool {
        if self.grant.is_none() {
            return false;
        }
        self.bump_liveness();
        self.prune_expired_early(now);
        self.revision = self.revision.wrapping_add(1);
        self.verified = None;
        let deadline = now + START_BUDGET;
        self.probe_deadline = Some(
            self.probe_deadline
                .map_or(deadline, |cur| cur.max(deadline)),
        );
        self.pending_step = 0;
        match pid {
            Some(pid) => {
                if !self.early_pids.contains_key(&pid) && self.early_pids.len() < MAX_HINTS_PER_UID
                {
                    self.early_pids.insert(pid, deadline);
                }
                if !self.full_scan && self.pid_hints.len() < MAX_HINTS_PER_UID {
                    self.pid_hints.insert(pid);
                } else {
                    self.pid_hints.clear();
                    self.full_scan = true;
                }
            }
            None => {
                // Only treat a newly-created `uid_<uid>` directory as an early
                // cold start when this UID has no known live processes (or the
                // previous session already ended via `UidGone`).
                let no_live_session = (self.known.is_empty() && self.indeterminate.is_empty())
                    || self.session_ended.is_some();
                if no_live_session {
                    self.cold_start = Some(ColdStart {
                        revision: self.revision,
                        deadline,
                    });
                }
                self.pid_hints.clear();
                self.full_scan = true;
            }
        }
        true
    }

    /// Conservative discovery for a newly-selected UID that already has a
    /// cgroup directory: probes `Pending` processes with a bounded budget,
    /// without granting early-mount eligibility.
    pub fn on_existing(&mut self, now: Instant) -> bool {
        if self.grant.is_none() {
            return false;
        }
        self.bump_liveness();
        self.revision = self.revision.wrapping_add(1);
        self.verified = None;
        self.early_pids.clear();
        self.cold_start = None;
        self.arm_conservative_probe(now);
        true
    }

    /// Arms a bounded conservative probe budget without altering any early
    /// start eligibility that may have arrived concurrently.
    pub fn arm_conservative_probe(&mut self, now: Instant) {
        let deadline = now + START_BUDGET;
        self.probe_deadline = Some(
            self.probe_deadline
                .map_or(deadline, |cur| cur.max(deadline)),
        );
        self.pending_step = 0;
        self.full_scan = true;
        self.pid_hints.clear();
    }

    /// Records the end of a process session (`IN_IGNORED` on `uid_<uid>`) so a
    /// rapid restart in the same batch can settle prior-session traffic once
    /// old processes are confirmed gone and observations predate new processes.
    pub fn on_uid_gone(&mut self) -> bool {
        if self.grant.is_none() {
            return false;
        }
        self.bump_liveness();
        let has_prior = !self.known.is_empty()
            || !self.indeterminate.is_empty()
            || self.traffic.observed != self.traffic.verified
            || self.verified.is_some()
            || !self.unmount_pending.is_empty();
        if !has_prior {
            return false;
        }
        let added = self
            .known
            .keys()
            .chain(self.indeterminate.keys())
            .filter(|p| !self.ended_session_procs.contains(p))
            .count();
        if self.ended_session_procs.len() + added > MAX_ENDED_PROCS_PER_UID {
            // Bound exceeded: conservatively refuse to settle prior traffic.
            self.session_ended = None;
            self.ended_session_procs.clear();
        } else {
            self.session_ended = Some(EndedSession {
                observed: self.traffic.observed,
                last_observed_tick: self.traffic.last_observed_tick,
                newly_until: self.newly_until,
            });
            self.ended_session_procs.extend(self.known.keys().copied());
            self.ended_session_procs
                .extend(self.indeterminate.keys().copied());
        }
        self.revision = self.revision.wrapping_add(1);
        self.verified = None;
        self.early_pids.clear();
        self.cold_start = None;
        self.full_scan = true;
        self.pid_hints.clear();
        true
    }

    pub fn on_watcher_overflow(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.verified = None;
        self.early_pids.clear();
        self.cold_start = None;
        self.full_scan = true;
        self.pid_hints.clear();
        self.notify_waiters();
    }

    pub fn on_group_invalidation(&mut self) {
        self.verified = None;
        self.notify_waiters();
    }

    pub fn is_cooling_down(&self, proc: Process, ns: Namespace, now: Instant) -> bool {
        if self
            .failed_procs
            .get(&(proc, ns))
            .is_some_and(|cd| now < cd.until)
        {
            return true;
        }
        self.uid_fail_window_start
            .is_some_and(|start| now.duration_since(start) < UID_FAIL_WINDOW)
            && self.uid_fail_count >= UID_FAIL_LIMIT
    }

    pub fn record_failure(&mut self, proc: Process, ns: Namespace, now: Instant) {
        let attempts = self
            .failed_procs
            .get(&(proc, ns))
            .map_or(0, |cd| cd.attempts.saturating_add(1));
        let delay = FAIL_BACKOFFS[(attempts as usize).min(FAIL_BACKOFFS.len() - 1)];
        if self.failed_procs.len() >= MAX_FAILED_PER_UID
            && !self.failed_procs.contains_key(&(proc, ns))
        {
            self.failed_procs.retain(|_, cd| now < cd.until);
            if self.failed_procs.len() >= MAX_FAILED_PER_UID
                && let Some(first) = self.failed_procs.keys().next().copied()
            {
                self.failed_procs.remove(&first);
            }
        }
        self.failed_procs.insert(
            (proc, ns),
            FailureCooldown {
                attempts,
                until: now + delay,
            },
        );
        match self.uid_fail_window_start {
            Some(start) if now.duration_since(start) < UID_FAIL_WINDOW => {
                self.uid_fail_count = self.uid_fail_count.saturating_add(1);
            }
            _ => {
                self.uid_fail_window_start = Some(now);
                self.uid_fail_count = 1;
            }
        }
    }

    pub fn commit_mount(
        &mut self,
        work_gen: u64,
        cold_start_rev: Option<u64>,
        proc: Process,
        ns: Namespace,
        outcome: MountOutcome,
        now: Instant,
    ) -> MountCommit {
        self.in_flight_mount = None;
        if self.grant.as_ref().map(|g| g.generation) != Some(work_gen) {
            return self.commit_stale_mount(proc, outcome);
        }
        match outcome {
            MountOutcome::Mounted => self.commit_mounted(work_gen, cold_start_rev, proc, ns, now),
            MountOutcome::Had => self.commit_had(work_gen, proc, ns, now),
            MountOutcome::Gone => {
                self.known.remove(&proc);
                self.indeterminate.remove(&proc);
                self.failed_procs.remove(&(proc, ns));
                self.early_pids.remove(&proc.pid);
                MountCommit::NONE
            }
            MountOutcome::Failed => {
                self.record_failure(proc, ns, now);
                MountCommit::NONE
            }
            MountOutcome::Indeterminate => {
                if self.indeterminate.len() < MAX_INDETERMINATE_PER_UID
                    || self.indeterminate.contains_key(&proc)
                {
                    self.indeterminate.insert(proc, Some(ns));
                }
                self.record_failure(proc, ns, now);
                MountCommit::NONE
            }
        }
    }

    fn commit_stale_mount(&mut self, proc: Process, outcome: MountOutcome) -> MountCommit {
        if matches!(
            outcome,
            MountOutcome::Mounted | MountOutcome::Had | MountOutcome::Indeterminate
        ) {
            self.known.remove(&proc);
            self.verified = None;
            self.queue_unmount(proc);
        }
        MountCommit::NONE
    }

    fn commit_mounted(
        &mut self,
        work_gen: u64,
        cold_start_rev: Option<u64>,
        proc: Process,
        ns: Namespace,
        now: Instant,
    ) -> MountCommit {
        self.indeterminate.remove(&proc);
        self.failed_procs.remove(&(proc, ns));
        self.known.insert(proc, ns);
        let early_pid = self
            .early_pids
            .remove(&proc.pid)
            .is_some_and(|deadline| now < deadline);
        let early_cold = cold_start_rev.is_some()
            && self
                .cold_start
                .is_some_and(|cs| Some(cs.revision) == cold_start_rev && now < cs.deadline);
        let early_proc = early_pid || early_cold;
        let late = !early_proc || self.traffic.observed != self.traffic.verified;
        if late {
            self.extend_newly(now + NEW_TIME);
            self.extend_settle(now + SETTLE_TIME);
        }
        let queue_broadcast = self.queue_broadcast(work_gen, late);
        MountCommit {
            grant_early_retry: !late,
            queue_broadcast,
        }
    }

    fn commit_had(
        &mut self,
        work_gen: u64,
        proc: Process,
        ns: Namespace,
        now: Instant,
    ) -> MountCommit {
        self.failed_procs.remove(&(proc, ns));
        self.early_pids.remove(&proc.pid);
        self.known.insert(proc, ns);
        if self.indeterminate.remove(&proc).is_some() {
            // Previous helper timed out/crashed and now mounts exist:
            // recover conservatively as a late mount with no pin retry.
            self.extend_newly(now + NEW_TIME);
            self.extend_settle(now + SETTLE_TIME);
            let queue_broadcast = self.queue_broadcast(work_gen, true);
            return MountCommit {
                grant_early_retry: false,
                queue_broadcast,
            };
        }
        MountCommit::NONE
    }

    /// Selects up to `limit` due pending unmounts, prioritizing fewest attempts
    /// and FIFO order within the same attempt count so re-armed entries rotate
    /// behind entries that have not yet been tried.
    pub fn select_unmount_batch(&self, now: Instant, limit: usize) -> Vec<Process> {
        let mut eligible: Vec<(u8, u64, Process)> = self
            .unmount_pending
            .iter()
            .filter(|(_, entry)| {
                entry.attempts < MAX_UNMOUNT_RETRIES
                    && entry.retry_at.is_none_or(|until| now >= until)
            })
            .map(|(&proc, entry)| (entry.attempts, entry.order, proc))
            .collect();
        eligible.sort_unstable();
        eligible
            .into_iter()
            .take(limit)
            .map(|(_, _, p)| p)
            .collect()
    }

    pub fn has_due_unmount(&self, now: Instant) -> bool {
        self.unmount_pending.values().any(|entry| {
            entry.attempts < MAX_UNMOUNT_RETRIES && entry.retry_at.is_none_or(|until| now >= until)
        })
    }

    pub fn earliest_unmount_retry(&self) -> Option<Instant> {
        self.unmount_pending
            .values()
            .filter(|entry| entry.attempts < MAX_UNMOUNT_RETRIES)
            .filter_map(|entry| entry.retry_at)
            .min()
    }

    pub fn has_retryable_unmount(&self) -> bool {
        self.unmount_pending
            .values()
            .any(|entry| entry.attempts < MAX_UNMOUNT_RETRIES)
    }

    pub fn has_stale_in_flight_mount(&self) -> bool {
        self.in_flight_mount
            .is_some_and(|(gen_id, _)| self.grant.as_ref().map(|g| g.generation) != Some(gen_id))
    }

    pub fn remaining_revoked_mounts(&self) -> usize {
        let stale_extra = self.in_flight_mount.is_some_and(|(gen_id, proc)| {
            self.grant.as_ref().map(|g| g.generation) != Some(gen_id)
                && !self.unmount_pending.contains_key(&proc)
        });
        self.unmount_pending.len() + usize::from(stale_extra)
    }

    /// Advances `liveness_epoch` and grants one bounded liveness/unmount
    /// re-check for previously exhausted cleanup entries so an exited old
    /// process cannot permanently wedge a UID.
    pub fn bump_liveness(&mut self) {
        self.liveness_epoch = self.liveness_epoch.wrapping_add(1).max(1);
        let epoch = self.liveness_epoch;
        let mut order = self.unmount_order;
        for entry in self.unmount_pending.values_mut() {
            if entry.attempts >= MAX_UNMOUNT_RETRIES {
                order = order.wrapping_add(1);
                entry.attempts = MAX_UNMOUNT_RETRIES.saturating_sub(1);
                entry.retry_at = None;
                entry.rearmed_epoch = epoch;
                entry.order = order;
            }
        }
        self.unmount_order = order;
    }

    /// Rate-limits traffic-driven liveness re-checks for exhausted unmount
    /// entries when no cgroup watcher is available (zero idle timers).
    pub fn maybe_rearm_exhausted_on_traffic(&mut self, now: Instant) -> bool {
        let ready = self.grant.is_some()
            && !self.unmount_pending.is_empty()
            && !self.has_retryable_unmount()
            && self.work == Work::Idle
            && self
                .last_cleanup_probe
                .is_none_or(|last| now.duration_since(last) >= EXHAUSTED_CLEANUP_PROBE_COOLDOWN);
        if !ready {
            return false;
        }
        self.last_cleanup_probe = Some(now);
        self.bump_liveness();
        true
    }

    pub fn reset_unmount_retries(&mut self) {
        for entry in self.unmount_pending.values_mut() {
            entry.attempts = 0;
            entry.retry_at = None;
            entry.rearmed_epoch = 0;
        }
    }

    pub fn commit_unmount(
        &mut self,
        proc: Process,
        outcome: UnmountOutcome,
        liveness_before: u64,
        now: Instant,
    ) {
        match outcome {
            UnmountOutcome::Absent | UnmountOutcome::Gone => {
                self.unmount_pending.remove(&proc);
                if self.known.remove(&proc).is_some() {
                    self.verified = None;
                }
                self.indeterminate.remove(&proc);
            }
            UnmountOutcome::StillMounted | UnmountOutcome::Failed => {
                let next_order = self.next_unmount_order();
                if let Some(entry) = self.unmount_pending.get_mut(&proc) {
                    entry.attempts = entry.attempts.saturating_add(1);
                    entry.order = next_order;
                    if entry.attempts >= MAX_UNMOUNT_RETRIES
                        && self.liveness_epoch != liveness_before
                        && entry.rearmed_epoch != self.liveness_epoch
                    {
                        entry.attempts = MAX_UNMOUNT_RETRIES.saturating_sub(1);
                        entry.rearmed_epoch = self.liveness_epoch;
                        entry.retry_at = None;
                    } else {
                        entry.retry_at = (entry.attempts < MAX_UNMOUNT_RETRIES)
                            .then_some(now + UNMOUNT_RETRY_BACKOFF);
                    }
                }
            }
        }
    }

    pub fn queue_broadcast(&mut self, generation: u64, late: bool) -> bool {
        let was_pending = self.broadcast_pending.is_some();
        let merged_late = match self.broadcast_pending {
            Some(cur) if cur.generation == generation => cur.late || late,
            _ => late,
        };
        self.broadcast_pending = Some(PendingBroadcast {
            generation,
            late: merged_late,
        });
        // Only push to the broadcaster queue when nothing is already running or queued.
        !was_pending && self.broadcast_running.is_none()
    }

    pub fn cancel_broadcast(&mut self) {
        self.broadcast_pending = None;
    }

    pub fn next_pending_delay(&mut self) -> Duration {
        let step = self.pending_step.min(PENDING_BACKOFFS.len() - 1);
        self.pending_step = self.pending_step.saturating_add(1);
        PENDING_BACKOFFS[step]
    }

    pub fn can_prune_entry(&self) -> bool {
        self.grant.is_none()
            && self.known.is_empty()
            && self.indeterminate.is_empty()
            && self.unmount_pending.is_empty()
            && self.in_flight_mount.is_none()
            && self.work == Work::Idle
            && self.broadcast_pending.is_none()
            && self.broadcast_running.is_none()
            && self.version_tx.0.receiver_count() == 0
    }
}
