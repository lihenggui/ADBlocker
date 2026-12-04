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

package li.mercury.adblocker.feature.onboarding.impl

import android.content.Intent
import android.os.UserHandle
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.FilterCatalog
import li.mercury.adblocker.core.data.repository.AppsRepository
import li.mercury.adblocker.core.data.repository.DaemonRepository
import li.mercury.adblocker.core.data.repository.DeviceRepository
import li.mercury.adblocker.core.data.repository.FilterMethodRepository
import li.mercury.adblocker.core.data.repository.FilterMethodSwitch
import li.mercury.adblocker.core.data.repository.ListUpdateHandle
import li.mercury.adblocker.core.data.repository.ListUpdateScheduler
import li.mercury.adblocker.core.data.repository.ListsRepository
import li.mercury.adblocker.core.data.repository.ModuleRepository
import li.mercury.adblocker.core.data.vpn.VpnController
import li.mercury.adblocker.core.model.AppIconSource
import li.mercury.adblocker.core.model.AppInventory
import li.mercury.adblocker.core.model.AppUnavailableReason
import li.mercury.adblocker.core.model.DaemonStatus
import li.mercury.adblocker.core.model.DeviceCheck
import li.mercury.adblocker.core.model.DeviceCheckKind
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.InstalledApp
import li.mercury.adblocker.core.model.ListUpdateOutcome
import li.mercury.adblocker.core.model.ListUpdateStatus
import li.mercury.adblocker.core.model.LoadFailure
import li.mercury.adblocker.core.model.ModuleState
import li.mercury.adblocker.core.model.SharedAppMember
import li.mercury.adblocker.core.model.UpdateEvent
import li.mercury.adblocker.core.model.VpnState
import li.mercury.adblocker.core.model.VpnStatus
import li.mercury.adblocker.core.model.VpnTransferPart
import li.mercury.adblocker.core.model.WorkApp
import li.mercury.adblocker.core.model.WorkSelection
import li.mercury.adblocker.core.testing.MainDispatcherRule
import li.mercury.adblocker.core.testing.TestUserDataRepository
import li.mercury.adblocker.core.testing.unexpected
import org.junit.Rule
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

@RunWith(RobolectricTestRunner::class)
@OptIn(ExperimentalCoroutinesApi::class)
class OnboardingViewModelTest {
    @get:Rule
    val main = MainDispatcherRule()

    /** What was done, in order, by every double: the order is what the tests are about. */
    private val done = mutableListOf<String>()

    private var root = false
    private var languages = listOf("zh-Hans-CN")
    private var switchResult: FilterMethodSwitch = FilterMethodSwitch.Complete
    private var vpnFails = false
    private var vpnAfterStart = VpnState.On
    private val vpnStatus = MutableStateFlow(VpnStatus())
    private var suspendDownload = false
    private var downloadCancelled = false
    private var downloadFails = false
    private var updateSoonCalls = 0
    private var cancelPendingCalls = 0
    private val updateStatusFlow = MutableStateFlow(ListUpdateStatus())
    private var activeOutcome: CompletableDeferred<ListUpdateOutcome>? = null
    private var activeOnFailed: (suspend () -> Unit)? = null
    private var activeOnSucceeded: (suspend () -> Unit)? = null
    private val userData = TestUserDataRepository()
    private val subscriptions = FilterCatalog.setupLists(listOf("zh-Hans-CN"), "Etc/UTC").toMutableMap()
    private val browser = InstalledApp("com.example.browser", "Browser", AppIconSource("com.example.browser", "test"), isSystem = false)
    private val ordinaryApp = InstalledApp("com.example.notes", "Notes", AppIconSource("com.example.notes", "test"), isSystem = false)

    private val device = object : DeviceRepository {
        override fun languageTags() = languages

        override fun timeZoneId() = "Etc/UTC"

        override suspend fun check(kind: DeviceCheckKind) = DeviceCheck(
            kind,
            passed = when (kind) {
                DeviceCheckKind.Root, DeviceCheckKind.Kernel -> root
                else -> true
            },
            detail = null,
        )
    }

