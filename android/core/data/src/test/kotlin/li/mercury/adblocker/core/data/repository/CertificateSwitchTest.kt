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
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.model.CertificateOption
import li.mercury.adblocker.core.model.CertificateRequest
import li.mercury.adblocker.core.model.HookEffect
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
        override suspend fun forgetPinned(packageName: String, host: String?) {
            assertNull(host)
            forgetting()
            forgotten += packageName to hook.forceStopped.toList()
        }
    }
    private val certificate = CertificateSwitch(hook, apps)

    private fun refused(packageName: String, since: Long, profileSerial: Long? = null) = PinnedHost(packageName, "api.example", Instant.ofEpochSecond(since), profileSerial)

    @Test
    fun givenARunningApp_whenTheUserAllowsIt_thenItTakesEffectAfterARestart() = runTest {
        hook.connect()
        hook.running = setOf(news)
        val effect = async { certificate.set(news, accept = true) }
        runCurrent()
        assertEquals(CertificateRequest(news, "Vector"), certificate.request.first())

        hook.answer(approved = true)

        assertEquals(HookEffect.AfterRestart, effect.await())
        assertNull(certificate.request.first())
        assertTrue(certificate.options(setOf(news), emptyList()).getValue(news).accepts)
    }

    @Test
    fun givenAnAppThatIsNotRunning_whenTheUserAllowsIt_thenItTakesEffectAtTheNextStart() = runTest {
        hook.connect()
        val effect = async { certificate.set(news, accept = true) }
        runCurrent()
        hook.answer(approved = true)

        assertEquals(HookEffect.NextStart, effect.await())
    }

    @Test
    fun givenAnAppThatIsNotRunning_whenTheUserAllowsIt_thenItsRefusalsAreForgotten() = runTest {
        hook.connect()
        val effect = async { certificate.set(news, accept = true) }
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
        val effect = async { certificate.set(news, accept = true) }
        runCurrent()
        hook.answer(approved = true)
        effect.await()
        assertEquals(emptyList(), forgotten)

        certificate.forceStop(news)

        assertEquals(listOf(news to listOf(news)), forgotten)
    }

    @Test
    fun givenAnAppSwitchedOff_whenItIsStopped_thenItsRefusalsAreKept() = runTest {
        hook.connect(news)
        certificate.set(news, accept = false)

        certificate.forceStop(news)

        assertEquals(listOf(news), hook.forceStopped)
        assertEquals(emptyList(), forgotten)
    }

    @Test
    fun givenAnAppThatCannotBeStopped_whenTried_thenItFailsAndItsRefusalsAreKept() = runTest {
        hook.connect(news)
        val stuck = object : HookScopeRepository by hook {
            override suspend fun forceStop(packageName: String) = throw AbdException.CommandFailed("am force-stop: exit 1")
        }

        assertFailsWith<AbdException.CommandFailed> { CertificateSwitch(stuck, apps).forceStop(news) }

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
        val effect = async { certificate.set(news, accept = true) }
        runCurrent()
        hook.answer(approved = true)
        assertEquals(HookEffect.NextStart, effect.await())

        assertEquals(1, attempts)

        certificate.forceStop(news)

        assertEquals(2, attempts)
        assertEquals(listOf(news), hook.forceStopped)
    }

    @Test
    fun givenProcessesThatCannotBeRead_whenChanged_thenARestartIsSaidToBeNeeded() = runTest {
        hook.connect()
        hook.running = null
        val effect = async { certificate.set(news, accept = true) }
        runCurrent()
        hook.answer(approved = true)

        assertEquals(HookEffect.AfterRestart, effect.await())
        assertEquals(emptyList(), forgotten)
        assertEquals(HookEffect.AfterRestart, certificate.set(news, accept = false))
    }

    @Test
    fun givenARequest_whenTheUserDeniesIt_thenTheRefusalStaysUntilDismissed() = runTest {
        hook.connect()
        val effect = async { certificate.set(news, accept = true) }
        runCurrent()
        hook.answer(approved = false)

        assertNull(effect.await())
        assertEquals(CertificateRequest(news, "Vector", refused = true), certificate.request.first())

        certificate.dismiss()
        assertNull(certificate.request.first())
    }

    @Test
    fun givenARequest_whenDismissedWhileWaiting_thenItsAnswerCountsAndAnotherCanBeMade() = runTest {
        hook.connect()
        val first = async { certificate.set(news, accept = true) }
        runCurrent()
        certificate.dismiss()
        assertNull(certificate.request.first())
        hook.answer(approved = true)

        assertEquals(HookEffect.NextStart, first.await())
        assertEquals(listOf(news to emptyList()), forgotten)
        assertTrue(certificate.options(setOf(news), emptyList()).getValue(news).accepts)

        val second = async { certificate.set(bank, accept = true) }
        runCurrent()
        hook.answer(approved = true)
        assertEquals(HookEffect.NextStart, second.await())
        assertEquals(listOf(news, bank), hook.requested)
    }

    @Test
    fun givenADismissedCallThatHasNotReturned_whenTheAppIsAskedAboutAgain_thenTheNewQuestionStays() = runTest {
        hook.connect()
        val calls = mutableListOf<CompletableDeferred<Boolean>>()
        val blocking = object : HookScopeRepository by hook {
            // A binder call does not return early.
            override suspend fun request(packageName: String) = withContext(NonCancellable) { CompletableDeferred<Boolean>().also(calls::add).await() }
        }
        val certificate = CertificateSwitch(blocking, apps)
        val first = async { certificate.set(news, accept = true) }
        runCurrent()
        certificate.dismiss()
        runCurrent()
        val second = async { certificate.set(news, accept = true) }
        runCurrent()

        calls[0].complete(false)
        assertNull(first.await())
        assertEquals(CertificateRequest(news, "Vector"), certificate.request.first())

        calls[1].complete(true)
        assertEquals(HookEffect.NextStart, second.await())
    }

    @Test
    fun givenARefusal_whenTheAppIsEnabledAfterAll_thenTheRefusalIsGone() = runTest {
        hook.connect()
        val effect = async { certificate.set(news, accept = true) }
        runCurrent()
        hook.answer(approved = false)
        assertNull(effect.await())
        certificate.options(setOf(news), emptyList())
        assertEquals(CertificateRequest(news, "Vector", refused = true), certificate.request.first())

        hook.answer(approved = true)
        certificate.options(setOf(news), emptyList())

        assertNull(certificate.request.first())
    }

    @Test
    fun givenARequest_whenTheAppIsEnabledInTheFramework_thenTheQuestionCloses() = runTest {
        hook.connect()
        val effect = async { certificate.set(news, accept = true) }
        runCurrent()

        hook.connect(news)
        certificate.options(setOf(news), emptyList())
        assertNull(certificate.request.first())

        hook.answer(approved = true)
        assertEquals(HookEffect.NextStart, effect.await())
        assertNull(certificate.request.first())
    }

    @Test
    fun givenARequestInProgress_whenAnotherAppIsSwitchedOn_thenItIsLeftAlone() = runTest {
        hook.connect()
        val first = async { certificate.set(news, accept = true) }
        runCurrent()

        assertNull(certificate.set(bank, accept = true))
        assertEquals(listOf(news), hook.requested)

        hook.answer(approved = true)
        assertEquals(HookEffect.NextStart, first.await())
    }

    @Test
    fun givenAnEnabledApp_whenSwitchedOff_thenNothingIsAsked() = runTest {
        hook.connect(news)

        assertEquals(HookEffect.NextStart, certificate.set(news, accept = false))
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
