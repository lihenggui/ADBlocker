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

package li.mercury.adblocker.widget

import androidx.datastore.preferences.core.mutablePreferencesOf
import li.mercury.adblocker.core.data.repository.CachedOverview
import li.mercury.adblocker.core.designsystem.component.MarkState
import li.mercury.adblocker.core.model.DaemonStatus
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.ThemeMode
import li.mercury.adblocker.core.model.UserData
import li.mercury.adblocker.core.model.VpnState
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZoneOffset
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class WidgetStateTest {
    private val now = Instant.parse("2026-06-01T12:00:00Z")
    private val today = LocalDate.of(2026, 6, 1)

    @Test
    fun givenOnboardingIncomplete_whenBuildingSnapshot_thenShowsOnboardingAndOpensApp() {
        val snapshot = buildWidgetSnapshot(
            userData = UserData(onboardingDone = false, themeMode = ThemeMode.Dark, useDynamicColor = false),
            daemon = status(paused = false),
            vpn = VpnState.On,
            engineAvailable = true,
            consentGiven = true,
            blockedToday = 42,
            snapshotDate = today,
            listsUpdating = false,
        )

        assertEquals(WidgetStatus.Onboarding, snapshot.status)
        assertEquals(WidgetPrimaryAction.OpenApp, snapshot.primaryAction)
        assertEquals(MarkState.Paused, snapshot.markState)
        assertEquals(ThemeMode.Dark, snapshot.themeMode)
        assertEquals(false, snapshot.useDynamicColor)
        assertNull(snapshot.blockedToday)
    }

    @Test
    fun givenRootFiltering_whenBuildingSnapshot_thenShowsFilteringCountWeekAndPauseAction() {
        val week = listOf(10L, 20L, 30L, 40L, 50L, 60L, 1248L)
        val snapshot = buildWidgetSnapshot(
            userData = UserData(onboardingDone = true, filterMethod = FilterMethod.Root),
            daemon = status(paused = false, apps = 14, scope = FilteringScope.User),
            vpn = VpnState.Off,
            engineAvailable = false,
            consentGiven = false,
            blockedToday = 1248,
            week = week,
            snapshotDate = today,
            snapshotZone = ZoneOffset.UTC,
            capturedAt = now,
            listsUpdating = false,
        )

        assertEquals(WidgetStatus.Filtering, snapshot.status)
        assertEquals(WidgetPrimaryAction.Pause, snapshot.primaryAction)
        assertEquals(MarkState.Filtering, snapshot.markState)
        assertEquals(1248L, snapshot.blockedToday)
        assertEquals(14, snapshot.filteredApps)
        assertEquals(FilteringScope.User, snapshot.filteringScope)
        assertEquals(week, snapshot.week)
        assertEquals(true, snapshot.toggleChecked)

        val partialWeek = buildWidgetSnapshot(
            userData = UserData(onboardingDone = true, filterMethod = FilterMethod.Root),
            daemon = status(paused = false),
            vpn = VpnState.Off,
            engineAvailable = false,
            consentGiven = false,
            blockedToday = 1,
            week = listOf(1L, 2L),
            snapshotDate = today,
            listsUpdating = false,
        )
        assertNull(partialWeek.week)
    }

    @Test
    fun givenZeroChosenAppsOrUnreadableDaemon_whenBuildingSnapshot_thenDoesNotClaimFiltering() {
        val rootUser = UserData(onboardingDone = true, filterMethod = FilterMethod.Root)
        val noApps = buildWidgetSnapshot(
            userData = rootUser,
            daemon = status(paused = false, apps = 0, scope = FilteringScope.Chosen),
            vpn = VpnState.Off,
            engineAvailable = false,
            consentGiven = false,
            blockedToday = 0,
            snapshotDate = today,
            snapshotZone = ZoneOffset.UTC,
            capturedAt = now,
            listsUpdating = false,
        )
        assertEquals(WidgetStatus.NoApps, noApps.status)
        assertEquals(WidgetPrimaryAction.OpenApp, noApps.primaryAction)

        val autoScopeNoApps = buildWidgetSnapshot(
            userData = rootUser,
            daemon = status(paused = false, apps = 0, scope = FilteringScope.All),
            vpn = VpnState.Off,
            engineAvailable = false,
            consentGiven = false,
            blockedToday = 0,
            snapshotDate = today,
            snapshotZone = ZoneOffset.UTC,
            capturedAt = now,
            listsUpdating = false,
        )
        assertEquals(WidgetStatus.NoApps, autoScopeNoApps.status)
        assertEquals(WidgetPrimaryAction.OpenApp, autoScopeNoApps.primaryAction)

        val unreadableRoot = buildWidgetSnapshot(
            userData = rootUser,
            daemon = null,
            vpn = VpnState.Off,
            engineAvailable = false,
            consentGiven = false,
            blockedToday = null,
            snapshotDate = null,
            listsUpdating = false,
        )
        assertEquals(WidgetStatus.Unavailable, unreadableRoot.status)
        assertEquals(WidgetPrimaryAction.OpenApp, unreadableRoot.primaryAction)

        val unreadableVpn = buildWidgetSnapshot(
            userData = UserData(onboardingDone = true, filterMethod = FilterMethod.Vpn),
            daemon = null,
            vpn = VpnState.On,
            engineAvailable = true,
            consentGiven = true,
            blockedToday = null,
            snapshotDate = null,
            listsUpdating = false,
        )
        assertEquals(WidgetStatus.Unavailable, unreadableVpn.status)
        assertEquals(WidgetPrimaryAction.OpenApp, unreadableVpn.primaryAction)
    }

    @Test
    fun givenManualAndTimedPause_whenEvaluatingClockAndDate_thenInvalidatesStaleData() {
        val future = now.plusSeconds(1800)
        val timed = buildWidgetSnapshot(
            userData = UserData(onboardingDone = true, filterMethod = FilterMethod.Root),
            daemon = status(paused = true, apps = 5, resumeAt = future),
            vpn = VpnState.Off,
            engineAvailable = false,
            consentGiven = false,
            blockedToday = 10,
            snapshotDate = today,
            snapshotZone = ZoneOffset.UTC,
            capturedAt = now,
            listsUpdating = false,
        )
        assertEquals(WidgetStatus.Paused, timed.status)
        assertEquals(WidgetPrimaryAction.Resume, timed.primaryAction)
        assertEquals(future, timed.activeResumeAt(now))

        val afterExpirySameDay = timed.effectiveAt(future.plusSeconds(1), ZoneOffset.UTC)
        assertEquals(WidgetStatus.Filtering, afterExpirySameDay.status)
        assertEquals(WidgetPrimaryAction.Pause, afterExpirySameDay.primaryAction)
        assertEquals(10L, afterExpirySameDay.blockedToday)
        assertNull(afterExpirySameDay.resumeAtEpochSeconds)

        val sameDateDifferentZone = timed.effectiveAt(now, ZoneId.of("America/Los_Angeles"))
        assertNull(sameDateDifferentZone.blockedToday)

        val staleRoot = timed.effectiveAt(now.plusSeconds(ROOT_SNAPSHOT_FRESHNESS_SECONDS + 1), ZoneOffset.UTC)
        assertEquals(WidgetStatus.Unavailable, staleRoot.status)
        assertEquals(WidgetPrimaryAction.OpenApp, staleRoot.primaryAction)

        // Future capturedAt (clock moved backwards) also degrades rather than staying fresh forever.
        val futureCapturedRoot = timed.effectiveAt(now.minusSeconds(10), ZoneOffset.UTC)
        assertEquals(WidgetStatus.Unavailable, futureCapturedRoot.status)
        assertEquals(WidgetPrimaryAction.OpenApp, futureCapturedRoot.primaryAction)

        // Root Stopped also degrades past the freshness cutoff so an independently started daemon isn't masked forever.
        val stoppedRoot = buildWidgetSnapshot(
            userData = UserData(onboardingDone = true, filterMethod = FilterMethod.Root),
            daemon = status(paused = false, running = false),
            vpn = VpnState.Off,
            engineAvailable = false,
            consentGiven = false,
            blockedToday = null,
            snapshotDate = today,
            snapshotZone = ZoneOffset.UTC,
            capturedAt = now,
            listsUpdating = false,
        )
        assertEquals(WidgetStatus.Stopped, stoppedRoot.status)
        val staleStoppedRoot = stoppedRoot.effectiveAt(now.plusSeconds(ROOT_SNAPSHOT_FRESHNESS_SECONDS + 1), ZoneOffset.UTC)
        assertEquals(WidgetStatus.Unavailable, staleStoppedRoot.status)
        assertEquals(WidgetPrimaryAction.OpenApp, staleStoppedRoot.primaryAction)

        val nextDay = timed.copy(week = List(WEEK_DAYS) { 1L }).effectiveAt(Instant.parse("2026-06-02T00:01:00Z"), ZoneOffset.UTC)
        assertNull(nextDay.blockedToday)
        assertNull(nextDay.week)
    }

    @Test
    fun givenToggleTapped_whenEvaluatingNote_thenShowsItOnlyWhileCurrent() {
        val filtering = WidgetSnapshot(
            status = WidgetStatus.Filtering,
            primaryAction = WidgetPrimaryAction.Pause,
            method = FilterMethod.Vpn,
        )
        val pending = filtering.copy(note = WidgetActionNote(WidgetPrimaryAction.Pause, failed = false, atEpochSeconds = now.epochSecond))
        assertEquals(pending.note, pending.effectiveAt(now.plusSeconds(PENDING_NOTE_SECONDS - 1), ZoneOffset.UTC).note)
        assertEquals(false, pending.toggleChecked)
        // A pause that never confirms, as when the process dies, is not shown forever.
        assertNull(pending.effectiveAt(now.plusSeconds(PENDING_NOTE_SECONDS), ZoneOffset.UTC).note)

        val failed = filtering.copy(note = WidgetActionNote(WidgetPrimaryAction.Pause, failed = true, atEpochSeconds = now.epochSecond))
        assertEquals(failed.note, failed.effectiveAt(now.plusSeconds(FAILED_NOTE_SECONDS - 1), ZoneOffset.UTC).note)
        assertEquals(true, failed.toggleChecked)
        assertNull(failed.effectiveAt(now.plusSeconds(FAILED_NOTE_SECONDS), ZoneOffset.UTC).note)
        assertNull(failed.effectiveAt(now.minusSeconds(1), ZoneOffset.UTC).note)

        // Once the state has moved on, the note is no longer about it.
        val paused = failed.copy(status = WidgetStatus.Paused, primaryAction = WidgetPrimaryAction.Resume)
        assertNull(paused.effectiveAt(now, ZoneOffset.UTC).note)
        assertEquals(false, paused.toggleChecked)

        val resuming = paused.copy(note = WidgetActionNote(WidgetPrimaryAction.Resume, failed = false, atEpochSeconds = now.epochSecond))
        assertEquals(true, resuming.toggleChecked)
        val starting = WidgetSnapshot(
            status = WidgetStatus.Stopped,
            primaryAction = WidgetPrimaryAction.StartVpn,
            note = WidgetActionNote(WidgetPrimaryAction.StartVpn, failed = false, atEpochSeconds = now.epochSecond),
        )
        assertEquals(true, starting.toggleChecked)
    }

    @Test
    fun givenStoredStateFromDuringATap_whenTheTapIsNoLongerCarriedOut_thenItIsNotTakenForTheState() {
        val pending = WidgetActionNote(WidgetPrimaryAction.Pause, failed = false, atEpochSeconds = now.epochSecond)
        val failed = pending.copy(failed = true)
        val shownDuringTap = WidgetSnapshot(status = WidgetStatus.Filtering, primaryAction = WidgetPrimaryAction.Pause, note = pending)

        // Still being carried out by this process: what it showed is still the state.
        assertEquals(false, showsStateBeforeTap(shownDuringTap, inFlight = pending))
        // Done, failed, or lost with the process that carried it out: the state may be what the tap changed.
        assertEquals(true, showsStateBeforeTap(shownDuringTap, inFlight = null))
        assertEquals(true, showsStateBeforeTap(shownDuringTap, inFlight = failed))
        assertEquals(false, showsStateBeforeTap(shownDuringTap.copy(note = failed), inFlight = null))
        assertEquals(false, showsStateBeforeTap(shownDuringTap.copy(note = null), inFlight = null))
    }

    @Test
    fun givenStatusOnlyRead_whenMergingWithWhatWasShown_thenKeepsTodaysCountsOfTheSameDayOnly() {
        val zone = ZoneId.of("Asia/Shanghai")
        val shown = WidgetSnapshot(
            method = FilterMethod.Root,
            blockedToday = 42L,
            week = listOf(1L, 2L, 3L, 4L, 5L, 6L, 42L),
            snapshotDate = now.atZone(zone).toLocalDate().toString(),
            snapshotZone = zone.id,
        )
        val statusOnly = CachedOverview(
            method = FilterMethod.Root,
            status = status(paused = false),
            blockedToday = null,
            localDate = null,
            zoneId = null,
            capturedAt = now.plusSeconds(60),
        )

        val merged = statusOnly.withCountsFrom(shown)
        assertEquals(42L, merged.blockedToday)
        assertEquals(shown.week, merged.week)
        assertEquals(now.atZone(zone).toLocalDate(), merged.localDate)
        assertEquals(zone, merged.zoneId)
        assertEquals(statusOnly.status, merged.status)

        // Counts from another day, another method or a read that has its own are not carried over.
        val nextDay = statusOnly.copy(capturedAt = now.plusSeconds(86_400))
        assertEquals(nextDay, nextDay.withCountsFrom(shown))
        assertEquals(statusOnly, statusOnly.withCountsFrom(shown.copy(method = FilterMethod.Vpn)))
        val counted = statusOnly.copy(blockedToday = 7L)
        assertEquals(counted, counted.withCountsFrom(shown))
    }

    @Test
    fun givenVpnStates_whenBuildingSnapshot_thenMapsStartStartingAndFailedRecovery() {
        val user = UserData(onboardingDone = true, filterMethod = FilterMethod.Vpn)

        val stoppedWithConsent = buildWidgetSnapshot(
            userData = user,
            daemon = null,
            vpn = VpnState.Off,
            engineAvailable = true,
            consentGiven = true,
            blockedToday = null,
            snapshotDate = null,
            listsUpdating = false,
        )
        assertEquals(WidgetStatus.Stopped, stoppedWithConsent.status)
        assertEquals(WidgetPrimaryAction.StartVpn, stoppedWithConsent.primaryAction)

        val failedVpn = buildWidgetSnapshot(
            userData = user,
            daemon = null,
            vpn = VpnState.Failed,
            engineAvailable = true,
            consentGiven = true,
            blockedToday = null,
            snapshotDate = null,
            listsUpdating = false,
        )
        assertEquals(WidgetStatus.Failed, failedVpn.status)
        assertEquals(WidgetPrimaryAction.OpenApp, failedVpn.primaryAction)

        val failedFromTap = buildWidgetSnapshot(
            userData = user,
            daemon = null,
            vpn = VpnState.Off,
            engineAvailable = true,
            consentGiven = true,
            blockedToday = null,
            snapshotDate = null,
            listsUpdating = false,
            vpnStartFailed = true,
        )
        assertEquals(WidgetStatus.Failed, failedFromTap.status)
        assertEquals(WidgetPrimaryAction.OpenApp, failedFromTap.primaryAction)

        val emptyPausedVpn = buildWidgetSnapshot(
            userData = user,
            daemon = status(paused = true, running = false, apps = 0),
            vpn = VpnState.On,
            engineAvailable = true,
            consentGiven = true,
            blockedToday = 0,
            snapshotDate = today,
            snapshotZone = ZoneOffset.UTC,
            capturedAt = now,
            listsUpdating = false,
        )
        assertEquals(WidgetStatus.NoApps, emptyPausedVpn.status)
        assertEquals(WidgetPrimaryAction.OpenApp, emptyPausedVpn.primaryAction)

        val starting = buildWidgetSnapshot(
            userData = user,
            daemon = null,
            vpn = VpnState.Starting,
            engineAvailable = true,
            consentGiven = true,
            blockedToday = null,
            snapshotDate = null,
            listsUpdating = false,
        )
        assertEquals(WidgetStatus.Starting, starting.status)
        assertEquals(WidgetPrimaryAction.None, starting.primaryAction)
    }

    @Test
    fun givenSnapshot_whenWrittenToPreferences_thenRoundTripsWithoutLoss() {
        val original = WidgetSnapshot(
            status = WidgetStatus.Paused,
            primaryAction = WidgetPrimaryAction.Resume,
            method = FilterMethod.Vpn,
            blockedToday = 9876,
            snapshotDate = today.toString(),
            snapshotZone = ZoneOffset.UTC.id,
            capturedAtEpochSeconds = now.epochSecond,
            filteredApps = 9,
            filteringScope = FilteringScope.All,
            resumeAtEpochSeconds = now.plusSeconds(3600).epochSecond,
            listsUpdating = true,
            themeMode = ThemeMode.Light,
            useDynamicColor = false,
            week = listOf(1L, 2L, 3L, 4L, 5L, 6L, 9876L),
            note = WidgetActionNote(WidgetPrimaryAction.Resume, failed = true, atEpochSeconds = now.epochSecond),
        )
        val prefs = mutablePreferencesOf()
        prefs.writeWidgetSnapshot(original)

        assertEquals(original, prefs.toWidgetSnapshot())

        val cleared = WidgetSnapshot(status = WidgetStatus.Stopped, primaryAction = WidgetPrimaryAction.OpenApp)
        prefs.writeWidgetSnapshot(cleared)
        assertEquals(cleared, prefs.toWidgetSnapshot())
    }

    private fun status(
        paused: Boolean,
        running: Boolean = true,
        apps: Int? = 5,
        scope: FilteringScope = FilteringScope.Chosen,
        resumeAt: Instant? = null,
    ) = DaemonStatus(
        running = running,
        pid = null,
        startedAt = null,
        version = null,
        apps = apps,
        rules = null,
        hostRules = null,
        exclusions = null,
        paused = paused,
        resumeAt = resumeAt,
        ipv6 = null,
        listsUpdated = null,
        filteringScope = scope,
    )
}
