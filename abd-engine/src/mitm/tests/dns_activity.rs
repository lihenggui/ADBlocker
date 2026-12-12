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

use super::*;
use crate::dns::{self, DnsOutcome, DnsTransport, Lookup, Question};

const QUERY: &[u8] = b"\xab\xcd\x01\0\0\x01\0\0\0\0\0\0\x04site\x04test\0\0\x01\0\x01";

#[tokio::test]
async fn a_dns_block_records_one_typed_event_without_a_connection_duplicate() {
    let rig = rig(Setup {
        rules: "||site.test^\n",
        ..Setup::default()
    })
    .await;
    let ctx = &rig.ctx;
    let mut watch = ctx.services.live.join(None).unwrap();
    let lookup = Lookup::start(Some(ctx), UID, QUERY, DnsTransport::Udp);
    let reply = dns::blocked_answer(ctx, UID, &Question::parse(QUERY, false).unwrap(), 0).unwrap();
    lookup.finish(DnsOutcome::Blocked, &reply);
    let got = only_watch_event(&mut watch).await;
    assert_eq!(got["app"], PACKAGE);
    assert_eq!(got["host"], HOST);
    assert_eq!(got["verdict"], "host_blocked");
    assert_eq!(got["dns"]["transport"], "udp");
    assert_eq!(got["dns"]["outcome"], "blocked");
    assert_eq!(got["dns"]["query_type"], 1);
    assert_eq!(rig.count(Counter::HostsBlocked), 1);
}

#[tokio::test]
async fn a_lookup_cannot_refill_the_cleared_buffer_cross_recordings_or_follow_a_reused_uid() {
    let rig = rig(Setup::default()).await;
    let ctx = &rig.ctx;
    let hub = &ctx.services.live;
    let start = || Lookup::start(Some(ctx), UID, QUERY, DnsTransport::Tcp);
    let unobserved = start();
    hub.set_buffer_enabled(true);
    let first = hub.join(None).unwrap();
    let prior = start();
    drop(first);
    hub.clear_buffer();
    let mut second = hub.join(None).unwrap();
    drop(unobserved);
    drop(prior);
    let replaced = start();
    let original = ctx.selection.apps.read().unwrap().clone();
    *ctx.selection.apps.write().unwrap() =
        Arc::new([(UID, Arc::from("com.another"))].into_iter().collect());
    drop(replaced);
    *ctx.selection.apps.write().unwrap() = original;
    drop(start());
    for watch in [&mut second, &mut hub.join(None).unwrap()] {
        let event = only_watch_event(watch).await;
        assert_eq!(event["verdict"], "dns_failed");
        assert_eq!(event["dns"]["outcome"], "failed");
        assert_eq!(event["dns"]["transport"], "tcp");
        assert_eq!(event["dns"]["rcode"], serde_json::Value::Null);
    }
}