    private var configuredApps = emptySet<String>()
    private var configuredWork: WorkSelection? = null
    private var configuredScope: FilteringScope? = null
    private var workApp: InstalledApp? = null
    private var extraPersonalApps = emptyList<InstalledApp>()
    private var workUnavailable = false
    private var personalUnavailable = false
    private var sharedUid = false
    private var listWithheld = false
    private var installedFails = false

    private val apps = object : AppsRepository by unexpected() {
        override suspend fun installed(method: FilterMethod) = if (installedFails) {
            throw IllegalStateException("package manager died")
        } else if (listWithheld) {
            AppInventory(emptyList(), listWithheld = true)
        } else {
            installedApps(method)
        }

        private fun installedApps(method: FilterMethod) = AppInventory(
            listOf(
                ordinaryApp.copy(unavailableReason = AppUnavailableReason.SharedUid.takeIf { sharedUid && method == FilterMethod.Root }),
                browser,
            ) + extraPersonalApps + listOfNotNull(workApp.takeIf { method == FilterMethod.Root }),
            workUnavailable = workUnavailable && method == FilterMethod.Root,
            personalUnavailable = personalUnavailable && method == FilterMethod.Root,
        )

        override suspend fun configure(packages: Set<String>, work: WorkSelection) {
            configuredApps = packages
            configuredWork = work
            done += "configure apps"
        }
    }

    private val lists = object : ListsRepository by unexpected() {
        override suspend fun configure(choices: Map<String, Boolean>) {
            if (commandsRejected) throw AbdException.ModuleOutdated()
            subscriptions.putAll(choices)
            done += "configure lists"
        }

        override val updateStatus: StateFlow<ListUpdateStatus> = updateStatusFlow

        override fun startUpdate(
            onSucceeded: (suspend () -> Unit)?,
            onFailed: (suspend () -> Unit)?,
        ): ListUpdateHandle {
            done += "update"
            val generation = updateStatusFlow.value.generation + 1
            activeOnSucceeded = onSucceeded
            activeOnFailed = onFailed
            val outcome = CompletableDeferred<ListUpdateOutcome>()
            activeOutcome = outcome
            if (suspendDownload) {
                updateStatusFlow.value = ListUpdateStatus(generation = generation, running = true, total = 2)
            } else if (downloadFails) {
                val finished = ListUpdateOutcome.Finished(UpdateEvent.Finished(updated = 0, unchanged = 0, failed = 1))
                updateStatusFlow.value = ListUpdateStatus(generation = generation, running = false, outcome = finished)
                outcome.complete(finished)
            } else {
                val finished = ListUpdateOutcome.Finished(UpdateEvent.Finished(updated = 1, unchanged = 0, failed = 0))
                updateStatusFlow.value = ListUpdateStatus(generation = generation, running = false, outcome = finished)
                outcome.complete(finished)
            }
            return ListUpdateHandle(generation, outcome) {
                if (!outcome.isCompleted) {
                    downloadCancelled = true
                    updateStatusFlow.value = updateStatusFlow.value.copy(running = false, outcome = ListUpdateOutcome.Failed)
                    outcome.complete(ListUpdateOutcome.Failed)
                }
            }
        }

        override fun update(): Flow<UpdateEvent> = flow {
            done += "update"
            emit(UpdateEvent.Started(1))
            if (suspendDownload) {
                try {
                    awaitCancellation()
                } finally {
                    downloadCancelled = true
                }
            }
            emit(UpdateEvent.Finished(updated = 1, unchanged = 0, failed = 0))
        }
    }

    private val methods = object : FilterMethodRepository by unexpected() {
        override suspend fun rootAvailable() = root

        override suspend fun switchTo(method: FilterMethod): FilterMethodSwitch {
            done += "method $method"
            return switchResult
        }
    }

    private val vpn = object : VpnController {
        override suspend fun engineAvailable() = true
        override val status: StateFlow<VpnStatus> = vpnStatus

        override fun consentIntent(): Intent? = null

        override suspend fun start() {
            if (vpnFails) throw AbdException.EngineMissing()
            done += "vpn start"
            vpnStatus.value = VpnStatus(state = vpnAfterStart)
        }

        override suspend fun stop() = Unit
    }

