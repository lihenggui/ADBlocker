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
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import li.mercury.adblocker.core.common.result.suspendRunCatching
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
import li.mercury.adblocker.core.data.repository.UserDataRepository
import li.mercury.adblocker.core.data.toLoadFailure
import li.mercury.adblocker.core.data.vpn.VpnController
import li.mercury.adblocker.core.model.AppInventory
import li.mercury.adblocker.core.model.DeviceCheck
import li.mercury.adblocker.core.model.DeviceCheckKind
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.InstalledApp
import li.mercury.adblocker.core.model.ListUpdateOutcome
import li.mercury.adblocker.core.model.LoadFailure
import li.mercury.adblocker.core.model.ModuleState
import li.mercury.adblocker.core.model.VpnState
import li.mercury.adblocker.core.model.WorkSelection
import timber.log.Timber
import javax.inject.Inject

/**
 * The steps, the same six for either method. [About] says what the method
 * costs: the certificate under root, the VPN without. [Install] sets up and
 * starts filtering: sets up root mode, or starts the VPN.
 */
enum class OnboardingStep { Welcome, Check, About, Apps, Lists, Install }

/** How the initial filter list download is progressing once filtering has started. */
sealed interface ListsDownload {
    data class Downloading(val progress: Float = 0f) : ListsDownload

    data object Downloaded : ListsDownload

    data object Failed : ListsDownload
}

/** Where the installation is. */
sealed interface InstallState {
    data object Idle : InstallState

    data class Running(val stage: InstallStage, val progress: Float) : InstallState

    /**
     * Done; [active] when filtering runs, false when the VPN was set up with
     * no app to filter yet. With the VPN, [rules] is how many the downloaded
     * lists hold. [lists] tracks the application-scoped download so setup
     * never blocks on the network.
     */
    data class Done(
        val active: Boolean,
        val apps: Int,
        val rules: Int? = null,
        val lists: ListsDownload = ListsDownload.Downloaded,
    ) : InstallState

    /**
     * Not done, for [failure]. [detail] is what the installer said was wrong
     * when it was the one to fail, for a line under the app's own message;
     * null otherwise.
     */
    data class Failed(val failure: LoadFailure, val detail: String? = null) : InstallState
}

/** Setting up root mode, or the VPN's start, which only the VPN has. */
enum class InstallStage { Module, Apps, Vpn, Lists }

data class OnboardingUiState(
    val step: OnboardingStep = OnboardingStep.Welcome,
    /** The checks done so far; a kind not in it is still being checked. */
    val checks: Map<DeviceCheckKind, DeviceCheck> = emptyMap(),
    val acknowledged: Boolean = false,
    val apps: List<InstalledApp> = emptyList(),
    val workInventoryUnavailable: Boolean = true,
    val personalEligibilityUnavailable: Boolean = false,
    /** The system withholds the installed apps until ADBlocker is allowed to read them. */
    val appListWithheld: Boolean = false,
    val picks: Set<String> = emptySet(),
    val filteringScope: FilteringScope = FilteringScope.Chosen,
    /** Waiting for the installed app list. */
    val appsLoading: Boolean = false,
    /** The default lists, and whether each is kept. */
    val lists: Map<String, Boolean> = FilterCatalog.setupLists(emptyList(), ""),
    val install: InstallState = InstallState.Idle,
    /** With the VPN: whether notifications may be shown, once asked; null before. */
    val notifications: Boolean? = null,
    /** With the VPN: the system's consent was refused the last time it was asked. */
    val consentRefused: Boolean = false,
    val vpnTransferFailure: FilterMethodSwitch.VpnTransferIncomplete? = null,
    /** The method setup goes on with, set when the check is left: root mode where it can run, the VPN otherwise. */
    val method: FilterMethod = FilterMethod.Root,
) {
    val previousStep: OnboardingStep?
        get() = if (step == OnboardingStep.Welcome || install is InstallState.Running ||
            (install as? InstallState.Done)?.active == true
        ) {
            null
        } else {
            OnboardingStep.entries[step.ordinal - 1]
        }

    val willStartVpn: Boolean get() = filteringScope.isAutomatic || picks.isNotEmpty()

    val setupAppCount: Int get() = when (filteringScope) {
        FilteringScope.All -> apps.count { it.profileSerial == null && it.canEnableFiltering } + picks.count { ':' in it }
        FilteringScope.User -> apps.count { it.profileSerial == null && it.isUserInstalled && it.canEnableFiltering } + picks.count { ':' in it }
        FilteringScope.Chosen -> picks.size
    }

    val checksPassed: Boolean get() = checks.size == DeviceCheckKind.entries.size && checks.values.all { it.passed }
    val checking: Boolean get() = checks.size < DeviceCheckKind.entries.size

    /** Root is granted; whether root mode can run is [checksPassed]. */
    val rootGranted: Boolean get() = checks[DeviceCheckKind.Root]?.passed == true

    /**
     * Whether the VPN can run here: its engine is built for this processor.
     * It needs Android 10, the app's own minimum, and no root.
     */
    val vpnPossible: Boolean get() = checks[DeviceCheckKind.Architecture]?.passed == true

    /** Whether setup can go on from the check, with either method. */
    val canContinue: Boolean get() = !checking && (checksPassed || vpnPossible)
}

