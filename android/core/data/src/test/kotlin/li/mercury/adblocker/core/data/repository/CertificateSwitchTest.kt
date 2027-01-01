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
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import kotlinx.coroutines.yield
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.model.CertificateOption
import li.mercury.adblocker.core.model.CertificateRequest
import li.mercury.adblocker.core.model.HookEffect
import li.mercury.adblocker.core.model.HookScope
import li.mercury.adblocker.core.model.PinnedHost
import li.mercury.adblocker.core.testing.TestHookScopeRepository
import li.mercury.adblocker.core.testing.unexpected
import java.time.Instant
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
class CertificateSwitchTest {
    private val news = "com.example.news"
    private val bank = "com.example.bank"
    private val hook = TestHookScopeRepository()

    /** The apps whose refusals were forgotten, each with the apps that had been stopped by then. */
    private val forgotten = mutableListOf<Pair<String, List<String>>>()
    private var forgetting: () -> Unit = {}
    private val apps = object : AppsRepository by unexpected() {
        override suspend fun forgetPinned(packages: Set<String>) {
            forgetting()
            packages.forEach { forgotten += it to hook.forceStopped.toList() }
        }
    }
    private val certificate = CertificateSwitch(hook, apps)

    private fun refused(packageName: String, since: Long, profileSerial: Long? = null) = PinnedHost(packageName, "api.example", Instant.ofEpochSecond(since), profileSerial)

    @Test
    fun givenARunningApp_whenTheUserAllowsIt_thenItTakesEffectAfterARestart() = runTest {
        hook.connect()
        hook.running = setOf(news)
        val effect = async { certificate.accept(setOf(news)) }
        runCurrent()
        assertEquals(CertificateRequest(setOf(news), "Vector"), certificate.request.first())

        hook.answer(approved = true)

        assertEquals(HookEffect.AfterRestart(setOf(news)), effect.await())
        assertNull(certificate.request.first())
        assertTrue(certificate.options(setOf(news), emptyList()).getValue(news).accepts)
    }

    @Test
    fun givenAnAppThatIsNotRunning_whenTheUserAllowsIt_thenItTakesEffectAtTheNextStart() = runTest {
        hook.connect()
        val effect = async { certificate.accept(setOf(news)) }
        runCurrent()
        hook.answer(approved = true)

        assertEquals(HookEffect.NextStart(setOf(news)), effect.await())
    }

    @Test
    fun givenAnAppThatIsNotRunning_whenTheUserAllowsIt_thenItsRefusalsAreForgotten() = runTest {
        hook.connect()
        val effect = async { certificate.accept(setOf(news)) }
        runCurrent()
        assertEquals(emptyList(), forgotten)
        hook.answer(approved = true)
        effect.await()

        assertEquals(listOf(news to emptyList()), forgotten)
    }

    @Test
    fun givenARunningApp_whenTheUserAllowsIt_thenItsRefusalsAreForgottenOnlyOnceItIsStopped() = runTest {
        hook.connect()
        hook.running = setOf(news)
        val effect = async { certificate.accept(setOf(news)) }
        runCurrent()
        hook.answer(approved = true)
        effect.await()
        assertEquals(emptyList(), forgotten)

        certificate.forceStop(setOf(news))

        assertEquals(listOf(news to listOf(news)), forgotten)
    }

    @Test
    fun givenAnAppSwitchedOff_whenItIsStopped_thenItsRefusalsAreKept() = runTest {
        hook.connect(news)
        certificate.remove(news)

        certificate.forceStop(setOf(news))

        assertEquals(listOf(news), hook.forceStopped)
        assertEquals(emptyList(), forgotten)
    }

    @Test
    fun givenAnAppThatCannotBeStopped_whenTried_thenItFailsAndItsRefusalsAreKept() = runTest {
        hook.connect(news)
        val stuck = object : HookScopeRepository by hook {
            override suspend fun forceStop(packageName: String) = throw AbdException.CommandFailed("am force-stop: exit 1")
        }

        assertFailsWith<AbdException.CommandFailed> { CertificateSwitch(stuck, apps).forceStop(setOf(news)) }

        assertEquals(emptyList(), forgotten)
    }

    @Test
    fun givenRefusalsThatCannotBeForgotten_whenChanged_thenTheChangeStands() = runTest {
        hook.connect()
        var attempts = 0
        forgetting = {
            attempts++
            throw AbdException.CommandFailed("pinned forget: exit 1")
        }
        val effect = async { certificate.accept(setOf(news)) }
        runCurrent()
        hook.answer(approved = true)
        assertEquals(HookEffect.NextStart(setOf(news)), effect.await())
        assertEquals(1, attempts)

        certificate.forceStop(setOf(news))

        assertEquals(2, attempts)
        assertEquals(listOf(news), hook.forceStopped)
    }