    private val daemon = object : DaemonRepository by unexpected() {
        override suspend fun setFilteringScope(scope: FilteringScope) {
            configuredScope = scope
        }

        override suspend fun status() = DaemonStatus(
            running = true, pid = null, startedAt = null, version = null, apps = 1, rules = 1_000, hostRules = null,
            exclusions = null, paused = false, resumeAt = null, ipv6 = null, listsUpdated = null,
        )
    }

    /** Nothing in use, as also while a module flashed in Magisk or APatch waits for a restart. */
    private var moduleState = ModuleState.NotInstalled
    private var installerFailure: String? = null
    private var installFailure: AbdException? = null

    /** The module in use is older than the app and does not know what setup asks of it. */
    private var commandsRejected = false
    private var startFailure: AbdException? = null

    private val viewModel by lazy { newViewModel() }

    private fun newViewModel() = OnboardingViewModel(
        device = device,
        module = object : ModuleRepository by unexpected() {
            override suspend fun state() = moduleState

            override suspend fun installBundled(): Boolean {
                done += "install"
                installFailure?.let { throw it }
                installerFailure?.let { throw AbdException.CommandFailed(it) }
                moduleState = ModuleState.Ready
                return true
            }

            override suspend fun ensureRunning() {
                done += "start"
                startFailure?.let { throw it }
            }
        },
        apps = apps,
        lists = lists,
        userData = userData,
        scheduler = object : ListUpdateScheduler by unexpected() {
            override suspend fun updateSoon() {
                updateSoonCalls++
            }

            override suspend fun cancelPendingUpdate() {
                cancelPendingCalls++
            }
        },
        methods = methods,
        vpn = vpn,
        daemon = daemon,
    )

    /** Through the check, to the step after it. */
    private fun leaveTheCheck(model: OnboardingViewModel = viewModel) {
        model.next()
        model.next()
    }

    private fun pickBrowser() {
        viewModel.next()
        viewModel.togglePick(browser.appKey)
    }

    @Test
    fun appsAreListedForManualSelectionAndBackNavigationKeepsTheChoice() = runTest {
        leaveTheCheck()
        viewModel.next()
        assertEquals(listOf(browser, ordinaryApp), viewModel.uiState.value.apps)
        assertTrue(viewModel.uiState.value.picks.isEmpty())
        viewModel.togglePick(ordinaryApp.packageName)
        viewModel.next()
        viewModel.back()
        assertEquals(setOf(ordinaryApp.packageName), viewModel.uiState.value.picks)
    }

    @Test
    fun givenARootGroup_whenChoosingApps_thenOnlyAnExplicitPickSelectsOneGroupKey() = runTest {
        root = true
        val group = ordinaryApp.copy(
            packageName = "@com.example.suite",
            sharedProfileSerial = 37,
            sharedMembers = listOf(SharedAppMember(ordinaryApp.packageName, ordinaryApp.label), SharedAppMember("com.example.hidden", "com.example.hidden")),
        )
        workApp = group
        leaveTheCheck()
        viewModel.next()
        assertTrue(viewModel.uiState.value.picks.isEmpty())
        viewModel.togglePick(group.appKey)
        assertEquals(setOf("37:@com.example.suite"), viewModel.uiState.value.picks)
        viewModel.togglePick(group.appKey)
        assertTrue(viewModel.uiState.value.picks.isEmpty())
    }

    @Test
    fun givenTheSamePackageInBothProfiles_whenSettingUpRoot_thenBothInstancesCanBeChosen() = runTest {
        root = true
        val work = InstalledApp(
            packageName = browser.packageName,
            label = browser.label,
            icon = null,
            isSystem = false,
            work = WorkApp(37, UserHandle.getUserHandleForUid(1_010_000), null, quiet = false, available = true),
        )
        workApp = work
        leaveTheCheck()
        viewModel.next()
        assertEquals(setOf(browser.appKey, work.appKey), viewModel.uiState.value.apps.filter { it.packageName == browser.packageName }.map { it.appKey }.toSet())

        viewModel.togglePick(work.appKey)
        assertEquals(setOf(work.appKey), viewModel.uiState.value.picks)
        viewModel.togglePick(browser.appKey)
        assertEquals(setOf(browser.appKey, work.appKey), viewModel.uiState.value.picks)

        viewModel.back()
        viewModel.back()
        root = false
        viewModel.runChecks()
        runCurrent()
        viewModel.next()
        viewModel.next()
        assertEquals(FilterMethod.Vpn, viewModel.uiState.value.method)
        assertTrue(viewModel.uiState.value.apps.none { it.work != null })
        assertEquals(setOf(browser.appKey), viewModel.uiState.value.picks)

        viewModel.back()
        viewModel.back()
        root = true
        viewModel.runChecks()
        runCurrent()
        viewModel.next()
        viewModel.next()
        assertEquals(setOf(browser.appKey, work.appKey), viewModel.uiState.value.picks)
        viewModel.next()
        viewModel.next()
        assertEquals(setOf(browser.appKey, work.appKey), configuredApps)
        assertEquals(WorkSelection.Replace, configuredWork)
    }

