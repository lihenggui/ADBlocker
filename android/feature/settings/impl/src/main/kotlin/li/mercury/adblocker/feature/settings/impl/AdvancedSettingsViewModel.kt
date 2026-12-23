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
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.assisted.Assisted
import dagger.assisted.AssistedFactory
import dagger.assisted.AssistedInject
import dagger.hilt.android.lifecycle.HiltViewModel
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import li.mercury.adblocker.core.common.dispatchers.ADBlockerDispatchers.IO
import li.mercury.adblocker.core.common.dispatchers.Dispatcher
import li.mercury.adblocker.core.common.flow.refreshWhileCollected
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.readSection
import li.mercury.adblocker.core.data.repository.DaemonRepository
import li.mercury.adblocker.core.data.repository.DataChanges
import li.mercury.adblocker.core.data.repository.HttpsRepository
import li.mercury.adblocker.core.data.repository.ModuleRepository
import li.mercury.adblocker.core.data.repository.ModuleUpdate
import li.mercury.adblocker.core.data.repository.ModuleUpdater
import li.mercury.adblocker.core.data.repository.UserDataRepository
import li.mercury.adblocker.core.model.DaemonStatus
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.ModuleState
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.StealthConfig
import li.mercury.adblocker.core.model.UserscriptSummary

/** Which sub-screen an [AdvancedSettingsViewModel] loads, so unrelated reads never block it. */
enum class AdvancedSettingsSection { Dns, Stealth, Userscripts }

/** Loaded state for a single advanced settings sub-screen, without probing root in VPN mode. */
data class AdvancedSettingsUiState(
    val isRootMode: Boolean = true,
    val status: ReadState<DaemonStatus> = ReadState.Pending,
    val certificateInstalled: Boolean = true,
    val readContext: SettingReadContext = SettingReadContext(),
    val dnsConfig: ReadState<DnsConfig> = ReadState.Pending,
    val dnsDraft: DnsDraft? = null,
    val dnsSaving: Boolean = false,
    val stealthConfig: ReadState<StealthConfig> = ReadState.Pending,
    val userscripts: ReadState<List<UserscriptSummary>> = ReadState.Pending,
    val removingUserscripts: Set<String> = emptySet(),
    val userscriptImporting: Boolean = false,
    val enablingPrerequisites: Boolean = false,
) {
    val needsVpnCertificate: Boolean get() = !isRootMode && !certificateInstalled
}

private data class LoadedAdvancedData(
    val method: FilterMethod = FilterMethod.Root,
    val status: ReadState<DaemonStatus> = ReadState.Pending,
    val certificateInstalled: Boolean = true,
    val module: ModuleState? = null,
    val stagedInManager: Boolean = false,
    val dnsConfig: ReadState<DnsConfig> = ReadState.Pending,
    val stealthConfig: ReadState<StealthConfig> = ReadState.Pending,
    val stealthReadRevision: Long = 0L,
    val userscripts: ReadState<List<UserscriptSummary>> = ReadState.Pending,
    val userscriptsReadRevision: Long = 0L,
)

private data class MutationOverlay(
    val dnsSaving: Boolean = false,
    val stealthOverride: OptimisticValue<StealthConfig>? = null,
    val scriptOverrides: Map<String, OptimisticValue<Boolean>> = emptyMap(),
    val removingScripts: Set<String> = emptySet(),
    val importing: Boolean = false,
    val enablingPrerequisites: Boolean = false,
)

