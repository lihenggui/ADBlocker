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

//! Reading and publishing the configuration shared by both filtering methods.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use anyhow::{Context as _, Result};

use super::{Ctx, SelectionUpdate, SnapshotSelection};
use crate::allow::Allow;
use crate::app_policy::AppPolicies;
use crate::dns_config::DnsConfig;
use crate::exclusions::UserExclusions;
use crate::paths::Paths;
use crate::pause::Pauses;
use crate::policy::Policy;
use crate::settings::Settings;
use crate::state::{self, State};
use crate::stealth::StealthConfig;
use crate::userscript::Userscripts;

impl Ctx {
    pub fn snapshot(&self, ipv6: bool, selection: SnapshotSelection) -> State {
        let filters = self.lists.filters.read().unwrap().clone();
        let exclusions = self.lists.exclusions.read().unwrap().clone();
        let pid = std::process::id();
        let started = state::started();
        let (profile_tls, filtering_apps) = match selection {
            SnapshotSelection::Root => (
                self.selection
                    .profile_tls
                    .read()
                    .unwrap()
                    .keys()
                    .copied()
                    .collect(),
                self.selection.apps.read().unwrap().len(),
            ),
            SnapshotSelection::Vpn(filtering_apps) => (BTreeSet::new(), filtering_apps),
        };
        State {
            pid,
            started,
            rules: filters.rules,
            copies: filters.copies.clone(),
            host_rules: filters.host_rules,
            exclusions: exclusions.len(),
            exclusions_ready: exclusions.ready(),
            profile_tls,
            filtering_apps: Some(filtering_apps),
            ipv6,
        }
    }

    pub fn keep_written(&self, paths: &Paths) {
        self.services.stats.clone().keep_written(paths.stats());
        self.services.policy.clone().keep_written();
    }

    /// Reload sources that can be published without compiling filter rules.
    pub fn reload_sources(
        &self,
        paths: &Paths,
        forget: impl FnOnce(&Policy, &std::path::Path) -> std::io::Result<()>,
    ) {
        let current = self.lists.exclusions.read().unwrap().clone();
        match current.changed(&paths.exclusions()) {
            Ok(Some(new)) => *self.lists.exclusions.write().unwrap() = Arc::new(new),
            Ok(None) => {}
            Err(e) => eprintln!("exclusions: kept as they were: {e}"),
        }
        if let Err(error) = forget(&self.services.policy, &paths.forget()) {
            eprintln!("pins: pending removals could not be applied: {error}");
        }
    }

    /// Before filtering any app, verify the choices that can require its
    /// traffic to pass unread. Keep the last trust list for in-flight work
    /// when a reload fails and let the caller suspend new filtering.
    pub fn reload_user_policy(&self, paths: &Paths, now: u64) -> Result<(Settings, Pauses)> {
        let settings =
            Settings::try_read(&paths.settings(), Settings::UNSAID).context("reading settings")?;
        // Apply activity-buffer opt-out immediately so unrelated policy read
        // failures cannot leave retained history in memory.
        self.services
            .live
            .set_buffer_enabled(settings.activity_buffer);
        let pauses = Pauses::load(&paths.pauses(), now).context("reading pauses")?;
        let allow = Allow::try_load(&paths.allow()).context("reading trusted sites")?;
        let app_policies =
            AppPolicies::try_load(&paths.app_policy()).context("reading app policies")?;
        let user_exclusions = UserExclusions::try_load(&paths.https_exclusions())
            .context("reading HTTPS exclusions")?;
        let dns = DnsConfig::try_load(&paths.dns()).context("reading DNS config")?;
        let stealth =
            StealthConfig::try_load(&paths.stealth()).context("reading stealth config")?;
        let userscripts =
            Userscripts::try_load(&paths.userscripts()).context("reading userscripts")?;
        *self.lists.allow.write().unwrap() = Arc::new(allow);
        *self.selection.app_policies.write().unwrap() = Arc::new(app_policies);
        *self.selection.dns.write().unwrap() = Arc::new(dns);
        *self.selection.stealth.write().unwrap() = Arc::new(stealth);
        *self.selection.userscripts.write().unwrap() = Arc::new(userscripts);
        if !self
            .lists
            .exclusions
            .read()
            .unwrap()
            .user_eq(&user_exclusions)
        {
            let mut exclusions = self.lists.exclusions.write().unwrap();
            if !exclusions.user_eq(&user_exclusions) {
                *exclusions = Arc::new(exclusions.with_user(user_exclusions));
            }
        }
        Ok((settings, pauses))
    }

    pub fn publish_selection(
        &self,
        settings: Settings,
        chosen: Option<&BTreeSet<&str>>,
        active: BTreeMap<u32, String>,
        update: SelectionUpdate,
    ) -> usize {
        if let Some(chosen) = chosen {
            self.services.policy.keep_only(chosen);
        }
        let selection = &self.selection;
        let url_filtering = || {
            selection
                .url_filtering
                .store(settings.url_filtering, Relaxed)
        };
        let cosmetic = || selection.cosmetic.store(settings.cosmetic, Relaxed);
        selection
            .user_apps_only
            .store(settings.scope.user_apps_only(), Relaxed);
        // Preserve the publication order of each host. Root replaces the
        // profile verifiers before publishing the active map.
        match update {
            SelectionUpdate::Root(profiles) => {
                url_filtering();
                cosmetic();
                *selection.profile_tls.write().unwrap() = profiles;
            }
            SelectionUpdate::Vpn => {
                cosmetic();
                url_filtering();
            }
        }
        let active_count = active.len();
        let mut published = selection.apps.write().unwrap();
        *published = Arc::new(
            active
                .into_iter()
                .map(|(uid, name)| (uid, Arc::from(name)))
                .collect(),
        );
        self.services
            .policy
            .temporary
            .retain(|key| published.values().any(|name| name.as_ref() == key));
        active_count
    }
}
