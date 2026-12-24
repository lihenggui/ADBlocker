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

use std::collections::BTreeSet;

use anyhow::Result;

use crate::{dns, rules};

pub(super) trait TcpCapture {
    fn set_block_dot_853(&mut self, families: Option<rules::Families>);
    fn using_bpf(&self) -> bool;
    fn bpf_chains_clean(&self) -> bool;
    fn disable_bpf(&mut self) -> Result<()>;
    fn set(
        &mut self,
        uids: &BTreeSet<u32>,
        families: rules::Families,
        owners: rules::Owners,
    ) -> Result<()>;
    fn taken(&mut self) -> Result<bool>;
    fn forget(&mut self);
    fn remove(&mut self) -> Result<()>;
}

impl TcpCapture for rules::Rules {
    fn set_block_dot_853(&mut self, families: Option<rules::Families>) {
        Self::set_block_dot_853(self, families);
    }

    fn using_bpf(&self) -> bool {
        Self::using_bpf(self)
    }

    fn bpf_chains_clean(&self) -> bool {
        Self::bpf_chains_clean(self)
    }

    fn disable_bpf(&mut self) -> Result<()> {
        Self::disable_bpf(self)
    }

    fn set(
        &mut self,
        uids: &BTreeSet<u32>,
        families: rules::Families,
        owners: rules::Owners,
    ) -> Result<()> {
        Self::set(self, uids, families, owners)
    }

    fn taken(&mut self) -> Result<bool> {
        Self::taken(self)
    }

    fn forget(&mut self) {
        Self::forget(self);
    }

    fn remove(&mut self) -> Result<()> {
        Self::remove(self)
    }
}

pub(super) trait DnsCapture {
    fn active_families(&self, requested: rules::Families) -> Option<rules::Families>;
    fn using_bpf(&self) -> bool;
    fn bpf_rejected(&self) -> bool;
    fn bpf_chains_clean(&self) -> bool;
    fn disable_bpf(&mut self) -> Result<()>;
    fn set(&mut self, uids: &BTreeSet<u32>, families: rules::Families) -> bool;
    fn taken(&mut self) -> Result<bool>;
    fn forget(&mut self);
    fn withdraw(&mut self) -> Result<()>;
    fn remove(&mut self) -> Result<()>;
}

impl DnsCapture for dns::Dns {
    fn active_families(&self, requested: rules::Families) -> Option<rules::Families> {
        Self::active_families(self, requested)
    }

    fn using_bpf(&self) -> bool {
        Self::using_bpf(self)
    }

    fn bpf_rejected(&self) -> bool {
        Self::bpf_rejected(self)
    }

    fn bpf_chains_clean(&self) -> bool {
        Self::bpf_chains_clean(self)
    }

    fn disable_bpf(&mut self) -> Result<()> {
        Self::disable_bpf(self)
    }

    fn set(&mut self, uids: &BTreeSet<u32>, families: rules::Families) -> bool {
        Self::set(self, uids, families)
    }

    fn taken(&mut self) -> Result<bool> {
        Self::taken(self)
    }

    fn forget(&mut self) {
        Self::forget(self);
    }

    fn withdraw(&mut self) -> Result<()> {
        Self::withdraw(self)
    }

    fn remove(&mut self) -> Result<()> {
        Self::remove(self)
    }
}

/// The rules that bring the active apps' connections and lookups here,
/// changed together for the same apps.
pub(super) struct CaptureRules<T = rules::Rules, D = dns::Dns> {
    tcp: T,
    dns: D,
    want_block_dot_853: bool,
    pins_pending_removal: bool,
    remove_pins: Box<dyn FnMut() -> Result<()>>,
    dns_uids: BTreeSet<u32>,
    dns_families: Option<rules::Families>,
}

