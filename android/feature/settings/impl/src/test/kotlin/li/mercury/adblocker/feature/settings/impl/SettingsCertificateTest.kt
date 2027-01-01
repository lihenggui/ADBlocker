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

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import li.mercury.adblocker.core.data.apps.AppPlatformInfo
import li.mercury.adblocker.core.data.repository.AppsRepository
import li.mercury.adblocker.core.data.repository.CertificateSwitch
import li.mercury.adblocker.core.data.repository.DataChanges
import li.mercury.adblocker.core.data.repository.HookScopeRepository
import li.mercury.adblocker.core.data.repository.HttpsRepository
import li.mercury.adblocker.core.data.repository.ModuleRepository
import li.mercury.adblocker.core.data.repository.ModuleUpdater
import li.mercury.adblocker.core.data.vpn.VpnController
import li.mercury.adblocker.core.model.CertificateOption
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.InstalledApp
import li.mercury.adblocker.core.model.PinnedHost
import li.mercury.adblocker.core.model.UserData
import li.mercury.adblocker.core.model.VpnStatus
import li.mercury.adblocker.core.testing.MainDispatcherRule
import li.mercury.adblocker.core.testing.TestHookScopeRepository
import li.mercury.adblocker.core.testing.TestUserDataRepository
import li.mercury.adblocker.core.testing.unexpected
import org.junit.Rule
import java.time.Instant
import kotlin.test.Test
import kotlin.test.assertEquals
import li.mercury.adblocker.core.ui.R as UiR

@OptIn(ExperimentalCoroutinesApi::class)
class SettingsCertificateTest {
    @get:Rule
    val main = MainDispatcherRule()

    private val news = "com.example.news"
    private val hook = TestHookScopeRepository()
    private val userData = TestUserDataRepository(UserData(filterMethod = FilterMethod.Root))
    private val pin = PinnedHost(news, "news.example", Instant.EPOCH)

    private fun viewModel(pinned: List<PinnedHost>, hook: HookScopeRepository = this.hook): SettingsViewModel {
        val module = unexpected<ModuleRepository>()
        val changes = DataChanges()
        var shown = pinned
        val apps = object : AppsRepository by unexpected() {
            override suspend fun pinned(packageName: String?) = shown

            override suspend fun forgetPinned(packages: Set<String>) = changes.changing { shown = shown.filter { it.appKey !in packages } }
        }
        return SettingsViewModel(
            platform = object : AppPlatformInfo by unexpected() {
                override suspend fun notificationsAllowed() = true

                override suspend fun personalApps(packages: Set<String>) = packages.associateWith { InstalledApp(it, "News", icon = null, isSystem = false) }
            },
            userData = userData,
            daemon = unexpected(),
            module = module,
            updater = ModuleUpdater(userData, module),
            apps = apps,
            diagnostics = unexpected(),
            methods = unexpected(),
            https = object : HttpsRepository by unexpected() {
                override suspend fun certificateInstalled() = true
            },
            vpn = object : VpnController by unexpected() {
                override val status = MutableStateFlow(VpnStatus())
            },
            scheduler = unexpected(),
            mutations = AdvancedSettingsMutations(unexpected(), unexpected(), userData, CoroutineScope(SupervisorJob() + main.testDispatcher)),
            certificate = CertificateSwitch(hook, apps),
            changes = changes,
        )
    }

    private fun TestScope.show(viewModel: SettingsViewModel) {
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()
    }

    @Test
    fun givenRefusedHosts_whenShown_thenOnlyPersonalAppsHaveASwitch() = runTest {
        hook.connect()
        val viewModel = viewModel(listOf(pin, pin.copy(packageName = "com.example.work", profileSerial = 37), pin.copy(packageName = "@com.example.suite")))
        show(viewModel)

        assertEquals(mapOf(news to CertificateOption(accepts = false)), viewModel.uiState.value.service.certificates)
    }

    @Test
    fun givenNoFramework_whenOneConnects_thenTheSwitchAppears() = runTest {
        val viewModel = viewModel(listOf(pin))
        show(viewModel)
        assertEquals(emptyMap(), viewModel.uiState.value.service.certificates)

        hook.connect(news)
        runCurrent()

        assertEquals(mapOf(news to CertificateOption(accepts = true)), viewModel.uiState.value.service.certificates)
    }

    @Test
    fun givenAnAppThatIsNotRunning_whenTheUserAllowsIt_thenItsHostsLeaveTheList() = runTest {
        hook.connect()
        val work = pin.copy(profileSerial = 37)
        val viewModel = viewModel(listOf(pin, work))
        show(viewModel)

        viewModel.acceptCertificate(setOf(news))
        runCurrent()
        hook.answer(approved = true)
        runCurrent()

        assertEquals(listOf(work), viewModel.uiState.value.service.pinned.valueOrNull)
        val message = viewModel.pendingMessages.value.single().message
        assertEquals(UiR.string.core_ui_certificate_next_start, message.text)
        assertEquals(listOf<Any>("News"), message.args)
    }

