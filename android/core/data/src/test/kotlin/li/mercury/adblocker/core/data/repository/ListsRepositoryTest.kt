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

package li.mercury.adblocker.core.data.repository

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import li.mercury.adblocker.core.data.AbdClient
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.model.FilterList
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.ListUpdateOutcome
import li.mercury.adblocker.core.model.ListUpdateState
import li.mercury.adblocker.core.model.UpdateEvent
import li.mercury.adblocker.core.model.UserData
import li.mercury.adblocker.core.testing.TestUserDataRepository
import li.mercury.adblocker.core.testing.unexpected
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class ListsRepositoryTest {
    @Test
    fun aRootUpdateCannotStartBeforeDeferredSubscriptionsAreSaved() = runTest {
        val settings = TestUserDataRepository(UserData(pendingDisabledLists = setOf("https://lists.example/disabled.txt")))
        val lists = AbdListsRepository(unexpected<AbdClient>(), unexpected<AbdClient>(), DataChanges(), settings)
        assertFailsWith<AbdException.CommandFailed> { lists.update().toList() }
        settings.setFilterMethod(FilterMethod.Vpn)
        assertFailsWith<AbdException.CommandFailed> { lists.updateRoot().toList() }
    }

    @Test
    fun twoUpdatesAskedAtOnceRunOneAfterTheOther() = runTest {
        var running = 0
        var mostAtOnce = 0
        val abd = object : AbdClient by unexpected() {
            override fun update(): Flow<UpdateEvent> = flow {
                running++
                mostAtOnce = maxOf(mostAtOnce, running)
                delay(1_000)
                emit(UpdateEvent.Finished(updated = 1, unchanged = 0, failed = 0))
                running--
            }
        }
        // As the Filters page and the background update would, on the one
        // instance the app has.
        val lists = AbdListsRepository(abd, abd, DataChanges(), TestUserDataRepository())
        val page = launch { lists.update().toList() }
        val background = launch { lists.updateRoot().toList() }
        testScheduler.advanceUntilIdle()
        page.join()
        background.join()
        assertEquals(1, mostAtOnce)
        assertEquals(0, running)
    }

    @Test
    fun givenAFailedListWithASavedCopy_whenRetried_thenOnlyThatSubscriptionIsUpdatedOnce() = runTest {
        var saved = FilterList("https://lists.example/ads.txt", true, null, 30, null, "timeout", loaded = true)
        val calls = mutableListOf<String>()
        val abd = object : AbdClient by unexpected() {
            override suspend fun lists() = listOf(saved)

            override fun updateList(url: String): Flow<UpdateEvent> = flow {
                calls.add(url)
                saved = saved.copy(error = null)
                emit(UpdateEvent.Finished(updated = 0, unchanged = 1, failed = 0))
            }
        }
        val lists = AbdListsRepository(abd, unexpected(), DataChanges(), TestUserDataRepository())
        repeat(2) { lists.updateList(saved.url).toList() }
        assertEquals(listOf(saved.url), calls)
    }

    @Test
    fun givenLocalAndDisabledSubscriptions_whenRetried_thenNeitherStartsADownload() = runTest {
        val remote = FilterList("https://lists.example/ads.txt", false, null, null, null, "timeout")
        val local = remote.copy(url = "local://ads", enabled = true)
        val abd = object : AbdClient by unexpected() {
            override suspend fun lists() = listOf(remote, local)
        }
        val lists = AbdListsRepository(abd, unexpected(), DataChanges(), TestUserDataRepository())
        for (list in listOf(remote, local)) {
            assertTrue(lists.updateList(list.url).toList().isEmpty())
        }
    }

    @Test
    fun givenAListWasFetchedByAnOngoingUpdate_whenItsQueuedDownloadRuns_thenItUsesTheLocalCopy() = runTest {
        val started = CompletableDeferred<Unit>()
        val finish = CompletableDeferred<Unit>()
        var saved = FilterList("https://lists.example/ads.txt", true, null, null, null, null)
        val abd = object : AbdClient by unexpected() {
            override suspend fun lists() = listOf(saved)

            override fun update(): Flow<UpdateEvent> = flow {
                started.complete(Unit)
                finish.await()
                saved = saved.copy(rules = 3)
            }
        }
        val lists = AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository())
        val all = launch { lists.update().toList() }
        started.await()
        val single = launch { assertTrue(lists.updateList(saved.url).toList().isEmpty()) }
        finish.complete(Unit)
        all.join()
        single.join()
    }

    @Test
    fun givenAnUpdateRuns_whenItEndsWithAFailure_thenItIsReportedAsRunningOnlyMeanwhile() = runTest {
        val started = CompletableDeferred<Unit>()
        val finish = CompletableDeferred<Unit>()
        val abd = object : AbdClient by unexpected() {
            override fun update(): Flow<UpdateEvent> = flow {
                started.complete(Unit)
                finish.await()
                throw AbdException.CommandFailed("unreachable")
            }
        }
        val lists = AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository())
        assertFalse(lists.updating.value)
        val update = launch { assertFailsWith<AbdException.CommandFailed> { lists.update().toList() } }
        started.await()
        assertTrue(lists.updating.value)
        finish.complete(Unit)
        update.join()
        assertFalse(lists.updating.value)
    }

    @Test
    fun anUpdateThatNeverEndsTimesOut() = runTest {
        val abd = object : AbdClient by unexpected() {
            override fun update(): Flow<UpdateEvent> = flow { awaitCancellation() }
        }
        assertFailsWith<AbdException.TimedOut> { AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository()).update().toList() }
    }

    @Test
    fun anUpdateThatTimedOutLetsTheNextOneRun() = runTest {
        var runs = 0
        val abd = object : AbdClient by unexpected() {
            override fun update(): Flow<UpdateEvent> = flow {
                if (runs++ == 0) awaitCancellation()
                emit(UpdateEvent.Finished(updated = 0, unchanged = 1, failed = 0))
            }
        }
        val lists = AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository())
        assertFailsWith<AbdException.TimedOut> { lists.update().toList() }
        assertEquals(listOf(UpdateEvent.Finished(updated = 0, unchanged = 1, failed = 0)), lists.update().toList())
    }

    @Test
    fun givenStartUpdateRunsInApplicationScope_whenObserved_thenReportsLiveProgressAndOutcome() = runTest {
        val gate = CompletableDeferred<Unit>()
        val url = "https://lists.example/ads.txt"
        val abd = object : AbdClient by unexpected() {
            override fun update(): Flow<UpdateEvent> = flow {
                emit(UpdateEvent.Started(2))
                emit(UpdateEvent.ListProgress(url, ListUpdateState.Updated, rules = 10, error = null))
                gate.await()
                emit(UpdateEvent.Finished(updated = 2, unchanged = 0, failed = 0))
            }
        }
        val lists = AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository(), appScope = backgroundScope)
        var failures = 0
        var successes = 0
        val handle = lists.startUpdate(onSucceeded = { successes++ }, onFailed = { failures++ })
        testScheduler.runCurrent()

        val mid = lists.updateStatus.value
        assertEquals(handle.generation, mid.generation)
        assertTrue(mid.running)
        assertEquals(2, mid.total)
        assertEquals(0.5f, mid.progress)
        assertEquals(ListUpdateState.Updated, mid.lists[url])

        gate.complete(Unit)
        testScheduler.runCurrent()
        val done = lists.updateStatus.value
        assertFalse(done.running)
        assertFalse(lists.updating.value)
        val expected = ListUpdateOutcome.Finished(UpdateEvent.Finished(updated = 2, unchanged = 0, failed = 0))
        assertEquals(expected, done.outcome)
        assertEquals(expected, handle.outcome.await())
        assertEquals(1, successes)
        assertEquals(0, failures)
    }

    @Test
    fun givenStartUpdateFails_whenFinished_thenRunsFailureCallbackAndClearsRunningState() = runTest {
        val abd = object : AbdClient by unexpected() {
            override fun update(): Flow<UpdateEvent> = flow {
                emit(UpdateEvent.Started(1))
                emit(UpdateEvent.Finished(updated = 0, unchanged = 0, failed = 1))
            }
        }
        val lists = AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository(), appScope = backgroundScope)
        var failures = 0
        var successes = 0
        lists.startUpdate(onSucceeded = { successes++ }, onFailed = { failures++ })
        testScheduler.runCurrent()

        assertFalse(lists.updating.value)
        assertFalse(lists.updateStatus.value.running)
        assertEquals(0, successes)
        assertEquals(1, failures)
    }

    @Test
    fun givenStartUpdateRunning_whenHandleCancelled_thenCancelsWithoutFailureCallback() = runTest {
        var cancelled = false
        val abd = object : AbdClient by unexpected() {
            override fun update(): Flow<UpdateEvent> = flow {
                emit(UpdateEvent.Started(1))
                try {
                    awaitCancellation()
                } finally {
                    cancelled = true
                }
            }
        }
        val lists = AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository(), appScope = backgroundScope)
        var failures = 0
        val handle = lists.startUpdate(onFailed = { failures++ })
        testScheduler.runCurrent()
        assertTrue(lists.updating.value)

        handle.cancel()
        testScheduler.runCurrent()

        assertTrue(cancelled)
        assertFalse(lists.updating.value)
        assertFalse(lists.updateStatus.value.running)
        assertEquals(ListUpdateOutcome.Failed, handle.outcome.await())
        assertEquals(0, failures)
    }

    @Test
    fun givenStartUpdateCancelledBeforeBodyRuns_whenCancelled_thenClearsReservationImmediately() = runTest {
        val lists = AbdListsRepository(unexpected<AbdClient>(), unexpected<AbdClient>(), DataChanges(), TestUserDataRepository(), appScope = backgroundScope)
        val handle = lists.startUpdate()
        assertTrue(lists.updating.value)

        handle.cancel()

        assertFalse(lists.updating.value)
        assertFalse(lists.updateStatus.value.running)
        assertEquals(ListUpdateOutcome.Failed, handle.outcome.await())
    }

    @Test
    fun givenAnOlderUpdateIsRunning_whenStartUpdateCalled_thenQueuesAFreshRefreshBehindIt() = runTest {
        val firstGate = CompletableDeferred<Unit>()
        var runs = 0
        val abd = object : AbdClient by unexpected() {
            override fun update(): Flow<UpdateEvent> = flow {
                val run = ++runs
                emit(UpdateEvent.Started(1))
                if (run == 1) firstGate.await()
                emit(UpdateEvent.Finished(updated = run, unchanged = 0, failed = 0))
            }
        }
        val lists = AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository(), appScope = backgroundScope)
        val first = launch { lists.update().toList() }
        testScheduler.runCurrent()
        assertEquals(1, runs)

        val second = lists.startUpdate()
        testScheduler.runCurrent()
        assertEquals(1, runs)

        firstGate.complete(Unit)
        testScheduler.runCurrent()
        first.join()
        assertEquals(2, runs)
        assertEquals(ListUpdateOutcome.Finished(UpdateEvent.Finished(updated = 2, unchanged = 0, failed = 0)), second.outcome.await())
        assertFalse(lists.updating.value)
    }

    @Test
    fun givenStreamThrowsAfterFinishedEvent_whenUpdating_thenReportsFailedOutcome() = runTest {
        val abd = object : AbdClient by unexpected() {
            override fun update(): Flow<UpdateEvent> = flow {
                emit(UpdateEvent.Started(1))
                emit(UpdateEvent.Finished(updated = 1, unchanged = 0, failed = 0))
                throw AbdException.BadOutput("truncated stream")
            }
        }
        val lists = AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository(), appScope = backgroundScope)
        var successes = 0
        var failures = 0
        val handle = lists.startUpdate(onSucceeded = { successes++ }, onFailed = { failures++ })
        testScheduler.runCurrent()

        assertEquals(ListUpdateOutcome.Failed, handle.outcome.await())
        assertEquals(ListUpdateOutcome.Failed, lists.updateStatus.value.outcome)
        assertEquals(0, successes)
        assertEquals(1, failures)
    }

    @Test
    fun givenDisabledSubscription_whenReplacingUrl_thenDelegatesAtomicallyAndReturnsEffectiveUrl() = runTest {
        var call: Triple<String, String, Boolean>? = null
        val abd = object : AbdClient by unexpected() {
            override suspend fun replaceList(oldUrl: String, newUrl: String, enabled: Boolean): String {
                call = Triple(oldUrl, newUrl, enabled)
                return "https://canonical.example/list.txt"
            }
        }
        val lists = AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository(), appScope = backgroundScope)

        val effective = lists.replace("https://old.example/list.txt", "https://new.example/list.txt", enabled = false)

        assertEquals("https://canonical.example/list.txt", effective)
        assertEquals(Triple("https://old.example/list.txt", "https://new.example/list.txt", false), call)
    }

    @Test
    fun givenDuplicateReplacementRejectedByEngine_whenReplacingUrl_thenThrowsListAlreadySubscribed() = runTest {
        val abd = object : AbdClient by unexpected() {
            override suspend fun replaceList(oldUrl: String, newUrl: String, enabled: Boolean): String = throw AbdException.SubscriptionAlreadyExists()
        }
        val lists = AbdListsRepository(abd, unexpected<AbdClient>(), DataChanges(), TestUserDataRepository(), appScope = backgroundScope)

        assertFailsWith<ListAlreadySubscribedException> {
            lists.replace("https://old.example/list.txt", "https://dup.example/list.txt", enabled = true)
        }
    }

    @Test
    fun givenMultilineReplacementUrl_whenReplacingDisabledSubscription_thenRejectsWithoutWriting() = runTest {
        val lists = AbdListsRepository(unexpected<AbdClient>(), unexpected<AbdClient>(), DataChanges(), TestUserDataRepository(), appScope = backgroundScope)

        assertFailsWith<AbdException.CommandRejected> {
            lists.replace("https://old.example/list.txt", "https://a.example/1.txt\nhttps://b.example/2.txt", enabled = false)
        }
    }
}