    @Test
    fun givenTheSystemWithholdsTheAppList_whenItIsAllowedAndReadAgain_thenTheAppsAreListed() = runTest {
        listWithheld = true
        leaveTheCheck()
        viewModel.next()
        assertTrue(viewModel.uiState.value.appListWithheld)
        assertEquals(emptyList(), viewModel.uiState.value.apps)

        listWithheld = false
        viewModel.loadApps()

        assertFalse(viewModel.uiState.value.appListWithheld)
        assertEquals(setOf(ordinaryApp.appKey, browser.appKey), viewModel.uiState.value.apps.map { it.appKey }.toSet())
    }

    @Test
    fun givenTheVpnAppListCannotBeRead_whenTheAppsStepOpens_thenItIsUnavailableNotEmpty() = runTest {
        installedFails = true
        leaveTheCheck()
        viewModel.next()

        assertTrue(viewModel.uiState.value.personalEligibilityUnavailable)
        viewModel.next()
        assertEquals(OnboardingStep.Apps, viewModel.uiState.value.step)
    }

    @Test
    fun givenPersonalEligibilityFailure_whenContinuingSetup_thenRetryIsRequiredAndChoiceSurvives() = runTest {
        root = true
        personalUnavailable = true
        leaveTheCheck()
        pickBrowser()
        assertEquals(setOf(browser.appKey), viewModel.uiState.value.picks)
        assertTrue(viewModel.uiState.value.personalEligibilityUnavailable)

        viewModel.next()
        assertEquals(OnboardingStep.Apps, viewModel.uiState.value.step)

        personalUnavailable = false
        sharedUid = true
        viewModel.loadApps()
        viewModel.togglePick(ordinaryApp.appKey)
        assertFalse(viewModel.uiState.value.personalEligibilityUnavailable)
        assertEquals(setOf(browser.appKey), viewModel.uiState.value.picks)

        viewModel.next()
        assertEquals(OnboardingStep.Lists, viewModel.uiState.value.step)
    }

    @Test
    fun givenAllAppsWithNoExplicitPicks_whenInstallingVpn_thenVpnStarts() = runTest {
        val vm = viewModel
        assertFalse(vm.uiState.value.willStartVpn)
        vm.setFilteringScope(FilteringScope.All)
        assertTrue(vm.uiState.value.willStartVpn)
        vm.startVpn()
        assertEquals(FilteringScope.All, configuredScope)
        assertTrue("vpn start" in done)
    }

    @Test
    fun givenUserAppsWithNoExplicitPicks_whenInstallingVpn_thenVpnStartsAndCountsOnlyUserApps() = runTest {
        val vm = viewModel
        val preinstalled = InstalledApp("com.example.preinstalled", "Preinstalled", null, isSystem = false, isUserInstalled = false)
        extraPersonalApps = listOf(preinstalled)
        leaveTheCheck()
        vm.next()
        vm.setFilteringScope(FilteringScope.User)

        assertTrue(vm.uiState.value.willStartVpn)
        // ordinaryApp and browser are user-installed; preinstalled is excluded from User scope.
        assertEquals(2, vm.uiState.value.setupAppCount)

        vm.startVpn()
        assertEquals(FilteringScope.User, configuredScope)
        assertTrue("vpn start" in done)
    }

