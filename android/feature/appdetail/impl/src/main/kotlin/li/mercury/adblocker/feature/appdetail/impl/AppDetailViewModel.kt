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

package li.mercury.adblocker.feature.appdetail.impl

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.assisted.Assisted
import dagger.assisted.AssistedFactory
import dagger.assisted.AssistedInject
import dagger.hilt.android.lifecycle.HiltViewModel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import li.mercury.adblocker.core.common.flow.refreshWhileCollected
import li.mercury.adblocker.core.common.result.launchCatching
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.readSection
import li.mercury.adblocker.core.data.repository.AppsRepository
import li.mercury.adblocker.core.data.repository.CertificateSwitch
import li.mercury.adblocker.core.data.repository.DataChanges
import li.mercury.adblocker.core.data.repository.HttpsRepository
import li.mercury.adblocker.core.data.repository.PauseMutations
import li.mercury.adblocker.core.data.repository.PendingAppPause
import li.mercury.adblocker.core.data.repository.StatsRepository
import li.mercury.adblocker.core.data.repository.UserDataRepository
import li.mercury.adblocker.core.data.toLoadFailure
import li.mercury.adblocker.core.model.AppCount
import li.mercury.adblocker.core.model.AppEntry
import li.mercury.adblocker.core.model.CertificateOption
import li.mercury.adblocker.core.model.CertificateRequest
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.LoadFailure
import li.mercury.adblocker.core.model.PinnedHost
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.ui.MessageQueue
import li.mercury.adblocker.core.ui.UiMessage
import li.mercury.adblocker.core.ui.certificateMessage
import li.mercury.adblocker.feature.activity.api.ActivityFilter
import li.mercury.adblocker.core.ui.R as UiR

data class AppDetailUiState(
    val loading: Boolean = true,
    val failure: LoadFailure? = null,
    /** Null once loaded if the app is not installed. */
    val entry: AppEntry? = null,
    val counts: ReadState<AppCount?> = ReadState.Pending,
    /**
     * The hosts this app does not accept our certificate for. Read with the
     * rest and kept by this screen only: they are never stored by the app.
     */
    val pinned: ReadState<List<PinnedHost>> = ReadState.Pending,
    val pinnedExpanded: Boolean = false,
    val method: FilterMethod = FilterMethod.Root,
    /** Without root: whether the certificate is in the user store, which full filtering needs. */
    val certificateInstalled: Boolean = false,
    /** Whether the LSPosed module lets this app accept our certificate; null where that is of no use, or not possible. */
    val certificate: CertificateOption? = null,
    val certificateRequest: CertificateRequest? = null,
)

/** How long "pause this app" lasts. */
internal const val APP_PAUSE_MINUTES = 60

private data class LoadedDetail(val state: AppDetailUiState = AppDetailUiState(), val appVersion: Long = 0L)

