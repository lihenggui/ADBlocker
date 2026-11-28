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

//! Peeking the first bytes of a connection before deciding whether to inspect
//! or splice it.

use std::time::Duration;

use tokio::net::TcpStream;

use crate::clienthello::{self, Peeked};

use super::{Ctx, Origin};

/// Grace period after an upstream server banner arrives on a non-web port,
/// giving the app's own first packet time to cross the VPN tunnel before
/// splicing as a server-first protocol.
const SERVER_BANNER_GRACE: Duration = Duration::from_millis(25);

pub(super) async fn peek_client(
    ctx: &Ctx,
    app: &TcpStream,
    origin: Origin,
) -> std::io::Result<Peeked> {
    let server = match origin.dst().port() {
        // An early byte from the server must not bypass web filtering.
        80 | 443 => None,
        _ => ctx
            .hooks
            .server_spoke
            .as_ref()
            .and_then(|spoke| spoke(origin)),
    };
    let Some(server) = server else {
        return clienthello::peek(app).await;
    };
    let client = clienthello::peek(app);
    tokio::pin!(client);
    tokio::select! {
        biased;
        peeked = &mut client => peeked,
        () = async {
            server.await;
            // The app's first packet still has to cross the tunnel to reach us.
            tokio::time::sleep(SERVER_BANNER_GRACE).await;
        } => {
            let mut byte = [0];
            tokio::select! {
                biased;
                seen = app.peek(&mut byte) => {
                    seen?;
                    // ClientHello may be fragmented. Keep the original deadline.
                    client.await
                }
                () = std::future::ready(()) => Ok(Peeked::Silent),
            }
        }
    }
}
