// Copyright (C) 2026 My-Responsitories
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

//! In-flight DNS-over-HTTPS (RFC 8484 wire format and `application/dns-json`)
//! filtering inside decrypted HTTP/1.1 and HTTP/2 connections.
//!
//! Blocked queries receive a valid HTTP `200 OK` DoH response synthesized from
//! the user's DNS block response setting (`0.0.0.0`/`::`, `NXDOMAIN`, or
//! `REFUSED`) instead of an HTTP error or connection reset. Allowed queries
//! flow through the unified HTTP forwarder and are checked for CNAME cloaking.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::{Bytes, BytesMut};
use http_body_util::{BodyExt, Full};
use hyper::body::{Body as _, Frame, Incoming};
use hyper::header::{
    ACCEPT, ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, ETAG, EXPIRES, HeaderMap,
    HeaderValue, LAST_MODIFIED, TRANSFER_ENCODING,
};
use hyper::{Method, Request, Response, StatusCode};
use tokio::time::Instant;

use super::doh_json::{self, DNS_JSON_MIME, JsonQuery, JsonVerdict};
use super::response::empty;
use super::{Body, Shared};
use crate::dns::{self, DnsOutcome, DnsTransport, Lookup, Question};
use crate::encoding::{ContentEncoding, PrefixBody, parse_content_encoding};
use crate::mitm::upstream::ReqBody;

const BLOCKED_TTL: u32 = 0;
const DOH_BODY_WAIT: Duration = Duration::from_secs(5);
const DNS_MESSAGE_MIME: &str = "application/dns-message";
const MAX_DOH_QUERY: usize = 4096;
const MAX_DOH_QUERY_B64: usize = 5600;
pub(super) const MAX_DOH_RESPONSE: usize = 65_535;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DohFormat {
    Wire,
    Json,
}

enum DohQuery {
    Wire(Bytes),
    Json(JsonQuery),
}

pub(super) struct DohInspect {
    format: DohFormat,
    query: DohQuery,
    lookup: Lookup,
}

impl DohInspect {
    pub(super) fn format(&self) -> DohFormat {
        self.format
    }

    pub(super) fn cancel(self) {
        self.lookup.cancel();
    }
}

#[expect(
    clippy::large_enum_variant,
    reason = "matched immediately by the caller; boxing would allocate for every forwarded request"
)]
pub(super) enum DohRequest {
    LocalReply(Response<Body>),
    Forward {
        req: Request<ReqBody>,
        inspect: Option<DohInspect>,
    },
}

enum Bounded<B: hyper::body::Body> {
    Complete {
        body: Bytes,
        trailers: Option<HeaderMap>,
    },
    Passthrough(PrefixBody<B>),
    Error(PrefixBody<B>),
}

pub(super) fn response_matches_format<B>(resp: &Response<B>, format: DohFormat) -> bool {
    if resp.status() != StatusCode::OK {
        return false;
    }
    match format {
        DohFormat::Wire => crate::media_type::read(resp.headers())
            .is_some_and(|mime| mime.eq_ignore_ascii_case(DNS_MESSAGE_MIME)),
        DohFormat::Json => doh_json::is_response_mime(resp.headers()),
    }
}

/// Inspects an incoming HTTPS request for a recognized DoH query. Locally
/// blocked queries return `DohRequest::LocalReply` immediately without
/// contacting the upstream server; all other requests flow through the
/// standard HTTP forwarder.
pub(super) async fn prepare(shared: &Shared, req: Request<Incoming>) -> DohRequest {
    if is_wire_post(&req) {
        return prepare_wire_post(shared, req).await;
    }
    if let Some(wire) = extract_wire_get(&req) {
        return prepare_wire_get(shared, req, wire);
    }
    if let Some(query) = extract_json_get(&req) {
        return prepare_json_get(shared, req, query);
    }
    DohRequest::Forward {
        req: req.map(ReqBody::Incoming),
        inspect: None,
    }
}

