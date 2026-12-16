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

//! Bounded asynchronous `ACTION_TRUST_STORE_CHANGED` broadcaster.
//!
//! Keeps running and pending notifications separate so a new grant generation
//! is never swallowed by an in-flight broadcast for an older generation,
//! re-checks authorization before every package in a shared UID, and starts
//! `SETTLE_TIME` after a late notification finishes.

use std::sync::Arc;

use tokio::task::JoinSet;
use tokio::time::Instant;

use super::coord::{Coord, CoordState, resolve_group_members};
use super::state::{RunningBroadcast, SETTLE_TIME};

const MAX_BROADCAST_WORKERS: usize = 2;

struct BroadcastJob {
    uid: u32,
    generation: u64,
    late: bool,
    identity: Arc<str>,
}

pub async fn run_broadcaster(coord: Arc<Coord>) {
    let mut workers: JoinSet<()> = JoinSet::new();
    let mut shutdown_rx = coord.shutdown_tx.subscribe();
    loop {
        // Register wake interest BEFORE locking so concurrent wakeups are never lost.
        let notified = coord.broadcast_wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let shutting_down = {
            let mut inner = coord.inner.lock().unwrap();
            if !inner.shutting_down {
                while workers.len() < MAX_BROADCAST_WORKERS {
                    let Some(job) = pop_broadcast_job(&mut inner) else {
                        break;
                    };
                    let coord = coord.clone();
                    workers.spawn(async move { send_broadcast(coord, job).await });
                }
            }
            inner.shutting_down
        };

        if shutting_down && workers.is_empty() {
            break;
        }

        tokio::select! {
            Some(_) = workers.join_next(), if !workers.is_empty() => {}
            _ = shutdown_rx.changed(), if !shutting_down => {}
            _ = &mut notified, if !shutting_down => {}
        }
    }
}

fn pop_broadcast_job(inner: &mut CoordState) -> Option<BroadcastJob> {
    while let Some(uid) = inner.broadcast_queue.pop_front() {
        inner.broadcast_queued.remove(&uid);
        let Some(state) = inner.uids.get_mut(&uid) else {
            continue;
        };
        if state.broadcast_running.is_some() {
            continue;
        }
        let Some(pending) = state.broadcast_pending.take() else {
            continue;
        };
        let Some(grant) = state
            .grant
            .as_ref()
            .filter(|grant| grant.generation == pending.generation)
        else {
            continue;
        };
        let identity = grant.identity.clone();
        state.broadcast_running = Some(RunningBroadcast {
            generation: pending.generation,
            late: pending.late,
        });
        return Some(BroadcastJob {
            uid,
            generation: pending.generation,
            late: pending.late,
            identity,
        });
    }
    None
}

async fn send_broadcast(coord: Arc<Coord>, job: BroadcastJob) {
    let (mut expected_group_gen, packages) = if job.identity.starts_with('@') {
        let gen_before = coord.inner.lock().unwrap().group_generation;
        match resolve_group_members(&coord, job.uid, job.identity.to_string()).await {
            Some((group_gen, members)) => (Some(group_gen), Some(members)),
            None => (Some(gen_before), None),
        }
    } else {
        (None, Some(Arc::from([job.identity.to_string()])))
    };

    let mut group_changed = false;
    if let Some(packages) = packages {
        for package in packages.iter() {
            let (still_valid, stale_group) = {
                let inner = coord.inner.lock().unwrap();
                let valid = !inner.shutting_down
                    && inner
                        .uids
                        .get(&job.uid)
                        .and_then(|s| s.grant.as_ref())
                        .is_some_and(|g| g.generation == job.generation);
                let stale = expected_group_gen.is_some_and(|g| inner.group_generation != g);
                (valid, stale)
            };
            if !still_valid {
                expected_group_gen = None;
                break;
            }
            if stale_group {
                group_changed = true;
                break;
            }
            coord.ops.broadcast_package(package.clone()).await;
        }
    }

    let requeued = finish_broadcast(&coord, job, expected_group_gen, group_changed);
    if requeued {
        coord.broadcast_wake.notify_one();
    }
}

fn finish_broadcast(
    coord: &Coord,
    job: BroadcastJob,
    expected_group_gen: Option<u64>,
    group_changed: bool,
) -> bool {
    let mut inner = coord.inner.lock().unwrap();
    let shutting_down = inner.shutting_down;
    let stale_group =
        group_changed || expected_group_gen.is_some_and(|g| inner.group_generation != g);
    let mut requeue = false;
    if let Some(state) = inner.uids.get_mut(&job.uid) {
        let still_same_grant = state
            .grant
            .as_ref()
            .is_some_and(|g| g.generation == job.generation);
        let was_late = state
            .broadcast_running
            .take()
            .is_some_and(|running| running.late);
        if stale_group && still_same_grant && !shutting_down {
            let _ = state.queue_broadcast(job.generation, job.late || was_late);
        } else if still_same_grant && (job.late || was_late) {
            // Give the app a full SETTLE_TIME after the late notification finishes.
            state.extend_settle(Instant::now() + SETTLE_TIME);
        }
        if !shutting_down && let Some(pending) = state.broadcast_pending {
            if state
                .grant
                .as_ref()
                .is_some_and(|g| g.generation == pending.generation)
            {
                requeue = true;
            } else {
                state.broadcast_pending = None;
            }
        }
        state.notify_waiters();
    }
    if requeue {
        inner.enqueue_broadcast(job.uid);
    }
    inner.prune_idle_uids();
    requeue
}
