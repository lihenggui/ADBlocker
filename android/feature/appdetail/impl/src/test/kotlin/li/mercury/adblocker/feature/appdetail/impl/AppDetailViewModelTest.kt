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

package li.mercury.adblocker.feature.appdetail.impl

import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.repository.AppsRepository
import li.mercury.adblocker.core.data.repository.CertificateSwitch
import li.mercury.adblocker.core.data.repository.DataChanges
import li.mercury.adblocker.core.data.repository.PauseMutations
import li.mercury.adblocker.core.data.repository.StatsRepository
import li.mercury.adblocker.core.model.AppCount
import li.mercury.adblocker.core.model.AppEntry
import li.mercury.adblocker.core.model.AppIconSource
import li.mercury.adblocker.core.model.BlockedCount
import li.mercury.adblocker.core.model.CertificateOption
import li.mercury.adblocker.core.model.CertificateRequest
import li.mercury.adblocker.core.model.FilterLevel
import li.mercury.adblocker.core.model.FilteredApp
import li.mercury.adblocker.core.model.InstalledApp
import li.mercury.adblocker.core.model.LoadFailure
import li.mercury.adblocker.core.model.PinnedHost
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.SharedAppMember
import li.mercury.adblocker.core.model.StatsSummary
import li.mercury.adblocker.core.testing.MainDispatcherRule
import li.mercury.adblocker.core.testing.TestHookScopeRepository
import li.mercury.adblocker.core.testing.TestUserDataRepository
import li.mercury.adblocker.core.testing.unexpected
import li.mercury.adblocker.feature.activity.api.ActivityFilter
import org.junit.Rule
import java.time.Clock
import java.time.Instant
import java.time.ZoneOffset
import javax.inject.Provider
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import li.mercury.adblocker.core.ui.R as UiR

@OptIn(ExperimentalCoroutinesApi::class)
class AppDetailViewModelTest {
    @get:Rule
    val main = MainDispatcherRule()

    private val hook = TestHookScopeRepository()
    private val certificate = CertificateSwitch(hook, unexpected())

    private val fixedNow = Instant.parse("2026-11-19T15:00:00Z")
    private val fixedClock = Provider { Clock.fixed(fixedNow, ZoneOffset.UTC) }

    private fun pauseMutations(
        apps: AppsRepository,
        changes: DataChanges,
        appScope: CoroutineScope = CoroutineScope(SupervisorJob() + main.testDispatcher),
    ) = PauseMutations(
        daemon = unexpected(),
        apps = apps,
        changes = changes,
        clock = fixedClock,
        appScope = appScope,
    )

    @Test
    fun givenIndependentCountAndPinReadFailures_whenDetailsReload_thenAvailableSectionsStayUsable() = runTest {
        val app = InstalledApp("com.example.news", "News", null, isSystem = false)
        val pin = PinnedHost(app.packageName, "news.example", Instant.EPOCH)
        var countsFail = true
        var pinsFail = false
        var pins = listOf(pin)
        val apps = object : AppsRepository by unexpected() {
            override suspend fun app(packageName: String) = AppEntry(app, FilteredApp(packageName, FilterLevel.Hosts, null))

            override suspend fun pinned(packageName: String?): List<PinnedHost> {
                if (pinsFail) throw AbdException.TimedOut()
                return pins
            }
        }
        val stats = object : StatsRepository {
            override suspend fun summary(): StatsSummary {
                if (countsFail) throw AbdException.TimedOut()
                return StatsSummary.Empty
            }
        }
        val changes = DataChanges()
        val viewModel = AppDetailViewModel(app.packageName, apps, pauseMutations(apps, changes), stats, ActivityFilter(), TestUserDataRepository(), unexpected(), certificate, changes)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        assertEquals(app, viewModel.uiState.value.entry?.app)
        assertEquals(null, viewModel.uiState.value.failure)
        assertEquals(ReadState.Unavailable(LoadFailure.TimedOut), viewModel.uiState.value.counts)
        assertEquals(ReadState.Available(listOf(pin)), viewModel.uiState.value.pinned)

        countsFail = false
        pinsFail = true
        viewModel.refresh()
        runCurrent()

        assertEquals(ReadState.Available(null), viewModel.uiState.value.counts)
        assertEquals(ReadState.Unavailable(LoadFailure.TimedOut), viewModel.uiState.value.pinned)

        pinsFail = false
        pins = emptyList()
        viewModel.refresh()
        runCurrent()

        assertEquals(ReadState.Available(emptyList<PinnedHost>()), viewModel.uiState.value.pinned)
    }