/// Inspects a forwarded DoH response for CNAME cloaking and records its final
/// DNS Activity outcome, failing open to streaming passthrough on oversized or
/// uninspectable responses.
pub(super) async fn inspect_response(
    shared: &Shared,
    resp: Response<Body>,
    inspect: DohInspect,
    allow_transform: bool,
) -> Response<Body> {
    if resp.status() != StatusCode::OK {
        return resp;
    }
    if !response_matches_format(&resp, inspect.format) {
        inspect.cancel();
        return resp;
    }
    if parse_content_encoding(resp.headers()) != ContentEncoding::Identity {
        inspect.lookup.finish_rcode(DnsOutcome::Reply, None);
        return resp;
    }
    let (mut parts, body) = resp.into_parts();
    match collect_bounded(body, MAX_DOH_RESPONSE, DOH_BODY_WAIT, true).await {
        Bounded::Passthrough(prefix) => {
            inspect.lookup.finish_rcode(DnsOutcome::Reply, None);
            Response::from_parts(parts, prefix.boxed())
        }
        Bounded::Error(prefix) => Response::from_parts(parts, prefix.boxed()),
        Bounded::Complete {
            body: reply,
            trailers,
        } => {
            let (final_body, final_trailers) = if allow_transform {
                let (body, rewritten) = inspect_payload(
                    shared,
                    inspect,
                    reply,
                    &mut parts.headers,
                    trailers.is_none(),
                );
                (body, if rewritten { None } else { trailers })
            } else {
                observe_payload(inspect, &reply);
                (reply, trailers)
            };
            Response::from_parts(parts, response_body(final_body, final_trailers))
        }
    }
}

fn response_body(body: Bytes, trailers: Option<HeaderMap>) -> Body {
    match trailers {
        None => Full::new(body).map_err(|never| match never {}).boxed(),
        Some(trailers) => {
            let mut frames = VecDeque::with_capacity(2);
            if !body.is_empty() {
                frames.push_back(Frame::data(body));
            }
            frames.push_back(Frame::trailers(trailers));
            PrefixBody::new(frames, None, http_body_util::Empty::<Bytes>::new(), None)
                .map_err(|never| match never {})
                .boxed()
        }
    }
}

fn observe_payload(inspect: DohInspect, reply: &[u8]) {
    match inspect.query {
        DohQuery::Wire(_) => inspect.lookup.finish(DnsOutcome::Reply, reply),
        DohQuery::Json(_) => {
            let (rcode, truncated) = doh_json::observe_payload(reply);
            let outcome = if truncated {
                DnsOutcome::Truncated
            } else {
                DnsOutcome::Reply
            };
            inspect.lookup.finish_rcode(outcome, rcode);
        }
    }
}

fn inspect_payload(
    shared: &Shared,
    inspect: DohInspect,
    reply: Bytes,
    headers: &mut HeaderMap,
    fix_length: bool,
) -> (Bytes, bool) {
    match inspect.query {
        DohQuery::Wire(wire_query) => {
            if let Some(question) = Question::parse(&wire_query, false)
                && question.matches(&reply)
                && let Some(blocked) =
                    dns::filter_reply(&shared.ctx, shared.uid, &question, &reply, BLOCKED_TTL)
            {
                inspect.lookup.finish(DnsOutcome::AliasBlocked, &blocked);
                mark_rewritten_headers(headers, blocked.len());
                return (Bytes::from(blocked), true);
            }
            inspect.lookup.finish(DnsOutcome::Reply, &reply);
            if fix_length {
                set_fixed_length(headers, reply.len());
            }
            (reply, false)
        }
        DohQuery::Json(query) => match doh_json::inspect_payload(shared, &query, &reply) {
            JsonVerdict::AliasBlocked { body, rcode } => {
                inspect
                    .lookup
                    .finish_rcode(DnsOutcome::AliasBlocked, Some(rcode));
                mark_rewritten_headers(headers, body.len());
                (body, true)
            }
            JsonVerdict::Reply { rcode, truncated } => {
                let outcome = if truncated {
                    DnsOutcome::Truncated
                } else {
                    DnsOutcome::Reply
                };
                inspect.lookup.finish_rcode(outcome, rcode);
                if fix_length {
                    set_fixed_length(headers, reply.len());
                }
                (reply, false)
            }
        },
    }
}

