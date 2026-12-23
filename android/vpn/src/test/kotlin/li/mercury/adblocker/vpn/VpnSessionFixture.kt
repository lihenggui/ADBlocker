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

package li.mercury.adblocker.vpn

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import li.mercury.adblocker.core.engine.PersonalAppIdentity
import li.mercury.adblocker.core.engine.VpnBinding
import li.mercury.adblocker.core.model.DaemonStatus
import li.mercury.adblocker.core.model.FilterLevel
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.FilteredApp
import li.mercury.adblocker.core.testing.TestVpnAppRepository
import java.time.Instant

@OptIn(ExperimentalCoroutinesApi::class)
internal class VpnSessionFixture(test: TestScope) {
    val host = FakeHost()
    val engine = FakeEngine()
    val running = RunningVpn()
    val method = MutableStateFlow(FilterMethod.Vpn)
    val changes = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    val apps = TestVpnAppRepository(status(paused = false, resumeAt = null))
    var reloads = 0
    var wallClockOffsetMs = 0L

    val session = VpnSession(
        host = host,
        engine = engine,
        vpnApps = apps,
        reload = { reloads++ },
        method = method,
        changes = changes,
        running = running,
        ownPackage = OWN,
        scope = test.backgroundScope,
        now = { NOW.plusMillis(test.testScheduler.currentTime + wallClockOffsetMs) },
    )

    val state get() = running.status.value.state

    fun choose(vararg packages: String) {
        apps.chosen = packages.map { FilteredApp(it, FilterLevel.Full, pausedUntil = null) }
    }

    /** The system's side of the VPN: what was built, shown and stopped. */
    class FakeHost : VpnHost {
        val installed = mutableMapOf<String, Int>()
        val systemPackages = mutableSetOf<String>()
        val built = mutableListOf<Set<String>>()
        override fun personalAppIdentities(): List<PersonalAppIdentity> {
            inventories++
            inventoryFailure?.let { throw it }
            return installed.filter { (key, uid) -> key != OWN && uid in 10_000..19_999 }
                .map { (key, uid) -> PersonalAppIdentity(key, uid, setOf(key), isUserApp = key !in systemPackages) }
        }

        var inventories = 0
        var inventoryFailure: RuntimeException? = null
        var listAccess = false

        override fun appListAccess() = listAccess

        val closed = mutableListOf<Int>()
        val shown = mutableListOf<Shown?>()
        val finished = mutableListOf<Int>()
        val interruptions = mutableListOf<Boolean>()
        var revokedNotices = 0
        var givesDescriptor = true
        var isPrepared = true
        private var nextFd = 100

        override var alwaysOn = false
        override var lockdown = false
        override var networkHandle: Long? = 1L
        override var dnsServers: List<String> = emptyList()
        val builtWithVirtualDns = mutableListOf<Boolean>()
        override var ipv6 = true
        val builtIpv6 = mutableListOf<Boolean>()

        override fun uidOf(packageName: String): Int? = installed[packageName]

        override fun establish(apps: Set<String>, ipv6: Boolean, virtualDns: Boolean): Int? {
            built += apps
            builtIpv6 += ipv6
            builtWithVirtualDns += virtualDns
            return if (givesDescriptor) nextFd++ else null
        }

        override fun close(fd: Int) {
            closed += fd
        }

        override fun protect(fd: Int) = true

        override fun prepared() = isPrepared

        override fun show(shown: Shown?) {
            this.shown += shown
        }

        override fun filteringEnded(interrupted: Boolean) {
            interruptions += interrupted
        }

        override fun noticeRevoked() {
            revokedNotices++
        }

        override fun finish(startId: Int) {
            finished += startId
        }
    }

    /** The engine's stack: which descriptor it runs, if any. */
    class FakeEngine : VpnEngine {
        override suspend fun available() = true
        override var binding: VpnBinding? = null
        val started = mutableListOf<Int>()
        val startedDns = mutableListOf<List<String>>()
        val dnsUpdates = mutableListOf<List<String>>()
        var acceptsDnsUpdates = true
        var running: Int? = null
        var stops = 0
        var answer = 0
        var throwsOnStart = false

        /** Holds [stop] until it completes, as an engine that takes time to let go. */
        var stopGate: CompletableDeferred<Unit>? = null

        /** Runs while the engine stops, as a stack that ends meanwhile would tell. */
        var whileStopping: (() -> Unit)? = null

        override suspend fun start(tunFd: Int, ipv6: Boolean, dnsServers: List<String>): Int {
            if (throwsOnStart) throw IllegalStateException("the engine could not open")
            started += tunFd
            startedDns += dnsServers
            if (answer == 0) running = tunFd
            return answer
        }

        override suspend fun setDnsServers(dnsServers: List<String>): Boolean {
            dnsUpdates += dnsServers
            return acceptsDnsUpdates
        }

        override suspend fun <T> withPersonalAppSnapshot(apps: List<PersonalAppIdentity>, refresh: suspend () -> T): T = refresh()

        override suspend fun stop() {
            stopGate?.await()
            if (running != null) whileStopping?.invoke()
            stops++
            running = null
        }
    }

    companion object {
        const val OWN = "li.mercury.adblocker"
        const val NEWS = "com.example.news"
        const val SHOP = "com.example.shop"
        val NOW: Instant = Instant.parse("2026-11-19T12:00:00Z")

        fun status(paused: Boolean, resumeAt: Instant?) = DaemonStatus(
            running = true,
            pid = null,
            startedAt = null,
            version = null,
            apps = null,
            rules = null,
            hostRules = null,
            exclusions = null,
            paused = paused,
            resumeAt = resumeAt,
            ipv6 = null,
            listsUpdated = null,
        )
    }
}
