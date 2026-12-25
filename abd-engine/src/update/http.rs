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

use std::collections::HashSet;
use std::fs::File;
use std::future::{Future, poll_fn};
use std::io::{self, BufWriter, Seek as _};
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use bytes::Bytes;
use flate2::write::MultiGzDecoder;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Incoming;
use hyper::header::{
    ACCEPT_ENCODING, ETAG, HOST, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, LOCATION,
    USER_AGENT,
};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::encoding::{Coding, ContentEncoding, parse_content_encoding};
use crate::list_url::{same_origin, split, trusted_download, valid};
use crate::protocol_types::Failure;
use crate::sources::Validator;

const MAX_REDIRECTS: usize = 3;
/// Fails blackholed or stalled connections quickly while still giving large
/// list bodies the full transfer timeout in `super::TIMEOUT`.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Bounds each individual address attempt so stalled slots free up and later
/// resolved candidates can still be dialed before `CONNECT_TIMEOUT`.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
const IDLE_TIMEOUT: Duration = Duration::from_secs(20);
const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(250);
const MAX_CONNECT_ADDRS: usize = 8;
const MAX_PARALLEL_CONNECTS: usize = 4;

pub type Dial = Arc<
    dyn Fn(String, u16) -> Pin<Box<dyn Future<Output = io::Result<Option<TcpStream>>> + Send>>
        + Send
        + Sync,
>;

pub(super) struct Client {
    pub(super) tls: TlsConnector,
    pub(super) dial: Option<Dial>,
}

pub(super) enum Download {
    Body(Body),
    Unchanged,
}

pub(super) struct Body {
    pub(super) file: File,
    pub(super) validator: Option<Validator>,
    redirected_to: Option<String>,
}

impl Body {
    #[cfg(test)]
    pub(super) fn new(bytes: Bytes, validator: Option<Validator>) -> Self {
        let mut file = tempfile::tempfile().unwrap();
        io::Write::write_all(&mut file, &bytes).unwrap();
        file.rewind().unwrap();
        Self {
            file,
            validator,
            redirected_to: None,
        }
    }

