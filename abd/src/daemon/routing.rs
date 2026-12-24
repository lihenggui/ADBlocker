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
//! Capture set up again after Android deleted its rules.
//!
//! As it starts, netd empties the chain that marks the packets, then
//! deletes the policy routing rules. The kernel tells of the second. The
//! rules are looked at after a change of ours as well: where netd starts
//! before the routing rule is added, there is nothing for it to delete.

use std::io;

use super::reconcile::Reconciler;
use crate::{rules, watch};

pub(super) struct Routing {
    /// None while the kernel cannot be listened to.
    changes: Option<watch::RuleChanges>,
    /// The wait before looking at the rules: netd deletes them one by one.
    /// It grows while there is a reason to look again.
    check: watch::Retry,
}

impl Routing {
    pub(super) fn watch() -> Self {
        let mut this = Self {
            changes: None,
            check: watch::Retry::new(),
        };
        if let Err(error) = this.listen() {
            this.deaf(&error);
        }
        this
    }

    fn listen(&mut self) -> io::Result<()> {
        self.changes = Some(watch::RuleChanges::watch(rules::routing_rule())?);
        Ok(())
    }

    fn deaf(&mut self, error: &io::Error) {
        eprintln!("rules: cannot tell when Android deletes them ({error}); trying again later");
        self.changes = None;
        self.check.arm(true);
    }

    /// Completes some time after a capture routing rule was added or
    /// deleted, by whomever, or could have been.
    pub(super) async fn disturbed(&mut self) {
        loop {
            tokio::select! {
                () = self.check.fired() => return,
                changed = next_change(&mut self.changes) => match changed {
                    Ok(()) => self.check.arm(true),
                    Err(error) => self.deaf(&error),
                }
            }
        }
    }

    pub(super) fn on_disturbed(&mut self, reconcile: &mut Reconciler<'_>, v6: bool) {
        // Listening comes first: a deletion after the look is then told.
        if self.changes.is_none() && self.listen().is_err() {
            self.check.arm(true);
            return;
        }
        self.check.arm(reconcile.restore_capture(v6));
    }
}

async fn next_change(changes: &mut Option<watch::RuleChanges>) -> io::Result<()> {
    match changes {
        Some(changes) => changes.changed().await,
        None => std::future::pending().await,
    }
}
