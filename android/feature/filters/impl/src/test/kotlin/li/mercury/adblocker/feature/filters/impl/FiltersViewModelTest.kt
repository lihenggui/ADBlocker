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

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.FilterCatalog
import li.mercury.adblocker.core.data.repository.DataChanges
import li.mercury.adblocker.core.data.repository.ListsRepository
import li.mercury.adblocker.core.data.repository.RulesRepository
import li.mercury.adblocker.core.model.BundledExclusionEntry
import li.mercury.adblocker.core.model.BundledExclusionSource
import li.mercury.adblocker.core.model.BundledExclusions
import li.mercury.adblocker.core.model.FilterList
import li.mercury.adblocker.core.model.ListUpdateState
import li.mercury.adblocker.core.model.ListUpdateStatus
import li.mercury.adblocker.core.model.MAX_BUNDLED_EXCLUSION_QUERY_BYTES
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.RulesCheck
import li.mercury.adblocker.core.model.UpdateEvent
import li.mercury.adblocker.core.testing.MainDispatcherRule
import li.mercury.adblocker.core.testing.TestUserDataRepository
import li.mercury.adblocker.core.testing.unexpected
import org.junit.Rule
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
class FiltersViewModelTest {
    @get:Rule
    val main = MainDispatcherRule()

    private val noCustomRules = object : RulesRepository by unexpected() {
        override suspend fun userRules() = ""
        override suspend fun check(text: String) = RulesCheck(0, emptyList())
        override suspend fun trustedSites() = emptyList<String>()
    }

    private fun newViewModel(lists: ListsRepository, rules: RulesRepository = noCustomRules, changes: DataChanges = DataChanges()) = FiltersViewModel(lists, rules, TestUserDataRepository(), changes, main.testDispatcher)

    @Test
    fun givenRulesAndSites_whenSearched_thenEachPartHoldsItsMatches() = runTest {
        val list = FilterList("https://lists.example/ads.txt", true, "News ads", 40, null, null)
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = listOf(list)
        }
        val rules = object : RulesRepository by noCustomRules {
            override suspend fun userRules() = "||news.example^\n\n||shop.example^\n||news.example^\n"
            override suspend fun trustedSites() = listOf("news.example", "bank.example")
        }
        val model = newViewModel(lists, rules)
        backgroundScope.launch { model.uiState.collect {} }
        backgroundScope.launch { model.searchResults.collect {} }
        runCurrent()
        assertNull(model.searchResults.value)

        model.search(" NEWS ")
        runCurrent()
        val found = assertNotNull(model.searchResults.value)
        assertEquals(listOf(list), found.subscribed)
        assertEquals(listOf(IndexedValue(0, "||news.example^"), IndexedValue(2, "||news.example^")), found.rules)
        assertEquals(listOf("news.example"), found.trusted)

        model.search("nothing matches this")
        runCurrent()
        assertTrue(assertNotNull(model.searchResults.value).isEmpty)