impl CaptureRules<rules::Rules, dns::Dns> {
    /// Resolves once the DNS serving task stops so TCP 853 rejection can be
    /// withdrawn immediately.
    pub(super) async fn dns_stopped(&mut self) {
        self.dns.stopped().await;
    }
}

impl<T: TcpCapture, D: DnsCapture> CaptureRules<T, D> {
    pub(super) fn new(tcp: T, dns: D) -> Self {
        Self::with_pin_remover(tcp, dns, Box::new(crate::xtbpf::remove_pins))
    }

    fn with_pin_remover(tcp: T, dns: D, remove_pins: Box<dyn FnMut() -> Result<()>>) -> Self {
        Self {
            tcp,
            dns,
            want_block_dot_853: false,
            pins_pending_removal: false,
            remove_pins,
            dns_uids: BTreeSet::new(),
            dns_families: None,
        }
    }

    fn retry_bpf_cleanup(&mut self) {
        if !self.pins_pending_removal {
            return;
        }
        if !self.tcp.bpf_chains_clean()
            && let Err(error) = self.tcp.disable_bpf()
        {
            eprintln!("rules: {error:#}");
        }
        if !self.dns.bpf_chains_clean()
            && let Err(error) = self.dns.disable_bpf()
        {
            eprintln!("dns: {error:#}");
        }
        self.try_remove_pins();
    }

    fn try_remove_pins(&mut self) {
        if self.pins_pending_removal
            && !self.tcp.using_bpf()
            && !self.dns.using_bpf()
            && self.tcp.bpf_chains_clean()
            && self.dns.bpf_chains_clean()
        {
            match (self.remove_pins)() {
                Ok(()) => self.pins_pending_removal = false,
                Err(error) => eprintln!("rules: {error:#}"),
            }
        }
    }

    fn disable_dns_bpf(&mut self) {
        self.pins_pending_removal = true;
        if let Err(error) = self.dns.disable_bpf() {
            eprintln!("dns: {error:#}");
        }
        self.try_remove_pins();
    }

    fn sync_dns_bpf_fallback(&mut self) -> bool {
        if !(self.dns.bpf_rejected() && self.tcp.using_bpf()) {
            return false;
        }
        self.pins_pending_removal = true;
        if let Err(error) = self.tcp.disable_bpf() {
            eprintln!("rules: {error:#}");
        }
        self.try_remove_pins();
        true
    }

    fn install_dns(&mut self, lookups: &BTreeSet<u32>, families: rules::Families) -> bool {
        let installed = self.dns.set(lookups, families);
        if installed && !lookups.is_empty() {
            self.dns_uids = lookups.clone();
            self.dns_families = Some(families);
        } else {
            self.dns_uids.clear();
            self.dns_families = None;
        }
        installed
    }

    fn clear_dns(&mut self, families: rules::Families) {
        if !self.dns.set(&BTreeSet::new(), families) {
            // Best-effort netlink withdrawal if rule update already failed.
            let _ = self.dns.withdraw();
        }
        self.dns_uids.clear();
        self.dns_families = None;
    }

    fn dot_for_dns(
        &self,
        dns_installed: bool,
        uids: &BTreeSet<u32>,
        families: rules::Families,
    ) -> Option<rules::Families> {
        if dns_installed && !uids.is_empty() {
            self.want_block_dot_853
                .then(|| self.dns.active_families(families))
                .flatten()
        } else {
            None
        }
    }

