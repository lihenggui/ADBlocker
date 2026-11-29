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

package li.mercury.adblocker.core.data.repository

import li.mercury.adblocker.core.data.AbdClient
import li.mercury.adblocker.core.model.DaemonStatus
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.ProxyConfig
import li.mercury.adblocker.core.model.ProxyPasswordUpdate
import li.mercury.adblocker.core.model.StealthConfig
import li.mercury.adblocker.core.model.UserscriptSummary
import javax.inject.Inject

/** Whether the daemon runs, and pausing it. */
interface DaemonRepository {
    suspend fun status(): DaemonStatus

    /** Pauses filtering of every app, for [minutes], or until resumed if null. */
    suspend fun pause(minutes: Int?)

    suspend fun resume()

    /** Off, no app is decrypted: every one is filtered by domain only. */
    suspend fun setUrlFiltering(on: Boolean)

    suspend fun setFilteringScope(scope: FilteringScope)

    /** On, the elements the lists name are hidden on decrypted pages. */
    suspend fun setCosmetic(on: Boolean)

    /** On, recent watch events are buffered in memory while nobody watches. */
    suspend fun setActivityBuffer(on: Boolean) {}

    /** Discards events currently held in the in-memory activity buffer. */
    suspend fun clearActivityBuffer() {}

    /** Upstream DNS and DNS blocking configuration. */
    suspend fun dnsConfig(): DnsConfig = DnsConfig()

    suspend fun setDnsConfig(config: DnsConfig) {}

    /** Opt-in Stealth tracking protection configuration. */
    suspend fun stealthConfig(): StealthConfig = StealthConfig()

    suspend fun setStealthConfig(config: StealthConfig) {}

    /** Locally installed `.user.js` userscripts. */
    suspend fun userscripts(): List<UserscriptSummary> = emptyList()

    suspend fun setUserscriptEnabled(id: String, enabled: Boolean) {}

    suspend fun removeUserscript(id: String) {}

    /** VPN-mode outbound proxy configuration. */
    suspend fun proxyConfig(): ProxyConfig = ProxyConfig()

    suspend fun setProxyConfig(config: ProxyConfig, password: ProxyPasswordUpdate = ProxyPasswordUpdate.Keep) {}
}

internal class AbdDaemonRepository @Inject constructor(
    private val abd: AbdClient,
    private val changes: DataChanges,
) : DaemonRepository {
    override suspend fun status(): DaemonStatus = abd.status()

    override suspend fun setFilteringScope(scope: FilteringScope) = changes.changing { abd.setFilteringScope(scope) }

    override suspend fun setUrlFiltering(on: Boolean) = changes.changing { abd.setUrlFiltering(on) }

    override suspend fun setCosmetic(on: Boolean) = changes.changing { abd.setCosmetic(on) }

    override suspend fun setActivityBuffer(on: Boolean) = changes.changing { abd.setActivityBuffer(on) }

    override suspend fun clearActivityBuffer() = abd.clearActivityBuffer()

    override suspend fun dnsConfig(): DnsConfig = abd.dnsConfig()

    override suspend fun setDnsConfig(config: DnsConfig) = changes.changing { abd.setDnsConfig(config) }

    override suspend fun stealthConfig(): StealthConfig = abd.stealthConfig()

    override suspend fun setStealthConfig(config: StealthConfig) = changes.changing { abd.setStealthConfig(config) }

    override suspend fun userscripts(): List<UserscriptSummary> = abd.userscripts()

    override suspend fun setUserscriptEnabled(id: String, enabled: Boolean) = changes.changing { abd.setUserscriptEnabled(id, enabled) }

    override suspend fun removeUserscript(id: String) = changes.changing { abd.removeUserscript(id) }

    override suspend fun proxyConfig(): ProxyConfig = abd.proxyConfig()

    override suspend fun setProxyConfig(config: ProxyConfig, password: ProxyPasswordUpdate) = changes.changing { abd.setProxyConfig(config, password) }

    override suspend fun pause(minutes: Int?) = changes.changing { abd.pause(minutes) }

    override suspend fun resume() = changes.changing { abd.resume() }
}