    @Test
    fun givenAPausedApp_whenUndoIsCollectedAgain_thenItStillTargetsThatApp() = runTest {
        val target = "com.example.news"
        val pauses = mutableListOf<String>()
        val resumes = mutableListOf<String>()
        val apps = object : AppsRepository by unexpected() {
            override suspend fun pause(packageName: String, minutes: Int) {
                pauses += packageName
            }

            override suspend fun resume(packageName: String) {
                resumes += packageName
            }
        }
        val changes = DataChanges()
        val viewModel = AppDetailViewModel(target, apps, pauseMutations(apps, changes), unexpected(), ActivityFilter(), TestUserDataRepository(), unexpected(), certificate, changes)
        viewModel.pause()
        runCurrent()
        assertEquals(listOf(target), pauses)

        val message = viewModel.pendingMessages.first().single()
        assertEquals(R.string.feature_appdetail_paused, message.message.text)
        assertEquals(message, viewModel.pendingMessages.first().single())
        viewModel.onMessageShown(message.id)
        assertEquals(emptyList(), viewModel.pendingMessages.value)

        assertEquals(R.string.feature_appdetail_undo, message.message.actionLabel)
        requireNotNull(message.message.onAction).invoke()
        runCurrent()
        assertEquals(listOf(target), resumes)
    }

    @Test
    fun givenAnEffectiveLevelChange_whenShown_thenTheDetailsReload() = runTest {
        val changes = DataChanges()
        val app = InstalledApp("com.example.news", "News", AppIconSource("com.example.news", "test"), isSystem = false)
        var currentMode = FilterLevel.Full
        var reads = 0
        val apps = object : AppsRepository by unexpected() {
            override suspend fun app(packageName: String): AppEntry {
                reads++
                return AppEntry(app, FilteredApp(packageName, currentMode, null))
            }

            override suspend fun pinned(packageName: String?) = emptyList<PinnedHost>()
        }
        val viewModel = AppDetailViewModel(app.packageName, apps, pauseMutations(apps, changes), unexpected(), ActivityFilter(), TestUserDataRepository(), unexpected(), certificate, changes)
        val visible = backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()
        assertEquals(1, reads)
        assertEquals(FilterLevel.Full, viewModel.uiState.value.entry?.filter?.level)

        currentMode = FilterLevel.Hosts
        changes.notifyChanged()
        runCurrent()
        assertEquals(2, reads)
        assertEquals(FilterLevel.Hosts, viewModel.uiState.value.entry?.filter?.level)

        visible.cancel()
        advanceTimeBy(5_000)
        runCurrent()
        changes.notifyChanged()
        runCurrent()
        assertEquals(2, reads)
    }

    @Test
    fun givenAWorkMember_whenOpened_thenItsGroupControlsAndRecordingUseOneTarget() = runTest {
        val member = "37:com.example.news"
        val target = "37:@com.example.suite"
        val app = InstalledApp(
            "@com.example.suite",
            "News",
            null,
            isSystem = false,
            sharedProfileSerial = 37,
            sharedMembers = listOf(SharedAppMember("com.example.news", "News"), SharedAppMember("com.example.other", "Other")),
        )
        val writes = mutableListOf<Pair<String, String>>()
        val pinTargets = mutableListOf<String?>()
        val apps = object : AppsRepository by unexpected() {
            override suspend fun app(packageName: String) = AppEntry(app, FilteredApp(app.packageName, FilterLevel.Hosts, null, profileSerial = 37))

            override suspend fun pinned(packageName: String?): List<PinnedHost> {
                pinTargets += packageName
                return emptyList()
            }

            override suspend fun setFiltered(packageName: String, filtered: Boolean) {
                writes += packageName to "filtered:$filtered"
            }

            override suspend fun pause(packageName: String, minutes: Int) {
                writes += packageName to "pause:$minutes"
            }

            override suspend fun resume(packageName: String) {
                writes += packageName to "resume"
            }

            override suspend fun forgetPinned(packageName: String, host: String?) {
                writes += packageName to "forget:$host"
            }
        }
        val filter = ActivityFilter()
        val counts = AppCount(BlockedCount(3, 2), BlockedCount(3, 2), List(7) { 0L })
        val stats = object : StatsRepository {
            override suspend fun summary() = StatsSummary.Empty.copy(perApp = mapOf(target to counts))
        }
        val changes = DataChanges()
        val viewModel = AppDetailViewModel(member, apps, pauseMutations(apps, changes), stats, filter, TestUserDataRepository(), unexpected(), certificate, changes)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()
        assertEquals(target, viewModel.uiState.value.entry?.appKey)
        assertEquals(ReadState.Available(counts), viewModel.uiState.value.counts)

        viewModel.showActivity()
        viewModel.setFiltered(false)
        viewModel.pause()
        viewModel.resume()
        viewModel.forget("example.com")
        runCurrent()

        assertEquals(target, filter.packageName.value)
        assertEquals(listOf<String?>(target), pinTargets)
        assertEquals(listOf("filtered:false", "pause:60", "resume", "forget:example.com").map { target to it }, writes)
    }