async fn prepare_wire_post(shared: &Shared, req: Request<Incoming>) -> DohRequest {
    let (mut parts, body) = req.into_parts();
    let wire = match collect_bounded(body, MAX_DOH_QUERY, DOH_BODY_WAIT, false).await {
        Bounded::Complete { body: bytes, .. } => bytes,
        Bounded::Passthrough(prefix) => {
            return DohRequest::Forward {
                req: Request::from_parts(parts, ReqBody::Prefix(prefix)),
                inspect: None,
            };
        }
        Bounded::Error(_) => return DohRequest::LocalReply(empty(StatusCode::BAD_REQUEST)),
    };
    set_fixed_length(&mut parts.headers, wire.len());
    let Some(question) = Question::parse(&wire, false) else {
        return DohRequest::Forward {
            req: Request::from_parts(parts, ReqBody::Full(Full::new(wire))),
            inspect: None,
        };
    };
    let lookup = Lookup::start(Some(&shared.ctx), shared.uid, &wire, DnsTransport::Doh);
    if let Some(answer) = dns::blocked_answer(&shared.ctx, shared.uid, &question, BLOCKED_TTL) {
        lookup.finish(DnsOutcome::Blocked, &answer);
        return DohRequest::LocalReply(doh_response(DNS_MESSAGE_MIME, Bytes::from(answer)));
    }
    DohRequest::Forward {
        req: Request::from_parts(parts, ReqBody::Full(Full::new(wire.clone()))),
        inspect: Some(DohInspect {
            format: DohFormat::Wire,
            query: DohQuery::Wire(wire),
            lookup,
        }),
    }
}

fn prepare_wire_get(shared: &Shared, req: Request<Incoming>, wire: Bytes) -> DohRequest {
    let Some(question) = Question::parse(&wire, false) else {
        return DohRequest::Forward {
            req: req.map(ReqBody::Incoming),
            inspect: None,
        };
    };
    let lookup = Lookup::start(Some(&shared.ctx), shared.uid, &wire, DnsTransport::Doh);
    if let Some(answer) = dns::blocked_answer(&shared.ctx, shared.uid, &question, BLOCKED_TTL) {
        lookup.finish(DnsOutcome::Blocked, &answer);
        return DohRequest::LocalReply(doh_response(DNS_MESSAGE_MIME, Bytes::from(answer)));
    }
    DohRequest::Forward {
        req: req.map(ReqBody::Incoming),
        inspect: Some(DohInspect {
            format: DohFormat::Wire,
            query: DohQuery::Wire(wire),
            lookup,
        }),
    }
}

fn prepare_json_get(shared: &Shared, req: Request<Incoming>, query: JsonQuery) -> DohRequest {
    let lookup = Lookup::start_host(
        Some(&shared.ctx),
        shared.uid,
        query.host.clone(),
        query.kind,
        DnsTransport::Doh,
    );
    if shared.ctx.blocks_lookup(shared.uid, &query.host) {
        let mode = shared.ctx.dns_config().block_response;
        let (body, rcode) = doh_json::blocked_json(&query.host, query.kind, mode);
        lookup.finish_rcode(DnsOutcome::Blocked, Some(rcode));
        return DohRequest::LocalReply(doh_response(DNS_JSON_MIME, body));
    }
    DohRequest::Forward {
        req: req.map(ReqBody::Incoming),
        inspect: Some(DohInspect {
            format: DohFormat::Json,
            query: DohQuery::Json(query),
            lookup,
        }),
    }
}

fn is_wire_post(req: &Request<Incoming>) -> bool {
    if *req.method() != Method::POST {
        return false;
    }
    if !crate::media_type::read(req.headers())
        .is_some_and(|mime| mime.eq_ignore_ascii_case(DNS_MESSAGE_MIME))
    {
        return false;
    }
    if parse_content_encoding(req.headers()) != ContentEncoding::Identity {
        return false;
    }
    let declared = req
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    if declared.is_some_and(|len| len > MAX_DOH_QUERY as u64) {
        return false;
    }
    req.body().size_hint().lower() <= MAX_DOH_QUERY as u64
}

fn extract_wire_get(req: &Request<Incoming>) -> Option<Bytes> {
    if *req.method() != Method::GET {
        return None;
    }
    let is_doh = accepts_explicit_media(req.headers(), DNS_MESSAGE_MIME)
        || (req.uri().path().ends_with("/dns-query") && allows_wire_get_accept(req.headers()));
    if !is_doh {
        return None;
    }
    let QueryParam::Value(raw) = query_param(req.uri().query()?, "dns") else {
        return None;
    };
    let trimmed = raw.trim_end_matches('=');
    if trimmed.is_empty() || trimmed.len() > MAX_DOH_QUERY_B64 {
        return None;
    }
    let wire = URL_SAFE_NO_PAD.decode(trimmed).ok()?;
    if wire.len() > MAX_DOH_QUERY {
        return None;
    }
    Question::parse(&wire, false)?.host()?;
    Some(Bytes::from(wire))
}

