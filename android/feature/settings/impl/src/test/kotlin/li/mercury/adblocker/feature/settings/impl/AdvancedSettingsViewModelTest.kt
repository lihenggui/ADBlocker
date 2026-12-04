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

package li.mercury.adblocker.feature.settings.impl

import android.net.Uri
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.repository.DaemonRepository
import li.mercury.adblocker.core.data.repository.DataChanges
import li.mercury.adblocker.core.data.repository.DiagnosticsRepository
import li.mercury.adblocker.core.data.repository.HttpsRepository
import li.mercury.adblocker.core.data.repository.ModuleRepository
import li.mercury.adblocker.core.data.repository.ModuleUpdater
import li.mercury.adblocker.core.model.DaemonStatus
import li.mercury.adblocker.core.model.DnsBlockMode
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.DnsMode
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.ModuleState
import li.mercury.adblocker.core.model.StealthConfig
import li.mercury.adblocker.core.model.UserData
import li.mercury.adblocker.core.model.UserscriptSummary
import li.mercury.adblocker.core.testing.MainDispatcherRule
import li.mercury.adblocker.core.testing.TestUserDataRepository
import li.mercury.adblocker.core.testing.unexpected
import org.junit.Rule
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

@RunWith(RobolectricTestRunner::class)
@OptIn(ExperimentalCoroutinesApi::class)
class AdvancedSettingsViewModelTest {
    @get:Rule
    val main = MainDispatcherRule()

    private val changes = DataChanges()
    private val userData = TestUserDataRepository(UserData(filterMethod = FilterMethod.Vpn))
    private var urlFiltering = true
    private var cosmetic = true
    private var dnsConfig = DnsConfig(mode = DnsMode.Doh, server = "https://cloudflare-dns.com/dns-query", bootstrap = listOf("1.1.1.1", "1.0.0.1"))
    private var dnsReadFailure: AbdException? = null
    private var dnsWriteGate: CompletableDeferred<Unit>? = null
    private var dnsWriteCount = 0
    private var stealthConfig = StealthConfig()
    private val stealthWrites = mutableListOf<StealthConfig>()
    private var stealthWriteGate: CompletableDeferred<Unit>? = null
    private var userscripts = listOf(UserscriptSummary(id = "demo", name = "Demo", enabled = true, matchCount = 1))
    private var userscriptsReadGate: CompletableDeferred<Unit>? = null
    private val scriptToggleWrites = mutableListOf<Pair<String, Boolean>>()
    private var scriptWriteGate: CompletableDeferred<Unit>? = null
    private var importGate: CompletableDeferred<Unit>? = null
    private val importedMethods = mutableListOf<FilterMethod>()

    private val daemon = object : DaemonRepository by unexpected() {
        override suspend fun status(): DaemonStatus = DaemonStatus(
            running = true, pid = null, startedAt = null, version = null, apps = 0, rules = 1, hostRules = null,
            exclusions = null, paused = false, resumeAt = null, ipv6 = null, listsUpdated = null,
            urlFiltering = urlFiltering, cosmetic = cosmetic,
        )

        override suspend fun dnsConfig(): DnsConfig {
            dnsReadFailure?.let { throw it }
            return dnsConfig
        }

        override suspend fun setDnsConfig(config: DnsConfig) {
            dnsWriteCount++
            dnsWriteGate?.await()
            dnsConfig = config
            changes.notifyChanged()
        }

        override suspend fun stealthConfig(): StealthConfig = stealthConfig

        override suspend fun setStealthConfig(config: StealthConfig) {
            stealthWrites += config
            stealthWriteGate?.await()
            stealthConfig = config
            changes.notifyChanged()
        }

        override suspend fun userscripts(): List<UserscriptSummary> {
            userscriptsReadGate?.await()
            return userscripts
        }

        override suspend fun setUserscriptEnabled(id: String, enabled: Boolean) {
            scriptToggleWrites += id to enabled
            scriptWriteGate?.await()
            userscripts = userscripts.map { if (it.id == id) it.copy(enabled = enabled) else it }
            changes.notifyChanged()
        }

        override suspend fun removeUserscript(id: String) {
            userscripts = userscripts.filterNot { it.id == id }
            changes.notifyChanged()
        }

        override suspend fun setUrlFiltering(on: Boolean) {
            urlFiltering = on
            changes.notifyChanged()
        }

        override suspend fun setCosmetic(on: Boolean) {
            cosmetic = on
            changes.notifyChanged()
        }
    }

    private val diagnostics = object : DiagnosticsRepository by unexpected() {
        override suspend fun importUserscriptIf(source: Uri, shouldCommit: suspend () -> Boolean): UserscriptSummary? {
            importGate?.await()
            if (!shouldCommit()) return null
            importedMethods += userData.userData.value.method
            val added = UserscriptSummary(id = "demo", name = "Demo", enabled = true, matchCount = 1)
            userscripts = listOf(added)
            changes.notifyChanged()
            return added
        }
    }

