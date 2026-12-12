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
import li.mercury.adblocker.core.model.FilterList
import li.mercury.adblocker.core.model.ListUpdateState
import li.mercury.adblocker.core.model.ListUpdateStatus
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
        val model = FiltersViewModel(lists, rules, TestUserDataRepository(), DataChanges())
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
            val model = FiltersViewModel(lists, noCustomRules, TestUserDataRepository(), DataChanges())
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
            val model = FiltersViewModel(lists, noCustomRules, TestUserDataRepository(), DataChanges())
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

            override fun updateList(url: String) = flow<UpdateEvent> { downloads++ }
        }
        val model = FiltersViewModel(lists, noCustomRules, TestUserDataRepository(), DataChanges())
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
        val model = FiltersViewModel(lists, noCustomRules, TestUserDataRepository(), DataChanges())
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
        val viewModel = FiltersViewModel(lists, rules, TestUserDataRepository(), DataChanges())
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
        val viewModel = FiltersViewModel(lists, rules, TestUserDataRepository(), DataChanges())
        val visible = backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        val loaded = viewModel.uiState.value
        assertNull(loaded.failure)
        assertFalse(loaded.loading)
        assertEquals(listOf(list), loaded.lists)
        assertEquals(text, loaded.userRules)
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
        val viewModel = FiltersViewModel(lists, noCustomRules, TestUserDataRepository(), changes)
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

            override fun updateList(url: String) = flow {
                assertEquals(saved.url, url)
                emit(UpdateEvent.Started(1))
                download.await()
            }
        }
        val model = FiltersViewModel(lists, noCustomRules, TestUserDataRepository(), DataChanges())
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
        val model = FiltersViewModel(lists, noCustomRules, TestUserDataRepository(), DataChanges())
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
        val model = FiltersViewModel(lists, noCustomRules, TestUserDataRepository(), DataChanges())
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
        val viewModel = FiltersViewModel(lists, noCustomRules, TestUserDataRepository(), DataChanges())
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
}