fn extract_json_get(req: &Request<Incoming>) -> Option<JsonQuery> {
    if *req.method() != Method::GET || !accepts_explicit_media(req.headers(), DNS_JSON_MIME) {
        return None;
    }
    let query = req.uri().query()?;
    let QueryParam::Value(raw_name) = query_param(query, "name") else {
        return None;
    };
    let raw_type = match query_param(query, "type") {
        QueryParam::Absent => None,
        QueryParam::Value(value) => Some(value),
        QueryParam::Invalid => return None,
    };
    doh_json::parse_query(&raw_name, raw_type.as_deref())
}

async fn collect_bounded<B>(
    mut body: B,
    limit: usize,
    wait: Duration,
    capture_trailers: bool,
) -> Bounded<B>
where
    B: hyper::body::Body<Data = Bytes> + Unpin,
{
    let deadline = Instant::now() + wait;
    let mut prefix: VecDeque<Frame<Bytes>> = VecDeque::new();
    let mut trailers: Option<HeaderMap> = None;
    let mut total = 0usize;
    loop {
        let Ok(next) = tokio::time::timeout_at(deadline, body.frame()).await else {
            if let Some(t) = trailers.take() {
                prefix.push_back(Frame::trailers(t));
            }
            return Bounded::Passthrough(PrefixBody::new(prefix, None, body, None));
        };
        match next {
            None => {
                return Bounded::Complete {
                    body: flatten_frames(prefix, total),
                    trailers,
                };
            }
            Some(Err(err)) => {
                if let Some(t) = trailers.take() {
                    prefix.push_back(Frame::trailers(t));
                }
                return Bounded::Error(PrefixBody::new(prefix, Some(err), body, None));
            }
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    if data.is_empty() {
                        continue;
                    }
                    if let Some(t) = trailers.take() {
                        prefix.push_back(Frame::trailers(t));
                        prefix.push_back(frame);
                        return Bounded::Passthrough(PrefixBody::new(prefix, None, body, None));
                    }
                    let next_total = total.checked_add(data.len());
                    prefix.push_back(frame);
                    let Some(next_total) = next_total.filter(|&n| n <= limit) else {
                        return Bounded::Passthrough(PrefixBody::new(prefix, None, body, None));
                    };
                    total = next_total;
                } else if capture_trailers && trailers.is_none() && frame.is_trailers() {
                    trailers = frame.into_trailers().ok();
                } else {
                    if let Some(t) = trailers.take() {
                        prefix.push_back(Frame::trailers(t));
                    }
                    prefix.push_back(frame);
                    return Bounded::Passthrough(PrefixBody::new(prefix, None, body, None));
                }
            }
        }
    }
}

fn flatten_frames(mut frames: VecDeque<Frame<Bytes>>, total: usize) -> Bytes {
    if frames.len() == 1
        && let Some(data) = frames.pop_front().and_then(|frame| frame.into_data().ok())
    {
        return data;
    }
    let mut out = BytesMut::with_capacity(total);
    for frame in frames {
        if let Ok(data) = frame.into_data() {
            out.extend_from_slice(&data);
        }
    }
    out.freeze()
}

fn doh_response(mime: &'static str, body: Bytes) -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, mime)
        .header(CONTENT_LENGTH, body.len())
        .header(CACHE_CONTROL, "no-store")
        .body(Full::new(body).map_err(|never| match never {}).boxed())
        .expect("fixed DoH response headers")
}

fn set_fixed_length(headers: &mut HeaderMap, len: usize) {
    headers.remove(TRANSFER_ENCODING);
    headers.insert(CONTENT_LENGTH, HeaderValue::from(len));
}