    private val module = object : ModuleRepository by unexpected() {
        override suspend fun state() = ModuleState.Ready

        override suspend fun isStagedInManager() = false
    }

    private val appScope by lazy { CoroutineScope(SupervisorJob() + main.testDispatcher) }
    private val mutations by lazy {
        AdvancedSettingsMutations(
            daemon = daemon,
            diagnostics = diagnostics,
            userData = userData,
            appScope = appScope,
        )
    }

    private fun newViewModel(section: AdvancedSettingsSection) = AdvancedSettingsViewModel(
        section = section,
        userData = userData,
        daemon = daemon,
        module = module,
        updater = ModuleUpdater(userData, module),
        https = object : HttpsRepository by unexpected() {
            override fun certificateInstalled() = true
        },
        mutations = mutations,
        io = main.testDispatcher,
        changes = changes,
    )

    private fun TestScope.collect(vm: AdvancedSettingsViewModel) = backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) {
        vm.uiState.collect {}
    }.also { runCurrent() }

    @Test
    fun givenCustomDnsBootstrapBoundaries_whenValidated_thenAcceptsFourAndRejectsFive() {
        val base = DnsDraft.from(dnsConfig).selectCustom().withServer("https://dns.example/dns-query")
        assertEquals("", base.bootstrap)
        assertEquals(DnsBootstrapIssue.RequiredForHostname, base.bootstrapIssue)
        assertFalse(base.isValid)

        val fourIps = base.withBootstrap("1.1.1.1, 1.0.0.1, 8.8.8.8, 8.8.4.4")
        assertNull(fourIps.bootstrapIssue)
        assertTrue(fourIps.isValid)

        val fiveIps = base.withBootstrap("1.1.1.1, 1.0.0.1, 8.8.8.8, 8.8.4.4, 9.9.9.9")
        assertEquals(DnsBootstrapIssue.TooMany, fiveIps.bootstrapIssue)
        assertFalse(fiveIps.isValid)
    }

    @Test
    fun givenPresetServerWithCustomBootstrap_whenRoundTrippingThroughSystem_thenCustomBootstrapPreserved() {
        val customConfig = DnsConfig(
            mode = DnsMode.Doh,
            server = "https://cloudflare-dns.com/dns-query",
            bootstrap = listOf("203.0.113.10"),
        )
        val draft = DnsDraft.from(customConfig)
        assertTrue(draft.isCustom)

        val backToDoh = draft.withMode(DnsMode.System).withMode(DnsMode.Doh)
        assertTrue(backToDoh.isCustom)
        assertEquals("203.0.113.10", backToDoh.bootstrap)
    }

    @Test
    fun givenDnsSaveRequested_whenEditedOrSavedAgainBeforeDispatch_thenReservedSynchronously() = runTest {
        val gate = CompletableDeferred<Unit>()
        dnsWriteGate = gate
        val vm = newViewModel(AdvancedSettingsSection.Dns)
        collect(vm)

        vm.editDnsDraft { it.copy(blockMode = DnsBlockMode.Nxdomain) }
        vm.saveDns()
        // Attempt an edit and duplicate save BEFORE runCurrent() dispatches the coroutine.
        vm.editDnsDraft { it.copy(cname = false) }
        vm.saveDns()
        runCurrent()

        assertTrue(vm.uiState.value.dnsDraft?.cname == true)
        assertEquals(1, dnsWriteCount)

        gate.complete(Unit)
        runCurrent()
        assertEquals(DnsBlockMode.Nxdomain, dnsConfig.blockResponse)
        assertEquals(1, dnsWriteCount)
    }

    @Test
    fun givenSlowUserscriptsRead_whenDnsScreenOpens_thenDnsLoadsImmediatelyWithoutWaiting() = runTest {
        userscriptsReadGate = CompletableDeferred()
        val vm = newViewModel(AdvancedSettingsSection.Dns)
        collect(vm)

        assertNotNull(vm.uiState.value.dnsDraft)
        assertEquals(dnsConfig, vm.uiState.value.dnsConfig.valueOrNull)
    }

    @Test
    fun givenPresetThenIndividualStealthToggle_whenCoalesced_thenBothPersistAndPresetOutcomeAnnounced() = runTest {
        val gate = CompletableDeferred<Unit>()
        stealthWriteGate = gate
        val vm = newViewModel(AdvancedSettingsSection.Stealth)
        collect(vm)

        vm.updateStealth(announce = true) { RECOMMENDED_STEALTH }
        vm.updateStealth(announce = false) { it.copy(hideReferer = true) }
        runCurrent()

        stealthWriteGate = null
        gate.complete(Unit)
        runCurrent()

        val expected = RECOMMENDED_STEALTH.copy(hideReferer = true)
        assertEquals(expected, stealthConfig)
        assertEquals(expected, vm.uiState.value.stealthConfig.valueOrNull)
        assertEquals(R.string.feature_settings_stealth_saved, mutations.pendingMessages.value.single().message.text)
    }

    @Test
    fun givenQueuedUserscriptToggle_whenRemovedAndReimportedWithSameId_thenReplacementStaysEnabled() = runTest {
        userscripts = listOf(UserscriptSummary(id = "demo", name = "Demo", enabled = false, matchCount = 1))
        val gate = CompletableDeferred<Unit>()
        scriptWriteGate = gate
        val vm = newViewModel(AdvancedSettingsSection.Userscripts)
        collect(vm)

        vm.setUserscriptEnabled("demo", true)
        runCurrent()
        // Queue Off while On is still in flight, then remove and reimport.
        vm.setUserscriptEnabled("demo", false)
        vm.removeUserscript("demo")
        vm.importUserscript(Uri.parse("content://example/demo.user.js"))

        scriptWriteGate = null
        gate.complete(Unit)
        runCurrent()

        assertEquals(listOf("demo" to true), scriptToggleWrites)
        assertEquals(true, userscripts.single().enabled)
    }

    @Test
    fun givenMethodSwitchedDuringDelayedImportRead_whenReadCompletes_thenSkipsWrongMethod() = runTest {
        val gate = CompletableDeferred<Unit>()
        importGate = gate
        val vm = newViewModel(AdvancedSettingsSection.Userscripts)
        collect(vm)

        vm.importUserscript(Uri.parse("content://example/demo.user.js"))
        runCurrent()
        userData.setFilterMethod(FilterMethod.Root)
        gate.complete(Unit)
        runCurrent()

        assertTrue(importedMethods.isEmpty())
    }

    @Test
    fun givenStealthRestoredExternally_whenUserTogglesOneOption_thenRestoredOptionsArePreserved() = runTest {
        val vm = newViewModel(AdvancedSettingsSection.Stealth)
        collect(vm)

        vm.updateStealth(announce = false) { it.copy(stripTrackingParams = true) }
        runCurrent()
        assertEquals(StealthConfig(stripTrackingParams = true), stealthConfig)

        // Simulate restoring a backup that turned on sendGpc and hideReferer.
        stealthConfig = StealthConfig(sendGpc = true, hideReferer = true)
        changes.notifyChanged()
        runCurrent()

        vm.updateStealth(announce = false) { it.copy(stripClientData = true) }
        runCurrent()
        assertEquals(StealthConfig(sendGpc = true, hideReferer = true, stripClientData = true), stealthConfig)
    }

    @Test
    fun givenBlankServerWithCustomBootstrap_whenSwitchingThroughSystem_thenBootstrapPreserved() {
        val custom = DnsDraft.from(dnsConfig).selectCustom().withServer("").withBootstrap("203.0.113.10")
        val returned = custom.withMode(DnsMode.System).withMode(DnsMode.Doh)
        assertTrue(returned.isCustom)
        assertEquals("203.0.113.10", returned.bootstrap)
    }

    @Test
    fun givenDnsSaveInFlight_whenChildScreenCloses_thenWriteStillFinishesAndDeliversOutcome() = runTest {
        val gate = CompletableDeferred<Unit>()
        dnsWriteGate = gate
        val vm = newViewModel(AdvancedSettingsSection.Dns)
        val collector = collect(vm)

        vm.editDnsDraft { it.copy(blockMode = DnsBlockMode.Nxdomain) }
        vm.saveDns()
        runCurrent()
        collector.cancel()
        assertTrue(mutations.dnsSaving.value)

        gate.complete(Unit)
        runCurrent()

        assertEquals(DnsBlockMode.Nxdomain, dnsConfig.blockResponse)
        assertEquals(R.string.feature_settings_dns_saved, mutations.pendingMessages.value.single().message.text)
    }

    @Test
    fun givenHttpsPrerequisitesOff_whenUserscriptPrerequisitesEnabled_thenTurnsBothOn() = runTest {
        urlFiltering = false
        cosmetic = false
        val vm = newViewModel(AdvancedSettingsSection.Userscripts)
        collect(vm)

        vm.enableUserscriptPrerequisites()
        runCurrent()

        assertTrue(urlFiltering)
        assertTrue(cosmetic)
        assertEquals(true, vm.uiState.value.status.valueOrNull?.urlFiltering)
        assertEquals(true, vm.uiState.value.status.valueOrNull?.cosmetic)
    }
}
