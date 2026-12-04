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

package li.mercury.adblocker.feature.settings.api.navigation

import androidx.navigation3.runtime.NavKey
import kotlinx.serialization.Serializable

/** Appearance, updates, the filtering service, data and about. Opened from the top app bar. */
@Serializable
data object SettingsNavKey : NavKey

/** Upstream encrypted DNS, CNAME uncloaking and advanced DNS blocking options. */
@Serializable
data object DnsSettingsNavKey : NavKey

/** Opt-in HTTP tracking protection switches grouped by compatibility impact. */
@Serializable
data object StealthSettingsNavKey : NavKey

/** Local .user.js userscripts injected into matching HTTPS pages. */
@Serializable
data object UserscriptsSettingsNavKey : NavKey
