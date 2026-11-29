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

use std::io::Write as _;

use bytes::Bytes;
use flate2::Compression;
use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
use http_body_util::{BodyExt, Full};
use hyper::Response;
use hyper::header::{
    ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_LENGTH, ETAG, HeaderMap, HeaderValue,
};

use super::{
    Coding, ContentEncoding, cap_accept_encoding, decompress, forbids_identity, has_no_transform,
    parse_content_encoding,
};

fn gzip_bytes(data: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn zlib_bytes(data: &[u8]) -> Vec<u8> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn raw_deflate_bytes(data: &[u8]) -> Vec<u8> {
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

#[test]
fn accept_encoding_drops_unsupported_codings_and_preserves_exclusions() {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("gzip, br, zstd"));
    cap_accept_encoding(&mut headers);
    assert_eq!(headers[ACCEPT_ENCODING], "gzip, br");

    let mut only_zstd = HeaderMap::new();
    only_zstd.insert(ACCEPT_ENCODING, HeaderValue::from_static("zstd"));
    cap_accept_encoding(&mut only_zstd);
    assert_eq!(only_zstd[ACCEPT_ENCODING], "identity");

    let mut absent = HeaderMap::new();
    cap_accept_encoding(&mut absent);
    assert!(!absent.contains_key(ACCEPT_ENCODING));

    let mut wildcard = HeaderMap::new();
    wildcard.insert(
        ACCEPT_ENCODING,
        HeaderValue::from_static("gzip;q=0, *;q=0.5"),
    );
    cap_accept_encoding(&mut wildcard);
    assert_eq!(
        wildcard[ACCEPT_ENCODING],
        "gzip;q=0, deflate;q=0.5, br;q=0.5"
    );

    let mut forbid = HeaderMap::new();
    forbid.insert(
        ACCEPT_ENCODING,
        HeaderValue::from_static("gzip, identity;q=0"),
    );
    assert!(forbids_identity(&forbid));
    cap_accept_encoding(&mut forbid);
    assert_eq!(forbid[ACCEPT_ENCODING], "gzip, identity;q=0");
}

#[test]
fn cache_control_detects_no_transform_case_insensitively() {
    let mut headers = HeaderMap::new();
    assert!(!has_no_transform(&headers));
    headers.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("public, No-Transform, max-age=60"),
    );
    assert!(has_no_transform(&headers));
}

#[test]
fn content_encoding_parses_single_and_stacked_codings_in_decode_order() {
    let mut headers = HeaderMap::new();
    assert_eq!(parse_content_encoding(&headers), ContentEncoding::Identity);

    headers.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip, br"));
    assert_eq!(
        parse_content_encoding(&headers),
        ContentEncoding::Supported(vec![Coding::Brotli, Coding::Gzip])
    );

    headers.insert(CONTENT_ENCODING, HeaderValue::from_static("zstd"));
    assert_eq!(
        parse_content_encoding(&headers),
        ContentEncoding::Unsupported
    );

    headers.insert(
        CONTENT_ENCODING,
        HeaderValue::from_static("gzip, gzip, gzip"),
    );
    assert_eq!(
        parse_content_encoding(&headers),
        ContentEncoding::Unsupported
    );
}

#[tokio::test]
async fn decompresses_gzip_multi_member_zlib_and_raw_deflate_and_strips_digests() {
    let plain = b"<html><head></head><body>hello world</body></html>";
    let mut two_members = gzip_bytes(b"<html><head></head>");
    two_members.extend_from_slice(&gzip_bytes(b"<body>hello world</body></html>"));

    for (coding, encoded) in [
        (Coding::Gzip, gzip_bytes(plain)),
        (Coding::Gzip, two_members),
        (Coding::Deflate, zlib_bytes(plain)),
        (Coding::Deflate, raw_deflate_bytes(plain)),
    ] {
        let resp = Response::builder()
            .header(CONTENT_ENCODING, "gzip")
            .header(CONTENT_LENGTH, encoded.len())
            .header(ETAG, "\"abc\"")
            .header("content-digest", "sha-256=:AAAA:")
            .header("repr-digest", "sha-256=:BBBB:")
            .body(Full::new(Bytes::from(encoded)))
            .unwrap();
        let decoded = decompress(resp, vec![coding]).await;
        assert!(!decoded.headers().contains_key(CONTENT_ENCODING));
        assert!(!decoded.headers().contains_key(CONTENT_LENGTH));
        assert!(!decoded.headers().contains_key(ETAG));
        assert!(!decoded.headers().contains_key("content-digest"));
        assert!(!decoded.headers().contains_key("repr-digest"));
        let bytes = decoded.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(bytes.as_ref(), plain);
    }
}

#[tokio::test]
async fn decompresses_brotli_response() {
    let encoded: &[u8] = &[
        0x8b, 0x05, 0x80, b'h', b'e', b'l', b'l', b'o', b' ', b'b', b'r', b'o', b't', b'l', b'i',
        0x03,
    ];
    let resp = Response::builder()
        .header(CONTENT_ENCODING, "br")
        .body(Full::new(Bytes::copy_from_slice(encoded)))
        .unwrap();
    let decoded = decompress(resp, vec![Coding::Brotli]).await;
    let bytes = decoded.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), b"hello brotli");
}

#[tokio::test]
async fn fails_open_with_original_encoding_when_decompression_exceeds_limit() {
    let zeros = vec![0u8; 4 << 20];
    let bomb = gzip_bytes(&zeros);
    assert!(bomb.len() < 16 << 10);
    let resp = Response::builder()
        .header(CONTENT_ENCODING, "gzip")
        .header(CONTENT_LENGTH, bomb.len())
        .header(ETAG, "\"keep\"")
        .body(Full::new(Bytes::from(bomb.clone())))
        .unwrap();
    let passed = decompress(resp, vec![Coding::Gzip]).await;
    assert_eq!(passed.headers()[CONTENT_ENCODING], "gzip");
    assert_eq!(passed.headers()[ETAG], "\"keep\"");
    let bytes = passed.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(bytes.as_ref(), bomb.as_slice());
}