    @Test
    fun givenSharedUidUncheckedByRoot_whenSettingUpVpn_thenPersonalChoiceIsAvailable() = runTest {
        sharedUid = true
        leaveTheCheck()
        viewModel.next()
        viewModel.togglePick(ordinaryApp.appKey)
        assertEquals(FilterMethod.Vpn, viewModel.uiState.value.method)
        assertEquals(setOf(ordinaryApp.appKey), viewModel.uiState.value.picks)
    }

    @Test
    fun givenIncompleteRootInventory_whenRootModeIsSetUp_thenTheSavedWorkAppsAreKept() = runTest {
        root = true
        workUnavailable = true
        leaveTheCheck()
        pickBrowser()
        assertEquals(setOf(browser.appKey), viewModel.uiState.value.picks)

        viewModel.next()
        viewModel.next()
        assertEquals(setOf(browser.appKey), configuredApps)
        assertEquals(WorkSelection.Keep, configuredWork)
    }

    @Test
    fun givenDeviceLocales_whenSuggestingLists_thenLanguageOrRegionSelectsRegionalDefaults() {
        fun url(id: String) = FilterCatalog.entries.first { it.id == id }.url
        val china = url("easylist_china")
        val japan = url("japanese_filters")
        val chinese = FilterCatalog.setupLists(listOf("zh-Hans-CN"), "Etc/UTC")

        assertEquals(true, chinese[china])
        assertEquals(true, chinese[url("adguard_chinese")])
        assertEquals(true, chinese[url("awavenue")])
        assertEquals(true, chinese[url("anti_ad")])
        assertEquals(null, chinese[japan])
        assertEquals(false, FilterCatalog.setupLists(listOf("ja-JP"), "Etc/UTC")[china])
        assertEquals(true, FilterCatalog.setupLists(listOf("ja-JP"), "Etc/UTC")[japan])
        assertEquals(true, FilterCatalog.setupLists(listOf("en-US", "ja-JP"), "Etc/UTC")[japan])
        assertEquals(true, FilterCatalog.setupLists(listOf("en-JP"), "Etc/UTC")[japan])
        assertEquals(true, FilterCatalog.setupLists(listOf("pt-BR"), "Etc/UTC")[url("easylist_portuguese")])
        assertEquals(false, FilterCatalog.setupLists(listOf("en-US"), "Etc/UTC")[china])
        assertEquals(FilterCatalog.setupLists(listOf("en-US"), "Etc/UTC"), FilterCatalog.setupLists(emptyList(), "Etc/UTC"))
    }

    @Test
    fun givenAModuleWaitingForARestart_whenSettingUp_thenRootModeIsSetUpAndFiltersNow() = runTest {
        root = true
        languages = listOf("ja-JP")
        leaveTheCheck()
        repeat(3) { viewModel.next() }

        val china = FilterCatalog.entries.first { it.id == "easylist_china" }.url
        val japan = FilterCatalog.entries.first { it.id == "japanese_filters" }.url
        assertEquals(listOf("install", "configure lists", "configure apps", "update"), done)
        assertEquals(false, subscriptions[china])
        assertEquals(true, subscriptions[japan])
        assertEquals(InstallState.Done(active = true, apps = 0), viewModel.uiState.value.install)
        assertTrue(userData.userData.value.pendingApps.isEmpty())
    }

    @Test
    fun givenRootModeReady_whenSettingUp_thenNothingIsInstalledAndItIsMadeToRun() = runTest {
        root = true
        moduleState = ModuleState.Ready
        leaveTheCheck()
        repeat(3) { viewModel.next() }

        assertEquals(listOf("start", "configure lists", "configure apps", "update"), done)
        assertTrue(viewModel.uiState.value.install is InstallState.Done)
    }

    @Test
    fun givenRootModeReadyButItDoesNotRun_whenSettingUp_thenSetupFails() = runTest {
        root = true
        moduleState = ModuleState.Ready
        startFailure = AbdException.TimedOut()
        leaveTheCheck()
        repeat(3) { viewModel.next() }

        assertEquals(InstallState.Failed(LoadFailure.TimedOut), viewModel.uiState.value.install)
        assertEquals(listOf("start"), done)

        startFailure = null
        viewModel.install()
        assertEquals(listOf("start", "start", "configure lists", "configure apps", "update"), done)
        assertTrue(viewModel.uiState.value.install is InstallState.Done)
    }

