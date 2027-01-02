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

//! Value types, bounds, and timing budgets for per-UID mount coordination.

use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use crate::processes::cgroup::CacheAnchor;

/// How long an app stays encrypted after a late mount (and its broadcast) so it
/// can reload roots before being shown a local certificate.
pub const SETTLE_TIME: Duration = Duration::from_secs(1);
/// How long after a late mount refusals are not recorded as 30-day pins.
pub const NEW_TIME: Duration = Duration::from_secs(10);
/// Maximum total time a connection waits in `ensure()` (fast path + slow path).
pub const ENSURE_WAIT: Duration = Duration::from_millis(500);
/// Active start-probing budget for `Pending` (pre-`setresuid`) processes.
pub const START_BUDGET: Duration = Duration::from_millis(1500);
/// Bounded shutdown budget that stays well below `supervise.sh`'s ~4s SIGKILL.
pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

pub const PENDING_BACKOFFS: [Duration; 6] = [
    Duration::from_millis(0),
    Duration::from_millis(2),
    Duration::from_millis(5),
    Duration::from_millis(10),
    Duration::from_millis(20),
    Duration::from_millis(25),
];

pub const FAIL_BACKOFFS: [Duration; 4] = [
    Duration::from_millis(200),
    Duration::from_millis(500),
    Duration::from_millis(1000),
    Duration::from_millis(2000),
];

pub const UNMOUNT_RETRY_BACKOFF: Duration = Duration::from_millis(500);
pub const EXHAUSTED_CLEANUP_PROBE_COOLDOWN: Duration = Duration::from_secs(2);
pub const MAX_UNMOUNT_RETRIES: u8 = 3;
pub const UID_FAIL_WINDOW: Duration = Duration::from_secs(10);
pub const UID_FAIL_LIMIT: u32 = 16;

pub const MAX_KNOWN_PER_UID: usize = 256;
pub const MAX_INDETERMINATE_PER_UID: usize = 64;
pub const MAX_ENDED_PROCS_PER_UID: usize = MAX_KNOWN_PER_UID + MAX_INDETERMINATE_PER_UID;
pub const MAX_FAILED_PER_UID: usize = 64;
pub const MAX_HINTS_PER_UID: usize = 32;
pub const MAX_PROCS_PER_TURN: usize = 8;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Grant {
    pub identity: Arc<str>,
    pub generation: u64,
}

#[derive(Clone, Debug)]
pub struct Verified {
    pub proof_id: u64,
    pub generation: u64,
    pub revision: u64,
    pub group_generation: u64,
    pub watcher_epoch: u64,
    pub covered_ensure_seq: u64,
    pub covered_observation: u64,
    pub anchor: Option<CacheAnchor>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Traffic {
    pub observed: u64,
    pub verified: u64,
    /// Boottime tick of the latest unverified observation, or `None` if unknown.
    pub last_observed_tick: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
pub struct EndedSession {
    pub observed: u64,
    pub last_observed_tick: Option<u64>,
    /// `UidState::newly_until`, for late mounts of that session.
    pub newly_until: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ColdStart {
    pub revision: u64,
    pub deadline: Instant,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Work {
    #[default]
    Idle,
    Queued,
    Running,
    Waiting {
        until: Instant,
    },
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PendingUnmount {
    pub attempts: u8,
    pub retry_at: Option<Instant>,
    pub rearmed_epoch: u64,
    pub order: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PendingBroadcast {
    pub generation: u64,
    pub late: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RunningBroadcast {
    pub generation: u64,
    pub late: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct FailureCooldown {
    pub attempts: u8,
    pub until: Instant,
}

#[derive(Clone, Copy, Debug)]
pub struct MountCommit {
    pub grant_early_retry: bool,
    pub queue_broadcast: bool,
}

impl MountCommit {
    pub const NONE: Self = Self {
        grant_early_retry: false,
        queue_broadcast: false,
    };
}

#[derive(Clone, Copy, Debug)]
pub struct GrantChange {
    pub changed: bool,
    pub needs_cleanup: bool,
}
