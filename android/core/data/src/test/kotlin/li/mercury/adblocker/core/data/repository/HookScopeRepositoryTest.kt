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

import android.content.pm.ApplicationInfo
import android.content.pm.PackageInfo
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.apps.AppProcesses
import li.mercury.adblocker.core.data.hook.HookFramework
import li.mercury.adblocker.core.data.hook.HookFrameworkSource
import li.mercury.adblocker.core.data.root.CommandResult
import li.mercury.adblocker.core.data.root.RootShell
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.HookScope
import li.mercury.adblocker.core.model.UserData
import li.mercury.adblocker.core.testing.TestUserDataRepository
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.time.Clock
import java.time.Instant
import java.time.ZoneOffset
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.minutes
import kotlin.time.toJavaDuration

@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE)
@OptIn(ExperimentalCoroutinesApi::class)
class HookScopeRepositoryTest {
    private val news = "com.example.news"
    private val bank = "com.example.bank"
    private val shop = "com.example.shop"
    private var now = Instant.parse("2026-12-26T12:00:00Z")
    private val userData = TestUserDataRepository(UserData(filterMethod = FilterMethod.Root))
    private val framework = FakeFramework()
    private val source = object : HookFrameworkSource {
        override val framework = MutableStateFlow<HookFramework?>(this@HookScopeRepositoryTest.framework)
    }
    private val commands = mutableListOf<String>()
    private var processes = CommandResult(true, 0, "", "")

    private class FakeFramework : HookFramework {
        var packages = emptySet<String>()
        var hooked: Set<Int>? = emptySet()
        var failure: RuntimeException? = null
        var requested = emptySet<String>()
        var onAnswer: ((Set<String>) -> Unit)? = null

        override val name = "Vector"

        override fun scope(): Set<String> {
            failure?.let { throw it }
            return packages
        }

        override fun requestScope(packages: Set<String>, onAnswer: (Set<String>) -> Unit) {
            requested = packages
            this.onAnswer = onAnswer
        }

        override fun removeScope(packageName: String) {
            packages = packages - packageName
        }

        override fun hookedProcesses(): Set<Int>? = hooked
    }

    private fun TestScope.repository(userId: Int = 0): HookScopeRepository {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val shell = object : RootShell(dispatcher) {
            override suspend fun run(command: String, label: String, timeoutSeconds: Int): CommandResult {
                commands += command
                return processes
            }
        }
        val application = RuntimeEnvironment.getApplication()
        return DefaultHookScopeRepository(source, AppProcesses(application, shell, { Clock.fixed(now, ZoneOffset.UTC) }), userData, userId, dispatcher)
    }

    private fun install(name: String, uid: Int) = shadowOf(RuntimeEnvironment.getApplication().packageManager).installPackage(
        PackageInfo().apply {
            packageName = name
            applicationInfo = ApplicationInfo().apply {
                packageName = name
                this.uid = uid
            }
        },
    )

    private fun running(vararg lines: String) {
        processes = CommandResult(true, 0, (listOf("  UID   PID     ELAPSED") + lines).joinToString("\n"), "")
    }

    @Test
    fun givenAConnectedFramework_whenTheScopeIsRead_thenItsNameAndAppsAreGiven() = runTest {
        framework.packages = setOf(news)

        assertEquals(HookScope("Vector", setOf(news)), repository().scope())
    }

    @Test
    fun givenVpnMode_whenTheScopeIsRead_thenThereIsNone() = runTest {
        userData.userData.value = UserData(filterMethod = FilterMethod.Vpn)

        assertNull(repository().scope())
    }

    @Test
    fun givenASecondaryUser_whenTheScopeIsRead_thenThereIsNone() = runTest {
        assertNull(repository(userId = 10).scope())
    }

    @Test
    fun givenAFrameworkThatIsGone_whenTheScopeIsRead_thenThereIsNone() = runTest {
        framework.failure = IllegalStateException("dead")
        assertNull(repository().scope())

        source.framework.value = null
        assertNull(repository().scope())
    }

    @Test
    fun givenEveryProcessHooked_whenLoadedSinceIsRead_thenItIsTheStartOfTheNewest() = runTest {
        install(news, uid = 10_123)
        framework.hooked = setOf(41, 42)
        running("10123    41       02:05", "10123    42 1-00:00:10", "10999    43       00:01")

        assertEquals(mapOf(news to now.minusSeconds(125)), repository().loadedSince(setOf(news, "com.example.missing")))
    }

    @Test
    fun givenAClockWithinASecond_whenLoadedSinceIsRead_thenItIsInWholeSeconds() = runTest {
        install(news, uid = 10_123)
        framework.hooked = setOf(41)
        running("10123    41       00:05")
        val second = now
        now += 600.milliseconds.toJavaDuration()

        assertEquals(mapOf(news to second.minusSeconds(5)), repository().loadedSince(setOf(news)))
    }

    @Test
    fun givenAProcessFromBeforeTheModule_whenLoadedSinceIsRead_thenTheAppIsLeftOut() = runTest {
        install(news, uid = 10_123)
        framework.hooked = setOf(41)
        running("10123    41       02:05", "10123    42    01:00:00")

        assertEquals(emptyMap(), repository().loadedSince(setOf(news)))
    }

    @Test
    fun givenAFrameworkThatCannotTell_whenLoadedSinceIsRead_thenNoCommandIsRun() = runTest {
        framework.hooked = null

        assertEquals(emptyMap(), repository().loadedSince(setOf(news)))
        assertEquals(emptyList(), commands)
    }

