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

package li.mercury.adblocker.feature.filters.impl

import android.net.Uri
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import dagger.hilt.android.lifecycle.HiltViewModel
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import li.mercury.adblocker.core.common.dispatchers.ADBlockerDispatchers.DEFAULT
import li.mercury.adblocker.core.common.dispatchers.Dispatcher
import li.mercury.adblocker.core.common.flow.refreshWhileCollected
import li.mercury.adblocker.core.common.result.launchCatching
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.CatalogEntry
import li.mercury.adblocker.core.data.FilterCatalog
import li.mercury.adblocker.core.data.readSection
import li.mercury.adblocker.core.data.repository.DataChanges
import li.mercury.adblocker.core.data.repository.ListAlreadySubscribedException
import li.mercury.adblocker.core.data.repository.ListsRepository
import li.mercury.adblocker.core.data.repository.RulesRepository
import li.mercury.adblocker.core.data.repository.RulesTooLargeException
import li.mercury.adblocker.core.data.repository.UserDataRepository
import li.mercury.adblocker.core.data.repository.checkEnteredUrl
import li.mercury.adblocker.core.data.repository.hostOf
import li.mercury.adblocker.core.data.repository.httpsExclusionOf
import li.mercury.adblocker.core.data.repository.isSingleHttpsUrl
import li.mercury.adblocker.core.data.toLoadFailure
import li.mercury.adblocker.core.model.BundledExclusions
import li.mercury.adblocker.core.model.FilterList
import li.mercury.adblocker.core.model.ListUpdateState
import li.mercury.adblocker.core.model.ListUpdateStatus
import li.mercury.adblocker.core.model.LoadFailure
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.RuleCheckResult
import li.mercury.adblocker.core.model.RulesCheck
import li.mercury.adblocker.core.model.UpdateEvent
import li.mercury.adblocker.core.model.UpdateInterval
import li.mercury.adblocker.core.model.clampBundledExclusionQuery
import li.mercury.adblocker.core.ui.MessageQueue
import li.mercury.adblocker.core.ui.UiMessage
import li.mercury.adblocker.core.ui.isolateLtr
import java.text.NumberFormat
import javax.inject.Inject

enum class FiltersTab { Lists, Rules, Trusted }

data class FiltersUiState(
    val loading: Boolean = true,
    val failure: LoadFailure? = null,
    val tab: FiltersTab = FiltersTab.Lists,
    val lists: List<FilterList> = emptyList(),
    /** While an update runs: the state of each list, by address. */
    val updating: Map<String, ListUpdateState>? = null,
    val userRules: UserRules = UserRules(),
    val rulesCheck: RulesCheck? = null,
    val rulesCheckUnavailable: Boolean = false,
    val trusted: List<String> = emptyList(),
    val httpsExclusions: ReadState<List<String>> = ReadState.Available(emptyList()),
    val bundledExclusionsSummary: ReadState<BundledExclusions> = ReadState.Pending,
    val bundledExclusions: ReadState<BundledExclusions> = ReadState.Pending,
    val bundledQuery: String = "",
    val bundledSource: String? = null,
    val urlCheck: RuleCheckResult? = null,
    /** When the lists are updated by themselves, as the settings say. */
    val schedule: UpdateInterval = UpdateInterval.Daily,
    val wifiOnly: Boolean = true,
) {
    val totalRules: Int get() = lists.filter { it.enabled }.sumOf { it.rules ?: 0 }

    /** Of the update that runs, how much is done, from 0 to 1. */
    val progress: Float
        get() = updating?.takeIf { it.isNotEmpty() }?.let { states ->
            states.values.count { it != ListUpdateState.Fetching } / states.size.toFloat()
        } ?: 0f

    /** The catalog's lists not subscribed to. */
    val catalog: List<CatalogEntry> get() = FilterCatalog.entries.filter { entry -> lists.none { it.url == entry.url } }
}