    @Test
    fun givenAModuleItsManagerHoldsForARestart_whenSettingUp_thenItIsUsedAsItIsWithoutInstalling() = runTest {
        root = true
        moduleState = ModuleState.NeedsRestart
        leaveTheCheck()
        repeat(3) { viewModel.next() }

        assertEquals(listOf("start", "configure lists", "configure apps", "update"), done)
        assertTrue(viewModel.uiState.value.install is InstallState.Done)
    }

    @Test
    fun givenAnOlderModuleItsManagerHoldsForARestart_whenItRejectsSetup_thenSetupFailsAsOutdated() = runTest {
        root = true
        moduleState = ModuleState.NeedsRestart
        commandsRejected = true
        leaveTheCheck()
        repeat(3) { viewModel.next() }

        assertEquals(InstallState.Failed(LoadFailure.ModuleOutdated), viewModel.uiState.value.install)
        assertEquals(listOf("start"), done)
    }

    @Test
    fun givenADaemonThatDoesNotComeUpAfterInstalling_whenSettingUp_thenSetupFails() = runTest {
        root = true
        moduleState = ModuleState.NotInstalled
        installFailure = AbdException.TimedOut()
        leaveTheCheck()
        repeat(3) { viewModel.next() }

        assertEquals(InstallState.Failed(LoadFailure.TimedOut), viewModel.uiState.value.install)
        assertEquals(listOf("install"), done)
    }

    @Test
    fun givenTheInstallerFails_whenSettingUp_thenOnlyWhatItSaidIsShownAndItCanBeTriedAgain() = runTest {
        root = true
        moduleState = ModuleState.NotInstalled
        installerFailure = "Not enough free space"
        leaveTheCheck()
        repeat(3) { viewModel.next() }

        assertEquals(InstallState.Failed(LoadFailure.Failed, detail = "Not enough free space"), viewModel.uiState.value.install)
        assertEquals(listOf("install"), done)
        assertEquals(OnboardingStep.Lists, viewModel.uiState.value.previousStep)

        installerFailure = null
        viewModel.install()
        assertEquals(listOf("install", "install", "configure lists", "configure apps", "update"), done)
        assertTrue(viewModel.uiState.value.install is InstallState.Done)
    }

    @Test
    fun setupWithNoAppsSavesTheListsWithoutStartingTheVpn() = runTest {
        languages = listOf("ja-JP")
        leaveTheCheck()
        repeat(3) { viewModel.next() }
        viewModel.startVpn()
        viewModel.finish()

        val china = FilterCatalog.entries.first { it.id == "easylist_china" }.url
        val japan = FilterCatalog.entries.first { it.id == "japanese_filters" }.url
        assertEquals(listOf("method Vpn", "configure lists", "configure apps"), done)
        assertEquals(false, subscriptions[china])
        assertEquals(true, subscriptions[japan])
        assertTrue(userData.userData.value.onboardingDone)
    }

    @Test
    fun givenTheAppListIsWithheldAndNoRootSettings_whenSavingVpnSetup_thenNoTransferWarningAppears() = runTest {
        listWithheld = true
        leaveTheCheck()
        repeat(3) { viewModel.next() }
        viewModel.startVpn()

        assertTrue(viewModel.uiState.value.appListWithheld)
        assertEquals(InstallState.Done(active = false, apps = 0), viewModel.uiState.value.install)
        assertNull(viewModel.uiState.value.vpnTransferFailure)
    }

    @Test
    fun withoutRootTheCheckGoesOnWithTheVpnAndNothingOfTheModuleIsTouched() = runTest {
        leaveTheCheck()
        assertEquals(OnboardingStep.About, viewModel.uiState.value.step)
        assertEquals(FilterMethod.Vpn, viewModel.uiState.value.method)

        // On to the start step: the VPN waits for its grants, and the module is never asked about.
        repeat(3) { viewModel.next() }
        assertEquals(OnboardingStep.Install, viewModel.uiState.value.step)
        assertEquals(InstallState.Idle, viewModel.uiState.value.install)
        assertTrue(done.isEmpty())
    }

    @Test
    fun withRootTheCheckGoesOnWithTheModule() = runTest {
        root = true
        leaveTheCheck()
        assertEquals(FilterMethod.Root, viewModel.uiState.value.method)
    }