    @Test
    fun givenFilteredApp_whenPaused_thenUiUpdatesImmediatelyAndRollsBackOnFailure() = runTest {
        val changes = DataChanges()
        val app = InstalledApp("com.example.news", "News", null, isSystem = false)
        var pausedUntil: Instant? = null
        var gate: CompletableDeferred<Unit>? = null
        var fail = false
        val apps = object : AppsRepository by unexpected() {
            override suspend fun app(packageName: String) = AppEntry(app, FilteredApp(packageName, FilterLevel.Hosts, pausedUntil))

            override suspend fun pinned(packageName: String?) = emptyList<PinnedHost>()

            override suspend fun pause(packageName: String, minutes: Int) = changes.changing {
                gate?.await()
                if (fail) throw AbdException.TimedOut()
                pausedUntil = fixedNow.plusSeconds(minutes * 60L + 5)
            }
        }
        val stats = object : StatsRepository {
            override suspend fun summary() = StatsSummary.Empty
        }
        val viewModel = AppDetailViewModel(app.packageName, apps, pauseMutations(apps, changes), stats, ActivityFilter(), TestUserDataRepository(), unexpected(), certificate, changes)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()
        assertNull(viewModel.uiState.value.entry?.filter?.pausedUntil)

        val failGate = CompletableDeferred<Unit>()
        gate = failGate
        fail = true
        viewModel.pause()
        runCurrent()
        assertEquals(fixedNow.plusSeconds(3_600), viewModel.uiState.value.entry?.filter?.pausedUntil)
        assertEquals(emptyList(), viewModel.pendingMessages.value)

        failGate.complete(Unit)
        runCurrent()
        assertNull(viewModel.uiState.value.entry?.filter?.pausedUntil)
        assertEquals(R.string.feature_appdetail_failed, viewModel.pendingMessages.value.single().message.text)
        viewModel.onMessageShown(viewModel.pendingMessages.value.single().id)

        val okGate = CompletableDeferred<Unit>()
        gate = okGate
        fail = false
        viewModel.pause()
        runCurrent()
        assertEquals(fixedNow.plusSeconds(3_600), viewModel.uiState.value.entry?.filter?.pausedUntil)

        okGate.complete(Unit)
        runCurrent()
        assertEquals(fixedNow.plusSeconds(3_605), viewModel.uiState.value.entry?.filter?.pausedUntil)
        assertEquals(R.string.feature_appdetail_paused, viewModel.pendingMessages.value.single().message.text)
    }

    @Test
    fun givenGlobalPauseChange_whenDetailsAreCollected_thenDetailsDoNotReload() = runTest {
        val changes = DataChanges()
        val app = InstalledApp("com.example.news", "News", null, isSystem = false)
        var reads = 0
        val apps = object : AppsRepository by unexpected() {
            override suspend fun app(packageName: String): AppEntry {
                reads++
                return AppEntry(app, FilteredApp(packageName, FilterLevel.Hosts, null))
            }

            override suspend fun pinned(packageName: String?) = emptyList<PinnedHost>()
        }
        val stats = object : StatsRepository {
            override suspend fun summary() = StatsSummary.Empty
        }
        val viewModel = AppDetailViewModel(app.packageName, apps, pauseMutations(apps, changes), stats, ActivityFilter(), TestUserDataRepository(), unexpected(), certificate, changes)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()
        assertEquals(1, reads)

        changes.notifyPauseChanged()
        runCurrent()
        assertEquals(1, reads)
    }

    @Test
    fun givenPauseInFlightAndResumeQueued_whenScreenCloses_thenQueuedResumeStillCompletes() = runTest {
        val changes = DataChanges()
        val app = InstalledApp("com.example.news", "News", null, isSystem = false)
        val pauseGate = CompletableDeferred<Unit>()
        val writes = mutableListOf<String>()
        val apps = object : AppsRepository by unexpected() {
            override suspend fun app(packageName: String) = AppEntry(app, FilteredApp(packageName, FilterLevel.Hosts, null))

            override suspend fun pinned(packageName: String?) = emptyList<PinnedHost>()

            override suspend fun pause(packageName: String, minutes: Int) = changes.changing {
                writes += "pause"
                pauseGate.await()
            }

            override suspend fun resume(packageName: String) = changes.changing {
                writes += "resume"
            }
        }
        val stats = object : StatsRepository {
            override suspend fun summary() = StatsSummary.Empty
        }
        val mutations = pauseMutations(apps, changes, backgroundScope)
        val viewModel = AppDetailViewModel(app.packageName, apps, mutations, stats, ActivityFilter(), TestUserDataRepository(), unexpected(), certificate, changes)
        val collector = backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()

        viewModel.pause()
        runCurrent()
        viewModel.resume()
        // Simulate closing the screen before the first write finishes.
        collector.cancel()
        viewModel.viewModelScope.cancel()

        pauseGate.complete(Unit)
        runCurrent()
        assertEquals(listOf("pause", "resume"), writes)
    }

