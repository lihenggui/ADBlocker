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
//! The form of the kernel's rtnetlink messages, for whoever asks it about
//! routing or is told of a change.

pub const NLMSG_HDRLEN: usize = 16;
pub const RTM_NEWRULE: u16 = 32;
pub const RTM_DELRULE: u16 = 33;
/// `struct fib_rule_hdr`, before a routing rule's attributes.
pub const RULE_HEADER: usize = 12;
pub const FRA_PRIORITY: u16 = 6;
pub const FRA_TABLE: u16 = 15;

/// What one of the kernel's messages is about.
pub struct Message<'a> {
    pub kind: u16,
    pub flags: u16,
    pub seq: u32,
    pub payload: &'a [u8],
}

/// The messages of one read, as far as they are whole.
pub fn messages(mut bytes: &[u8]) -> impl Iterator<Item = Message<'_>> {
    std::iter::from_fn(move || {
        let header = bytes.get(..NLMSG_HDRLEN)?;
        let len = u32::from_ne_bytes(header[0..4].try_into().ok()?) as usize;
        let message = Message {
            kind: u16::from_ne_bytes([header[4], header[5]]),
            flags: u16::from_ne_bytes([header[6], header[7]]),
            seq: u32::from_ne_bytes(header[8..12].try_into().ok()?),
            payload: bytes.get(NLMSG_HDRLEN..len)?,
        };
        bytes = bytes
            .get(len.checked_next_multiple_of(4)?..)
            .unwrap_or_default();
        Some(message)
    })
}

/// The attributes after a message's fixed part of `fixed` bytes.
pub fn attributes(payload: &[u8], fixed: usize) -> impl Iterator<Item = (u16, &[u8])> {
    let mut rest = payload.get(fixed..).unwrap_or_default();
    std::iter::from_fn(move || {
        let header = rest.get(..4)?;
        let len = usize::from(u16::from_ne_bytes([header[0], header[1]]));
        let kind = u16::from_ne_bytes([header[2], header[3]]);
        let data = rest.get(4..len)?;
        rest = rest
            .get(len.checked_next_multiple_of(4)?..)
            .unwrap_or_default();
        Some((kind, data))
    })
}

pub fn u32_of(data: &[u8]) -> Option<u32> {
    data.first_chunk().copied().map(u32::from_ne_bytes)
}

/// The priority and the table of the routing rule a message is about.
pub fn rule_place(payload: &[u8]) -> Option<(u32, u32)> {
    let (mut priority, mut table) = (None, payload.get(4).map(|&table| u32::from(table)));
    for (kind, data) in attributes(payload, RULE_HEADER) {
        match kind {
            FRA_PRIORITY => priority = u32_of(data),
            FRA_TABLE => table = u32_of(data),
            _ => {}
        }
    }
    priority.zip(table)
}
