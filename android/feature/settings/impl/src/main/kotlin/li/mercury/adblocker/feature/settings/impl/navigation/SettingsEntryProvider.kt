/*
 * Copyright (C) 2026 Mercury Li
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License version 3 as
 * published by the Free Software Foundation.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program. If not, see <https://www.gnu.org/licenses/>.
 */

package li.mercury.adblocker.feature.settings.impl.navigation

import androidx.hilt.lifecycle.viewmodel.compose.hiltViewModel
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import li.mercury.adblocker.core.navigation.Navigator
import li.mercury.adblocker.feature.https.api.navigation.HttpsNavKey
import li.mercury.adblocker.feature.settings.api.navigation.DnsSettingsNavKey
import li.mercury.adblocker.feature.settings.api.navigation.SettingsNavKey
import li.mercury.adblocker.feature.settings.api.navigation.StealthSettingsNavKey
import li.mercury.adblocker.feature.settings.api.navigation.UserscriptsSettingsNavKey
import li.mercury.adblocker.feature.settings.impl.AdvancedSettingsSection
import li.mercury.adblocker.feature.settings.impl.AdvancedSettingsViewModel
import li.mercury.adblocker.feature.settings.impl.DnsSettingsScreen
import li.mercury.adblocker.feature.settings.impl.SettingsScreen
import li.mercury.adblocker.feature.settings.impl.StealthSettingsScreen
import li.mercury.adblocker.feature.settings.impl.UserscriptsSettingsScreen

fun EntryProviderScope<NavKey>.settingsEntry(navigator: Navigator) {
    entry<SettingsNavKey> { key ->
        fun openFromSettings(target: NavKey) {
            if (navigator.state.currentKey == key) navigator.navigate(target)
        }
        SettingsScreen(
            onBack = { if (navigator.state.currentKey == key) navigator.goBack() },
            onOpenHttps = { openFromSettings(HttpsNavKey) },
            onOpenDns = { openFromSettings(DnsSettingsNavKey) },
            onOpenStealth = { openFromSettings(StealthSettingsNavKey) },
            onOpenUserscripts = { openFromSettings(UserscriptsSettingsNavKey) },
            viewModel = hiltViewModel(),
        )
    }
    entry<DnsSettingsNavKey> { key ->
        DnsSettingsScreen(
            onBack = { if (navigator.state.currentKey == key) navigator.goBack() },
            viewModel = hiltViewModel<AdvancedSettingsViewModel, AdvancedSettingsViewModel.Factory> {
                it.create(AdvancedSettingsSection.Dns)
            },
        )
    }
    entry<StealthSettingsNavKey> { key ->
        StealthSettingsScreen(
            onBack = { if (navigator.state.currentKey == key) navigator.goBack() },
            onOpenHttps = { if (navigator.state.currentKey == key) navigator.navigate(HttpsNavKey) },
            viewModel = hiltViewModel<AdvancedSettingsViewModel, AdvancedSettingsViewModel.Factory> {
                it.create(AdvancedSettingsSection.Stealth)
            },
        )
    }
    entry<UserscriptsSettingsNavKey> { key ->
        UserscriptsSettingsScreen(
            onBack = { if (navigator.state.currentKey == key) navigator.goBack() },
            onOpenHttps = { if (navigator.state.currentKey == key) navigator.navigate(HttpsNavKey) },
            viewModel = hiltViewModel<AdvancedSettingsViewModel, AdvancedSettingsViewModel.Factory> {
                it.create(AdvancedSettingsSection.Userscripts)
            },
        )
    }
}
