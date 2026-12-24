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
//! The kernel's word that a policy routing rule was added or deleted.

#![allow(
    unsafe_code,
    reason = "the address and the registration of a netlink socket"
)]

use std::io::{self, ErrorKind, Read as _};

use socket2::{Domain, Protocol, SockAddr, SockAddrStorage, Socket, Type};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

use crate::netlink::{RTM_DELRULE, RTM_NEWRULE, messages, rule_place};

/// `RTMGRP_IPV4_RULE` and the same bit for `RTNLGRP_IPV6_RULE`.
const RULE_GROUPS: u32 = 1 << 7 | 1 << 18;
/// The kernel sends one rule at a time, of a few hundred bytes at most.
const BUFFER: usize = 8 * 1024;

/// Changes of the rules with one priority and table, in either family and
/// by anyone, this daemon included.
pub struct RuleChanges {
    socket: AsyncFd<Socket>,
    place: (u32, u32),
    buffer: Vec<u8>,
}

impl RuleChanges {
    pub fn watch(place: (u32, u32)) -> io::Result<Self> {
        let socket = Socket::new(
            Domain::from(libc::AF_NETLINK),
            Type::RAW,
            Some(Protocol::from(libc::NETLINK_ROUTE)),
        )?;
        socket.set_nonblocking(true)?;
        socket.bind(&rule_groups())?;
        // SAFETY: the socket stays open in the `AsyncFd` for as long as it
        // is registered.
        let registered = unsafe { AsyncFd::register_with_interest(socket, Interest::READABLE) };
        Ok(Self {
            socket: registered?,
            place,
            buffer: vec![0; BUFFER],
        })
    }

    /// Completes when such a rule was added or deleted, or could have been
    /// among messages the kernel had to drop.
    pub async fn changed(&mut self) -> io::Result<()> {
        loop {
            let buffer = &mut self.buffer;
            let read = self
                .socket
                .async_io(Interest::READABLE, |mut socket| socket.read(buffer))
                .await;
            match read {
                Ok(n) if changes(&self.buffer[..n], self.place) => return Ok(()),
                Ok(_) => {}
                Err(error) if error.raw_os_error() == Some(libc::ENOBUFS) => return Ok(()),
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

fn rule_groups() -> SockAddr {
    let mut storage = SockAddrStorage::zeroed();
    // SAFETY: `sockaddr_nl` is the platform's address type for netlink.
    let address = unsafe { storage.view_as::<libc::sockaddr_nl>() };
    address.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    address.nl_groups = RULE_GROUPS;
    let len = size_of::<libc::sockaddr_nl>() as libc::socklen_t;
    // SAFETY: the storage holds a `sockaddr_nl`, of the length given.
    unsafe { SockAddr::new(storage, len) }
}

fn changes(bytes: &[u8], place: (u32, u32)) -> bool {
    messages(bytes)
        .filter(|message| matches!(message.kind, RTM_NEWRULE | RTM_DELRULE))
        .any(|message| rule_place(message.payload) == Some(place))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::time::timeout;

    use super::*;
    use crate::netlink::{FRA_PRIORITY, FRA_TABLE, NLMSG_HDRLEN, RULE_HEADER};

    const RTM_GETRULE: u16 = 34;

    fn message(kind: u16, priority: u32, table: u32) -> Vec<u8> {
        let mut message = vec![0; NLMSG_HDRLEN + RULE_HEADER];
        for (attribute, value) in [(FRA_PRIORITY, priority), (FRA_TABLE, table)] {
            message.extend_from_slice(&8u16.to_ne_bytes());
            message.extend_from_slice(&attribute.to_ne_bytes());
            message.extend_from_slice(&value.to_ne_bytes());
        }
        let len = message.len() as u32;
        message[0..4].copy_from_slice(&len.to_ne_bytes());
        message[4..6].copy_from_slice(&kind.to_ne_bytes());
        message
    }

    #[test]
    fn only_a_change_of_the_rule_watched_for_is_told() {
        let place = (100, 233);
        assert!(changes(&message(RTM_DELRULE, 100, 233), place));
        assert!(changes(&message(RTM_NEWRULE, 100, 233), place));
        assert!(!changes(&message(RTM_GETRULE, 100, 233), place));
        assert!(!changes(&message(RTM_DELRULE, 99, 233), place));
        assert!(!changes(&message(RTM_DELRULE, 100, 234), place));
        assert!(!changes(&message(RTM_DELRULE, 100, 233)[..20], place));

        let mut two = message(RTM_DELRULE, 11000, 1002);
        two.extend(message(RTM_DELRULE, 100, 233));
        assert!(changes(&two, place));
    }

    #[tokio::test]
    async fn rules_can_be_watched_without_any_being_changed() {
        let mut rules = RuleChanges::watch((100, 233)).unwrap();
        let waited = timeout(Duration::from_millis(20), rules.changed()).await;
        assert!(waited.is_err());
    }
}
