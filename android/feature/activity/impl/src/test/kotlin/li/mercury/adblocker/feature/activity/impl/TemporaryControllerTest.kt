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

package li.mercury.adblocker.feature.activity.impl

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import li.mercury.adblocker.core.data.repository.RulesRepository
import li.mercury.adblocker.core.model.RequestEvent
import li.mercury.adblocker.core.model.TemporaryChange
import li.mercury.adblocker.core.model.TemporaryEntry
import li.mercury.adblocker.core.model.TemporaryIssue
import li.mercury.adblocker.core.model.TemporaryMode
import li.mercury.adblocker.core.model.TemporaryState
import li.mercury.adblocker.core.model.Verdict
import li.mercury.adblocker.core.testing.unexpected
import java.time.Instant
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
class TemporaryControllerTest {
    private val event = RequestEvent(1, Instant.EPOCH, "com.reader", Verdict.Blocked, "site.test", "https://site.test/feed?token=private", null, null, null, 37)
    private val draft = checkNotNull(TemporaryDraft.from(event, null))
    private val entry = TemporaryEntry("id", event.identity, event.host, draft.mode, draft.path, 60_010)
    private fun repo(action: suspend (TemporaryChange) -> TemporaryState) = object : RulesRepository by unexpected() {
        override suspend fun temporary(change: TemporaryChange) = action(change)
    }

    @Test
    fun givenARecordedPath_whenProposingAnException_thenOnlyTheExactAppAndPathAreSelected() {
        assertEquals(TemporaryChange.Grant(event.identity, "site.test", TemporaryMode.AllowPath, "https://site.test/feed", 5), draft.grant())
        assertNull(draft.copy(mode = TemporaryMode.AllowHost).grant().address)
        assertNull(TemporaryDraft.from(event.copy(incomplete = true), null)?.path)
        assertNull(TemporaryDraft.from(event.copy(host = ""), null))
        assertNull(TemporaryDraft.from(event.copy(url = "https://site.test/login/user"), null)?.path)
        val shared = checkNotNull(TemporaryDraft.from(event.copy(packageName = "@group"), null))
        assertEquals("37:@group", shared.grant().app.key)
    }

    @Test
    fun givenAPendingGrant_whenTappedTwice_thenOnlyTheEngineAcknowledgementChangesTheList() = runTest {
        val gate = CompletableDeferred<TemporaryState>()
        val sent = mutableListOf<TemporaryChange>()
        val controller = TemporaryController(
            repo {
                sent += it
                gate.await()
            },
            this,
        ) { testScheduler.currentTime }
        controller.act(TemporaryAction.Edit(draft))
        repeat(2) { controller.act(TemporaryAction.Apply) }
        runCurrent()
        assertEquals(1, sent.size)
        assertTrue(checkNotNull(controller.panel.value).busy)
        gate.complete(TemporaryState(listOf(entry), null))
        runCurrent()
        assertEquals(TemporaryPanel(entries = listOf(entry)), controller.panel.value)
        controller.act(TemporaryAction.Revoke("stale"))
        controller.act(TemporaryAction.Revoke("id"))
        runCurrent()
        assertEquals(2, sent.size)
        assertEquals(TemporaryChange.Revoke("id"), sent.last())
    }

    @Test
    fun givenAConflict_whenOpeningTheManagerFails_thenNoSuccessOrEmptyStateIsReported() = runTest {
        val controller = TemporaryController(
            repo {
                if (it == TemporaryChange.List) error("offline")
                TemporaryState(listOf(entry), TemporaryIssue.Conflict)
            },
            this,
        ) { testScheduler.currentTime }
        controller.act(TemporaryAction.Edit(draft))
        controller.act(TemporaryAction.Apply)
        runCurrent()
        assertEquals(TemporaryIssue.Conflict, controller.panel.value?.issue)
        assertEquals(draft, controller.panel.value?.draft)
        controller.act(TemporaryAction.Manage)
        runCurrent()
        assertTrue(checkNotNull(controller.panel.value).unavailable)
    }

    @Test
    fun givenATimer_whenTheDeadlinePasses_thenTheListIsReadAgainOnlyAtExpiry() = runTest {
        var reads = 0
        val controller = TemporaryController(
            repo {
                TemporaryState(if (reads++ == 0) listOf(entry) else emptyList(), null)
            },
            this,
        ) { testScheduler.currentTime }
        controller.act(TemporaryAction.Manage)
        runCurrent()
        controller.countdown(checkNotNull(controller.panel.value))
        assertEquals(1, reads)
        assertEquals(60_000L, controller.panel.value?.entries?.single()?.remainingMs)
        controller.countdown(checkNotNull(controller.panel.value))
        runCurrent()
        assertEquals(2, reads)
        assertFalse(checkNotNull(controller.panel.value).busy)
        assertTrue(checkNotNull(controller.panel.value).entries.isEmpty())
        controller.act(TemporaryAction.Close)
        assertNull(controller.panel.value)
    }
}
