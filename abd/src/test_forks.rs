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

//! Tests run as threads of one process, and a child forked by one of them
//! keeps the descriptors open at the fork until it exits. A file is released,
//! and inotify told of its close, when its last descriptor closes: one that
//! another test closes meanwhile is reported only when the child exits, after
//! events that happened later, and under the name it has then. Tests whose
//! result depends on that order run in [`observing_closes`], and code that
//! forks holds [`forking`] until its child has exited. Tests that only wait
//! for a close need neither: the child lives for microseconds.

use std::sync::{PoisonError, RwLock, RwLockWriteGuard};

static FORKS: RwLock<()> = RwLock::new(());

/// Waits for tests that observe closes to finish, and keeps new ones out
/// for as long as it is held.
pub fn forking() -> RwLockWriteGuard<'static, ()> {
    // The lock guards no data, so a panic while it was held broke nothing.
    FORKS.write().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `test` on a runtime of its own while nothing forks. Tests observing
/// closes still run alongside each other. `test` must not fork itself: it
/// would wait for its own guard.
pub fn observing_closes<T>(test: impl Future<Output = T>) -> T {
    // Held around the runtime: a guard held across an await inside the test
    // could block the thread that is to release it.
    let _closes = FORKS.read().unwrap_or_else(PoisonError::into_inner);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for the test")
        .block_on(test)
}