    fn apply_second_tcp_update(
        &mut self,
        uids: &BTreeSet<u32>,
        families: rules::Families,
        final_dot: Option<rules::Families>,
    ) -> Result<()> {
        let tcp_was_bpf = self.tcp.using_bpf();
        self.tcp.set_block_dot_853(final_dot);
        let updated = self.tcp.set(uids, families, rules::Owners::Confirmed);
        if tcp_was_bpf && !self.tcp.using_bpf() {
            self.disable_dns_bpf();
            if updated.is_ok() {
                let dns_installed = self.install_dns(uids, families);
                let migrated_dot = self.dot_for_dns(dns_installed, uids, families);
                // `Rules::fallback_to_owner` installs owner rules with DoT 853
                // disabled, so enable it only after legacy DNS is confirmed.
                if migrated_dot.is_some() {
                    self.tcp.set_block_dot_853(migrated_dot);
                    let adjusted = self.tcp.set(uids, families, rules::Owners::Confirmed);
                    if adjusted.is_err() {
                        self.clear_dns(families);
                    }
                    return adjusted;
                }
                return Ok(());
            }
        }
        if updated.is_err() {
            self.clear_dns(families);
        }
        updated
    }

    /// Only refuse TCP 853 when port-53 DNS capture is live and installed for
    /// the same UIDs and address families so apps always keep a working DNS path.
    pub(super) fn set_block_dot_853(&mut self, enabled: bool) {
        self.want_block_dot_853 = enabled;
    }

    /// Whether somebody else deleted rules that should be there.
    pub(super) fn taken(&mut self) -> Result<bool> {
        Ok(self.tcp.taken()? || self.dns.taken()?)
    }

    /// Makes the next `set` install everything again.
    pub(super) fn forget(&mut self) {
        self.tcp.forget();
        self.dns.forget();
        self.dns_uids.clear();
        self.dns_families = None;
    }

    /// Captures the apps of `uids`. Lookups follow what connections do:
    /// none are brought for apps whose connections are not. A failure of
    /// lookup capture is its own, and leaves connections filtered.
    pub(super) fn set(
        &mut self,
        uids: &BTreeSet<u32>,
        families: rules::Families,
        owners: rules::Owners,
    ) -> Result<()> {
        let result = self.apply_set(uids, families, owners);
        self.try_remove_pins();
        result
    }

    fn apply_set(
        &mut self,
        uids: &BTreeSet<u32>,
        families: rules::Families,
        owners: rules::Owners,
    ) -> Result<()> {
        self.retry_bpf_cleanup();
        let dot_families = self
            .want_block_dot_853
            .then(|| self.dns.active_families(families))
            .flatten();
        // Only keep TCP 853 rejection in the initial restore when port-53
        // capture is already confirmed for every requested UID and family.
        let dns_ready = owners == rules::Owners::Confirmed
            && !uids.is_empty()
            && self.dns_families == Some(families)
            && uids.is_subset(&self.dns_uids);
        let initial_dot = if dns_ready { dot_families } else { None };
        let tcp_was_bpf = self.tcp.using_bpf();
        self.tcp.set_block_dot_853(initial_dot);
        let tcp = self.tcp.set(uids, families, owners);
        let mut effective_initial_dot = initial_dot;
        if tcp_was_bpf && !self.tcp.using_bpf() {
            self.disable_dns_bpf();
            effective_initial_dot = None;
        }
        let lookups = if tcp.is_ok() { uids } else { &BTreeSet::new() };
        let dns_installed = self.install_dns(lookups, families);
        let tcp_needs_fallback = self.sync_dns_bpf_fallback();
        if tcp.is_ok() {
            let final_dot = self.dot_for_dns(dns_installed, uids, families);
            if tcp_needs_fallback || final_dot != effective_initial_dot {
                return self.apply_second_tcp_update(uids, families, final_dot);
            }
        }
        tcp
    }