fn mark_rewritten_headers(headers: &mut HeaderMap, len: usize) {
    set_fixed_length(headers, len);
    headers.remove(ACCEPT_RANGES);
    headers.remove(ETAG);
    headers.remove(LAST_MODIFIED);
    headers.remove(EXPIRES);
    crate::encoding::strip_digest_headers(headers);
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

fn accepts_explicit_media(headers: &HeaderMap, target: &str) -> bool {
    let (target_type, target_sub) = target.split_once('/').unwrap_or((target, ""));
    let Some((specificity, allowed)) = evaluate_accept(headers, target_type, target_sub) else {
        return false;
    };
    specificity == 3 && allowed
}

fn allows_wire_get_accept(headers: &HeaderMap) -> bool {
    if !headers.contains_key(ACCEPT) {
        return true;
    }
    evaluate_accept(headers, "application", "dns-message").is_some_and(|(_, allowed)| allowed)
}

/// Evaluates `Accept` media ranges per RFC 9110 §12.5.1 over raw header bytes
/// (preserving headers with valid opaque bytes in quoted strings). Media ranges
/// carrying non-quality media-type parameters before `q=` are skipped because
/// parameterless DoH representations do not match them.
fn evaluate_accept(headers: &HeaderMap, target_type: &str, target_sub: &str) -> Option<(u8, bool)> {
    let mut best: Option<(u8, bool)> = None;
    for value in headers.get_all(ACCEPT) {
        for item in split_unquoted_bytes(value.as_bytes(), b',') {
            let (mime, params) = split_first_unquoted_bytes(item, b';');
            let Some(slash) = mime.iter().position(|&b| b == b'/') else {
                continue;
            };
            let ty = mime[..slash].trim_ascii();
            let sub = mime[slash + 1..].trim_ascii();
            let specificity = if ty.eq_ignore_ascii_case(target_type.as_bytes())
                && sub.eq_ignore_ascii_case(target_sub.as_bytes())
            {
                3
            } else if ty.eq_ignore_ascii_case(target_type.as_bytes()) && sub == b"*" {
                2
            } else if ty == b"*" && sub == b"*" {
                1
            } else {
                continue;
            };
            let Some(allowed) = parameterless_accept_weight(params) else {
                continue;
            };
            best = match best {
                Some((prev_spec, _)) if specificity < prev_spec => best,
                Some((prev_spec, prev_ok)) if specificity == prev_spec => {
                    Some((prev_spec, prev_ok || allowed))
                }
                _ => Some((specificity, allowed)),
            };
        }
    }
    best
}

/// Returns `Some(allowed)` when `params` contains no media-range parameters
/// other than an optional `q=` weight (defaulting to `1.0`). Returns `None`
/// when any non-quality parameter is present, regardless of order.
fn parameterless_accept_weight(params: &[u8]) -> Option<bool> {
    let mut allowed = true;
    let mut saw_q = false;
    for param in split_unquoted_bytes(params, b';') {
        let trimmed = param.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        let eq = trimmed.iter().position(|&b| b == b'=')?;
        let key = trimmed[..eq].trim_ascii();
        if key.eq_ignore_ascii_case(b"q") && !saw_q {
            let val = std::str::from_utf8(trimmed[eq + 1..].trim_ascii()).ok()?;
            let q = val.parse::<f32>().ok()?;
            allowed = q > 0.0;
            saw_q = true;
        } else {
            // Any non-quality parameter does not match parameterless DoH media types.
            return None;
        }
    }
    Some(allowed)
}

fn split_unquoted_bytes(bytes: &[u8], sep: u8) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, &b) in bytes.iter().enumerate() {
        if in_quotes {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_quotes = false;
            }
            continue;
        }
        if b == b'"' {
            in_quotes = true;
        } else if b == sep {
            out.push(&bytes[start..idx]);
            start = idx + 1;
        }
    }
    out.push(&bytes[start..]);
    out
}

fn split_first_unquoted_bytes(bytes: &[u8], sep: u8) -> (&[u8], &[u8]) {
    let mut in_quotes = false;
    let mut escaped = false;
    for (idx, &b) in bytes.iter().enumerate() {
        if in_quotes {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_quotes = false;
            }
            continue;
        }
        if b == b'"' {
            in_quotes = true;
        } else if b == sep {
            return (&bytes[..idx], &bytes[idx + 1..]);
        }
    }
    (bytes, b"")
}

enum QueryParam<'a> {
    Absent,
    Invalid,
    Value(Cow<'a, str>),
}

