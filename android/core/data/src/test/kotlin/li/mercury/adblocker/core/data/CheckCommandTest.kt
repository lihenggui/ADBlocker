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

package li.mercury.adblocker.core.data

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.test.runTest
import li.mercury.adblocker.core.data.transport.AbdTransport
import li.mercury.adblocker.core.data.transport.TransportSource
import li.mercury.adblocker.core.model.RequestEvent
import li.mercury.adblocker.core.model.TemporaryChange
import li.mercury.adblocker.core.model.Verdict
import java.time.Instant
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class CheckCommandTest {
    private val commands = mutableListOf<List<String>>()
    private val inputs = mutableListOf<String?>()
    private var legacyDaemon = false
    private val client = DefaultAbdClient(
        object : TransportSource {
            override suspend fun current() = object : AbdTransport {
                override suspend fun run(args: List<String>, label: String, input: String?): String {
                    commands += args
                    inputs += input
                    if (args.first() == "temporary") return """{"entries":[],"issue":null}"""
                    if (args.getOrNull(1) == "preview") return """{"matched":true}"""
                    if (args.first() == "rules") {
                        if (legacyDaemon && args.last() == "--json") throw AbdException.ModuleOutdated()
                        return if (args.last() == "--json") """{"changed":true}""" else ""
                    }
                    return """{"blocked":false,"rule":null,"source":null}"""
                }

                override fun stream(args: List<String>, label: String, endsWithInput: Boolean): Flow<String> = error("not streamed")
            }
        },
        Dispatchers.Unconfined,
    )

    @Test
    fun givenATemporaryException_whenRevoking_thenOnlyStdinContainsTheId() = runTest {
        val id = "1234567890abcdef1234567890abcdef"
        client.temporary(TemporaryChange.Revoke(id))
        assertEquals(listOf("temporary", "--json"), commands.single())
        assertTrue(id in checkNotNull(inputs.single()))
    }

    @Test
    fun givenARecording_whenPreviewing_thenTheRequestAndRuleStayOutOfTheCommandArguments() = runTest {
        val event = RequestEvent(1, Instant.EPOCH, "com.reader", Verdict.Allowed, "ads.example", "https://ads.example/", null, "image", null, profileSerial = 37, method = "POST")
        assertTrue(client.previewRule("||ads.example^", event))
        assertEquals(listOf("rules", "preview", "--json"), commands.single())
        val input = checkNotNull(inputs.single())
        assertTrue("||ads.example^" in input && "37:com.reader" in input && "POST" in input)
    }

    @Test
    fun givenAnApp_whenARequestIsChecked_thenTheAppFollowsTheJsonFlag() = runTest {
        client.check("https://ads.example/a", "https://news.example/", "script", app = "12:com.example.news")

        assertEquals(listOf("check", "--json", "--app", "12:com.example.news", "https://ads.example/a", "https://news.example/", "script"), commands.single())
    }

    @Test
    fun givenAPost_whenCheckingCurrentRules_thenTheVerbIsPreserved() = runTest {
        client.check("https://ads.example/", null, null, app = "com.example.app", method = "POST")
        assertEquals(listOf("check", "--json", "--app", "com.example.app", "--method", "POST", "https://ads.example/"), commands.single())
    }

    @Test
    fun givenNoApp_whenARequestIsChecked_thenNoAppIsNamed() = runTest {
        client.check("https://ads.example/a", page = null, kind = "image")

        assertEquals(listOf("check", "--json", "https://ads.example/a", "", "image"), commands.single())
    }

    @Test
    fun givenADomainOnlyEvent_whenChecked_thenTheHostUsesItsOwnCheckMode() = runTest {
        client.checkHost("ads.example", "12:com.example.news")

        assertEquals(listOf("check", "--json", "--app", "12:com.example.news", "--host", "ads.example"), commands.single())
    }

    @Test
    fun givenAnExactRule_whenRemovedAndRestored_thenBothCommandsSendItThroughStandardInput() = runTest {
        val rule = "@@||ads.example^\$app=com.Example.News\n"

        assertTrue(client.removeUserRules(rule))
        assertTrue(client.appendUniqueUserRule(rule))

        assertEquals(listOf(listOf("rules", "remove", "--json"), listOf("rules", "append", "--unique", "--json")), commands)
        assertEquals(listOf<String?>(rule, rule), inputs)
    }

    @Test
    fun givenAnOlderDaemon_whenAppendingAUniqueRule_thenThePlainAppendStillWorksWithoutAnUndoReceipt() = runTest {
        legacyDaemon = true

        assertFalse(client.appendUniqueUserRule("||ads.example^\n"))

        assertEquals(listOf(listOf("rules", "append", "--unique", "--json"), listOf("rules", "append", "--unique")), commands)
    }
}