    @Test
    fun givenSeveralApps_whenTheUserAllowsThem_thenOnlyTheRunningOnesHaveToRestart() = runTest {
        hook.connect()
        hook.running = setOf(bank)
        val effect = async { certificate.accept(setOf(news, bank)) }
        runCurrent()
        assertEquals(listOf(setOf(news, bank)), hook.requested)
        hook.answer(approved = true)

        assertEquals(HookEffect.AfterRestart(setOf(bank)), effect.await())
        assertEquals(listOf(news to emptyList()), forgotten)
        certificate.forceStop(setOf(bank))
        assertEquals(listOf(news to emptyList(), bank to listOf(bank)), forgotten)
    }

    @Test
    fun givenSeveralApps_whenTheUserAllowsSome_thenTheRestAreNotARefusal() = runTest {
        hook.connect()
        val effect = async { certificate.accept(setOf(news, bank)) }
        runCurrent()
        hook.answer(approved = setOf(news))

        assertEquals(HookEffect.NextStart(setOf(news)), effect.await())
        assertNull(certificate.request.first())
        assertEquals(listOf(news to emptyList()), forgotten)
        assertEquals(listOf(true, false), certificate.options(setOf(news, bank), emptyList()).values.map { it.accepts })
    }

    @Test
    fun givenSeveralAppsRefused_whenTheyAreAllowedOneByOne_thenTheRefusalEndsWithTheLast() = runTest {
        hook.connect()
        val effect = async { certificate.accept(setOf(news, bank)) }
        runCurrent()
        hook.answer(approved = false)
        assertNull(effect.await())
        val refusal = CertificateRequest(setOf(news, bank), "Vector", refused = true)

        hook.connect(news)
        certificate.options(setOf(news, bank), emptyList())
        assertEquals(refusal, certificate.request.first())

        hook.connect(news, bank)
        certificate.options(setOf(news, bank), emptyList())
        assertNull(certificate.request.first())
    }

    @Test
    fun givenSeveralApps_whenOneCannotBeStopped_thenThoseStoppedBeforeItAreForgotten() = runTest {
        hook.connect(news, bank)
        val stuck = object : HookScopeRepository by hook {
            override suspend fun forceStop(packageName: String) {
                if (packageName == bank) throw AbdException.CommandFailed("am force-stop: exit 1")
                hook.forceStop(packageName)
            }
        }

        assertFailsWith<AbdException.CommandFailed> { CertificateSwitch(stuck, apps).forceStop(setOf(news, bank)) }

        assertEquals(listOf(news to listOf(news)), forgotten)
    }

    @Test
    fun givenSeveralApps_whenStoppingThemIsCancelled_thenThoseStoppedAreForgotten() = runTest {
        hook.connect(news, bank)
        val slow = object : HookScopeRepository by hook {
            override suspend fun scope(): HookScope? {
                yield()
                return hook.scope()
            }

            override suspend fun forceStop(packageName: String) {
                if (packageName == bank) awaitCancellation()
                hook.forceStop(packageName)
            }
        }
        val stopping = launch { CertificateSwitch(slow, apps).forceStop(setOf(news, bank)) }
        runCurrent()

        stopping.cancelAndJoin()

        assertEquals(listOf(news to listOf(news)), forgotten)
    }

    @Test
    fun givenProcessesThatCannotBeRead_whenChanged_thenARestartIsSaidToBeNeeded() = runTest {
        hook.connect()
        hook.running = null
        val effect = async { certificate.accept(setOf(news)) }
        runCurrent()
        hook.answer(approved = true)

        assertEquals(HookEffect.AfterRestart(setOf(news)), effect.await())
        assertEquals(emptyList(), forgotten)
        assertEquals(HookEffect.AfterRestart(setOf(news)), certificate.remove(news))
    }

    @Test
    fun givenARequest_whenTheUserDeniesIt_thenTheRefusalStaysUntilDismissed() = runTest {
        hook.connect()
        val effect = async { certificate.accept(setOf(news)) }
        runCurrent()
        hook.answer(approved = false)

        assertNull(effect.await())
        assertEquals(CertificateRequest(setOf(news), "Vector", refused = true), certificate.request.first())

        certificate.dismiss()
        assertNull(certificate.request.first())
    }

