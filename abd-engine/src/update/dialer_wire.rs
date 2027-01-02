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

//! Wire framing shared between `abd update --app-dialer` and the app's native
//! update dialer in `abd-vpn`.

use std::fmt;
use std::hint::black_box;
use std::io;
use std::time::Duration;

use super::connect::DialError;

pub const BOOTSTRAP_VERSION: &str = "v1";
pub const MAX_BOOTSTRAP_LINE: usize = 512;
pub const MIN_SOCKET_NAME: usize = 16;
pub const MAX_SOCKET_NAME: usize = 64;
pub const TOKEN_LEN: usize = 32;
pub const HANDSHAKE_MAGIC: &[u8; 4] = b"ABD1";
pub const HANDSHAKE_LEN: usize = HANDSHAKE_MAGIC.len() + TOKEN_LEN;
pub const HANDSHAKE_ACK: &[u8; 2] = b"OK";
pub const MAX_HOST_LEN: usize = 255;
pub const MAX_REQUEST_LEN: usize = 4 + 2 + 2 + MAX_HOST_LEN;
pub const RESPONSE_LEN: usize = 5;
pub const MAX_IN_FLIGHT: usize = 8;
pub const ACCEPT_TIMEOUT: Duration = Duration::from_secs(30);
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
pub const SEND_TIMEOUT: Duration = Duration::from_secs(5);
pub const DIAL_RPC_TIMEOUT: Duration = Duration::from_secs(16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DialStatus {
    Ok = 0,
    Dns = 1,
    Timeout = 2,
    Connect = 3,
}

impl DialStatus {
    pub fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Ok),
            1 => Some(Self::Dns),
            2 => Some(Self::Timeout),
            3 => Some(Self::Connect),
            _ => None,
        }
    }

    pub fn from_error(error: &DialError) -> Self {
        match error {
            DialError::Dns(_) => Self::Dns,
            DialError::Timeout(_) => Self::Timeout,
            DialError::Connect(_) => Self::Connect,
        }
    }

    pub fn into_error(self) -> DialError {
        match self {
            Self::Dns => DialError::Dns(io::Error::other("app dialer DNS lookup failed")),
            Self::Timeout => DialError::Timeout(io::Error::new(
                io::ErrorKind::TimedOut,
                "app dialer timed out",
            )),
            Self::Connect | Self::Ok => {
                DialError::Connect(io::Error::other("app dialer connection failed"))
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Bootstrap {
    pub socket_name: String,
    pub token: [u8; TOKEN_LEN],
}

impl fmt::Debug for Bootstrap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bootstrap")
            .field("socket_name", &self.socket_name)
            .field("token", &"[redacted]")
            .finish()
    }
}

pub fn valid_socket_name(name: &str) -> bool {
    (MIN_SOCKET_NAME..=MAX_SOCKET_NAME).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn decode_token_hex(hex: &str) -> Option<[u8; TOKEN_LEN]> {
    if hex.len() != TOKEN_LEN * 2 {
        return None;
    }
    let (chunks, remainder) = hex.as_bytes().as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let mut out = [0u8; TOKEN_LEN];
    for (slot, &[hi_byte, lo_byte]) in out.iter_mut().zip(chunks) {
        let hi = hex_nibble(hi_byte)?;
        let lo = hex_nibble(lo_byte)?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

pub fn format_bootstrap(socket_name: &str, token: &[u8; TOKEN_LEN]) -> String {
    format!("{BOOTSTRAP_VERSION} {socket_name} {}\n", encode_hex(token))
}

pub fn parse_bootstrap(line: &str) -> Option<Bootstrap> {
    let trimmed = line.strip_suffix('\n').unwrap_or(line);
    let mut parts = trimmed.split(' ');
    let version = parts.next()?;
    let socket_name = parts.next()?;
    let token_hex = parts.next()?;
    if parts.next().is_some() || version != BOOTSTRAP_VERSION || !valid_socket_name(socket_name) {
        return None;
    }
    let token = decode_token_hex(token_hex)?;
    Some(Bootstrap {
        socket_name: socket_name.to_owned(),
        token,
    })
}

pub fn encode_handshake(token: &[u8; TOKEN_LEN]) -> [u8; HANDSHAKE_LEN] {
    let mut buf = [0u8; HANDSHAKE_LEN];
    buf[..HANDSHAKE_MAGIC.len()].copy_from_slice(HANDSHAKE_MAGIC);
    buf[HANDSHAKE_MAGIC.len()..].copy_from_slice(token);
    buf
}

pub fn verify_handshake(packet: &[u8], expected: &[u8; TOKEN_LEN]) -> bool {
    if packet.len() != HANDSHAKE_LEN || &packet[..HANDSHAKE_MAGIC.len()] != HANDSHAKE_MAGIC {
        return false;
    }
    let diff = packet[HANDSHAKE_MAGIC.len()..]
        .iter()
        .zip(expected)
        .fold(0u8, |acc, (&a, &b)| acc | (a ^ b));
    black_box(diff) == 0
}

pub fn encode_request(id: u32, host: &str, port: u16) -> Option<Vec<u8>> {
    if host.is_empty() || host.len() > MAX_HOST_LEN || port == 0 {
        return None;
    }
    let mut buf = Vec::with_capacity(8 + host.len());
    buf.extend_from_slice(&id.to_be_bytes());
    buf.extend_from_slice(&port.to_be_bytes());
    buf.extend_from_slice(&(host.len() as u16).to_be_bytes());
    buf.extend_from_slice(host.as_bytes());
    Some(buf)
}

pub fn decode_request(packet: &[u8]) -> Option<(u32, String, u16)> {
    if packet.len() < 8 || packet.len() > MAX_REQUEST_LEN {
        return None;
    }
    let id = u32::from_be_bytes(packet[0..4].try_into().ok()?);
    let port = u16::from_be_bytes(packet[4..6].try_into().ok()?);
    let host_len = u16::from_be_bytes(packet[6..8].try_into().ok()?) as usize;
    if port == 0 || host_len == 0 || host_len > MAX_HOST_LEN || packet.len() != 8 + host_len {
        return None;
    }
    let host = std::str::from_utf8(&packet[8..]).ok()?;
    if host.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return None;
    }
    Some((id, host.to_owned(), port))
}

pub fn encode_response(id: u32, status: DialStatus) -> [u8; RESPONSE_LEN] {
    let mut buf = [0u8; RESPONSE_LEN];
    buf[0..4].copy_from_slice(&id.to_be_bytes());
    buf[4] = status as u8;
    buf
}

pub fn decode_response(packet: &[u8]) -> Option<(u32, DialStatus)> {
    if packet.len() != RESPONSE_LEN {
        return None;
    }
    let id = u32::from_be_bytes(packet[0..4].try_into().ok()?);
    let status = DialStatus::from_byte(packet[4])?;
    Some((id, status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_round_trips_and_rejects_malformed_lines() {
        let token = [0xab; TOKEN_LEN];
        let line = format_bootstrap("abd-dialer-0123456789abcdef", &token);
        let parsed = parse_bootstrap(&line).unwrap();
        assert_eq!(parsed.socket_name, "abd-dialer-0123456789abcdef");
        assert_eq!(parsed.token, token);

        assert!(parse_bootstrap("v2 abd-dialer-0123456789abcdef ").is_none());
        assert!(parse_bootstrap("v1 short aaaa").is_none());
        assert!(parse_bootstrap(&format!("v1 bad/name01234567 {}", encode_hex(&token))).is_none());
        assert!(
            parse_bootstrap(&format!(
                "v1 abd-dialer-0123456789abcdef {}",
                encode_hex(&token).to_uppercase()
            ))
            .is_none()
        );
        assert!(parse_bootstrap(&format!("{line} extra")).is_none());
    }

    #[test]
    fn handshake_and_request_response_codecs_validate_bounds() {
        let token = [0x42; TOKEN_LEN];
        let hello = encode_handshake(&token);
        assert!(verify_handshake(&hello, &token));
        let mut bad = hello;
        bad[HANDSHAKE_LEN - 1] ^= 1;
        assert!(!verify_handshake(&bad, &token));

        let req = encode_request(7, "lists.example", 443).unwrap();
        assert_eq!(decode_request(&req), Some((7, "lists.example".into(), 443)));
        assert!(encode_request(1, "", 443).is_none());
        assert!(encode_request(1, "lists.example", 0).is_none());
        assert!(decode_request(&[0; 7]).is_none());

        let resp = encode_response(7, DialStatus::Dns);
        assert_eq!(decode_response(&resp), Some((7, DialStatus::Dns)));
        assert!(decode_response(&[0, 0, 0, 7, 99]).is_none());
    }
}