@HiltViewModel
class OnboardingViewModel @Inject constructor(
    private val device: DeviceRepository,
    private val module: ModuleRepository,
    private val apps: AppsRepository,
    private val lists: ListsRepository,
    private val userData: UserDataRepository,
    private val scheduler: ListUpdateScheduler,
    private val methods: FilterMethodRepository,
    private val vpn: VpnController,
    private val daemon: DaemonRepository,
) : ViewModel() {
    private val state = MutableStateFlow(OnboardingUiState(lists = FilterCatalog.setupLists(device.languageTags(), device.timeZoneId())))
    val uiState: StateFlow<OnboardingUiState> = state.asStateFlow()

    private var checking: Job? = null
    private var loadingApps: Job? = null
    private val rememberedPicks = mutableSetOf<String>()
    private var vpnSetup: Job? = null
    private var downloadObserver: Job? = null
    private var setupUpdate: ListUpdateHandle? = null

    fun next() {
        val step = state.value.step
        if (step == OnboardingStep.Install) return
        if (step == OnboardingStep.Apps && (state.value.appsLoading || state.value.personalEligibilityUnavailable)) return
        if (step == OnboardingStep.Check) {
            if (!state.value.canContinue) return
            state.update { it.copy(method = if (it.checksPassed) FilterMethod.Root else FilterMethod.Vpn) }
        }
        go(OnboardingStep.entries[step.ordinal + 1])
    }

    fun back() {
        state.value.previousStep?.let(::go)
    }

    private fun go(step: OnboardingStep) {
        state.update { it.copy(step = step) }
        when (step) {
            OnboardingStep.Check -> if (!state.value.checksPassed) runChecks()

            OnboardingStep.Apps -> loadApps()

            // The VPN starts when asked: the system's dialogs follow the tap.
            OnboardingStep.Install -> if (state.value.method == FilterMethod.Root) install()

            else -> Unit
        }
    }

    /**
     * Checks one thing at a time, root first: it is what asks the user to
     * grant access. Checks still under way are dropped, so that two runs
     * never fill in the same list.
     */
    fun runChecks() {
        checking?.cancel()
        state.update { it.copy(checks = emptyMap()) }
        checking = viewModelScope.launch {
            for (kind in DeviceCheckKind.entries) {
                val check = suspendRunCatching { device.check(kind) }.getOrElse { DeviceCheck(kind, passed = false, detail = null) }
                state.update { it.copy(checks = it.checks + (kind to check)) }
            }
        }
    }

    fun setFilteringScope(scope: FilteringScope) = state.update { it.copy(filteringScope = scope) }

    fun acknowledge(value: Boolean) = state.update { it.copy(acknowledged = value) }

    fun loadApps() {
        loadingApps?.cancel()
        val method = state.value.method
        state.update { it.copy(appsLoading = true) }
        loadingApps = viewModelScope.launch {
            // A list that could not be read is unavailable, never an empty one.
            val inventory = suspendRunCatching { apps.installed(method) }
                .getOrElse { AppInventory(emptyList(), workUnavailable = method == FilterMethod.Root, personalUnavailable = true) }
            val sorted = inventory.apps.sortedWith(compareBy(String.CASE_INSENSITIVE_ORDER, InstalledApp::label))
            val available = sorted.filter(InstalledApp::canEnableFiltering).map(InstalledApp::appKey).toSet()
            state.update {
                it.copy(
                    apps = sorted,
                    appsLoading = false,
                    workInventoryUnavailable = inventory.workUnavailable,
                    personalEligibilityUnavailable = inventory.personalUnavailable,
                    appListWithheld = inventory.listWithheld,
                    picks = rememberedPicks intersect available,
                )
            }
        }
    }

    fun togglePick(packageName: String) {
        val current = state.value
        if (current.appsLoading || current.apps.none { it.appKey == packageName && it.canEnableFiltering }) return
        if (!rememberedPicks.add(packageName)) rememberedPicks.remove(packageName)
        state.update {
            it.copy(picks = if (packageName in rememberedPicks) it.picks + packageName else it.picks - packageName)
        }
    }

    fun toggleList(url: String) = state.update {
        val enabled = it.lists[url] ?: return@update it
        it.copy(lists = it.lists + (url to !enabled))
    }

    /**
     * Sets up root mode where it is not ready, then chooses the apps and
     * downloads the lists. A module flashed in Magisk or APatch that waits for
     * a restart is set up the same way: the app's own filters now, and the
     * manager's takes over at the restart, with the same settings.
     */
    fun install() {
        val choice = state.value
        if (choice.install is InstallState.Running) return
        viewModelScope.launch {
            suspendRunCatching("install") {
                state.update { it.copy(install = InstallState.Running(InstallStage.Module, 0.1f)) }
                // Only after a VPN setup that did not finish, before root was granted.
                val rootSelected = userData.userData.first().method == FilterMethod.Root || methods.switchTo(FilterMethod.Root) == FilterMethodSwitch.Complete
                when (module.state()) {
                    // Ready says what is installed, not that it runs: nothing
                    // may have started it since the device or the app did.
                    // A module that needs a restart is in use too, and the
                    // installer leaves it to the root manager until then;
                    // an older one rejects what follows, which says so.
                    ModuleState.Ready, ModuleState.NeedsRestart -> module.ensureRunning()

                    else -> if (!setUpRootMode()) return@suspendRunCatching
                }
                if (!rootSelected && !methods.retryRootSwitch() && userData.userData.first().method != FilterMethod.Root) {
                    throw AbdException.CommandFailed("Root setup is waiting for the module")
                }
                state.update { it.copy(install = InstallState.Running(InstallStage.Apps, 0.5f)) }
                lists.configure(choice.lists)
                apps.configure(choice.picks, work = if (choice.workInventoryUnavailable) WorkSelection.Keep else WorkSelection.Replace)
                daemon.setFilteringScope(choice.filteringScope)
                userData.setPending(emptySet(), emptySet(), emptySet())
                startBackgroundDownload(apps = choice.setupAppCount, readRules = false)
            }.onFailure { e ->
                state.update { it.copy(install = InstallState.Failed(e.toLoadFailure())) }
            }
        }
    }

    /**
     * Starts the initial list download in [lists]'s application scope so
     * setup finishes immediately and leaving onboarding never interrupts the
     * download. While this screen stays open, it mirrors progress live and
     * awaits the operation's dedicated outcome so later updates cannot conflate
     * or hide its completion.
     */
    private fun startBackgroundDownload(apps: Int, readRules: Boolean) {
        val handle = lists.startUpdate(
            onSucceeded = scheduler::cancelPendingUpdate,
            onFailed = scheduler::updateSoon,
        )
        setupUpdate = handle
        state.update { it.copy(install = InstallState.Done(active = true, apps = apps, lists = ListsDownload.Downloading())) }
        downloadObserver?.cancel()
        downloadObserver = viewModelScope.launch {
            val progressJob = launch {
                lists.updateStatus.collect { status ->
                    if (status.generation == handle.generation && status.running) {
                        updateDoneLists(ListsDownload.Downloading(status.progress))
                    }
                }
            }
            val outcome = try {
                handle.outcome.await()
            } finally {
                progressJob.cancel()
            }
            val downloaded = (outcome as? ListUpdateOutcome.Finished)?.event?.hasFailures == false
            val rules = if (downloaded && readRules) {
                suspendRunCatching { daemon.status().rules }.getOrNull()
            } else {
                null
            }
            updateDoneLists(if (downloaded) ListsDownload.Downloaded else ListsDownload.Failed, rules)
        }
    }

    private fun updateDoneLists(listsDownload: ListsDownload, rules: Int? = null) {
        state.update { current ->
            val done = current.install as? InstallState.Done ?: return@update current
            if (!done.active) return@update current
            current.copy(install = done.copy(lists = listsDownload, rules = rules ?: done.rules))
        }
    }

    /** The system's consent screen to show before the VPN starts, or null once given. */
    fun consentIntent(): Intent? = vpn.consentIntent()

    /** Whether notifications may be shown, as the system answered or had it. */
    fun notificationsAnswered(allowed: Boolean) = state.update { it.copy(notifications = allowed) }

    /** The VPN was not allowed: the start step again, saying so. */
    fun consentRefused() = state.update { it.copy(consentRefused = true, install = InstallState.Idle) }

    /**
     * With consent given: stores the method before anything is written for
     * it, and saves the selected apps and lists. When apps were selected,
     * starts the VPN and downloads the lists. A failed download is retried
     * in the background.
     */
    fun startVpn() {
        val choice = state.value
        if (choice.install is InstallState.Running || choice.install is InstallState.Done || vpnSetup?.isActive == true) return
        vpnSetup = viewModelScope.launch {
            suspendRunCatching("vpn start") {
                state.update { it.copy(consentRefused = false, install = InstallState.Running(InstallStage.Apps, 0.1f)) }
                val transfer = methods.switchTo(FilterMethod.Vpn)
                if (transfer is FilterMethodSwitch.VpnTransferIncomplete) {
                    state.update { it.copy(vpnTransferFailure = transfer) }
                }
                lists.configure(choice.lists)
                apps.configure(choice.picks)
                daemon.setFilteringScope(choice.filteringScope)
                userData.setPending(emptySet(), emptySet(), emptySet())
                if (!choice.willStartVpn) {
                    state.update { it.copy(install = InstallState.Done(active = false, apps = 0)) }
                    return@suspendRunCatching
                }
                state.update { it.copy(install = InstallState.Running(InstallStage.Vpn, 0.3f)) }
                vpn.start()
                val started = withTimeoutOrNull(VPN_START_TIMEOUT_MS) { vpn.status.first { it.state != VpnState.Starting } }
                    ?: throw AbdException.TimedOut()
                if (started.state != VpnState.On) throw AbdException.CommandFailed("VPN did not start")

                // Start the download in the background and unlock Done immediately.
                // Keep watching until onboarding is left: if the VPN drops meanwhile,
                // cancel the setup download and let the user retry.
                startBackgroundDownload(apps = choice.setupAppCount, readRules = true)
                vpn.status.first { it.state != VpnState.On }
                downloadObserver?.cancel()
                setupUpdate?.cancel()
                setupUpdate = null
                throw AbdException.CommandFailed("VPN stopped during setup")
            }.onFailure { e ->
                state.update { it.copy(install = InstallState.Failed(e.toLoadFailure())) }
            }
        }
    }

    /**
     * Sets up root mode and returns whether it runs; false when the installer
     * failed, which is then the state, with what it said was wrong.
     */
    private suspend fun setUpRootMode(): Boolean = try {
        module.installBundled()
    } catch (e: AbdException.CommandFailed) {
        Timber.w("install: installer failed")
        state.update { it.copy(install = InstallState.Failed(LoadFailure.Failed, detail = e.message?.trim()?.ifEmpty { null })) }
        false
    }

    /** Leaves onboarding for the app. Any active download keeps running in the repository. */
    fun finish() {
        viewModelScope.launch {
            val choice = state.value
            val installed = choice.install as? InstallState.Done ?: return@launch
            if (choice.method == FilterMethod.Vpn && installed.active && vpn.status.value.state != VpnState.On) return@launch
            // Persist a WorkManager fallback before marking onboarding done so
            // process death mid-download cannot leave the device without lists.
            // A clean in-process finish cancels that pending job automatically.
            if (!installed.active || installed.lists !is ListsDownload.Downloaded) {
                scheduler.updateSoon()
            }
            userData.setOnboardingDone(true)
            vpnSetup?.cancel()
            downloadObserver?.cancel()
        }
    }

    private companion object {
        const val VPN_START_TIMEOUT_MS = 10_000L
    }
}