@HiltViewModel(assistedFactory = AdvancedSettingsViewModel.Factory::class)
class AdvancedSettingsViewModel @AssistedInject constructor(
    @Assisted private val section: AdvancedSettingsSection,
    private val userData: UserDataRepository,
    private val daemon: DaemonRepository,
    private val module: ModuleRepository,
    private val updater: ModuleUpdater,
    private val https: HttpsRepository,
    private val mutations: AdvancedSettingsMutations,
    @Dispatcher(IO) private val io: CoroutineDispatcher,
    changes: DataChanges,
) : ViewModel() {
    @AssistedFactory
    interface Factory {
        fun create(section: AdvancedSettingsSection): AdvancedSettingsViewModel
    }

    val pendingMessages = mutations.pendingMessages

    fun onMessageShown(id: Long) = mutations.onMessageShown(id)

    private val loaded = MutableStateFlow(LoadedAdvancedData())
    private val dnsDraft = MutableStateFlow<DnsDraft?>(null)
    private var dnsBaseline: DnsConfig? = null
    private val reload = MutableSharedFlow<Unit>(extraBufferCapacity = 1)

    private val overlay = combine(
        mutations.dnsSaving,
        mutations.stealthOverride,
        mutations.userscriptOverrides,
        mutations.removingUserscripts,
        combine(mutations.userscriptImporting, mutations.enablingPrerequisites, ::Pair),
    ) { dnsSaving, stealthOverride, scriptOverrides, removing, (importing, prereqs) ->
        MutationOverlay(dnsSaving, stealthOverride, scriptOverrides, removing, importing, prereqs)
    }

    val uiState: StateFlow<AdvancedSettingsUiState> = combine(
        loaded,
        dnsDraft,
        overlay,
        updater.state,
    ) { data, draft, ov, update ->
        val isRoot = data.method != FilterMethod.Vpn
        val readContext = if (isRoot) {
            SettingReadContext(data.module, data.stagedInManager, update == ModuleUpdate.Updating)
        } else {
            SettingReadContext()
        }
        val effectiveStealth = ov.stealthOverride?.takeIf { it.appliesTo(data.stealthReadRevision) }
            ?.let { ReadState.Available(it.value) }
            ?: data.stealthConfig
        val effectiveScripts = when (val scripts = data.userscripts) {
            is ReadState.Available -> ReadState.Available(
                scripts.value.map { script ->
                    val override = ov.scriptOverrides[script.id]?.takeIf { it.appliesTo(data.userscriptsReadRevision) }
                    override?.let { script.copy(enabled = it.value) } ?: script
                },
            )

            else -> scripts
        }
        val baseline = dnsBaseline
        val effectiveDns = if (draft != null && data.dnsConfig !is ReadState.Available && baseline != null) {
            ReadState.Available(baseline)
        } else {
            data.dnsConfig
        }
        AdvancedSettingsUiState(
            isRootMode = isRoot,
            status = data.status,
            certificateInstalled = data.certificateInstalled,
            readContext = readContext,
            dnsConfig = effectiveDns,
            dnsDraft = draft,
            dnsSaving = ov.dnsSaving,
            stealthConfig = effectiveStealth,
            userscripts = effectiveScripts,
            removingUserscripts = ov.removingScripts,
            userscriptImporting = ov.importing,
            enablingPrerequisites = ov.enablingPrerequisites,
        )
    }
        .refreshWhileCollected(merge(changes.appChanges, reload, updater.state.drop(1).map {}), ::load)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), AdvancedSettingsUiState())

    private suspend fun load() {
        val method = userData.userData.first().method
        val usesVpn = method == FilterMethod.Vpn
        loaded.update { it.copy(method = method) }
        when (section) {
            AdvancedSettingsSection.Dns -> loadDns(method)
            AdvancedSettingsSection.Stealth -> loadStealth(usesVpn)
            AdvancedSettingsSection.Userscripts -> loadUserscripts(usesVpn)
        }
        if (!usesVpn) {
            val moduleState = readModule()
            val staged = readStaged(moduleState)
            loaded.update { it.copy(module = moduleState, stagedInManager = staged) }
        } else {
            loaded.update { it.copy(module = null, stagedInManager = false) }
        }
    }

    private suspend fun loadDns(method: FilterMethod) {
        if (loaded.value.dnsConfig is ReadState.Pending) {
            mutations.cachedDns(method)?.let { cached ->
                loaded.update { it.copy(dnsConfig = ReadState.Available(cached)) }
                reconcileDnsDraft(cached)
            }
        }
        val dns = readSection { daemon.dnsConfig() }
        dns.valueOrNull?.let { mutations.rememberDns(method, it) }
        loaded.update { it.copy(dnsConfig = dns) }
        dns.valueOrNull?.let(::reconcileDnsDraft)
    }

    private suspend fun loadStealth(usesVpn: Boolean) {
        val readRev = mutations.currentRevision
        val stealth = readSection { daemon.stealthConfig() }
        loaded.update { it.copy(stealthConfig = stealth, stealthReadRevision = readRev) }
        loadPrerequisites(usesVpn)
    }

    private suspend fun loadUserscripts(usesVpn: Boolean) {
        val readRev = mutations.currentRevision
        val scripts = readSection { daemon.userscripts() }
        loaded.update { it.copy(userscripts = scripts, userscriptsReadRevision = readRev) }
        loadPrerequisites(usesVpn)
    }

    private suspend fun loadPrerequisites(usesVpn: Boolean) {
        val status = readSection { daemon.status() }
        val certInstalled = if (usesVpn) withContext(io) { https.certificateInstalled() } else true
        loaded.update { it.copy(status = status, certificateInstalled = certInstalled) }
    }

    private fun reconcileDnsDraft(persisted: DnsConfig) {
        val currentDraft = dnsDraft.value
        val previousBaseline = dnsBaseline
        if (currentDraft == null) {
            dnsBaseline = persisted
            dnsDraft.value = DnsDraft.from(persisted)
        } else if (previousBaseline != persisted && currentDraft.buildConfig() == previousBaseline) {
            dnsBaseline = persisted
            dnsDraft.value = DnsDraft.from(persisted)
        }
    }

    private suspend fun readModule(): ModuleState = suspendRunCatching { module.state() }.getOrElse {
        if (it is AbdException.NoRoot) ModuleState.NoRoot else ModuleState.Unavailable
    }

    private suspend fun readStaged(state: ModuleState?): Boolean {
        val mayWait = state == ModuleState.Ready || state == ModuleState.Mismatched ||
            state == ModuleState.NotInstalled || state == ModuleState.NeedsRestart
        return mayWait && suspendRunCatching { module.isStagedInManager() }.getOrDefault(state == ModuleState.NeedsRestart)
    }

    fun editDnsDraft(transform: (DnsDraft) -> DnsDraft) {
        if (mutations.dnsSaving.value) return
        dnsDraft.update { current -> current?.let(transform) }
    }

    fun saveDns() {
        val draft = dnsDraft.value ?: return
        if (!draft.isValid) return
        val config = draft.buildConfig()
        val method = loaded.value.method
        mutations.saveDns(config) { saved ->
            mutations.rememberDns(method, saved)
            dnsBaseline = saved
            dnsDraft.value = DnsDraft.from(saved)
        }
    }

    fun updateStealth(announce: Boolean, transform: (StealthConfig) -> StealthConfig) {
        val snapshot = loaded.value
        val persisted = snapshot.stealthConfig.valueOrNull ?: return
        mutations.updateStealth(persisted, snapshot.stealthReadRevision, announce, transform)
    }

    fun importUserscript(uri: Uri) = mutations.importUserscript(uri, expectedMethod = loaded.value.method)

    fun setUserscriptEnabled(id: String, enabled: Boolean) = mutations.setUserscriptEnabled(id, enabled)

    fun removeUserscript(id: String) = mutations.removeUserscript(id)

    fun enableUrlFiltering() {
        mutations.enableHttpsPrerequisites(enableUrlFiltering = true, enableCosmetic = false)
    }

    fun enableUserscriptPrerequisites() {
        val status = loaded.value.status.valueOrNull
        mutations.enableHttpsPrerequisites(
            enableUrlFiltering = status?.urlFiltering == false,
            enableCosmetic = status?.cosmetic == false,
        )
    }
}