    @Test
    fun theMethodIsStoredBeforeTheAppsAndListsAreWrittenAndTheVpnStartsBeforeTheDownload() = runTest {
        leaveTheCheck()
        pickBrowser()
        viewModel.toggleList(viewModel.uiState.value.lists.keys.first())
        viewModel.startVpn()

        assertEquals(listOf("method Vpn", "configure lists", "configure apps", "vpn start", "update"), done)
        val install = viewModel.uiState.value.install as InstallState.Done
        assertTrue(install.active)
        assertEquals(1_000, install.rules)
        assertEquals(ListsDownload.Downloaded, install.lists)
    }

    @Test
    fun givenRootSettingsCouldNotBeCarried_whenVpnSetupFinishes_thenTheIncompleteTransferRemainsVisible() = runTest {
        val incomplete = FilterMethodSwitch.VpnTransferIncomplete(setOf(VpnTransferPart.Rules, VpnTransferPart.TrustedSites))
        switchResult = incomplete
        leaveTheCheck()
        pickBrowser()
        viewModel.startVpn()

        assertEquals(incomplete, viewModel.uiState.value.vpnTransferFailure)
        assertTrue((viewModel.uiState.value.install as InstallState.Done).active)
        assertEquals(setOf(browser.packageName), configuredApps)
    }

    @Test
    fun aRefusedConsentGoesBackToTheStartStepSayingSoUntilItIsGiven() = runTest {
        leaveTheCheck()
        viewModel.consentRefused()
        assertEquals(InstallState.Idle, viewModel.uiState.value.install)
        assertTrue(viewModel.uiState.value.consentRefused)
        assertTrue(done.isEmpty())

        pickBrowser()
        viewModel.startVpn()
        assertFalse(viewModel.uiState.value.consentRefused)
    }

    @Test
    fun aVpnThatCannotStartFailsWithoutDownloadingAndCanBeTriedAgain() = runTest {
        vpnFails = true
        leaveTheCheck()
        pickBrowser()
        viewModel.startVpn()
        assertEquals(InstallState.Failed(LoadFailure.EngineMissing), viewModel.uiState.value.install)
        assertFalse("update" in done)

        vpnFails = false
        viewModel.startVpn()
        assertTrue(viewModel.uiState.value.install is InstallState.Done)
    }

    @Test
    fun retryingSetupInANewViewModelReplacesThePriorAppSelection() = runTest {
        vpnFails = true
        leaveTheCheck()
        pickBrowser()
        viewModel.startVpn()

        assertEquals(setOf(browser.packageName), configuredApps)

        val restarted = newViewModel()
        leaveTheCheck(restarted)
        restarted.startVpn()
        assertEquals(emptySet(), configuredApps)
        assertEquals(InstallState.Done(active = false, apps = 0), restarted.uiState.value.install)
    }

    @Test
    fun theListsWaitForTheVpnAndStartupFailureCanBeRetried() = runTest {
        vpnAfterStart = VpnState.Starting
        leaveTheCheck()
        pickBrowser()
        viewModel.startVpn()
        assertEquals(InstallState.Running(InstallStage.Vpn, 0.3f), viewModel.uiState.value.install)
        assertFalse("update" in done)

        vpnStatus.value = VpnStatus(state = VpnState.Failed)
        runCurrent()
        assertEquals(InstallState.Failed(LoadFailure.Failed), viewModel.uiState.value.install)
        assertFalse("update" in done)

        vpnAfterStart = VpnState.On
        viewModel.startVpn()
        assertTrue(viewModel.uiState.value.install is InstallState.Done)
    }

    @Test
    fun losingTheVpnDuringTheDownloadCancelsSetup() = runTest {
        vpnAfterStart = VpnState.Starting
        suspendDownload = true
        leaveTheCheck()
        pickBrowser()
        viewModel.startVpn()
        vpnStatus.value = VpnStatus(state = VpnState.On)
        runCurrent()
        assertEquals(InstallState.Done(active = true, apps = 1, lists = ListsDownload.Downloading(0f)), viewModel.uiState.value.install)

        vpnStatus.value = VpnStatus(state = VpnState.Revoked)
        runCurrent()
        assertTrue(downloadCancelled)
        assertEquals(InstallState.Failed(LoadFailure.Failed), viewModel.uiState.value.install)
    }

