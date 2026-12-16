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

//! Shared coordinator state and queues accessed by `mounts`, `scheduler`, and `broadcast`.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use super::runner::MountOps;
use super::state::{UidState, Work};

const MAX_CACHED_GROUPS: usize = 1024;

pub type TrustingCallback = Arc<dyn Fn(&str) + Send + Sync>;

pub struct Coord {
    pub ops: Arc<dyn MountOps>,
    pub trusting: Mutex<TrustingCallback>,
    pub inner: Mutex<CoordState>,
    pub wake: Notify,
    pub broadcast_wake: Notify,
    pub shutdown_tx: watch::Sender<bool>,
    pub wanted_tx: watch::Sender<Arc<BTreeSet<u32>>>,
}

impl Coord {
    pub fn notify_early_start(&self, identity: &str) {
        let cb = self.trusting.lock().unwrap().clone();
        cb(identity);
    }
}

pub struct CoordState {
    pub uids: HashMap<u32, UidState>,
    pub ready_queue: VecDeque<u32>,
    pub waiting_uids: BTreeSet<u32>,
    pub broadcast_queue: VecDeque<u32>,
    pub broadcast_queued: BTreeSet<u32>,
    pub next_generation: u64,
    pub next_proof_id: u64,
    pub group_generation: u64,
    pub watcher_epoch: u64,
    pub group_members: HashMap<u32, (String, Arc<[String]>)>,
    pub watcher_healthy: bool,
    pub shutting_down: bool,
}

impl CoordState {
    pub fn new() -> Self {
        Self {
            uids: HashMap::new(),
            ready_queue: VecDeque::new(),
            waiting_uids: BTreeSet::new(),
            broadcast_queue: VecDeque::new(),
            broadcast_queued: BTreeSet::new(),
            next_generation: 0,
            next_proof_id: 0,
            group_generation: 0,
            watcher_epoch: 0,
            group_members: HashMap::new(),
            watcher_healthy: false,
            shutting_down: false,
        }
    }

    pub fn enqueue_uid(&mut self, uid: u32) -> bool {
        if self.shutting_down {
            return false;
        }
        let Some(state) = self.uids.get_mut(&uid) else {
            return false;
        };
        match state.work {
            Work::Idle => {
                state.work = Work::Queued;
                self.ready_queue.push_back(uid);
                true
            }
            Work::Waiting { .. } => {
                self.waiting_uids.remove(&uid);
                state.work = Work::Queued;
                self.ready_queue.push_back(uid);
                true
            }
            Work::Queued => false,
            Work::Running => {
                state.dirty = true;
                false
            }
        }
    }

    pub fn enqueue_broadcast(&mut self, uid: u32) {
        if !self.shutting_down && self.broadcast_queued.insert(uid) {
            self.broadcast_queue.push_back(uid);
        }
    }

    pub fn wanted_uids(&self) -> Arc<BTreeSet<u32>> {
        Arc::new(
            self.uids
                .iter()
                .filter_map(|(&uid, state)| state.grant.is_some().then_some(uid))
                .collect(),
        )
    }

    pub fn promote_due_waiters(&mut self, now: Instant) {
        let due: Vec<u32> = self
            .waiting_uids
            .iter()
            .copied()
            .filter(|uid| {
                self.uids
                    .get(uid)
                    .is_some_and(|s| matches!(s.work, Work::Waiting { until } if until <= now))
            })
            .collect();
        for uid in due {
            self.waiting_uids.remove(&uid);
            if let Some(state) = self.uids.get_mut(&uid) {
                state.work = Work::Queued;
                self.ready_queue.push_back(uid);
            }
        }
    }

    pub fn pop_ready(&mut self) -> Option<u32> {
        while let Some(uid) = self.ready_queue.pop_front() {
            if let Some(state) = self.uids.get_mut(&uid)
                && state.work == Work::Queued
            {
                state.work = Work::Running;
                return Some(uid);
            }
        }
        None
    }

    pub fn earliest_wait(&self) -> Option<Instant> {
        self.waiting_uids
            .iter()
            .filter_map(|uid| match self.uids.get(uid)?.work {
                Work::Waiting { until } => Some(until),
                _ => None,
            })
            .min()
    }

    pub fn prune_idle_uids(&mut self) {
        self.uids.retain(|_, state| !state.can_prune_entry());
    }
}

pub async fn resolve_group_members(
    coord: &Coord,
    uid: u32,
    group: String,
) -> Option<(u64, Arc<[String]>)> {
    let generation = {
        let inner = coord.inner.lock().unwrap();
        if let Some((name, members)) = inner.group_members.get(&uid)
            && name == &group
        {
            return Some((inner.group_generation, members.clone()));
        }
        inner.group_generation
    };
    let members = coord.ops.group_members(uid, group.clone()).await?;
    let mut inner = coord.inner.lock().unwrap();
    if inner.group_generation != generation {
        return None;
    }
    if inner.group_members.len() < MAX_CACHED_GROUPS {
        inner.group_members.insert(uid, (group, members.clone()));
    }
    Some((generation, members))
}
