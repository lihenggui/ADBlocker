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
import li.mercury.adblocker.core.model.PassReason
import li.mercury.adblocker.core.model.RequestEvent
import li.mercury.adblocker.core.model.Verdict
import li.mercury.adblocker.core.testing.unexpected
import java.time.Instant
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
class GuidedRuleTest {
    private val request = RequestEvent(
        1, Instant.EPOCH, "com.Reader", Verdict.Blocked, "ads.example",
        "https://ads.example/feed?type=ad&token=private&deviceId=dd&user_id=123&zone=uk&n=10&test=ok#fragment",
        null, "image", null, profileSerial = 37, method = "POST",
    )

    private fun draft(event: RequestEvent = request) = assertNotNull(GuidedRule.from(event))

    @Test
    fun givenARecording_whenEditing_thenTheDraftContainsNoQueryUntilExplicitlySelected() {
        val draft = draft()
        assertTrue(draft.allow)
        assertTrue(draft.usePath)
        assertEquals(listOf("type=ad", "zone=uk", "n=10", "test=ok"), draft.target?.pairs)
        assertTrue(draft.target?.omitted == true)
        val exact = assertNotNull(draft.line())
        assertEquals("""@@/^https:\/\/ads\.example\/feed(?:\?|$)/${'$'}match-case,to=ads.example,app=com.reader""", exact)
        assertNull(draft.copy(pairs = setOf("token=private")).line())
        assertEquals("@@||ads.example^", draft.copy(audience = RuleAudience.All, usePath = false).line())
        assertEquals("||ads.example^\$app=com.reader", draft.copy(allow = false, usePath = false).line())
    }

    @Test
    fun givenUnsafeOrTruncatedInput_whenOpening_thenOnlyAValidDomainIsAvailable() {
        for (url in listOf(
            "https://ads.example/account/123",
            "https://ads.example/a%40b.com",
            "https://ads.example/r/123456",
            "https://user:secret@ads.example/path",
            "https://ads.example2/foo",
            "https:///feed",
            "https://ads.example:+33/feed",
            "https://ads.example/api/secret=abc",
            "https://ads.example/x\nbad",
        )) {
            assertNull(draft(request.copy(url = url)).target)
        }
        assertNull(draft(request.copy(incomplete = true)).target)
        assertNull(GuidedRule.from(request.copy(host = "127.0.0.1:443")))
        assertNull(GuidedRule.from(request.copy(verdict = Verdict.Passed)))
        val group = draft(request.copy(packageName = "@org.shared"))
        assertNull(group.app)
        assertNull(group.line())
        assertNotNull(group.copy(audience = RuleAudience.All).line())
    }

    @Test
    fun givenAnUnreadConnection_whenEditing_thenTheDraftBlocksItsDomain() {
        // Path rules cannot match an encrypted connection.
        for (url in listOf(null, request.url)) {
            val draft = draft(request.copy(verdict = Verdict.Passed, reason = PassReason.Pinned, url = url))
            assertNull(draft.target)
            assertEquals("||ads.example^\$app=com.reader", draft.line())
        }
    }

    @Test
    fun givenThreeParameters_whenMatching_thenOrderIsIrrelevantButEveryValueAndTheWholePathMatter() {
        val draft = draft().copy(pairs = setOf("zone=uk", "type=ad", "n=10"))
        val pattern = Regex(assertNotNull(draft.line()).removePrefix("@@/").substringBefore("/\$match-case"))
        fun matches(path: String) = pattern.containsMatchIn("https://ads.example/$path")
        assertTrue(matches("feed?x=1&type=ad&n=10&z=b&zone=uk"))
        assertTrue(matches("feed?zone=uk&x=1&n=10&type=ad&ignored=1"))
        assertTrue(matches("feed?n=10&zone=uk&type=ad"))
        assertFalse(matches("feed/sub?type=ad&n=10&zone=uk"))
        assertFalse(matches("Feed?type=ad&n=10&zone=uk"))
        assertFalse(matches("feed?type=ad&n=100&zone=uk"))
        assertFalse(matches("feed?type=ad&n=10&zone=us"))
        assertFalse(matches("feed?type=ad&n=10&myzone=uk"))
        assertFalse(matches("feed?n=10&zone=uk"))
        assertNull(draft.copy(pairs = draft.pairs + "test=ok").line())
    }

    @Test
    fun givenRuleOperatorsInAPath_whenCompiling_thenTheOperatorsStayLiteral() {
        val line = assertNotNull(draft(request.copy(url = "https://ads.example/a*\$^|.+(x)")).line())
        val pattern = Regex(line.removePrefix("@@/").substringBefore("/\$match-case"))
        assertTrue(pattern.containsMatchIn("https://ads.example/a*\$^|.+(x)?yes=1"))
        assertFalse(pattern.containsMatchIn("https://ads.example/a"))
        assertFalse(pattern.containsMatchIn("https://ads.example/a*\$^|.+(x)/next"))
    }

    @Test
    fun givenASlowTest_whenTheDraftChanges_thenOnlyTheNewTestCanAuthorizeOneSave() = runTest {
        val gate = CompletableDeferred<Boolean>()
        val saved = mutableListOf<String>()
        val done = mutableListOf<String>()
        val repo = object : RulesRepository by unexpected() {
            override suspend fun previewRule(rule: String, event: RequestEvent): Boolean = gate.await()
            override suspend fun addRule(rule: String) = saved.add(rule)
        }
        val editor = RuleComposer(this, repo, request) { done.add(it) }
        editor.dispatch(DraftAction.Open)
        editor.dispatch(DraftAction.Test)
        runCurrent()
        editor.dispatch(DraftAction.Parameter("type=ad"))
        gate.complete(true)
        runCurrent()
        editor.dispatch(DraftAction.Save)
        runCurrent()
        assertTrue(saved.isEmpty())
        assertEquals(RuleTest.Ready, editor.draft.value?.test)
        editor.dispatch(DraftAction.Test)
        runCurrent()
        assertTrue(editor.draft.value?.canSave == true)
        editor.dispatch(DraftAction.Save)
        editor.dispatch(DraftAction.Save)
        editor.dispatch(DraftAction.Close)
        runCurrent()
        assertEquals(saved, done)
        assertTrue("type=ad" in saved.single())
        assertFalse("private" in saved.single())
        assertNull(editor.draft.value)
    }

    @Test
    fun givenARejectedTestOrDuplicate_whenSaving_thenNoNewRuleIsReported() = runTest {
        var accept = false
        var writes = 0
        val repo = object : RulesRepository by unexpected() {
            override suspend fun previewRule(rule: String, event: RequestEvent): Boolean {
                assertNull(event.url)
                return accept
            }
            override suspend fun addRule(rule: String): Boolean {
                writes++
                return false
            }
        }
        val editor = RuleComposer(this, repo, request) { error("No undo for a duplicate") }
        editor.dispatch(DraftAction.Open)
        editor.dispatch(DraftAction.Path(false))
        editor.dispatch(DraftAction.Test)
        runCurrent()
        editor.dispatch(DraftAction.Save)
        assertEquals(RuleTest.Miss, editor.draft.value?.test)
        assertEquals(0, writes)
        accept = true
        editor.dispatch(DraftAction.Test)
        runCurrent()
        editor.dispatch(DraftAction.Save)
        runCurrent()
        assertEquals(1, writes)
        assertEquals(RuleTest.Exists, editor.draft.value?.test)
    }
}