    @Test
    fun givenSeveralRunningApps_whenTheUserAllowsThem_thenTheirRestartIsOfferedAtOnce() = runTest {
        val shop = "com.example.shop"
        hook.connect()
        hook.running = setOf(news, shop)
        val viewModel = viewModel(listOf(pin, pin.copy(packageName = shop)))
        show(viewModel)

        viewModel.acceptCertificate(setOf(news, shop))
        runCurrent()
        hook.answer(approved = true)
        runCurrent()

        val message = viewModel.pendingMessages.value.single().message
        assertEquals(UiR.string.core_ui_certificate_apps_after_restart, message.text)
        assertEquals(emptyList(), message.args)
        requireNotNull(message.onAction).invoke()
        runCurrent()
        assertEquals(listOf(news, shop), hook.forceStopped)
        assertEquals(emptyList(), viewModel.uiState.value.service.pinned.valueOrNull)
        assertEquals(UiR.string.core_ui_apps_force_stopped, viewModel.pendingMessages.value.last().message.text)
    }

    @Test
    fun givenADismissedRequest_whenAllowedLater_thenItsRefusalsAreForgotten() = runTest {
        hook.connect()
        val viewModel = viewModel(listOf(pin))
        show(viewModel)
        viewModel.acceptCertificate(setOf(news))
        runCurrent()
        viewModel.dismissCertificateRequest()
        runCurrent()

        hook.answer(approved = true)
        runCurrent()

        assertEquals(emptyList(), viewModel.uiState.value.service.pinned.valueOrNull)
        assertEquals(UiR.string.core_ui_certificate_next_start, viewModel.pendingMessages.value.single().message.text)
    }

    @Test
    fun givenAnAppEnabledInTheFramework_whenItsRequestIsRefused_thenOnlyTheSwitchIsLeft() = runTest {
        hook.connect()
        val silent = object : HookScopeRepository by hook {
            override val changes = emptyFlow<Unit>()
        }
        val viewModel = viewModel(listOf(pin), silent)
        show(viewModel)
        viewModel.acceptCertificate(setOf(news))
        runCurrent()

        hook.connect(news)
        hook.answer(approved = false)
        runCurrent()

        assertEquals(null, viewModel.uiState.value.service.certificateRequest)
        assertEquals(mapOf(news to CertificateOption(accepts = true)), viewModel.uiState.value.service.certificates)
    }

    @Test
    fun givenARefusal_whenAllowedLater_thenOnlyTheSwitchIsLeft() = runTest {
        hook.connect()
        val viewModel = viewModel(listOf(pin))
        show(viewModel)
        viewModel.acceptCertificate(setOf(news))
        runCurrent()
        hook.answer(approved = false)
        runCurrent()

        hook.answer(approved = true)
        runCurrent()

        assertEquals(null, viewModel.uiState.value.service.certificateRequest)
        assertEquals(mapOf(news to CertificateOption(accepts = true)), viewModel.uiState.value.service.certificates)
    }

    @Test
    fun givenSwitchesShown_whenTheVpnIsUsedInstead_thenTheyAreGone() = runTest {
        hook.connect(news)
        val viewModel = viewModel(listOf(pin))
        show(viewModel)
        assertEquals(setOf(news), viewModel.uiState.value.service.certificates.keys)

        userData.userData.value = UserData(filterMethod = FilterMethod.Vpn)
        viewModel.refresh()
        runCurrent()

        assertEquals(emptyMap(), viewModel.uiState.value.service.certificates)
    }

    @Test
    fun givenARunningApp_whenSwitchedOff_thenTheRestartIsOffered() = runTest {
        hook.connect(news)
        hook.running = setOf(news)
        val viewModel = viewModel(listOf(pin))
        show(viewModel)

        viewModel.rejectCertificate(news)
        runCurrent()

        assertEquals(mapOf(news to CertificateOption(accepts = false)), viewModel.uiState.value.service.certificates)
        val message = viewModel.pendingMessages.value.single().message
        assertEquals(UiR.string.core_ui_certificate_after_restart, message.text)
        assertEquals(listOf<Any>("News"), message.args)
        requireNotNull(message.onAction).invoke()
        runCurrent()
        assertEquals(listOf(news), hook.forceStopped)
    }

    @Test
    fun givenARequest_whenDeniedAndDismissed_thenTheSwitchStaysOff() = runTest {
        hook.connect()
        val viewModel = viewModel(listOf(pin))
        show(viewModel)
        viewModel.acceptCertificate(setOf(news))
        runCurrent()

        hook.answer(approved = false)
        runCurrent()
        assertEquals(true, viewModel.uiState.value.service.certificateRequest?.refused)
        viewModel.dismissCertificateRequest()
        runCurrent()

        assertEquals(null, viewModel.uiState.value.service.certificateRequest)
        assertEquals(mapOf(news to CertificateOption(accepts = false)), viewModel.uiState.value.service.certificates)
        assertEquals(emptyList(), viewModel.pendingMessages.value)
    }
}