    pub(super) fn resource<'a>(&'a self, requested: &'a str) -> &'a str {
        self.redirected_to.as_deref().unwrap_or(requested)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Redirects {
    List,
    Refused,
    Include { trusted: bool },
}

impl Redirects {
    pub(super) fn of(url: &str, address: &str) -> Self {
        if trusted_download(url) || address != url {
            Self::Refused
        } else {
            Self::List
        }
    }
}

pub(super) fn conditional(
    url: &str,
    saved: Option<&Validator>,
) -> Option<(hyper::header::HeaderName, hyper::header::HeaderValue)> {
    let saved = saved.filter(|v| v.resource == url)?;
    let (name, value) = match (&saved.tag, &saved.modified) {
        (Some(tag), _) => (IF_NONE_MATCH, tag),
        (None, Some(date)) => (IF_MODIFIED_SINCE, date),
        _ => return None,
    };
    Some((name, hyper::header::HeaderValue::from_str(value).ok()?))
}

pub(super) fn validator(url: &str, headers: &hyper::HeaderMap) -> Option<Validator> {
    let value = |name| {
        let s = headers
            .get::<hyper::header::HeaderName>(name)?
            .to_str()
            .ok()?;
        (!s.is_empty() && s.len() <= 512).then(|| s.to_owned())
    };
    let tag = value(ETAG).filter(|s| {
        let tag = s.strip_prefix("W/").unwrap_or(s);
        tag.len() >= 2
            && tag.starts_with('"')
            && tag.ends_with('"')
            && tag[1..tag.len() - 1]
                .bytes()
                .all(|b| b >= 0x21 && b != b'"')
    });
    let modified = value(LAST_MODIFIED);
    ((tag.is_some() || modified.is_some()) && url.len() <= 4096).then(|| Validator {
        resource: url.to_owned(),
        tag,
        modified,
        file: [0; 5],
    })
}

/// Interleaves address families starting with the resolver's preferred family
/// so a blackholed family does not starve the other behind OS SYN timeouts.
pub(super) fn interleave_addrs(addrs: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    let mut seen = HashSet::new();
    let mut primary = Vec::new();
    let mut secondary = Vec::new();
    let mut first_is_v6 = None;
    for addr in addrs {
        if !seen.insert(addr) {
            continue;
        }
        let prefer_v6 = *first_is_v6.get_or_insert(addr.is_ipv6());
        if addr.is_ipv6() == prefer_v6 {
            primary.push(addr);
        } else {
            secondary.push(addr);
        }
    }
    let mut ordered = Vec::with_capacity((primary.len() + secondary.len()).min(MAX_CONNECT_ADDRS));
    let (mut first, mut other) = (primary.into_iter(), secondary.into_iter());
    while ordered.len() < MAX_CONNECT_ADDRS {
        let before = ordered.len();
        if let Some(a) = first.next() {
            ordered.push(a);
        }
        if ordered.len() < MAX_CONNECT_ADDRS
            && let Some(a) = other.next()
        {
            ordered.push(a);
        }
        if ordered.len() == before {
            break;
        }
    }
    ordered
}

pub(super) async fn connect_happy_eyeballs<T, C, F>(
    addrs: &[SocketAddr],
    stagger: Duration,
    attempt_timeout: Duration,
    dial: C,
) -> io::Result<T>
where
    C: Fn(SocketAddr) -> F,
    F: Future<Output = io::Result<T>>,
{
    type DialFuture<'a, T> = Pin<Box<dyn Future<Output = io::Result<T>> + 'a>>;
    let start_attempt = |addr| -> DialFuture<'_, T> {
        let fut = dial(addr);
        Box::pin(async move {
            match tokio::time::timeout(attempt_timeout, fut).await {
                Ok(result) => result,
                Err(_) => Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "connect attempt timed out",
                )),
            }
        })
    };
    let mut next = 0;
    let mut active: Vec<DialFuture<'_, T>> = Vec::new();
    let mut last_err = None;
    let mut timer: Option<Pin<Box<tokio::time::Sleep>>> = None;

    while next < addrs.len() || !active.is_empty() {
        if active.is_empty() && next < addrs.len() {
            active.push(start_attempt(addrs[next]));
            next += 1;
            timer = (next < addrs.len()).then(|| Box::pin(tokio::time::sleep(stagger)));
        }
        let step = poll_fn(|cx| {
            for (index, fut) in active.iter_mut().enumerate() {
                if let Poll::Ready(result) = fut.as_mut().poll(cx) {
                    return Poll::Ready(Some((index, result)));
                }
            }
            if active.len() < MAX_PARALLEL_CONNECTS
                && next < addrs.len()
                && let Some(sleep) = timer.as_mut()
                && sleep.as_mut().poll(cx).is_ready()
            {
                return Poll::Ready(None);
            }
            Poll::Pending
        })
        .await;
        match step {
            Some((_, Ok(stream))) => return Ok(stream),
            Some((index, Err(err))) => {
                drop(active.swap_remove(index));
                last_err = Some(err);
                if next < addrs.len() && active.len() < MAX_PARALLEL_CONNECTS {
                    active.push(start_attempt(addrs[next]));
                    next += 1;
                    timer = (next < addrs.len()).then(|| Box::pin(tokio::time::sleep(stagger)));
                }
            }
            None => {
                active.push(start_attempt(addrs[next]));
                next += 1;
                timer = (next < addrs.len()).then(|| Box::pin(tokio::time::sleep(stagger)));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "no addresses")))
}

async fn connect_tls(host: &str, port: u16, client: &Client) -> Result<TlsStream<TcpStream>> {
    let connect = async {
        let dialed = match &client.dial {
            Some(dial) => dial(host.to_owned(), port).await.map_err(not_connected)?,
            None => None,
        };
        let tcp = match dialed {
            Some(tcp) => tcp,
            None => connect_tcp(host, port).await?,
        };
        client
            .tls
            .connect(ServerName::try_from(host.to_owned())?, tcp)
            .await
            .map_err(not_connected)
    };
    in_time(CONNECT_TIMEOUT, connect).await?
}

async fn connect_tcp(host: &str, port: u16) -> Result<TcpStream> {
    let resolved = tokio::net::lookup_host((host, port))
        .await
        .context(Failure::Dns)?;
    let addrs = interleave_addrs(resolved);
    connect_happy_eyeballs(
        &addrs,
        HAPPY_EYEBALLS_DELAY,
        ATTEMPT_TIMEOUT,
        TcpStream::connect,
    )
    .await
    .map_err(not_connected)
}

fn not_connected(error: io::Error) -> anyhow::Error {
    let failure = if error.get_ref().is_some_and(|e| e.is::<rustls::Error>()) {
        Failure::Tls
    } else if error.kind() == io::ErrorKind::TimedOut {
        Failure::Timeout
    } else {
        Failure::Connect
    };
    anyhow!(error).context(failure)
}

async fn in_time<T>(limit: Duration, work: impl Future<Output = T>) -> Result<T> {
    tokio::time::timeout(limit, work)
        .await
        .map_err(|_| Failure::Timeout.into())
}