    /// Withdraws the lookup rules first: they need no lock, and the TCP
    /// rules may wait for one.
    pub(super) fn remove(&mut self) -> Result<()> {
        self.dns_uids.clear();
        self.dns_families = None;
        let withdrawn = self.dns.withdraw();
        let tcp = self.tcp.remove();
        let lookups = self.dns.remove();
        withdrawn.and(tcp).and(lookups)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use anyhow::bail;

    use super::*;
    use crate::rules::{Families, Owners};

    #[derive(Default)]
    struct Log {
        events: Vec<String>,
        fail_tcp_call: Option<usize>,
        tcp_calls: usize,
        dns_ok: bool,
        dns_families: Option<Families>,
        tcp_bpf: bool,
        dns_bpf: bool,
        tcp_bpf_dirty: bool,
        dns_bpf_dirty: bool,
        dns_bpf_rejected: bool,
        fail_tcp_disable_bpf: bool,
        fail_dns_disable_bpf: bool,
        fail_pin_removal: bool,
        pin_removal_attempts: usize,
        pin_removals: usize,
        tcp_fallback_on_set: bool,
        tcp_fallback_on_call: Option<usize>,
        tcp_clears_dirty_on_set: bool,
        dns_fallback_on_set: bool,
        dns_give_up_on_set: bool,
        dns_ok_after_disable_bpf: Option<bool>,
        tcp_taken: bool,
        dns_taken: bool,
    }

    struct FakeTcp {
        log: Rc<RefCell<Log>>,
        dot: Option<Families>,
    }

    impl TcpCapture for FakeTcp {
        fn set_block_dot_853(&mut self, families: Option<Families>) {
            self.dot = families;
        }

        fn using_bpf(&self) -> bool {
            self.log.borrow().tcp_bpf
        }

        fn bpf_chains_clean(&self) -> bool {
            !self.log.borrow().tcp_bpf_dirty
        }

        fn disable_bpf(&mut self) -> Result<()> {
            let mut log = self.log.borrow_mut();
            log.tcp_bpf = false;
            log.events.push("tcp disable_bpf".to_owned());
            if log.fail_tcp_disable_bpf {
                log.tcp_bpf_dirty = true;
                bail!("tcp cleanup failed");
            }
            log.tcp_bpf_dirty = false;
            Ok(())
        }

        fn set(&mut self, uids: &BTreeSet<u32>, families: Families, _owners: Owners) -> Result<()> {
            let mut log = self.log.borrow_mut();
            log.tcp_calls += 1;
            let call = log.tcp_calls;
            if log.tcp_clears_dirty_on_set {
                log.tcp_bpf_dirty = false;
            }
            if (log.tcp_fallback_on_set || log.tcp_fallback_on_call == Some(call)) && log.tcp_bpf {
                log.tcp_bpf = false;
                // Mirror `Rules::fallback_to_owner`, which installs owner rules
                // with DoT 853 disabled until legacy DNS is confirmed.
                self.dot = None;
            }
            log.events.push(format!(
                "tcp uids={} families={families:?} dot={:?}",
                uids.len(),
                self.dot
            ));
            if log.fail_tcp_call == Some(call) {
                bail!("tcp update failed");
            }
            Ok(())
        }

        fn taken(&mut self) -> Result<bool> {
            Ok(self.log.borrow().tcp_taken)
        }

        fn forget(&mut self) {
            let mut log = self.log.borrow_mut();
            log.tcp_taken = false;
            log.events.push("tcp forget".to_owned());
        }

        fn remove(&mut self) -> Result<()> {
            Ok(())
        }
    }

    struct FakeDns {
        log: Rc<RefCell<Log>>,
    }

    impl DnsCapture for FakeDns {
        fn active_families(&self, requested: Families) -> Option<Families> {
            match (self.log.borrow().dns_families, requested) {
                (Some(Families::DualStack), Families::DualStack) => Some(Families::DualStack),
                (Some(_), _) => Some(Families::Ipv4),
                (None, _) => None,
            }
        }

        fn using_bpf(&self) -> bool {
            self.log.borrow().dns_bpf
        }

        fn bpf_rejected(&self) -> bool {
            self.log.borrow().dns_bpf_rejected
        }

        fn bpf_chains_clean(&self) -> bool {
            !self.log.borrow().dns_bpf_dirty
        }

        fn disable_bpf(&mut self) -> Result<()> {
            let mut log = self.log.borrow_mut();
            log.dns_bpf = false;
            if let Some(ok) = log.dns_ok_after_disable_bpf {
                log.dns_ok = ok;
            }
            log.events.push("dns disable_bpf".to_owned());
            if log.fail_dns_disable_bpf {
                log.dns_bpf_dirty = true;
                bail!("dns cleanup failed");
            }
            log.dns_bpf_dirty = false;
            Ok(())
        }

        fn set(&mut self, uids: &BTreeSet<u32>, families: Families) -> bool {
            let mut log = self.log.borrow_mut();
            if log.dns_fallback_on_set && log.dns_bpf {
                log.dns_bpf = false;
                log.dns_bpf_rejected = true;
            } else if log.dns_give_up_on_set && log.dns_bpf {
                log.dns_bpf = false;
            }
            let ok = log.dns_ok;
            log.events.push(format!(
                "dns uids={} families={families:?} ok={ok}",
                uids.len()
            ));
            ok
        }

        fn taken(&mut self) -> Result<bool> {
            Ok(self.log.borrow().dns_taken)
        }

        fn forget(&mut self) {
            let mut log = self.log.borrow_mut();
            log.dns_taken = false;
            log.events.push("dns forget".to_owned());
        }

        fn withdraw(&mut self) -> Result<()> {
            self.log.borrow_mut().events.push("dns withdraw".to_owned());
            Ok(())
        }

        fn remove(&mut self) -> Result<()> {
            Ok(())
        }
    }

    fn harness(
        dns_ok: bool,
        dns_families: Option<Families>,
    ) -> (CaptureRules<FakeTcp, FakeDns>, Rc<RefCell<Log>>) {
        let log = Rc::new(RefCell::new(Log {
            dns_ok,
            dns_families,
            ..Log::default()
        }));
        let tcp = FakeTcp {
            log: log.clone(),
            dot: None,
        };
        let dns = FakeDns { log: log.clone() };
        let pin_log = log.clone();
        let remove_pins = Box::new(move || {
            let mut state = pin_log.borrow_mut();
            state.pin_removal_attempts += 1;
            if state.fail_pin_removal {
                bail!("pin removal denied");
            }
            state.pin_removals += 1;
            Ok(())
        });
        (CaptureRules::with_pin_remover(tcp, dns, remove_pins), log)
    }

    #[test]
    fn dot_rejection_enables_only_after_dns_capture_is_installed() {
        let (mut rules, log) = harness(true, Some(Families::DualStack));
        let uids = BTreeSet::from([10001]);
        rules.set_block_dot_853(true);
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        assert_eq!(
            log.borrow().events,
            [
                "tcp uids=1 families=DualStack dot=None",
                "dns uids=1 families=DualStack ok=true",
                "tcp uids=1 families=DualStack dot=Some(DualStack)",
            ]
        );
    }

    #[test]
    fn either_side_losing_its_rules_has_both_install_theirs_again_lookups_before_dot_rejection() {
        for tcp_taken in [false, true] {
            let (mut rules, log) = harness(true, Some(Families::DualStack));
            rules.set_block_dot_853(true);
            let uids = BTreeSet::from([10001]);
            let set = |rules: &mut CaptureRules<FakeTcp, FakeDns>| {
                log.borrow_mut().events.clear();
                rules
                    .set(&uids, Families::DualStack, Owners::Confirmed)
                    .unwrap();
                log.borrow().events.clone()
            };
            let first = set(&mut rules);
            assert!(!rules.taken().unwrap());
            assert_ne!(set(&mut rules), first);

            log.borrow_mut().tcp_taken = tcp_taken;
            log.borrow_mut().dns_taken = !tcp_taken;
            assert!(rules.taken().unwrap());
            log.borrow_mut().events.clear();
            rules.forget();
            assert_eq!(log.borrow().events, ["tcp forget", "dns forget"]);
            assert_eq!(set(&mut rules), first);
            assert!(!rules.taken().unwrap());
        }
    }

    #[test]
    fn failed_dns_install_leaves_base_capture_up_without_dot_rejection() {
        let (mut rules, log) = harness(false, Some(Families::DualStack));
        let uids = BTreeSet::from([10001]);
        rules.set_block_dot_853(true);
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        assert_eq!(
            log.borrow().events,
            [
                "tcp uids=1 families=DualStack dot=None",
                "dns uids=1 families=DualStack ok=false",
            ]
        );
    }

    #[test]
    fn failed_dot_rollback_after_dns_failure_is_propagated() {
        let (mut rules, log) = harness(true, Some(Families::DualStack));
        let both = BTreeSet::from([10001, 10002]);
        let one = BTreeSet::from([10001]);
        rules.set_block_dot_853(true);
        rules
            .set(&both, Families::DualStack, Owners::Confirmed)
            .unwrap();

        {
            let mut state = log.borrow_mut();
            state.events.clear();
            state.dns_ok = false;
            // Call 3 is the subset update (with DoT); call 4 is the DoT rollback.
            state.fail_tcp_call = Some(4);
        }
        assert!(
            rules
                .set(&one, Families::DualStack, Owners::Confirmed)
                .is_err()
        );
        assert_eq!(
            log.borrow().events,
            [
                "tcp uids=1 families=DualStack dot=Some(DualStack)",
                "dns uids=1 families=DualStack ok=false",
                "tcp uids=1 families=DualStack dot=None",
                "dns uids=0 families=DualStack ok=false",
                "dns withdraw",
            ]
        );
    }

    #[test]
    fn failed_dot_enable_withdraws_dns_capture_so_lookups_match_tcp() {
        let (mut rules, log) = harness(true, Some(Families::DualStack));
        let uids = BTreeSet::from([10001]);
        rules.set_block_dot_853(true);
        // Call 1 installs base TCP; call 2 enables DoT after DNS succeeds.
        log.borrow_mut().fail_tcp_call = Some(2);
        assert!(
            rules
                .set(&uids, Families::DualStack, Owners::Confirmed)
                .is_err()
        );
        assert_eq!(
            log.borrow().events,
            [
                "tcp uids=1 families=DualStack dot=None",
                "dns uids=1 families=DualStack ok=true",
                "tcp uids=1 families=DualStack dot=Some(DualStack)",
                "dns uids=0 families=DualStack ok=true",
            ]
        );
    }

    #[test]
    fn tcp_bpf_fallback_switches_dns_to_owner_before_installing_lookups() {
        let (mut rules, log) = harness(true, Some(Families::DualStack));
        {
            let mut state = log.borrow_mut();
            state.tcp_bpf = true;
            state.dns_bpf = true;
            state.tcp_fallback_on_set = true;
        }
        let uids = BTreeSet::from([10001]);
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        let state = log.borrow();
        assert!(!state.tcp_bpf);
        assert!(!state.dns_bpf);
        assert_eq!(
            state.events,
            [
                "tcp uids=1 families=DualStack dot=None",
                "dns disable_bpf",
                "dns uids=1 families=DualStack ok=true",
            ]
        );
    }

    #[test]
    fn dns_bpf_fallback_switches_tcp_to_owner_and_reapplies_capture() {
        let (mut rules, log) = harness(true, Some(Families::DualStack));
        {
            let mut state = log.borrow_mut();
            state.tcp_bpf = true;
            state.dns_bpf = true;
            state.dns_fallback_on_set = true;
        }
        let uids = BTreeSet::from([10001]);
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        let state = log.borrow();
        assert!(!state.tcp_bpf);
        assert!(!state.dns_bpf);
        assert_eq!(
            state.events,
            [
                "tcp uids=1 families=DualStack dot=None",
                "dns uids=1 families=DualStack ok=true",
                "tcp disable_bpf",
                "tcp uids=1 families=DualStack dot=None",
            ]
        );
        assert!(!rules.pins_pending_removal);
    }

    #[test]
    fn dns_give_up_without_bpf_rejection_leaves_tcp_bpf_running() {
        let (mut rules, log) = harness(false, Some(Families::DualStack));
        {
            let mut state = log.borrow_mut();
            state.tcp_bpf = true;
            state.dns_bpf = true;
            state.dns_give_up_on_set = true;
        }
        let uids = BTreeSet::from([10001]);
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        let state = log.borrow();
        assert!(state.tcp_bpf);
        assert!(!state.dns_bpf);
        assert!(!rules.pins_pending_removal);
        assert_eq!(
            state.events,
            [
                "tcp uids=1 families=DualStack dot=None",
                "dns uids=1 families=DualStack ok=false",
            ]
        );
    }

    #[test]
    fn pins_wait_until_both_sides_confirm_cleanup_and_retry_on_next_set() {
        let (mut rules, log) = harness(false, Some(Families::DualStack));
        {
            let mut state = log.borrow_mut();
            state.tcp_bpf = true;
            state.dns_bpf = true;
            state.dns_fallback_on_set = true;
            // Simulate IPv4 DNS chain cleanup failing during DNS fallback.
            state.dns_bpf_dirty = true;
        }
        let uids = BTreeSet::from([10001]);
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        assert!(!log.borrow().tcp_bpf);
        assert!(!log.borrow().dns_bpf);
        assert!(
            rules.pins_pending_removal,
            "pins must stay while DNS BPF chains remain dirty"
        );

        // Next set retries DNS BPF cleanup and clears pending pins once clean.
        log.borrow_mut().events.clear();
        log.borrow_mut().dns_ok = true;
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        assert!(!rules.pins_pending_removal);
        assert_eq!(
            log.borrow().events,
            [
                "dns disable_bpf",
                "tcp uids=1 families=DualStack dot=None",
                "dns uids=1 families=DualStack ok=true",
            ]
        );
    }

    #[test]
    fn dns_bpf_rejection_disables_tcp_bpf_even_when_tcp_set_failed() {
        let (mut rules, log) = harness(false, Some(Families::DualStack));
        {
            let mut state = log.borrow_mut();
            state.tcp_bpf = true;
            state.dns_bpf = true;
            state.fail_tcp_call = Some(1);
            state.dns_fallback_on_set = true;
        }
        let uids = BTreeSet::from([10001]);
        assert!(
            rules
                .set(&uids, Families::DualStack, Owners::Confirmed)
                .is_err()
        );
        let state = log.borrow();
        assert!(!state.tcp_bpf);
        assert!(!state.dns_bpf);
        assert!(!rules.pins_pending_removal);
        assert_eq!(
            state.events,
            [
                "tcp uids=1 families=DualStack dot=None",
                "dns uids=0 families=DualStack ok=false",
                "tcp disable_bpf",
            ]
        );
    }

    #[test]
    fn second_tcp_fallback_migrates_dns_to_legacy_and_updates_dot() {
        // Case 1: legacy DNS succeeds; fallback installs with dot=None first,
        // migrates DNS off BPF, and enables DoT 853 only after legacy DNS succeeds.
        let (mut rules, log) = harness(true, Some(Families::DualStack));
        {
            let mut state = log.borrow_mut();
            state.tcp_bpf = true;
            state.dns_bpf = true;
            state.tcp_fallback_on_call = Some(2);
        }
        rules.set_block_dot_853(true);
        let uids = BTreeSet::from([10001]);
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        {
            let state = log.borrow();
            assert!(!state.tcp_bpf);
            assert!(!state.dns_bpf);
            assert_eq!(state.pin_removals, 1);
            assert!(!rules.pins_pending_removal);
            assert_eq!(
                state.events,
                [
                    "tcp uids=1 families=DualStack dot=None",
                    "dns uids=1 families=DualStack ok=true",
                    "tcp uids=1 families=DualStack dot=None",
                    "dns disable_bpf",
                    "dns uids=1 families=DualStack ok=true",
                    "tcp uids=1 families=DualStack dot=Some(DualStack)",
                ]
            );
        }

        // Case 2: legacy DNS is unsupported after disable_bpf; DoT 853 was never
        // enabled on owner fallback so no extra TCP restore is needed.
        let (mut rules, log) = harness(true, Some(Families::DualStack));
        {
            let mut state = log.borrow_mut();
            state.tcp_bpf = true;
            state.dns_bpf = true;
            state.tcp_fallback_on_call = Some(2);
            state.dns_ok_after_disable_bpf = Some(false);
        }
        rules.set_block_dot_853(true);
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        let state = log.borrow();
        assert!(!state.tcp_bpf);
        assert!(!state.dns_bpf);
        assert_eq!(state.pin_removals, 1);
        assert!(!rules.pins_pending_removal);
        assert_eq!(
            state.events,
            [
                "tcp uids=1 families=DualStack dot=None",
                "dns uids=1 families=DualStack ok=true",
                "tcp uids=1 families=DualStack dot=None",
                "dns disable_bpf",
                "dns uids=1 families=DualStack ok=false",
            ]
        );
    }

    #[test]
    fn first_tcp_fallback_with_dns_ready_re_enables_dot_only_after_legacy_dns() {
        let (mut rules, log) = harness(true, Some(Families::DualStack));
        {
            let mut state = log.borrow_mut();
            state.tcp_bpf = true;
            state.dns_bpf = true;
        }
        let uids = BTreeSet::from([10001, 10002]);
        rules.set_block_dot_853(true);
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        log.borrow_mut().events.clear();
        log.borrow_mut().tcp_fallback_on_set = true;

        // Next steady-state update pauses one app (subset of dns_uids, so dns_ready=true
        // and initial_dot=Some(DualStack)), falls back on first tcp.set with dot=None,
        // migrates DNS, then re-enables DoT.
        let next_uids = BTreeSet::from([10001]);
        rules
            .set(&next_uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        let state = log.borrow();
        assert!(!state.tcp_bpf);
        assert!(!state.dns_bpf);
        assert_eq!(state.pin_removals, 1);
        assert_eq!(
            state.events,
            [
                "tcp uids=1 families=DualStack dot=None",
                "dns disable_bpf",
                "dns uids=1 families=DualStack ok=true",
                "tcp uids=1 families=DualStack dot=Some(DualStack)",
            ]
        );
    }

    #[test]
    fn pin_removal_runs_after_in_call_cleanup_and_retries_on_remove_error() {
        let (mut rules, log) = harness(true, Some(Families::DualStack));
        rules.pins_pending_removal = true;
        {
            let mut state = log.borrow_mut();
            state.tcp_bpf_dirty = true;
            state.fail_tcp_disable_bpf = true;
            state.tcp_clears_dirty_on_set = true;
            state.fail_pin_removal = true;
        }
        let uids = BTreeSet::from([10001]);
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        assert!(!log.borrow().tcp_bpf_dirty);
        assert_eq!(
            log.borrow().pin_removal_attempts,
            1,
            "set() must revisit try_remove_pins() after in-call cleanup succeeds"
        );
        assert_eq!(log.borrow().pin_removals, 0);
        assert!(
            rules.pins_pending_removal,
            "failed pin removal must remain pending for retry"
        );

        log.borrow_mut().fail_pin_removal = false;
        rules
            .set(&uids, Families::DualStack, Owners::Confirmed)
            .unwrap();
        assert_eq!(log.borrow().pin_removal_attempts, 2);
        assert_eq!(log.borrow().pin_removals, 1);
        assert!(!rules.pins_pending_removal);
    }
}