    @Test
    fun givenARequest_whenDismissedWhileWaiting_thenItsAnswerCountsAndAnotherCanBeMade() = runTest {
        hook.connect()
        val first = async { certificate.accept(setOf(news)) }
        runCurrent()
        certificate.dismiss()
        assertNull(certificate.request.first())
        hook.answer(approved = true)

        assertEquals(HookEffect.NextStart(setOf(news)), first.await())
        assertEquals(listOf(news to emptyList()), forgotten)
        assertTrue(certificate.options(setOf(news), emptyList()).getValue(news).accepts)

        val second = async { certificate.accept(setOf(bank)) }
        runCurrent()
        hook.answer(approved = true)
        assertEquals(HookEffect.NextStart(setOf(bank)), second.await())
        assertEquals(listOf(setOf(news), setOf(bank)), hook.requested)
    }

    @Test
    fun givenADismissedCallThatHasNotReturned_whenTheAppIsAskedAboutAgain_thenTheNewQuestionStays() = runTest {
        hook.connect()
        val calls = mutableListOf<CompletableDeferred<Set<String>>>()
        val blocking = object : HookScopeRepository by hook {
            // A binder call does not return early.
            override suspend fun request(packages: Set<String>) = withContext(NonCancellable) { CompletableDeferred<Set<String>>().also(calls::add).await() }
        }
        val certificate = CertificateSwitch(blocking, apps)
        val first = async { certificate.accept(setOf(news)) }
        runCurrent()
        certificate.dismiss()
        runCurrent()
        val second = async { certificate.accept(setOf(news)) }
        runCurrent()

        calls[0].complete(emptySet())
        assertNull(first.await())
        assertEquals(CertificateRequest(setOf(news), "Vector"), certificate.request.first())

        calls[1].complete(setOf(news))
        assertEquals(HookEffect.NextStart(setOf(news)), second.await())
    }

    @Test
    fun givenARefusal_whenTheAppIsEnabledAfterAll_thenTheRefusalIsGone() = runTest {
        hook.connect()
        val effect = async { certificate.accept(setOf(news)) }
        runCurrent()
        hook.answer(approved = false)
        assertNull(effect.await())
        certificate.options(setOf(news), emptyList())
        assertEquals(CertificateRequest(setOf(news), "Vector", refused = true), certificate.request.first())

        hook.answer(approved = true)
        certificate.options(setOf(news), emptyList())

        assertNull(certificate.request.first())
    }

    @Test
    fun givenARequest_whenTheAppIsEnabledInTheFramework_thenTheQuestionCloses() = runTest {
        hook.connect()
        val effect = async { certificate.accept(setOf(news)) }
        runCurrent()

        hook.connect(news)
        certificate.options(setOf(news), emptyList())
        assertNull(certificate.request.first())

        hook.answer(approved = true)
        assertEquals(HookEffect.NextStart(setOf(news)), effect.await())
        assertNull(certificate.request.first())
    }

    @Test
    fun givenARequestInProgress_whenAnotherAppIsSwitchedOn_thenItIsLeftAlone() = runTest {
        hook.connect()
        val first = async { certificate.accept(setOf(news)) }
        runCurrent()

        assertNull(certificate.accept(setOf(bank)))
        assertEquals(listOf(setOf(news)), hook.requested)

        hook.answer(approved = true)
        assertEquals(HookEffect.NextStart(setOf(news)), first.await())
    }

    @Test
    fun givenAnEnabledApp_whenSwitchedOff_thenNothingIsAsked() = runTest {
        hook.connect(news)

        assertEquals(HookEffect.NextStart(setOf(news)), certificate.remove(news))
        assertEquals(emptyList(), hook.requested)
        assertFalse(certificate.options(setOf(news), emptyList()).getValue(news).accepts)
    }

    @Test
    fun givenNoFramework_whenOptionsAreRead_thenNoAppHasASwitch() = runTest {
        assertEquals(emptyMap(), certificate.options(setOf(news), listOf(refused(news, since = 10))))
    }

    @Test
    fun givenTheModuleLoaded_whenAHostIsRefusedAgain_thenTheAppStillRejectsTheCertificate() = runTest {
        hook.connect(news, bank)
        hook.loaded = mapOf(news to Instant.ofEpochSecond(10), bank to Instant.ofEpochSecond(10))

        val options = certificate.options(setOf(news, bank), listOf(refused(news, since = 9), refused(news, since = 10), refused(bank, since = 9)))

        assertEquals(mapOf(news to CertificateOption(accepts = true, stillRejects = true), bank to CertificateOption(accepts = true)), options)
    }

    @Test
    fun givenAWorkCopyOfTheApp_whenItRefusesAHost_thenThePersonalAppIsNotBlamed() = runTest {
        hook.connect(news)
        hook.loaded = mapOf(news to Instant.ofEpochSecond(10))

        val options = certificate.options(setOf(news), listOf(refused(news, since = 20, profileSerial = 37)))

        assertEquals(mapOf(news to CertificateOption(accepts = true)), options)
    }
}