async fn get_once(
    url: &str,
    client: &Client,
    saved: Option<&Validator>,
    dir: &Path,
    limit: usize,
) -> Result<Result<Download, String>> {
    let (host, port, path) = split(url)?;
    let stream = connect_tls(host, port, client).await?;
    let (mut tx, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
    tokio::spawn(conn);
    let condition = conditional(url, saved);
    let mut req = Request::get(path)
        .header(HOST, host)
        .header(USER_AGENT, "abd")
        .header(ACCEPT_ENCODING, "gzip");
    if let Some((name, value)) = &condition {
        req = req.header(name, value);
    }
    let req = req.body(Empty::<Bytes>::new())?;
    let resp = in_time(IDLE_TIMEOUT, tx.send_request(req))
        .await?
        .context(Failure::Connect)?;
    let status = resp.status();
    if status == StatusCode::NOT_MODIFIED {
        ensure!(
            condition.is_some(),
            "unexpected 304 without a conditional request"
        );
        return Ok(Ok(Download::Unchanged));
    }
    if status.is_redirection() {
        let to = resp.headers().get(LOCATION).and_then(|v| v.to_str().ok());
        return Ok(Err(to.context("redirect without a location")?.to_owned()));
    }
    if status != StatusCode::OK {
        let passing = status.is_server_error()
            || matches!(
                status,
                StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS
            );
        return Err(anyhow!("{host} answered {status}").context(if passing {
            Failure::Server
        } else {
            Failure::Missing
        }));
    }
    let saved = validator(url, resp.headers());
    // Do not retain the body of a parent while fetching a fragment. Anonymous
    // private files also disappear on timeout, cancellation and process exit.
    let file = stage(resp, dir, limit).await.context("reading the list")?;
    Ok(Ok(Download::Body(Body {
        file,
        validator: saved,
        redirected_to: None,
    })))
}

struct Stage {
    file: BufWriter<File>,
    room: usize,
}

impl io::Write for Stage {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.room = self
            .room
            .checked_sub(data.len())
            .ok_or(io::ErrorKind::FileTooLarge)?;
        self.file.write_all(data)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

async fn stage(resp: Response<Incoming>, dir: &Path, limit: usize) -> Result<File> {
    let coding = parse_content_encoding(resp.headers());
    let mut stage = Stage {
        file: BufWriter::new(tempfile::tempfile_in(dir)?),
        room: limit,
    };
    match coding {
        ContentEncoding::Identity => receive(resp.into_body(), limit, &mut stage).await?,
        ContentEncoding::Supported(codings) if codings == [Coding::Gzip] => {
            let mut decoder = MultiGzDecoder::new(stage);
            receive(resp.into_body(), limit, &mut decoder).await?;
            stage = decoder.finish().map_err(|e| not_stored(e, limit))?;
        }
        _ => bail!("unsupported content encoding"),
    }
    let mut output = stage.file;
    output.rewind()?;
    Ok(output.into_inner().map_err(|e| e.into_error())?)
}

async fn receive(incoming: Incoming, limit: usize, output: &mut impl io::Write) -> Result<()> {
    use hyper::body::Body as _;
    if incoming.size_hint().lower() > limit as u64 {
        return Err(too_large(limit));
    }
    let mut body = Limited::new(incoming, limit);
    while let Some(frame) = in_time(IDLE_TIMEOUT, body.frame()).await? {
        let frame = frame.map_err(|e| {
            if e.is::<http_body_util::LengthLimitError>() {
                too_large(limit)
            } else {
                anyhow!("{e}").context(Failure::Connect)
            }
        })?;
        if let Ok(chunk) = frame.into_data() {
            output.write_all(&chunk).map_err(|e| not_stored(e, limit))?;
        }
    }
    Ok(())
}

fn too_large(limit: usize) -> anyhow::Error {
    anyhow!("list exceeds the {} MiB limit", limit >> 20).context(Failure::Size)
}

fn not_stored(error: io::Error, limit: usize) -> anyhow::Error {
    match error.kind() {
        io::ErrorKind::FileTooLarge => too_large(limit),
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => {
            anyhow!(error).context(Failure::Content)
        }
        _ => error.into(),
    }
}

pub(super) async fn get(
    url: &str,
    client: &Client,
    saved: Option<&Validator>,
    redirects: Redirects,
    dir: &Path,
    limit: usize,
) -> Result<Download> {
    let mut resource = url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        match get_once(&resource, client, saved, dir, limit).await? {
            Ok(Download::Body(mut body)) => {
                body.redirected_to = (resource != url).then_some(resource);
                return Ok(Download::Body(body));
            }
            Ok(Download::Unchanged) => return Ok(Download::Unchanged),
            Err(_) if matches!(redirects, Redirects::Refused) => {
                bail!("a trusted list or a mirror cannot redirect");
            }
            Err(_) if matches!(redirects, Redirects::Include { trusted: true }) => {
                bail!("an include of a trusted list cannot redirect");
            }
            Err(to) => {
                if matches!(redirects, Redirects::Include { .. }) {
                    ensure!(
                        valid(&to) && same_origin(url, &to),
                        "an include cannot redirect outside its HTTPS origin"
                    );
                }
                resource = to;
            }
        }
    }
    bail!("too many redirects")
}
