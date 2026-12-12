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

//! Single-response commands over the root-private local socket. A control
//! client never joins the recording or receives its backlog.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, ensure};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;

use crate::protocol_types::{TemporaryCommand, TemporaryState};

pub type Control = Arc<dyn Fn(TemporaryCommand) -> Result<TemporaryState> + Send + Sync>;

pub(super) fn answer(control: &Control, input: &str) -> Option<Vec<u8>> {
    let command = crate::temporary::parse(input).ok()?;
    let state = control(command).ok()?;
    serde_json::to_vec(&state).ok()
}

/// Local CLI calls are synchronous, but both connecting and transferring
/// the bounded response must have a deadline even with a full accept queue.
pub fn temporary(path: &Path, command: TemporaryCommand) -> Result<TemporaryState> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(4), exchange(path, command)).await?
    })
}

async fn exchange(path: &Path, command: TemporaryCommand) -> Result<TemporaryState> {
    let mut stream = UnixStream::connect(path).await?;
    let mut input = b"temporary ".to_vec();
    serde_json::to_writer(&mut input, &command)?;
    input.push(b'\n');
    stream.write_all(&input).await?;
    let mut reply = Vec::new();
    const MAX_REPLY: u64 = 256 * 1024;
    stream.take(MAX_REPLY + 1).read_to_end(&mut reply).await?;
    ensure!(
        reply.len() as u64 <= MAX_REPLY,
        "temporary response too large"
    );
    serde_json::from_slice(&reply).map_err(|_| anyhow::anyhow!("temporary response unavailable"))
}

#[tokio::test]
async fn temporary_commands_get_a_single_response_and_never_join_the_recording() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("watch.sock");
    let hub = super::Hub::new();
    let table = crate::temporary::Temporary::default();
    super::listen(
        &path,
        hub.clone(),
        Arc::new(move |command| table.apply(command, |_| true)),
    )
    .unwrap();
    let state = tokio::task::spawn_blocking(move || {
        let input = include_str!("../../../testdata/protocol/temporary-input.json");
        temporary(&path, crate::temporary::parse(input).unwrap()).unwrap()
    })
    .await
    .unwrap();
    assert_eq!(state.entries.len(), 1);
    hub.send("com.app", |_| panic!("a control command started recording"));
}