        model.search(" ")
        runCurrent()
        assertNull(model.searchResults.value)
    }

    @Test
    fun givenRulesWithCommentsAndBlankLines_whenCounted_thenOnlyRulesCount() {
        val rules = UserRules.of("! Mine\n||ads.example^\n\n  \n##.banner\n")
        assertEquals(listOf("! Mine", "||ads.example^", "##.banner"), rules.lines)
        assertEquals(2, rules.count)
    }

    @Test
    fun givenPendingCopies_whenTheEnginePublishes_thenOnlyListMetadataIsRefreshed() = runTest {
        var reads = 0
        var rulesReads = 0
        val saved = FilterList("https://lists.example/ads.txt", true, null, 40, null, null)
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = listOf(saved.copy(loaded = ++reads > 1))
        }
        val rules = object : RulesRepository by noCustomRules {
            override suspend fun userRules() = "".also { rulesReads++ }
        }
        val model = newViewModel(lists, rules)
        backgroundScope.launch { model.uiState.collect {} }
        runCurrent()
        assertEquals(false, model.uiState.value.lists.single().loaded)
        advanceTimeBy(20_000)
        assertEquals(true, model.uiState.value.lists.single().loaded)
        assertEquals(2, reads)
        assertEquals(1, rulesReads)
    }

    @Test
    fun givenAPendingCopy_whenConfirmationStallsOrFails_thenPollingStopsAndTheCopyRemainsVisible() = runTest {
        for (fail in listOf(false, true)) {
            var reads = 0
            val saved = FilterList("https://lists.example/ads.txt", true, null, 40, null, null, loaded = false)
            val lists = object : ListsRepository by unexpected() {
                override val updateStatus = MutableStateFlow(ListUpdateStatus())

                override suspend fun lists(): List<FilterList> {
                    if (++reads > 1 && fail) throw AbdException.TimedOut()
                    return listOf(saved)
                }
            }
            val model = newViewModel(lists)
            val visible = backgroundScope.launch { model.uiState.collect {} }
            advanceTimeBy(60_000)
            assertEquals(if (fail) 2 else 6, reads)
            assertEquals(saved, model.uiState.value.lists.single())
            assertNull(model.uiState.value.failure)
            visible.cancel()
        }
    }

    @Test
    fun givenAnEnableIsSaving_whenDisabledAgain_thenTheLatestChoiceWins() = runTest {
        for (failedWrite in listOf(null, true, false)) {
            val write = CompletableDeferred<Unit>()
            var saved = FilterList("https://lists.example/ads.txt", false, null, 40, null, null)
            val writes = mutableListOf<Boolean>()
            val lists = object : ListsRepository by unexpected() {
                override val updateStatus = MutableStateFlow(ListUpdateStatus())
                override suspend fun lists() = listOf(saved)

                override suspend fun setEnabled(url: String, enabled: Boolean) {
                    writes += enabled
                    write.await()
                    if (failedWrite == enabled) throw AbdException.TimedOut()
                    saved = saved.copy(enabled = enabled)
                }
            }
            val model = newViewModel(lists)
            backgroundScope.launch { model.uiState.collect {} }
            runCurrent()
            model.setEnabled(saved, true)
            runCurrent()
            assertTrue(model.uiState.value.lists.single().enabled)
            model.setEnabled(model.uiState.value.lists.single(), false)
            model.refresh()
            runCurrent()
            assertFalse(model.uiState.value.lists.single().enabled)
            assertEquals(listOf(true), writes)

            write.complete(Unit)
            runCurrent()
            assertEquals(listOf(true, false), writes)
            assertEquals(failedWrite == false, saved.enabled)
            assertEquals(saved.enabled, model.uiState.value.lists.single().enabled)
            assertEquals(failedWrite == false, model.pendingMessages.value.isNotEmpty())
        }
    }

    @Test
    fun givenAnEnableReadback_whenDisabledBeforeItReturns_thenNoDownloadStarts() = runTest {
        val read = CompletableDeferred<Unit>()
        var saved = FilterList("https://lists.example/ads.txt", false, null, null, null, null)
        var downloads = 0
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = listOf(saved).also { if (saved.enabled) read.await() }

            override suspend fun setEnabled(url: String, enabled: Boolean) {
                saved = saved.copy(enabled = enabled)
            }

            override fun updateList(url: String, force: Boolean) = flow<UpdateEvent> { downloads++ }
        }
        val model = newViewModel(lists)
        backgroundScope.launch { model.uiState.collect {} }
        runCurrent()
        model.setEnabled(saved, true)
        runCurrent()
        assertTrue(saved.enabled)
        model.setEnabled(saved, false)
        runCurrent()
        assertFalse(model.uiState.value.lists.single().enabled)
        read.complete(Unit)
        runCurrent()
        assertFalse(saved.enabled)
        assertFalse(model.uiState.value.lists.single().enabled)
        assertEquals(0, downloads)
    }

    @Test
    fun givenAListIsDownloading_whenUnsubscribedOrDisabled_thenItsDownloadStopsWithoutAFailure() = runTest {
        for (unsubscribe in listOf(true, false)) {
            val list = FilterList("https://lists.example/ads.txt", true, null, null, null, null)
            var saved: FilterList? = list
            var downloading = false
            val lists = object : ListsRepository by unexpected() {
                override val updateStatus = MutableStateFlow(ListUpdateStatus())
                override suspend fun lists() = listOfNotNull(saved)

                override suspend fun remove(url: String) {
                    saved = null
                }

                override suspend fun setEnabled(url: String, enabled: Boolean) {
                    saved = saved?.copy(enabled = enabled)
                }

                override fun updateList(url: String, force: Boolean) = flow<UpdateEvent> {
                    downloading = true
                    try {
                        awaitCancellation()
                    } finally {
                        downloading = false
                    }
                }
            }
            val model = newViewModel(lists)
            val collect = backgroundScope.launch { model.uiState.collect {} }
            runCurrent()
            model.updateList(list.url)
            runCurrent()
            assertTrue(downloading)

            if (unsubscribe) model.remove(list) else model.setEnabled(list, false)
            runCurrent()

            assertFalse(downloading)
            assertEquals(listOfNotNull(saved), model.uiState.value.lists)
            assertNull(model.uiState.value.updating)
            val messages = if (unsubscribe) listOf(R.string.feature_filters_removed) else emptyList()
            assertEquals(messages, model.pendingMessages.value.map { it.message.text })
            collect.cancel()
        }
    }

    @Test
    fun givenAllListsAreUpdating_whenOneIsUnsubscribed_thenItLeavesAtOnceAndTheOthersGoOn() = runTest {
        val first = FilterList("https://lists.example/first.txt", true, "First", 1, null, null)
        val second = first.copy(url = "https://lists.example/second.txt", title = "Second")
        val gate = CompletableDeferred<Unit>()
        var saved = listOf(first, second)
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = saved

            override suspend fun remove(url: String) {
                saved = saved.filterNot { it.url == url }
            }

            override fun update() = flow {
                emit(UpdateEvent.Started(2))
                gate.await()
                emit(UpdateEvent.Finished(updated = 1, unchanged = 0, failed = 0))
            }
        }
        val model = newViewModel(lists)
        backgroundScope.launch { model.uiState.collect {} }
        runCurrent()
        model.updateLists()
        runCurrent()

        model.remove(first)
        runCurrent()
        assertEquals(listOf(second), model.uiState.value.lists)
        assertNotNull(model.uiState.value.updating)

        gate.complete(Unit)
        runCurrent()
        assertNull(model.uiState.value.updating)
        assertEquals(listOf(second), model.uiState.value.lists)
    }

    @Test
    fun givenAListIsBeingAdded_whenUnsubscribed_thenItIsRemovedAfterItWasAdded() = runTest {
        val url = "https://lists.example/new.txt"
        val add = CompletableDeferred<Unit>()
        val calls = mutableListOf<String>()
        var saved = emptyList<FilterList>()
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = saved

            override suspend fun add(url: String) {
                add.await()
                calls += "add"
                saved = listOf(FilterList(url, true, null, null, null, null))
            }

            override suspend fun remove(url: String) {
                calls += "remove"
                saved = emptyList()
            }

            override fun updateList(url: String, force: Boolean) = flow<UpdateEvent> { awaitCancellation() }
        }
        val model = newViewModel(lists)
        backgroundScope.launch { model.uiState.collect {} }
        runCurrent()
        model.subscribe(url)
        runCurrent()
        model.remove(model.uiState.value.lists.single())
        runCurrent()
        assertEquals(emptyList(), calls)

        add.complete(Unit)
        runCurrent()
        assertEquals(listOf("add", "remove"), calls)
        assertEquals(emptyList(), model.uiState.value.lists)
        assertNull(model.uiState.value.updating)
    }

    @Test
    fun givenAPendingSubscription_whenDisabled_thenItIsSavedDisabledWithoutDownloading() = runTest {
        val add = CompletableDeferred<Unit>()
        val entry = FilterCatalog.entries.first()
        var saved: FilterList? = null
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = listOfNotNull(saved)

            override suspend fun add(url: String) {
                add.await()
                saved = FilterList(url, true, null, null, null, null)
            }

            override suspend fun setEnabled(url: String, enabled: Boolean) {
                saved = checkNotNull(saved).copy(enabled = enabled)
            }
        }
        val model = newViewModel(lists)
        backgroundScope.launch { model.uiState.collect {} }
        runCurrent()
        model.subscribe(entry)
        runCurrent()
        model.setEnabled(model.uiState.value.lists.single(), false)
        runCurrent()
        assertFalse(model.uiState.value.lists.single().enabled)
        add.complete(Unit)
        runCurrent()
        assertFalse(checkNotNull(saved).enabled)
        assertEquals(saved, model.uiState.value.lists.single())
        assertEquals(R.string.feature_filters_subscribed, model.pendingMessages.value.single().message.text)
    }

    @Test
    fun givenATrustedSite_whenUndoIsCollectedAgain_thenItStillRemovesTrust() = runTest {
        val trusted = mutableSetOf<String>()
        val rules = object : RulesRepository by unexpected() {
            override suspend fun trust(host: String) {
                trusted += host
            }

            override suspend fun untrust(host: String) {
                trusted -= host
            }
        }
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
        }
        val viewModel = newViewModel(lists, rules)
        viewModel.trust("news.example")
        runCurrent()
        assertEquals(setOf("news.example"), trusted)

        val message = viewModel.pendingMessages.first().single()
        assertEquals(R.string.feature_filters_trusted, message.message.text)
        assertEquals(message, viewModel.pendingMessages.first().single())
        viewModel.onMessageShown(message.id)
        assertEquals(emptyList(), viewModel.pendingMessages.value)

        assertEquals(R.string.feature_filters_undo, message.message.actionLabel)
        requireNotNull(message.message.onAction).invoke()
        runCurrent()
        assertTrue(trusted.isEmpty())
    }

    @Test
    fun givenRulesCheckFails_whenLoadingFilters_thenOtherDataAndARecoverableDiagnosticRemain() = runTest {
        val list = FilterList("https://list.example/rules.txt", true, null, 4, null, null)
        val text = "||ads.example^"
        var checkFails = true
        var reads = 0
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = listOf(list).also { reads++ }
        }
        val rules = object : RulesRepository by unexpected() {
            override suspend fun userRules() = text

            override suspend fun check(text: String): RulesCheck {
                if (checkFails) throw AbdException.TimedOut()
                return RulesCheck(1, emptyList())
            }

            override suspend fun trustedSites() = listOf("bank.example")
        }
        val viewModel = newViewModel(lists, rules)
        val visible = backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        val loaded = viewModel.uiState.value
        assertNull(loaded.failure)
        assertFalse(loaded.loading)
        assertEquals(listOf(list), loaded.lists)
        assertEquals(UserRules.of(text), loaded.userRules)
        assertEquals(listOf("bank.example"), loaded.trusted)
        assertNull(loaded.rulesCheck)
        assertTrue(loaded.rulesCheckUnavailable)

        visible.cancel()
        advanceTimeBy(4_999)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()
        assertEquals(1, reads)

        checkFails = false
        viewModel.refresh()
        runCurrent()
        assertFalse(viewModel.uiState.value.rulesCheckUnavailable)
        assertEquals(RulesCheck(1, emptyList()), viewModel.uiState.value.rulesCheck)
    }

    @Test
    fun aListUpdateFinishesWhileHiddenAndTheScreenReadsTheResultOnReturn() = runTest {
        val changes = DataChanges()
        val finishUpdate = CompletableDeferred<Unit>()
        var reads = 0
        var updated = false
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists(): List<FilterList> {
                reads++
                return listOf(FilterList("https://list.example/rules.txt", true, null, if (updated) 4 else null, null, null))
            }

            override fun update() = flow {
                emit(UpdateEvent.Started(1))
                finishUpdate.await()
                updated = true
                changes.notifyChanged()
            }
        }
        val viewModel = newViewModel(lists, changes = changes)
        val visible = backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()
        assertEquals(1, reads)
        assertNull(viewModel.uiState.value.lists.single().rules)

        viewModel.updateLists()
        runCurrent()
        assertNotNull(viewModel.uiState.value.updating)
        visible.cancel()
        advanceTimeBy(5_000)
        runCurrent()
        finishUpdate.complete(Unit)
        runCurrent()
        assertEquals(1, reads)

        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()
        assertEquals(2, reads)
        assertEquals(4, viewModel.uiState.value.lists.single().rules)
        assertNull(viewModel.uiState.value.updating)
    }

    @Test
    fun givenAnUndownloadedList_whenEnabled_thenTheSwitchTurnsOnAndOnlyThatListDownloads() = runTest {
        val write = CompletableDeferred<Unit>()
        val download = CompletableDeferred<Unit>()
        var saved = FilterList("https://lists.example/ads.txt", false, null, null, null, null)
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = listOf(saved)

            override suspend fun setEnabled(url: String, enabled: Boolean) {
                write.await()
                saved = saved.copy(enabled = enabled)
            }

            override fun updateList(url: String, force: Boolean) = flow {
                assertEquals(saved.url, url)
                emit(UpdateEvent.Started(1))
                download.await()
            }
        }
        val model = newViewModel(lists)
        backgroundScope.launch { model.uiState.collect {} }
        runCurrent()

        model.setEnabled(saved, true)
        model.refresh()
        runCurrent()
        assertTrue(model.uiState.value.lists.single().enabled)
        assertFalse(saved.enabled)

        write.complete(Unit)
        runCurrent()
        assertTrue(model.uiState.value.lists.single().enabled)
        assertNotNull(model.uiState.value.updating)
        assertTrue(model.pendingMessages.value.isEmpty())
        download.complete(Unit)
        runCurrent()
    }

    @Test
    fun givenACachedList_whenEnabled_thenItSkipsDownloadAndFailedDisableRollsBack() = runTest {
        var saved = FilterList("https://lists.example/ads.txt", false, null, 40, null, null)
        val disable = CompletableDeferred<Unit>()
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = listOf(saved)

            override suspend fun setEnabled(url: String, enabled: Boolean) {
                if (!enabled) disable.await()
                saved = saved.copy(enabled = enabled)
            }
        }
        val model = newViewModel(lists)
        backgroundScope.launch { model.uiState.collect {} }
        runCurrent()
        model.setEnabled(saved, true)
        runCurrent()
        assertEquals(40, model.uiState.value.totalRules)
        assertNull(model.uiState.value.updating)
        assertTrue(model.pendingMessages.value.isEmpty())

        model.setEnabled(saved, false)
        runCurrent()
        assertFalse(model.uiState.value.lists.single().enabled)
        disable.completeExceptionally(AbdException.TimedOut())
        runCurrent()
        assertTrue(model.uiState.value.lists.single().enabled)
        assertEquals(R.string.feature_filters_failed, model.pendingMessages.value.single().message.text)
    }

    @Test
    fun givenAnUnsubscribedList_whenAddingItFails_thenThePendingRowGoesBackToTheCatalog() = runTest {
        val entry = FilterCatalog.entries.first()
        val add = CompletableDeferred<Unit>()
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = emptyList<FilterList>()
            override suspend fun add(url: String) = add.await()
        }
        val model = newViewModel(lists)
        backgroundScope.launch { model.uiState.collect {} }
        runCurrent()
        model.subscribe(entry)
        model.refresh()
        runCurrent()
        assertTrue(model.uiState.value.lists.single().enabled)
        assertFalse(entry in model.uiState.value.catalog)

        add.completeExceptionally(AbdException.TimedOut())
        runCurrent()
        assertTrue(model.uiState.value.lists.isEmpty())
        assertTrue(entry in model.uiState.value.catalog)
        assertEquals(R.string.feature_filters_failed, model.pendingMessages.value.single().message.text)
    }

    @Test
    fun givenBackgroundListUpdateRunning_whenFiltersOpens_thenShowsLiveProgressExcludingLocalAndUnrelatedLists() = runTest {
        val first = FilterList("https://list.example/first.txt", true, null, null, null, null)
        val second = FilterList("https://list.example/second.txt", true, null, null, null, null)
        val local = FilterList("local://imported.txt", true, null, 12, null, null)
        val repoStatus = MutableStateFlow(
            ListUpdateStatus(
                generation = 1,
                running = true,
                total = 2,
                lists = mapOf(first.url to ListUpdateState.Updated),
            ),
        )
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = repoStatus
            override suspend fun lists() = listOf(first, second, local)
        }
        val viewModel = newViewModel(lists)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        val updating = viewModel.uiState.value.updating
        assertEquals(mapOf(first.url to ListUpdateState.Updated, second.url to ListUpdateState.Fetching), updating)
        assertEquals(0.5f, viewModel.uiState.value.progress)

        repoStatus.value = ListUpdateStatus(generation = 2, running = true, targetUrl = second.url, total = 1)
        runCurrent()
        assertEquals(mapOf(second.url to ListUpdateState.Fetching), viewModel.uiState.value.updating)

        repoStatus.value = repoStatus.value.copy(running = false)
        runCurrent()
        assertNull(viewModel.uiState.value.updating)
    }

    @Test
    fun givenExternalList_whenReplacingUrl_thenPublishesReplacementBeforeDownloadStarts() = runTest {
        val oldList = FilterList("https://old.example/list.txt", true, "Custom", 10, null, null)
        val newUrl = "https://new.example/list.txt"
        val downloadGate = CompletableDeferred<Unit>()
        var replaced: Triple<String, String, Boolean>? = null
        var forcedUrl: Pair<String, Boolean>? = null
        var current = listOf(oldList)
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = current
            override suspend fun replace(oldUrl: String, newUrl: String, enabled: Boolean): String {
                replaced = Triple(oldUrl, newUrl, enabled)
                current = listOf(oldList.copy(url = newUrl, title = null, rules = null))
                return newUrl
            }

            override fun updateList(url: String, force: Boolean) = flow {
                forcedUrl = url to force
                downloadGate.await()
                emit(UpdateEvent.Finished(updated = 1, unchanged = 0, failed = 0))
            }
        }
        val viewModel = newViewModel(lists)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        viewModel.replaceListUrl(oldList, "http://insecure.example/list.txt")
        runCurrent()
        assertNull(replaced)

        viewModel.replaceListUrl(oldList, "https://one.example/a.txt\nhttps://two.example/b.txt")
        runCurrent()
        assertNull(replaced)

        viewModel.replaceListUrl(oldList, newUrl)
        runCurrent()
        assertEquals(Triple(oldList.url, newUrl, true), replaced)
        assertEquals(newUrl to true, forcedUrl)
        // Before the download completes, the new subscription row is already shown as fetching.
        assertEquals(listOf(newUrl), viewModel.uiState.value.lists.map { it.url })
        assertEquals(mapOf(newUrl to ListUpdateState.Fetching), viewModel.uiState.value.updating)

        downloadGate.complete(Unit)
        runCurrent()
        assertNull(viewModel.uiState.value.updating)
    }

    @Test
    fun givenAListIsDownloading_whenItsUrlIsReplaced_thenTheOldDownloadStopsAndTheNewOneStarts() = runTest {
        val oldList = FilterList("https://old.example/list.txt", true, "Custom", 10, null, null)
        val newUrl = "https://new.example/list.txt"
        val downloading = mutableListOf<String>()
        var current = listOf(oldList)
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = current
            override suspend fun replace(oldUrl: String, newUrl: String, enabled: Boolean): String {
                current = listOf(oldList.copy(url = newUrl, title = null, rules = null))
                return newUrl
            }

            override fun updateList(url: String, force: Boolean) = flow<UpdateEvent> {
                downloading += url
                try {
                    awaitCancellation()
                } finally {
                    downloading -= url
                }
            }
        }
        val model = newViewModel(lists)
        backgroundScope.launch { model.uiState.collect {} }
        runCurrent()
        model.updateList(oldList.url)
        runCurrent()
        assertEquals(listOf(oldList.url), downloading)

        model.replaceListUrl(oldList, newUrl)
        runCurrent()
        assertEquals(listOf(newUrl), downloading)
        assertEquals(mapOf(newUrl to ListUpdateState.Fetching), model.uiState.value.updating)
    }

    @Test
    fun givenAReplacementIsReadBackDuringAnUpdate_whenAnotherListIsUnsubscribed_thenItDoesNotComeBack() = runTest {
        val edited = FilterList("https://old.example/list.txt", false, "Edited", 10, null, null)
        val removed = FilterList("https://lists.example/removed.txt", true, "Removed", 1, null, null)
        val newUrl = "https://new.example/list.txt"
        val readBack = CompletableDeferred<Unit>()
        var current = listOf(edited, removed)
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists(): List<FilterList> {
                val read = current
                if (read.size == 2 && read.first().url == newUrl) readBack.await()
                return read
            }

            override suspend fun replace(oldUrl: String, newUrl: String, enabled: Boolean): String {
                current = listOf(edited.copy(url = newUrl), removed)
                return newUrl
            }

            override suspend fun remove(url: String) {
                current = current.filterNot { it.url == url }
            }

            override fun update() = flow<UpdateEvent> { awaitCancellation() }
        }
        val model = newViewModel(lists)
        backgroundScope.launch { model.uiState.collect {} }
        runCurrent()
        model.updateLists()
        runCurrent()

        model.replaceListUrl(edited, newUrl)
        runCurrent()
        assertEquals(listOf(newUrl, removed.url), model.uiState.value.lists.map { it.url })
        model.remove(removed)
        runCurrent()
        readBack.complete(Unit)
        runCurrent()

        assertEquals(listOf(newUrl), model.uiState.value.lists.map { it.url })
    }

    @Test
    fun givenTwoManualListUpdatesInSuccession_whenQueuedBehindFirst_thenPreservesForceFlag() = runTest {
        val first = FilterList("https://list.example/first.txt", true, "First", 10, null, null)
        val second = FilterList("https://list.example/second.txt", true, "Second", 20, null, null)
        val firstGate = CompletableDeferred<Unit>()
        val calls = mutableListOf<Pair<String, Boolean>>()
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = listOf(first, second)
            override fun updateList(url: String, force: Boolean) = flow {
                calls += url to force
                if (url == first.url) firstGate.await()
                emit(UpdateEvent.Finished(updated = 1, unchanged = 0, failed = 0))
            }
        }
        val viewModel = newViewModel(lists)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        viewModel.updateList(first.url)
        runCurrent()
        viewModel.updateList(second.url)
        runCurrent()
        assertEquals(listOf(first.url to true), calls)

        firstGate.complete(Unit)
        runCurrent()
        assertEquals(listOf(first.url to true, second.url to true), calls)
    }

    @Test
    fun givenHttpsExclusionReadFails_whenAddingOverride_thenDoesNotMutatePolicy() = runTest {
        var added = false
        val rules = object : RulesRepository by unexpected() {
            override suspend fun userRules() = ""
            override suspend fun check(text: String) = RulesCheck(0, emptyList())
            override suspend fun trustedSites() = emptyList<String>()
            override suspend fun httpsExclusions(): List<String> = throw AbdException.TimedOut()
            override suspend fun bundledHttpsExclusions(source: String?, query: String?) = BundledExclusions(true, 0, emptyList(), 0, emptyList())
            override suspend fun addHttpsExclusion(entry: String) {
                added = true
            }
        }
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = emptyList<FilterList>()
        }
        val viewModel = newViewModel(lists, rules)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        viewModel.addHttpsExclusion("!bank.example")
        runCurrent()
        assertFalse(added)
        assertEquals(R.string.feature_filters_failed, viewModel.pendingMessages.value.single().message.text)
    }

    @Test
    fun givenAllowDomainAndBundledSearch_whenInvoked_thenDelegatesAndClampsOversizedQueries() = runTest {
        val allowed = mutableListOf<String>()
        val queries = mutableListOf<Pair<String?, String?>>()
        val summary = BundledExclusions(
            ready = true,
            total = 2,
            sources = listOf(BundledExclusionSource("android", 2)),
            matched = 2,
            entries = listOf(BundledExclusionEntry("googleapis.com", "android", "googleapis.com")),
        )
        val filtered = summary.copy(matched = 1)
        val rules = object : RulesRepository by unexpected() {
            override suspend fun userRules() = ""
            override suspend fun check(text: String) = RulesCheck(0, emptyList())
            override suspend fun trustedSites() = emptyList<String>()
            override suspend fun httpsExclusions() = emptyList<String>()
            override suspend fun allowDomain(domain: String, app: String?) {
                allowed += domain
            }

            override suspend fun bundledHttpsExclusions(source: String?, query: String?): BundledExclusions {
                queries += source to query
                return if (source == null && query == null) summary else filtered
            }
        }
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = emptyList<FilterList>()
        }
        val viewModel = newViewModel(lists, rules)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        viewModel.allowDomain("https://Api.Example.com/path")
        runCurrent()
        assertEquals(listOf("api.example.com"), allowed)

        viewModel.setBundledSource("android")
        viewModel.setBundledQuery("a".repeat(MAX_BUNDLED_EXCLUSION_QUERY_BYTES + 20))
        advanceTimeBy(200)
        runCurrent()
        assertEquals(MAX_BUNDLED_EXCLUSION_QUERY_BYTES, viewModel.uiState.value.bundledQuery.length)
        assertEquals(ReadState.Available(filtered), viewModel.uiState.value.bundledExclusions)
        assertEquals(MAX_BUNDLED_EXCLUSION_QUERY_BYTES, queries.last().second?.length)

        viewModel.resetBundledSearch()
        assertEquals("", viewModel.uiState.value.bundledQuery)
        assertNull(viewModel.uiState.value.bundledSource)
        assertEquals(ReadState.Available(summary), viewModel.uiState.value.bundledExclusions)
    }

    @Test
    fun givenActiveBundledSearch_whenDataRefreshes_thenRerunsFilteredSearch() = runTest {
        val empty = BundledExclusions(ready = false, total = 0, sources = emptyList(), matched = 0, entries = emptyList())
        val populated = BundledExclusions(
            ready = true,
            total = 1,
            sources = listOf(BundledExclusionSource("banks", 1)),
            matched = 1,
            entries = listOf(BundledExclusionEntry("bank.example", "banks", "bank.example")),
        )
        var ready = false
        val rules = object : RulesRepository by unexpected() {
            override suspend fun userRules() = ""
            override suspend fun check(text: String) = RulesCheck(0, emptyList())
            override suspend fun trustedSites() = emptyList<String>()
            override suspend fun httpsExclusions() = emptyList<String>()
            override suspend fun bundledHttpsExclusions(source: String?, query: String?): BundledExclusions = if (ready) populated else empty
        }
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = emptyList<FilterList>()
        }
        val viewModel = newViewModel(lists, rules)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        viewModel.setBundledQuery("bank")
        advanceTimeBy(200)
        runCurrent()
        assertEquals(ReadState.Available(empty), viewModel.uiState.value.bundledExclusions)

        ready = true
        viewModel.refresh()
        runCurrent()
        assertEquals(ReadState.Available(populated), viewModel.uiState.value.bundledExclusions)
    }

    @Test
    fun givenToggleInFlight_whenReplacingUrl_thenWaitsForToggleAndUsesConfirmedEnabledState() = runTest {
        val oldList = FilterList("https://old.example/list.txt", true, "Custom", 10, null, null)
        val newUrl = "https://new.example/list.txt"
        val toggleGate = CompletableDeferred<Unit>()
        var replaced: Triple<String, String, Boolean>? = null
        var current = listOf(oldList)
        val lists = object : ListsRepository by unexpected() {
            override val updateStatus = MutableStateFlow(ListUpdateStatus())
            override suspend fun lists() = current
            override suspend fun setEnabled(url: String, enabled: Boolean) {
                toggleGate.await()
                current = listOf(oldList.copy(enabled = enabled))
            }

            override suspend fun replace(oldUrl: String, newUrl: String, enabled: Boolean): String {
                replaced = Triple(oldUrl, newUrl, enabled)
                current = listOf(FilterList(newUrl, enabled = enabled, title = null, rules = null, updated = null, error = null))
                return newUrl
            }
        }
        val viewModel = newViewModel(lists)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        viewModel.setEnabled(oldList, false)
        runCurrent()
        viewModel.replaceListUrl(oldList, newUrl)
        runCurrent()
        assertNull(replaced)

        toggleGate.complete(Unit)
        runCurrent()
        assertEquals(Triple(oldList.url, newUrl, false), replaced)
        assertEquals(listOf(newUrl), viewModel.uiState.value.lists.map { it.url })
        assertFalse(viewModel.uiState.value.lists.single().enabled)
    }
}