    @Test
    fun givenARequest_whenAllowed_thenTheChangeIsTold() = runTest {
        val repository = repository()
        var changes = 0
        backgroundScope.launch { repository.changes.collect { changes++ } }
        val approved = async { repository.request(setOf(news)) }
        runCurrent()
        assertEquals(0, changes)

        framework.onAnswer!!(setOf(news))
        framework.onAnswer!!(emptySet())
        runCurrent()

        assertEquals(setOf(news), approved.await())
        assertEquals(1, changes)
    }

    @Test
    fun givenARequestForSeveralApps_whenAllowedInOneAnswer_thenOnlyThoseAskedForAreGiven() = runTest {
        val approved = async { repository().request(setOf(news, bank)) }
        runCurrent()
        assertEquals(setOf(news, bank), framework.requested)

        framework.onAnswer!!(setOf(news, bank, "com.example.other"))
        runCurrent()

        assertTrue(approved.isCompleted)
        assertEquals(setOf(news, bank), approved.await())
    }

    @Test
    fun givenAFrameworkThatAsksForEachApp_whenTheyAreAllowedOneByOne_thenAllAreGiven() = runTest {
        val approved = async { repository().request(setOf(news, bank)) }
        runCurrent()

        framework.onAnswer!!(setOf(news))
        runCurrent()
        assertTrue(approved.isActive)
        framework.onAnswer!!(setOf(bank))

        assertEquals(setOf(news, bank), approved.await())
    }

    @Test
    fun givenAFrameworkThatAsksForEachApp_whenOneIsRefused_thenTheOthersAreStillWaitedFor() = runTest {
        val approved = async { repository().request(setOf(news, bank, shop)) }
        runCurrent()

        framework.onAnswer!!(setOf(news))
        framework.onAnswer!!(emptySet())
        runCurrent()
        assertTrue(approved.isActive)
        framework.onAnswer!!(setOf(shop))

        assertEquals(setOf(news, shop), approved.await())
    }

    @Test
    fun givenARequestForSeveralApps_whenTheFirstAnswerIsARefusal_thenItEnds() = runTest {
        val approved = async { repository().request(setOf(news, bank)) }
        runCurrent()

        framework.onAnswer!!(emptySet())
        runCurrent()

        assertTrue(approved.isCompleted)
        assertEquals(emptySet(), approved.await())
    }

    @Test
    fun givenSomeAppsAllowed_whenNoAnswerComesForTwoMinutes_thenTheyAreGiven() = runTest {
        val approved = async { repository().request(setOf(news, bank)) }
        advanceTimeBy(1.minutes)
        framework.onAnswer!!(setOf(news))
        runCurrent()
        advanceTimeBy(2.minutes)
        assertTrue(approved.isActive)
        runCurrent()

        assertTrue(approved.isCompleted)
        assertEquals(setOf(news), approved.await())
    }

    @Test
    fun givenARequest_whenNobodyAnswers_thenItEndsAfterTwoMinutes() = runTest {
        val approved = async { repository().request(setOf(news)) }
        advanceTimeBy(2.minutes)
        assertTrue(approved.isActive)
        runCurrent()

        assertTrue(approved.isCompleted)
        assertEquals(emptySet(), approved.await())
    }

    @Test
    fun givenARequestNobodyWaitsFor_whenAllowed_thenTheChangeIsStillTold() = runTest {
        val repository = repository()
        var changes = 0
        backgroundScope.launch { repository.changes.collect { changes++ } }
        val dismissed = launch { repository.request(setOf(news)) }
        runCurrent()
        dismissed.cancelAndJoin()

        framework.onAnswer!!(setOf(news))
        runCurrent()

        assertEquals(1, changes)
    }

    @Test
    fun givenARequest_whenTheFrameworkLeaves_thenItFailsAtOnce() = runTest {
        val approved = async { runCatching { repository().request(setOf(news)) } }
        runCurrent()

        source.framework.value = null
        runCurrent()

        assertTrue(approved.isCompleted)
        assertIs<AbdException.CommandFailed>(approved.await().exceptionOrNull())
    }

    @Test
    fun givenNoFramework_whenChanged_thenItFails() = runTest {
        source.framework.value = null

        assertFailsWith<AbdException.CommandFailed> { repository().request(setOf(news)) }
        assertFailsWith<AbdException.CommandFailed> { repository().remove(news) }
    }

    @Test
    fun givenAnEnabledApp_whenRemoved_thenTheChangeIsTold() = runTest {
        framework.packages = setOf(news)
        val repository = repository()
        var changes = 0
        backgroundScope.launch { repository.changes.collect { changes++ } }
        runCurrent()

        repository.remove(news)
        runCurrent()

        assertEquals(HookScope("Vector", emptySet()), repository.scope())
        assertEquals(1, changes)
    }

    @Test
    fun givenAnApp_whenItsProcessesAreRead_thenItRunsOnlyWithOneOfItsOwn() = runTest {
        install(news, uid = 10_123)
        val repository = repository()
        running("10999    43       00:01")
        assertEquals(emptySet(), repository.running(setOf(news)))

        running("10123    41       00:01")
        assertEquals(setOf(news, "com.example.hidden"), repository.running(setOf(news, "com.example.hidden")))
    }

    @Test
    fun givenAnApp_whenForceStopped_thenOnlyThatPersonalAppIsNamed() = runTest {
        repository().forceStop(news)
        assertEquals(listOf("am force-stop --user 0 'com.example.news'"), commands)

        processes = CommandResult(false, 1, "", "")
        assertFailsWith<AbdException.CommandFailed> { repository().forceStop(news) }
    }
}
