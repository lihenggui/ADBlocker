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

import android.app.PendingIntent
import android.content.Context
import android.os.Build
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import li.mercury.adblocker.MainActivity
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.ThemeMode
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import java.time.Instant
import java.time.LocalDate
import java.util.Locale
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

@RunWith(RobolectricTestRunner::class)
class WidgetPresentationTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private val now = Instant.parse("2026-06-01T12:00:00Z")
    private val filtering = WidgetSnapshot(
        status = WidgetStatus.Filtering,
        primaryAction = WidgetPrimaryAction.Pause,
        method = FilterMethod.Vpn,
        blockedToday = 1248,
        filteredApps = 12,
        filteringScope = FilteringScope.Chosen,
    )
    private val paused = filtering.copy(status = WidgetStatus.Paused, primaryAction = WidgetPrimaryAction.Resume)

    @Test
    fun givenWidgetSizes_whenChoosingLayout_thenEachBreakpointGetsItsLayout() {
        for (layout in WidgetLayout.entries) assertEquals(layout, WidgetLayout.forSize(layout.minSize))
        assertEquals(WidgetLayout.Mark, WidgetLayout.forSize(DpSize(40.dp, 40.dp)))
        assertEquals(WidgetLayout.Mark, WidgetLayout.forSize(DpSize(100.dp, 200.dp)))
        assertEquals(WidgetLayout.Row, WidgetLayout.forSize(DpSize(400.dp, 100.dp)))
        assertEquals(WidgetLayout.Square, WidgetLayout.forSize(DpSize(200.dp, 300.dp)))
        // A 2×2 widget in landscape is too short for the count: it gets a row.
        assertEquals(WidgetLayout.Row, WidgetLayout.forSize(DpSize(332.dp, 136.dp)))
        // A row is laid out again where it is high enough for its larger controls.
        assertEquals(WidgetLayout.entries.size + 1, WidgetLayout.sizes.size)
        assertTrue(DpSize(WidgetLayout.Row.minSize.width, ROOMY_ROW_HEIGHT) in WidgetLayout.sizes)
    }

    @Test
    fun givenLongCount_whenSizingItLarge_thenShrinksItToTheRoomOfFiveCharacters() {
        assertEquals(36f, bigCountSp("1,248", 36f))
        assertEquals(30f, bigCountSp("12,345", 36f))
        assertEquals(20f, bigCountSp("1,234,567", 36f))
    }

    @Test
    fun givenStates_whenFormattingLine_thenSaysTheDetailWithoutNamingTheMethod() {
        val row = WidgetLayout.Row
        assertEquals("1,248 today", statusLine(context, filtering, now, row)?.text)
        assertEquals("1,248 today", statusLine(context, filtering, now, WidgetLayout.CompactRow)?.text)
        assertEquals("12 apps", statusLine(context, filtering, now, WidgetLayout.Panel)?.text)
        assertEquals("1,248 today", statusLine(context, paused, now, row)?.text)
        assertNull(statusLine(context, paused, now, WidgetLayout.Panel))
        val timed = paused.copy(resumeAtEpochSeconds = now.plusSeconds(3_600).epochSecond)
        assertTrue(statusLine(context, timed, now, row)?.text.orEmpty().startsWith("Until"))

        val stoppedVpn = WidgetSnapshot(status = WidgetStatus.Stopped, primaryAction = WidgetPrimaryAction.StartVpn, method = FilterMethod.Vpn)
        assertEquals("VPN disconnected", statusLine(context, stoppedVpn, now, row)?.text)
        assertEquals("Choose apps to filter", statusLine(context, WidgetSnapshot(status = WidgetStatus.NoApps), now, row)?.text)
        // Filtering and paused read the same in either method.
        for (snapshot in listOf(filtering, paused, filtering.copy(method = FilterMethod.Root))) {
            val text = statusLine(context, snapshot, now, row)?.text.orEmpty()
            assertFalse(text.contains("root", ignoreCase = true))
            assertFalse(text.contains("vpn", ignoreCase = true))
        }
    }

    @Test
    fun givenStateThatOnlyTheAppCanFix_whenFormattingLine_thenSaysToOpenItWhereNoButtonDoes() {
        val failed = WidgetSnapshot(status = WidgetStatus.Failed, primaryAction = WidgetPrimaryAction.OpenApp, method = FilterMethod.Vpn)
        val stoppedRoot = WidgetSnapshot(status = WidgetStatus.Stopped, primaryAction = WidgetPrimaryAction.OpenApp, method = FilterMethod.Root)
        for (snapshot in listOf(failed, stoppedRoot)) {
            assertNull(statusLine(context, snapshot, now, WidgetLayout.Row))
            assertNull(statusLine(context, snapshot, now, WidgetLayout.Panel))
            assertEquals("Open app", statusLine(context, snapshot, now, WidgetLayout.CompactRow)?.text)
            assertEquals("Open app", squareLine(context, snapshot, now)?.text)
        }
    }

    @Test
    fun givenTapOrListNews_whenFormattingLine_thenItComesBeforeTheDetail() {
        val row = WidgetLayout.Row
        val pausing = filtering.copy(note = WidgetActionNote(WidgetPrimaryAction.Pause, failed = false, atEpochSeconds = now.epochSecond))
        assertEquals(WidgetLine("Pausing…"), statusLine(context, pausing, now, row))
        val failed = paused.copy(note = WidgetActionNote(WidgetPrimaryAction.Resume, failed = true, atEpochSeconds = now.epochSecond))
        assertEquals(WidgetLine("Couldn't resume", isError = true), statusLine(context, failed, now, row))

        val updating = filtering.copy(listsUpdating = true)
        assertEquals(WidgetLine("Updating…", inProgress = true), statusLine(context, updating, now, row))
    }

    @Test
    fun givenCountShown_whenFormattingSquareLine_thenLabelsTheCountUnlessThereIsNews() {
        assertEquals(WidgetLine("Blocked today"), squareLine(context, filtering, now))
        assertEquals(WidgetLine("Updating…", inProgress = true), squareLine(context, filtering.copy(listsUpdating = true), now))
        val unavailable = WidgetSnapshot(status = WidgetStatus.Unavailable)
        assertEquals(WidgetLine("Status unavailable"), squareLine(context, unavailable, now))
    }

    @Test
    fun givenStates_whenChoosingTrailing_thenTogglesOrOffersTheNextStep() {
        assertEquals(WidgetTrailing.Toggle, trailing(context, filtering))
        assertEquals(WidgetTrailing.Toggle, trailing(context, paused))
        assertEquals(WidgetTrailing.Toggle, trailing(context, WidgetSnapshot(status = WidgetStatus.Stopped, primaryAction = WidgetPrimaryAction.StartVpn)))
        assertEquals(WidgetTrailing.Progress, trailing(context, WidgetSnapshot(status = WidgetStatus.Starting, primaryAction = WidgetPrimaryAction.None)))

        val noApps = WidgetSnapshot(status = WidgetStatus.NoApps, primaryAction = WidgetPrimaryAction.OpenApp)
        assertEquals(WidgetTrailing.Button("Choose", MainActivity.DESTINATION_APPS, filled = false), trailing(context, noApps))
        assertEquals(MainActivity.DESTINATION_APPS, cardDestination(noApps))
        val onboarding = WidgetSnapshot(status = WidgetStatus.Onboarding, primaryAction = WidgetPrimaryAction.OpenApp)
        assertEquals(WidgetTrailing.Button("Start", MainActivity.DESTINATION_OVERVIEW, filled = true), trailing(context, onboarding))
        val stoppedRoot = WidgetSnapshot(status = WidgetStatus.Stopped, primaryAction = WidgetPrimaryAction.OpenApp, method = FilterMethod.Root)
        assertEquals(WidgetTrailing.Button("Open", MainActivity.DESTINATION_OVERVIEW, filled = false), trailing(context, stoppedRoot))
        assertEquals(MainActivity.DESTINATION_OVERVIEW, cardDestination(filtering))
    }

    @Test
    fun givenOneByOneWidget_whenDescribingItsToggle_thenSaysTheTapInProgressOrFailedElseTheStatus() {
        assertEquals("Filtering", markToggleDescription(context, filtering))
        assertEquals("Paused", markToggleDescription(context, paused))
        val failed = filtering.copy(note = WidgetActionNote(WidgetPrimaryAction.Pause, failed = true, atEpochSeconds = now.epochSecond))
        assertEquals("Couldn't pause", markToggleDescription(context, failed))
    }

    @Test
    fun givenToggleTurned_whenMappingToAction_thenOnlyTheChangeTheStateOffersIsTaken() {
        assertEquals(WidgetPrimaryAction.Pause, toggleActionFor(filtering, checked = false))
        assertNull(toggleActionFor(filtering, checked = true))
        assertEquals(WidgetPrimaryAction.Resume, toggleActionFor(paused, checked = true))
        assertNull(toggleActionFor(paused, checked = false))
        val stoppedVpn = WidgetSnapshot(status = WidgetStatus.Stopped, primaryAction = WidgetPrimaryAction.StartVpn)
        assertEquals(WidgetPrimaryAction.StartVpn, toggleActionFor(stoppedVpn, checked = true))
        assertNull(toggleActionFor(WidgetSnapshot(status = WidgetStatus.Failed, primaryAction = WidgetPrimaryAction.OpenApp), checked = true))
    }

    @Test
    fun givenWidgetIntents_whenCreated_thenCarryExplicitDestinationsAndDistinctWidgetUris() {
        assertEquals(MainActivity.DESTINATION_OVERVIEW, openAppIntent(context).getStringExtra(MainActivity.EXTRA_DESTINATION))
        assertEquals(MainActivity.DESTINATION_APPS, openAppIntent(context, MainActivity.DESTINATION_APPS).getStringExtra(MainActivity.EXTRA_DESTINATION))

        val pauseRoot = widgetActionIntent(context, 7, ACTION_PAUSE_ROOT)
        val pauseVpn = widgetActionIntent(context, 7, ACTION_PAUSE_VPN)
        val otherWidget = widgetActionIntent(context, 8, ACTION_PAUSE_ROOT)
        assertEquals(WidgetActionReceiver::class.java.name, pauseRoot.component?.className)
        assertEquals("7", pauseRoot.data?.host)
        assertNotEquals(pauseRoot.data, pauseVpn.data)
        assertNotEquals(pauseRoot.data, otherWidget.data)
    }

    @Test
    fun givenToggle_whenCreatingItsPendingIntent_thenItIsMutableExplicitAndNamesItsWidgetInData() {
        val toggle = shadowOf(togglePendingIntent(context, 7, FilterMethod.Root))
        assertTrue(toggle.flags and PendingIntent.FLAG_MUTABLE != 0)
        assertEquals(WidgetActionReceiver::class.java.name, toggle.savedIntent.component?.className)
        assertEquals(ACTION_TOGGLE_ROOT, toggle.savedIntent.action)
        assertEquals("7", toggle.savedIntent.data?.host)
        assertNotEquals(
            toggle.savedIntent.data,
            shadowOf(togglePendingIntent(context, 7, FilterMethod.Vpn)).savedIntent.data,
        )
    }

    @Test
    fun givenThemeChoices_whenChoosingColorSet_thenFollowsTheSystemOrTheAppAndWallpaperFromAndroid12() {
        val s = Build.VERSION_CODES.S
        assertEquals(WidgetColorSet.Dynamic, widgetColorSet(ThemeMode.System, useDynamicColor = true, sdk = s))
        assertEquals(WidgetColorSet.Brand, widgetColorSet(ThemeMode.System, useDynamicColor = true, sdk = s - 1))
        assertEquals(WidgetColorSet.Brand, widgetColorSet(ThemeMode.System, useDynamicColor = false, sdk = s))
        assertEquals(WidgetColorSet.DynamicLight, widgetColorSet(ThemeMode.Light, useDynamicColor = true, sdk = s))
        assertEquals(WidgetColorSet.BrandDark, widgetColorSet(ThemeMode.Dark, useDynamicColor = false, sdk = s))
        for (set in WidgetColorSet.entries) assertIs<WidgetColors>(widgetColors(set))
    }

    @Test
    fun givenWeek_whenDrawingBars_thenScalesToTheBusiestDayAndNamesEachDayShortOnScreenAndInFullAloud() {
        assertEquals(4.dp, barHeight(0, most = 10))
        assertEquals(36.dp, barHeight(10, most = 10))
        assertEquals(20.dp, barHeight(5, most = 10))
        assertEquals("M", dayInitial(LocalDate.of(2026, 6, 1), Locale.US))
        assertEquals(
            "Blocked in the last 7 days: Tuesday 1, Wednesday 2, Thursday 3, Friday 4, Saturday 5, Sunday 6, Monday 7",
            weekDescription(context, (1L..7L).toList(), LocalDate.of(2026, 6, 1)),
        )
    }

    @Test
    fun givenSystemFontScale_whenCappingWidgetText_thenPreservesNormalScaleAndCapsLargeScales() {
        assertEquals(13f, cappedWidgetSp(13f, maxDp = 16f, fontScale = 1.0f).value)
        assertEquals(8f, cappedWidgetSp(13f, maxDp = 16f, fontScale = 2.0f).value)
        assertEquals(13f, cappedWidgetSp(13f, maxDp = 16f, fontScale = 0.85f).value)
    }
}