    @Test
    fun losingTheVpnBeforeFinishLeavesOnboardingOpen() = runTest {
        leaveTheCheck()
        pickBrowser()
        viewModel.startVpn()
        assertTrue(viewModel.uiState.value.install is InstallState.Done)

        vpnStatus.value = VpnStatus(state = VpnState.Revoked)
        viewModel.finish()
        runCurrent()
        assertEquals(InstallState.Failed(LoadFailure.Failed), viewModel.uiState.value.install)
        assertFalse(userData.userData.value.onboardingDone)
    }

    @Test
    fun startupTimesOutIfTheServiceNeverAnswers() = runTest {
        vpnAfterStart = VpnState.Starting
        leaveTheCheck()
        pickBrowser()
        viewModel.startVpn()
        advanceTimeBy(10_001L)
        assertEquals(InstallState.Failed(LoadFailure.TimedOut), viewModel.uiState.value.install)
        assertFalse("update" in done)
    }

    @Test
    fun givenRootSetupReady_whenListsStillDownload_thenFinishUnlocksImmediatelyPersistsFallbackAndKeepsDownloadRunning() = runTest {
        root = true
        suspendDownload = true
        leaveTheCheck()
        pickBrowser()
        viewModel.next()
        viewModel.next()
        runCurrent()

        assertEquals(InstallState.Done(active = true, apps = 1, lists = ListsDownload.Downloading(0f)), viewModel.uiState.value.install)

        viewModel.finish()
        runCurrent()
        assertTrue(userData.userData.value.onboardingDone)
        assertFalse(downloadCancelled)
        assertTrue(updateStatusFlow.value.running)
        assertEquals(1, updateSoonCalls)
        activeOnSucceeded?.invoke()
        assertEquals(1, cancelPendingCalls)
    }

    @Test
    fun givenVpnStarted_whenListsStillDownload_thenFinishUnlocksImmediatelyPersistsFallbackAndKeepsDownloadRunning() = runTest {
        suspendDownload = true
        leaveTheCheck()
        pickBrowser()
        viewModel.startVpn()
        runCurrent()

        assertEquals(InstallState.Done(active = true, apps = 1, lists = ListsDownload.Downloading(0f)), viewModel.uiState.value.install)

        viewModel.finish()
        runCurrent()
        assertTrue(userData.userData.value.onboardingDone)
        assertFalse(downloadCancelled)
        assertTrue(updateStatusFlow.value.running)
        assertEquals(1, updateSoonCalls)
    }

    @Test
    fun givenLaterUpdateConflatesSharedStatus_whenSetupDownloadFinishes_thenOnboardingStillShowsDownloaded() = runTest {
        root = true
        suspendDownload = true
        leaveTheCheck()
        pickBrowser()
        viewModel.next()
        viewModel.next()
        runCurrent()

        // Simulate another update overwriting the shared StateFlow before the
        // setup outcome is observed.
        val setupGen = updateStatusFlow.value.generation
        updateStatusFlow.value = ListUpdateStatus(generation = setupGen + 1, running = true, total = 1)
        activeOutcome?.complete(ListUpdateOutcome.Finished(UpdateEvent.Finished(updated = 1, unchanged = 0, failed = 0)))
        runCurrent()

        assertEquals(InstallState.Done(active = true, apps = 1, lists = ListsDownload.Downloaded), viewModel.uiState.value.install)
        viewModel.finish()
        runCurrent()
        assertEquals(0, updateSoonCalls)
    }

    @Test
    fun givenBackgroundDownloadFails_whenStayingOnDoneScreen_thenShowsFailedListsAndRetryCallbackSchedulesWork() = runTest {
        root = true
        downloadFails = true
        leaveTheCheck()
        pickBrowser()
        viewModel.next()
        viewModel.next()
        runCurrent()

        assertEquals(InstallState.Done(active = true, apps = 1, lists = ListsDownload.Failed), viewModel.uiState.value.install)
        activeOnFailed?.invoke()
        assertEquals(1, updateSoonCalls)
    }
}