@HiltViewModel(assistedFactory = AppDetailViewModel.Factory::class)
class AppDetailViewModel @AssistedInject constructor(
    @Assisted private val packageName: String,
    private val apps: AppsRepository,
    private val pauseMutations: PauseMutations,
    private val stats: StatsRepository,
    private val activityFilter: ActivityFilter,
    private val userData: UserDataRepository,
    private val https: HttpsRepository,
    private val certificate: CertificateSwitch,
    private val changes: DataChanges,
) : ViewModel() {
    private val messages = MessageQueue()
    val pendingMessages = messages.pending

    fun onMessageShown(id: Long) = messages.onMessageShown(id)
    private val loaded = MutableStateFlow(LoadedDetail())
    private val reload = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    val uiState: StateFlow<AppDetailUiState> = loaded
        .refreshWhileCollected(merge(changes.appChanges, certificate.changes, reload), ::load)
        .combine(pauseMutations.appPauses, ::applyPendingPause)
        .combine(certificate.request) { state, request -> state.copy(certificateRequest = request) }
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), AppDetailUiState())

    fun refresh() {
        reload.tryEmit(Unit)
    }

    private suspend fun load() {
        val appVersion = changes.appVersion
        suspendRunCatching("app detail") {
            val entry = apps.app(packageName)
            val target = entry?.appKey ?: packageName
            val counts = readSection { stats.summary().perApp[target] }
            val pinned = if (entry?.isFiltered == true) {
                readSection { apps.pinned(target) }
            } else {
                ReadState.Available(emptyList())
            }
            val capabilities = userData.userData.first().capabilities
            val installed = entry?.isFiltered == true && capabilities.needsUserCa && https.certificateInstalled()
            loaded.update { current ->
                LoadedDetail(
                    state = current.state.copy(
                        loading = false,
                        failure = null,
                        entry = entry,
                        counts = counts,
                        pinned = pinned,
                        method = capabilities.method,
                        certificateInstalled = installed,
                    ),
                    appVersion = appVersion,
                )
            }
            readCertificate(entry, pinned.valueOrNull.orEmpty())
        }.onFailure { e ->
            loaded.update { current ->
                LoadedDetail(current.state.copy(loading = false, failure = e.toLoadFailure()), appVersion)
            }
        }
    }

    /** Read after the page, as it can take a root command. */
    private suspend fun readCertificate(entry: AppEntry?, pinned: List<PinnedHost>) {
        val personal = entry?.takeIf { it.isFiltered && it.app.profileSerial == null && !it.app.isSharedGroup }
        val option = personal?.let { certificate.options(setOf(it.packageName), pinned)[it.packageName] }
        loaded.update { current ->
            // Once shown, the switch stays while the page is open, so that turning it off can be undone.
            val shown = option?.takeIf { it.accepts || pinned.isNotEmpty() || current.state.certificate != null }
            current.copy(state = current.state.copy(certificate = shown))
        }
    }

    fun setFiltered(filtered: Boolean) = act {
        val target = target()
        if (!filtered || apps.app(target)?.canEnableFiltering == true) apps.setFiltered(target, filtered)
    }

    fun setHttpsEnabled(enabled: Boolean) {
        loaded.update { current ->
            val entry = current.state.entry ?: return@update current
            val filter = entry.filter ?: return@update current
            current.copy(state = current.state.copy(entry = entry.copy(filter = filter.copy(httpsEnabled = enabled))))
        }
        act { apps.setAppHttps(target(), enabled) }
    }

    fun setCosmeticEnabled(enabled: Boolean) {
        loaded.update { current ->
            val entry = current.state.entry ?: return@update current
            val filter = entry.filter ?: return@update current
            current.copy(state = current.state.copy(entry = entry.copy(filter = filter.copy(cosmeticEnabled = enabled))))
        }
        act { apps.setAppCosmetic(target(), enabled) }
    }

    fun pause() {
        val target = target()
        val text = if (loaded.value.state.entry?.app?.isSharedGroup == true) R.string.feature_appdetail_group_paused else R.string.feature_appdetail_paused
        pauseMutations.pauseApp(
            target = target,
            minutes = APP_PAUSE_MINUTES,
            onSuccess = {
                messages.show(UiMessage(text, actionLabel = R.string.feature_appdetail_undo) { resumeTarget(target) })
            },
            onFailure = { messages.show(UiMessage(R.string.feature_appdetail_failed)) },
        )
    }

    fun resume() = resumeTarget(target())

    private fun resumeTarget(target: String) {
        pauseMutations.resumeApp(target) {
            messages.show(UiMessage(R.string.feature_appdetail_failed))
        }
    }

    fun togglePinned() = loaded.update { it.copy(state = it.state.copy(pinnedExpanded = !it.state.pinnedExpanded)) }

    fun forget(host: String?) = act {
        apps.forgetPinned(target(), host)
        messages.show(UiMessage(R.string.feature_appdetail_forgotten))
    }

    /** Has this app accept our certificate through the LSPosed module, or no longer. */
    fun setCertificateAccepted(accept: Boolean) = act {
        val target = target()
        val label = loaded.value.state.entry?.app?.label ?: target
        val effect = if (accept) certificate.accept(setOf(target)) else certificate.remove(target)
        effect?.let { messages.show(certificateMessage(it, { label }) { forceStop(target) }) }
    }

    fun dismissCertificateRequest() = certificate.dismiss()

    private fun forceStop(target: String) = act {
        certificate.forceStop(setOf(target))
        messages.show(UiMessage(UiR.string.core_ui_force_stopped))
    }

    /** Has the Activity page show this app's requests only. */
    fun showActivity() {
        activityFilter.packageName.value = target()
    }

    private fun target(): String = loaded.value.state.entry?.appKey ?: packageName

    private fun act(block: suspend () -> Unit) {
        viewModelScope.launchCatching("app detail action", onFailure = {
            messages.show(UiMessage(R.string.feature_appdetail_failed))
        }) {
            block()
        }
    }

    private companion object {
        fun applyPendingPause(loaded: LoadedDetail, pending: Map<String, PendingAppPause>): AppDetailUiState {
            val state = loaded.state
            val entry = state.entry ?: return state
            val filter = entry.filter?.takeIf { entry.isFiltered } ?: return state
            val active = pending[entry.appKey]?.takeIf { it.appliesTo(loaded.appVersion) } ?: return state
            return state.copy(entry = entry.copy(filter = filter.copy(pausedUntil = active.pausedUntil)))
        }
    }

    @AssistedFactory
    interface Factory {
        fun create(packageName: String): AppDetailViewModel
    }
}