    /** The page of an app that refused the hosts in [initialPins], shown until the test ends. */
    private fun TestScope.shownDetail(app: InstalledApp, initialPins: List<PinnedHost>): AppDetailViewModel {
        val changes = DataChanges()
        var pins = initialPins
        val apps = object : AppsRepository by unexpected() {
            override suspend fun app(packageName: String) = AppEntry(app, FilteredApp(app.packageName, FilterLevel.Full, null, profileSerial = app.profileSerial))

            override suspend fun pinned(packageName: String?) = pins

            override suspend fun forgetPinned(packageName: String, host: String?) = changes.changing { pins = emptyList() }
        }
        val viewModel = AppDetailViewModel(app.packageName, apps, pauseMutations(apps, changes), unexpected(), ActivityFilter(), TestUserDataRepository(), unexpected(), CertificateSwitch(hook, apps), changes)
        backgroundScope.launch { viewModel.uiState.collect {} }
        runCurrent()
        return viewModel
    }

    @Test
    fun givenAnAppThatRefusedAHost_whenTheUserAllowsIt_thenTheRestartIsOffered() = runTest {
        val news = InstalledApp("com.example.news", "News", null, isSystem = false)
        hook.connect()
        hook.running = setOf(news.packageName)
        val viewModel = shownDetail(news, listOf(PinnedHost(news.packageName, "news.example", Instant.EPOCH)))
        assertEquals(CertificateOption(accepts = false), viewModel.uiState.value.certificate)

        viewModel.setCertificateAccepted(true)
        runCurrent()
        assertEquals(CertificateRequest(news.packageName, "Vector"), viewModel.uiState.value.certificateRequest)
        hook.answer(approved = true)
        runCurrent()

        assertEquals(CertificateOption(accepts = true), viewModel.uiState.value.certificate)
        assertEquals(null, viewModel.uiState.value.certificateRequest)
        val message = viewModel.pendingMessages.value.single().message
        assertEquals(UiR.string.core_ui_certificate_after_restart, message.text)
        assertEquals(listOf<Any>("News"), message.args)
        assertEquals(1, viewModel.uiState.value.pinned.valueOrNull?.size)
        requireNotNull(message.onAction).invoke()
        runCurrent()
        assertEquals(listOf(news.packageName), hook.forceStopped)
        assertEquals(emptyList(), viewModel.uiState.value.pinned.valueOrNull)
        assertEquals(CertificateOption(accepts = true), viewModel.uiState.value.certificate)
        assertEquals(UiR.string.core_ui_force_stopped, viewModel.pendingMessages.value.last().message.text)
    }

    @Test
    fun givenAnEnabledAppWithNothingRefused_whenSwitchedOff_thenTheSwitchStaysToUndoIt() = runTest {
        val news = InstalledApp("com.example.news", "News", null, isSystem = false)
        hook.connect(news.packageName)
        val viewModel = shownDetail(news, emptyList())
        assertEquals(CertificateOption(accepts = true), viewModel.uiState.value.certificate)

        viewModel.setCertificateAccepted(false)
        runCurrent()

        assertEquals(CertificateOption(accepts = false), viewModel.uiState.value.certificate)
        assertEquals(UiR.string.core_ui_certificate_next_start, viewModel.pendingMessages.value.single().message.text)
    }

    @Test
    fun givenAnAppTheModuleCannotHelp_whenShown_thenThereIsNoSwitch() = runTest {
        val news = InstalledApp("com.example.news", "News", null, isSystem = false)
        val pins = listOf(PinnedHost(news.packageName, "news.example", Instant.EPOCH))
        assertEquals(null, shownDetail(news, pins).uiState.value.certificate)

        hook.connect()
        assertEquals(null, shownDetail(news, emptyList()).uiState.value.certificate)
        val group = news.copy(packageName = "@com.example.suite")
        assertEquals(null, shownDetail(group, pins).uiState.value.certificate)
    }
}
