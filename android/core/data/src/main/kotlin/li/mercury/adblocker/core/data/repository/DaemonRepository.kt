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

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.sync.withLock
import li.mercury.adblocker.core.common.dispatchers.ADBlockerDispatchers.DEFAULT
import li.mercury.adblocker.core.common.dispatchers.Dispatcher
import li.mercury.adblocker.core.data.AbdClient
import li.mercury.adblocker.core.data.AbdWriteLock
import li.mercury.adblocker.core.data.fixedAbdClient
import li.mercury.adblocker.core.data.transport.AbdTransport
import li.mercury.adblocker.core.data.transport.EngineTransport
import li.mercury.adblocker.core.data.transport.RootTransport
import li.mercury.adblocker.core.model.DaemonStatus
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.FilterMethod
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

    /** Pauses filtering only if [expected] is still the active, settled method and currently running unpaused. */
    suspend fun pauseForMethod(expected: FilterMethod, minutes: Int?, allowMutation: () -> Boolean = { true }): Boolean {
        if (!allowMutation()) return false
        pause(minutes)
        return true
    }

    /** Resumes filtering only if [expected] is still the active, settled method and currently paused. */
    suspend fun resumeForMethod(expected: FilterMethod, allowMutation: () -> Boolean = { true }): Boolean {
        if (!allowMutation()) return false
        resume()
        return true
    }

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

internal class AbdDaemonRepository(
    private val abd: AbdClient,
    private val transportOf: (FilterMethod) -> AbdTransport,
    private val userData: UserDataRepository,
    private val writes: AbdWriteLock,
    private val changes: DataChanges,
    private val defaultDispatcher: CoroutineDispatcher,
    private val overview: OverviewRepository? = null,
) : DaemonRepository {
    @Inject
    constructor(
        abd: AbdClient,
        root: RootTransport,
        engine: EngineTransport,
        userData: UserDataRepository,
        writes: AbdWriteLock,
        changes: DataChanges,
        @Dispatcher(DEFAULT) defaultDispatcher: CoroutineDispatcher,
        overview: OverviewRepository,
    ) : this(
        abd = abd,
        transportOf = { method ->
            when (method) {
                FilterMethod.Root -> root
                FilterMethod.Vpn -> engine
            }
        },
        userData = userData,
        writes = writes,
        changes = changes,
        defaultDispatcher = defaultDispatcher,
        overview = overview,
    )

    override suspend fun status(): DaemonStatus {
        val method = userData.userData.first().method
        return transportOf(method).fixedAbdClient(defaultDispatcher).status().also { overview?.recordAuthorizedStatus(method, it) }
    }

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

    override suspend fun pause(minutes: Int?) = changes.changingPause { abd.pause(minutes) }

    override suspend fun resume() = changes.changingPause { abd.resume() }

    override suspend fun pauseForMethod(expected: FilterMethod, minutes: Int?, allowMutation: () -> Boolean): Boolean = runForMethod(expected, expectedPaused = false, allowMutation = allowMutation) { it.pause(minutes) }

    override suspend fun resumeForMethod(expected: FilterMethod, allowMutation: () -> Boolean): Boolean = runForMethod(expected, expectedPaused = true, allowMutation = allowMutation) { it.resume() }

    private suspend fun runForMethod(
        expected: FilterMethod,
        expectedPaused: Boolean,
        allowMutation: () -> Boolean,
        change: suspend (AbdClient) -> Unit,
    ): Boolean = writes.mutex.withLock {
        if (!allowMutation()) return@withLock false
        val settings = userData.userData.first()
        if (!settings.onboardingDone || settings.method != expected || settings.rootSwitchPending || settings.rootSwitchCancelling) {
            return@withLock false
        }
        val client = transportOf(expected).fixedAbdClient(defaultDispatcher)
        val live = client.status()
        // Recheck lock state right before mutating in case the device locked during status I/O.
        if (!allowMutation() || !live.running || live.paused != expectedPaused) {
            overview?.recordAuthorizedStatus(expected, live)
            return@withLock false
        }
        try {
            changes.changingPause { change(client) }
        } finally {
            // What was read before the change is not shown after it, should the read that follows fail.
            overview?.forgetStatus(expected)
        }
        true
    }
}