@HiltViewModel
class FiltersViewModel @Inject constructor(
    private val listsRepository: ListsRepository,
    private val rules: RulesRepository,
    userData: UserDataRepository,
    changes: DataChanges,
    @Dispatcher(DEFAULT) private val defaultDispatcher: CoroutineDispatcher,
) : ViewModel() {
    private val messages = MessageQueue()
    val pendingMessages = messages.pending

    fun onMessageShown(id: Long) = messages.onMessageShown(id)
    private val state = MutableStateFlow(FiltersUiState())
    private val reload = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    val uiState: StateFlow<FiltersUiState> = combine(state, userData.userData, listsRepository.updateStatus) { filters, data, active ->
        val updating = filters.updating ?: active.toFilterStates(filters.lists)
        filters.copy(
            updating = updating,
            schedule = data.updateInterval,
            wifiOnly = data.updateOnWifiOnly,
        )
    }
        .refreshWhileCollected(merge(changes.appChanges, reload), ::load)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), FiltersUiState())

    private val searchQuery = MutableStateFlow("")

    /** What the search finds, or null while it asks for nothing. The rules it goes through can be 16 MiB. */
    val searchResults: StateFlow<FiltersSearchResults?> = combine(searchQuery, state) { query, filters -> filters.search(query) }
        .flowOn(defaultDispatcher)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), null)
    private var update: Job? = null
    private var updateTarget: String? = null
    private val changingLists = mutableMapOf<String, Boolean>()
    private val listWriteJobs = mutableMapOf<String, Job>()
    private var listRevision = 0L

    private var updateAgain = false
    private val pendingDownloads = linkedMapOf<String, Boolean>()
    private var bundledSearchJob: Job? = null

    fun refresh() {
        reload.tryEmit(Unit)
    }

    private suspend fun load() {
        // The active update reads the lists again as soon as it finishes.
        if (update != null) return
        suspendRunCatching("filters") {
            val revision = listRevision
            readLists(revision)
            val text = rules.userRules()
            val userRules = withContext(defaultDispatcher) { UserRules.of(text) }
            val check = suspendRunCatching { rules.check(text) }
            val trusted = rules.trustedSites()
            val httpsExclusions = readSection { rules.httpsExclusions() }
            val bundledSummary = readSection { rules.bundledHttpsExclusions() }
            state.update {
                val filteredBundled = if (it.bundledQuery.isBlank() && it.bundledSource == null) bundledSummary else it.bundledExclusions
                it.copy(
                    loading = false,
                    failure = null,
                    userRules = userRules,
                    rulesCheck = check.getOrNull(),
                    rulesCheckUnavailable = check.isFailure,
                    trusted = trusted,
                    httpsExclusions = httpsExclusions,
                    bundledExclusionsSummary = bundledSummary,
                    bundledExclusions = filteredBundled,
                )
            }
            if (state.value.bundledQuery.isNotBlank() || state.value.bundledSource != null) {
                queryBundledExclusions(immediate = true)
            }
            confirmLoadedCopies(revision)
        }.onFailure { e ->
            state.update { it.copy(loading = false, failure = e.toLoadFailure()) }
        }
    }

    // Root publishes a new generation after the download finishes. Re-read
    // only list metadata while the screen is visible, with a finite backoff.
    private suspend fun confirmLoadedCopies(revision: Long) {
        for (wait in listOf(500L, 1_000L, 2_000L, 4_000L, 8_000L)) {
            if (state.value.lists.none { it.enabled && it.loaded == false }) return
            delay(wait)
            if (update != null || revision != listRevision) return
            if (suspendRunCatching("confirm loaded lists") { readLists(revision) }.isFailure) return
        }
    }

    private suspend fun readLists(revision: Long) {
        val lists = listsRepository.lists()
        state.update { current ->
            if (revision != listRevision || update != null) return@update current
            current.copy(lists = mergeChangingLists(lists, current.lists))
        }
    }

    private fun mergeChangingLists(confirmed: List<FilterList>, current: List<FilterList>): List<FilterList> {
        val changes = current.filter { it.url in changingLists }.associateBy { it.url }.toMutableMap()
        val merged = confirmed.map { list ->
            val choice = changes.remove(list.url)?.enabled
            if (choice != null && choice != list.enabled) list.copy(enabled = choice, loaded = null) else list
        }
        return merged + changes.values
    }

    fun search(query: String) {
        searchQuery.value = query.trim()
    }

    fun selectTab(tab: FiltersTab) = state.update { it.copy(tab = tab) }

    /** Downloads every enabled list when explicitly requested. */
    fun updateLists() = requestUpdate(null)

    fun retryList(url: String) {
        if (state.value.lists.any { it.url == url && it.enabled && !it.isLocal }) requestUpdate(url, force = true)
    }

    fun updateList(url: String) {
        if (state.value.lists.any { it.url == url && it.enabled && !it.isLocal }) requestUpdate(url, force = true)
    }

    private fun requestUpdate(url: String?, force: Boolean = false) {
        if (update != null) {
            if (url == null) {
                updateAgain = true
            } else {
                pendingDownloads[url] = (pendingDownloads[url] == true) || force
            }
            return
        }
        // Started once it is known as the update, so that a second call
        // always sees it, however soon the first ends.
        val job = viewModelScope.launch(start = CoroutineStart.LAZY) {
            state.update { s ->
                s.copy(updating = s.lists.filter { it.enabled && !it.isLocal && (url == null || it.url == url) }.associate { it.url to ListUpdateState.Fetching })
            }
            // What each list held before, to say how many rules the update added.
            val before = state.value.lists.associate { it.url to (it.rules ?: 0) }
            var added = 0L
            try {
                suspendRunCatching("update") {
                    val events = if (url == null) listsRepository.update() else listsRepository.updateList(url, force = force)
                    events.collect { event ->
                        when (event) {
                            is UpdateEvent.Started -> Unit

                            is UpdateEvent.ListProgress -> {
                                val count = event.rules
                                if (event.state == ListUpdateState.Updated && count != null) {
                                    added += (count - (before[event.url] ?: 0)).coerceAtLeast(0)
                                }
                                state.update { current ->
                                    current.copy(
                                        updating = (current.updating ?: emptyMap()) + (event.url to event.state),
                                        lists = current.lists.map {
                                            if (it.url == event.url && it.enabled && count != null) it.copy(rules = count, loaded = null, error = null) else it
                                        },
                                    )
                                }
                            }

                            is UpdateEvent.Finished -> {
                                val lists = event.updated + event.unchanged
                                if (url != null && lists + event.failed == 0) return@collect
                                messages.show(
                                    when {
                                        url == null && !event.exclusionsReady -> UiMessage(R.string.feature_filters_exclusions_pending)
                                        url == null && event.exclusionsFailed > 0 -> UiMessage(R.string.feature_filters_exclusions_failed)
                                        event.failed > 0 -> UiMessage(R.plurals.feature_filters_updated_with_failures, listOf(lists, event.failed), quantity = lists)
                                        added > 0 -> UiMessage(R.plurals.feature_filters_updated_added, listOf(lists, NumberFormat.getIntegerInstance().format(added)), quantity = lists)
                                        else -> UiMessage(R.plurals.feature_filters_updated, listOf(lists), quantity = lists)
                                    },
                                )
                            }
                        }
                    }
                }.onFailure {
                    messages.show(UiMessage(R.string.feature_filters_update_failed))
                }
            } finally {
                update = null
                state.update { it.copy(updating = null) }
                startNextUpdate()
            }
        }
        update = job
        updateTarget = url
        // Cancel a read that began before the update took over.
        refresh()
        job.start()
    }

    private fun startNextUpdate() {
        if (updateAgain) {
            updateAgain = false
            updateLists()
        } else {
            val next = pendingDownloads.entries.firstOrNull()
            if (next == null) {
                refresh()
            } else {
                pendingDownloads.remove(next.key)
                requestUpdate(next.key, force = next.value)
            }
        }
    }

    fun setEnabled(list: FilterList, enabled: Boolean) {
        val before = state.value.lists.firstOrNull { it.url == list.url } ?: return
        if (before.enabled == enabled) return
        val saving = changingLists.put(list.url, enabled) != null
        replaceList(before.copy(enabled = enabled, loaded = null))
        if (saving) return
        val job = viewModelScope.launch {
            try {
                saveSelection(before)
            } finally {
                listWriteFinished(list.url)
            }
        }
        listWriteJobs[list.url] = job
    }

    // One writer per address. A tap can supersede either a save or its readback.
    private suspend fun saveSelection(before: FilterList, added: Boolean = false) {
        val url = before.url
        var confirmed = before.enabled
        var needsWrite = !added
        while (true) {
            val target = changingLists.getValue(url)
            if (needsWrite || target != confirmed) {
                val result = suspendRunCatching("list selection") {
                    listsRepository.setEnabled(url, target)
                }
                if (result.isFailure) {
                    // An unacknowledged write may still have changed the file.
                    if (changingLists[url] != target) {
                        needsWrite = true
                        continue
                    }
                    val current = state.value.lists.firstOrNull { it.url == url }
                    if (current != null) replaceList(current.copy(enabled = confirmed))
                    messages.show(UiMessage(R.string.feature_filters_failed))
                    return
                }
                confirmed = target
                needsWrite = false
            }
            if (changingLists[url] != target) continue
            if (!target) {
                stopDownload(url)
                return
            }
            val saved = suspendRunCatching("list selection readback") {
                listsRepository.lists().firstOrNull { it.url == url }
            }
            if (changingLists[url] != target) continue
            val list = saved.getOrNull()
            if (list != null) replaceList(list)
            val needsDownload = if (list != null) list.enabled && list.rules == null else saved.isFailure && before.rules == null
            if (needsDownload) requestUpdate(url)
            return
        }
    }

    private fun stopDownload(url: String) {
        pendingDownloads.remove(url)
        if (updateTarget == url) update?.cancel()
    }

    private fun replaceList(list: FilterList) {
        state.update { current -> current.copy(lists = current.lists.map { if (it.url == list.url) list else it }) }
    }

    private fun listWriteFinished(url: String) {
        listRevision++
        changingLists.remove(url)
        listWriteJobs.remove(url)
        refresh()
    }

    fun subscribe(entry: CatalogEntry) = subscribe(entry.url)

    fun subscribe(url: String) = act {
        val address = url.trim()
        if (!isSingleHttpsUrl(address)) {
            messages.show(UiMessage(R.string.feature_filters_https_only))
            return@act
        }
        val existing = state.value.lists.firstOrNull { it.url == address }
        if (existing != null) {
            setEnabled(existing, true)
            return@act
        }
        if (address in changingLists) return@act
        changingLists[address] = true
        listWriteJobs[address] = currentCoroutineContext().job
        val list = FilterList(address, enabled = true, title = null, rules = null, updated = null, error = null)
        state.update { it.copy(lists = it.lists + list) }
        try {
            listsRepository.add(address)
            messages.show(UiMessage(R.string.feature_filters_subscribed))
            saveSelection(list, added = true)
        } catch (e: Exception) {
            state.update { it.copy(lists = it.lists.filterNot { item -> item.url == address }) }
            throw e
        } finally {
            listWriteFinished(address)
        }
    }

    fun remove(list: FilterList) = act {
        listWriteJobs[list.url]?.join()
        changingLists[list.url] = list.enabled
        try {
            listsRepository.remove(list.url)
            state.update { it.copy(lists = it.lists.filterNot { item -> item.url == list.url }) }
            stopDownload(list.url)
            messages.show(UiMessage(R.string.feature_filters_removed))
        } finally {
            listWriteFinished(list.url)
        }
    }

    fun replaceListUrl(list: FilterList, newUrl: String) = act {
        val address = newUrl.trim()
        if (!isSingleHttpsUrl(address)) {
            messages.show(UiMessage(R.string.feature_filters_https_only))
            return@act
        }
        if (address == list.url) return@act
        // Wait for any in-flight toggle on this list so the replacement uses its
        // confirmed enabled state instead of racing or discarding the edit.
        listWriteJobs[list.url]?.join()
        listWriteJobs[address]?.join()
        val current = state.value.lists.firstOrNull { it.url == list.url } ?: return@act
        if (state.value.lists.any { it.url == address }) {
            messages.show(UiMessage(R.string.feature_filters_list_exists))
            return@act
        }
        val effectiveUrl = try {
            listsRepository.replace(current.url, address, current.enabled)
        } catch (_: ListAlreadySubscribedException) {
            messages.show(UiMessage(R.string.feature_filters_list_exists))
            return@act
        }
        stopDownload(current.url)
        val revision = ++listRevision
        state.update { s ->
            val replacement = FilterList(effectiveUrl, enabled = current.enabled, title = null, rules = null, updated = null, error = null)
            s.copy(lists = s.lists.filterNot { it.url == effectiveUrl }.map { if (it.url == current.url) replacement else it })
        }
        // Read back the replacement before starting a download, because an
        // active update suppresses DataChanges reloads.
        suspendRunCatching("list replace readback") { listsRepository.lists() }.onSuccess { refreshed ->
            state.update { if (revision == listRevision) it.copy(lists = mergeChangingLists(refreshed, it.lists)) else it }
        }
        messages.show(UiMessage(R.string.feature_filters_list_url_updated))
        if (current.enabled) requestUpdate(effectiveUrl, force = true)
    }

    fun blockDomain(input: String) = act {
        val host = hostOf(input)
        if (host == null) {
            messages.show(UiMessage(R.string.feature_filters_not_a_domain))
            return@act
        }
        rules.blockDomain(host)
        messages.show(UiMessage(R.string.feature_filters_blocked_domain, listOf(isolateLtr(host))))
    }

    fun allowDomain(input: String) = act {
        val host = hostOf(input)
        if (host == null) {
            messages.show(UiMessage(R.string.feature_filters_not_a_domain))
            return@act
        }
        rules.allowDomain(host)
        messages.show(UiMessage(R.string.feature_filters_allowed_domain, listOf(isolateLtr(host))))
    }

    fun trust(input: String) = act {
        val host = hostOf(input)
        if (host == null) {
            messages.show(UiMessage(R.string.feature_filters_not_a_domain))
            return@act
        }
        rules.trust(host)
        messages.show(UiMessage(R.string.feature_filters_trusted, listOf(isolateLtr(host)), R.string.feature_filters_undo) { untrust(host) })
    }

    fun untrust(host: String) = act { rules.untrust(host) }

    fun addHttpsExclusion(input: String) = act {
        val entry = httpsExclusionOf(input)
        if (entry == null) {
            messages.show(UiMessage(R.string.feature_filters_not_a_domain))
            return@act
        }
        val existing = rules.httpsExclusions()
        if (entry in existing) {
            return@act
        }
        val opposite = if (entry.startsWith('!')) entry.substring(1) else "!$entry"
        val replaced = opposite.takeIf { it in existing }
        rules.addHttpsExclusion(entry)
        messages.show(
            UiMessage(R.string.feature_filters_https_excluded, listOf(isolateLtr(entry)), R.string.feature_filters_undo) {
                if (replaced != null) {
                    act { rules.addHttpsExclusion(replaced) }
                } else {
                    removeHttpsExclusion(entry)
                }
            },
        )
    }

    fun removeHttpsExclusion(entry: String) = act { rules.removeHttpsExclusion(entry) }

    fun setBundledQuery(query: String) {
        val clamped = clampBundledExclusionQuery(query)
        state.update { it.copy(bundledQuery = clamped) }
        queryBundledExclusions()
    }

    fun setBundledSource(source: String?) {
        state.update { it.copy(bundledSource = source) }
        queryBundledExclusions()
    }

    fun resetBundledSearch() {
        bundledSearchJob?.cancel()
        state.update { it.copy(bundledQuery = "", bundledSource = null, bundledExclusions = it.bundledExclusionsSummary) }
    }

    private fun queryBundledExclusions(immediate: Boolean = false) {
        bundledSearchJob?.cancel()
        val query = state.value.bundledQuery.trim()
        val source = state.value.bundledSource
        if (query.isEmpty() && source == null) {
            state.update { it.copy(bundledExclusions = it.bundledExclusionsSummary) }
            return
        }
        bundledSearchJob = viewModelScope.launch {
            if (!immediate) delay(BUNDLED_SEARCH_DEBOUNCE_MS)
            val result = readSection { rules.bundledHttpsExclusions(source = source, query = query.ifEmpty { null }) }
            state.update { current ->
                if (current.bundledQuery.trim() == query && current.bundledSource == source) {
                    current.copy(bundledExclusions = result)
                } else {
                    current
                }
            }
        }
    }

    fun checkUrl(url: String, page: String, kind: String, app: String = "") = act {
        state.update { it.copy(urlCheck = rules.checkEnteredUrl(url, page, kind, app)) }
    }

    fun clearUrlCheck() = state.update { it.copy(urlCheck = null) }

    fun importLocalList(uri: Uri) = act {
        try {
            listsRepository.importLocal(uri)
            messages.show(UiMessage(R.string.feature_filters_local_list_imported))
        } catch (_: RulesTooLargeException) {
            messages.show(UiMessage(R.string.feature_filters_import_too_large))
        }
    }

    /** Adds the rules in a file the user picked to their own. */
    fun import(uri: Uri) = act {
        val count = try {
            rules.import(uri)
        } catch (_: RulesTooLargeException) {
            messages.show(UiMessage(R.string.feature_filters_import_too_large))
            return@act
        }
        if (count > 0) messages.show(UiMessage(R.plurals.feature_filters_imported, listOf(count), quantity = count))
    }

    /** Writes the user's rules into a file the user picked. */
    fun export(uri: Uri) = act {
        rules.export(uri)
        messages.show(UiMessage(R.string.feature_filters_exported))
    }

    private fun act(block: suspend () -> Unit) {
        viewModelScope.launchCatching("filters action", onFailure = {
            messages.show(UiMessage(R.string.feature_filters_failed))
        }) {
            block()
        }
    }
}

private const val BUNDLED_SEARCH_DEBOUNCE_MS = 180L

/** Maps an active repository update to the remote lists it is actually fetching. */
private fun ListUpdateStatus.toFilterStates(subscriptions: List<FilterList>): Map<String, ListUpdateState>? {
    if (!running) return null
    val targets = subscriptions.filter { it.enabled && !it.isLocal && (targetUrl == null || it.url == targetUrl) }
    if (targets.isEmpty() && lists.isEmpty()) return null
    return buildMap {
        for (list in targets) put(list.url, lists[list.url] ?: ListUpdateState.Fetching)
        for ((url, state) in lists) put(url, state)
    }
}
