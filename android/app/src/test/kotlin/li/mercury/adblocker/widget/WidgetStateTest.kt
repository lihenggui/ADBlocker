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
    fun givenRootFiltering_whenBuildingSnapshot_thenShowsFilteringCountAndPauseAction() {
        val updatedAt = Instant.parse("2026-06-01T10:00:00Z")
        val snapshot = buildWidgetSnapshot(
            userData = UserData(onboardingDone = true, filterMethod = FilterMethod.Root),
            daemon = status(paused = false, apps = 14, scope = FilteringScope.User, listsUpdated = updatedAt),
            vpn = VpnState.Off,
            engineAvailable = false,
            consentGiven = false,
            blockedToday = 1248,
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
        assertEquals(updatedAt, snapshot.listsUpdatedAt)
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

        val nextDay = timed.effectiveAt(Instant.parse("2026-06-02T00:01:00Z"), ZoneOffset.UTC)
        assertNull(nextDay.blockedToday)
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
            listsUpdatedEpochSeconds = now.minusSeconds(7200).epochSecond,
            listsUpdating = true,
            themeMode = ThemeMode.Light,
            useDynamicColor = false,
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
        listsUpdated: Instant? = null,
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
        listsUpdated = listsUpdated,
        filteringScope = scope,
    )
}