fn query_param<'a>(query: &'a str, key: &str) -> QueryParam<'a> {
    for pair in query.split('&') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        if percent_decode(name).is_some_and(|decoded| decoded == key) {
            return match percent_decode(value) {
                Some(decoded) => QueryParam::Value(decoded),
                None => QueryParam::Invalid,
            };
        }
    }
    QueryParam::Absent
}

fn percent_decode(input: &str) -> Option<Cow<'_, str>> {
    if !input.as_bytes().contains(&b'%') {
        return Some(Cow::Borrowed(input));
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = hex_val(*bytes.get(i + 1)?)?;
            let lo = hex_val(*bytes.get(i + 2)?)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok().map(Cow::Owned)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use super::*;

    struct FramesBody {
        frames: VecDeque<Frame<Bytes>>,
    }

    impl hyper::body::Body for FramesBody {
        type Data = Bytes;
        type Error = std::convert::Infallible;

        fn poll_frame(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
            Poll::Ready(self.frames.pop_front().map(Ok))
        }
    }

    #[tokio::test]
    async fn collect_bounded_skips_empty_data_frames_and_preserves_trailers() {
        let mut frames = VecDeque::new();
        frames.push_back(Frame::data(Bytes::new()));
        frames.push_back(Frame::data(Bytes::from_static(b"hel")));
        frames.push_back(Frame::data(Bytes::new()));
        frames.push_back(Frame::data(Bytes::from_static(b"lo")));
        match collect_bounded(FramesBody { frames }, 16, Duration::from_secs(1), false).await {
            Bounded::Complete { body, trailers } => {
                assert_eq!(body.as_ref(), b"hello");
                assert!(trailers.is_none());
            }
            _ => panic!("expected complete body"),
        }

        let mut trailer = HeaderMap::new();
        trailer.insert("x-trailer", HeaderValue::from_static("1"));
        let mut frames = VecDeque::new();
        frames.push_back(Frame::data(Bytes::new()));
        frames.push_back(Frame::data(Bytes::from_static(b"abc")));
        frames.push_back(Frame::trailers(trailer));
        match collect_bounded(FramesBody { frames }, 16, Duration::from_secs(1), true).await {
            Bounded::Complete { body, trailers } => {
                assert_eq!(body.as_ref(), b"abc");
                assert_eq!(trailers.unwrap()["x-trailer"], "1");
            }
            _ => panic!("expected complete body with preserved trailers"),
        }

        let mut trailer = HeaderMap::new();
        trailer.insert("x-trailer", HeaderValue::from_static("1"));
        let mut frames = VecDeque::new();
        frames.push_back(Frame::data(Bytes::new()));
        frames.push_back(Frame::data(Bytes::from_static(b"abc")));
        frames.push_back(Frame::trailers(trailer));
        match collect_bounded(FramesBody { frames }, 16, Duration::from_secs(1), false).await {
            Bounded::Passthrough(mut prefix) => {
                let first = prefix.frame().await.unwrap().unwrap();
                assert_eq!(first.into_data().unwrap().as_ref(), b"abc");
                let second = prefix.frame().await.unwrap().unwrap();
                assert_eq!(second.into_trailers().unwrap()["x-trailer"], "1");
                assert!(prefix.frame().await.is_none());
            }
            _ => panic!("expected passthrough when trailer capture is disabled"),
        }
    }

    #[test]
    fn accept_evaluation_ignores_parameterized_ranges_and_handles_opaque_bytes() {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static(r#"application/dns-message;profile="special";q=0, */*;q=1"#),
        );
        assert!(allows_wire_get_accept(&headers));

        headers.insert(
            ACCEPT,
            HeaderValue::from_static(r#"application/dns-message;q=0;profile="special", */*;q=1"#),
        );
        assert!(allows_wire_get_accept(&headers));

        headers.insert(
            ACCEPT,
            HeaderValue::from_static(
                r#"application/dns-message;q=0, application/dns-message;profile="special";q=1"#,
            ),
        );
        assert!(!allows_wire_get_accept(&headers));

        headers.insert(
            ACCEPT,
            HeaderValue::from_bytes(b"text/plain;p=\"\x80\", application/dns-message;q=0").unwrap(),
        );
        assert!(!allows_wire_get_accept(&headers));
    }
}
