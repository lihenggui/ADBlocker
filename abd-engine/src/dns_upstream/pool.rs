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

//! Short-lived, exclusive leases for verified upstream DNS connections.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::time::{Instant, sleep_until};

use super::{Connection, DnsConfig, Origin};

const MAX_IDLE: usize = 16;
const IDLE_TIME: Duration = Duration::from_secs(10);

pub(super) struct Route {
    origin: Origin,
    endpoint: SocketAddr,
    config: Weak<DnsConfig>,
}

impl Route {
    pub(super) fn new(origin: Origin, endpoint: SocketAddr, config: &Arc<DnsConfig>) -> Self {
        Self {
            origin,
            endpoint,
            config: Arc::downgrade(config),
        }
    }

    fn matches(&self, other: &Self) -> bool {
        self.origin == other.origin
            && self.endpoint == other.endpoint
            && self.config.ptr_eq(&other.config)
    }
}

struct Entry {
    route: Route,
    connection: Connection,
    expires: Instant,
}

#[derive(Default)]
struct Entries {
    items: VecDeque<Entry>,
    expiring: bool,
}

#[derive(Default)]
pub(super) struct Idle(Arc<Mutex<Entries>>);

impl Idle {
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.0.lock().unwrap().items.len()
    }

    pub(super) fn take(&self, route: &Route) -> Option<Connection> {
        let mut entries = self.0.lock().unwrap();
        let index = entries
            .items
            .iter()
            .position(|item| item.route.matches(route))?;
        let entry = entries.items.remove(index)?;
        (entry.expires > Instant::now()).then_some(entry.connection)
    }

    pub(super) fn put(&self, route: Route, connection: Connection) {
        if connection.closed() {
            return;
        }
        let mut entries = self.0.lock().unwrap();
        entries
            .items
            .retain(|item| item.route.config.strong_count() > 0 && !item.route.matches(&route));
        if entries.items.len() == MAX_IDLE {
            entries.items.pop_front();
        }
        let expires = Instant::now() + IDLE_TIME;
        entries.items.push_back(Entry {
            route,
            connection,
            expires,
        });
        if !entries.expiring {
            entries.expiring = true;
            tokio::spawn(expire(Arc::downgrade(&self.0), expires));
        }
    }
}

// A single timer also closes idle connections when no more queries arrive.
// It cannot keep a discarded resolver or its sockets alive.
async fn expire(pool: Weak<Mutex<Entries>>, mut next: Instant) {
    loop {
        sleep_until(next).await;
        let Some(pool) = pool.upgrade() else { return };
        let mut entries = pool.lock().unwrap();
        let now = Instant::now();
        while entries
            .items
            .front()
            .is_some_and(|entry| entry.expires <= now)
        {
            entries.items.pop_front();
        }
        let Some(front) = entries.items.front() else {
            entries.expiring = false;
            return;
        };
        next = front.expires;
    }
}
