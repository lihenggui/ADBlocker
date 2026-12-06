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

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import li.mercury.adblocker.MainActivity
import li.mercury.adblocker.R
import li.mercury.adblocker.core.designsystem.component.MarkState
import li.mercury.adblocker.core.designsystem.component.renderStatusMarkBitmap
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.ThemeMode
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode
import java.time.Instant
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class WidgetPresentationTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext()
    private val now = Instant.parse("2026-06-01T12:00:00Z")

    @Test
    fun givenAllMarkStates_whenRenderedToBitmap_thenProducesCappedCachedDistinctBitmaps() {
        val systemPalette = resolvePalette(
            context,
            WidgetSnapshot(status = WidgetStatus.Filtering, themeMode = ThemeMode.System, useDynamicColor = true),
        )
        assertNull(systemPalette.fixedScheme)

        val scheme = assertNotNull(
            resolvePalette(
                context,
                WidgetSnapshot(status = WidgetStatus.Filtering, themeMode = ThemeMode.Light, useDynamicColor = false),
            ).fixedScheme,
        )

        val filtering = renderStatusMarkBitmap(MarkState.Filtering, scheme, 96)
        val cached = renderStatusMarkBitmap(MarkState.Filtering, scheme, 96)
        val capped = renderStatusMarkBitmap(MarkState.Filtering, scheme, 512)
        val paused = renderStatusMarkBitmap(MarkState.Paused, scheme, 96)
        val stopped = renderStatusMarkBitmap(MarkState.Stopped, scheme, 96)

        assertSame(filtering, cached)
        assertEquals(128, capped.width)
        assertEquals(96, filtering.width)
        assertNotEquals(0, filtering.getPixel(48, 48))
        assertNotEquals(filtering.getPixel(48, 48), paused.getPixel(48, 48))
        assertNotEquals(paused.getPixel(48, 48), stopped.getPixel(48, 48))
    }

    @Test
    fun givenFilteringAndPausedSnapshots_whenFormattingSubtitles_thenOmitsFilterMethodNames() {
        val filtering = WidgetSnapshot(
            status = WidgetStatus.Filtering,
            primaryAction = WidgetPrimaryAction.Pause,
            blockedToday = 1248,
            filteredApps = 5,
            filteringScope = FilteringScope.Chosen,
        )
        val wide = wideSubtitle(context, filtering, now).orEmpty()
        val tall = tallHeaderSubtitle(context, filtering, now).orEmpty()
        assertTrue(wide.contains("1,248"))
        assertTrue(tall.contains("5"))
        assertFalse(wide.contains("root", ignoreCase = true))
        assertFalse(wide.contains("vpn", ignoreCase = true))
        assertFalse(tall.contains("root", ignoreCase = true))
        assertFalse(tall.contains("vpn", ignoreCase = true))

        val manualPause = WidgetSnapshot(
            status = WidgetStatus.Paused,
            primaryAction = WidgetPrimaryAction.Resume,
            resumeAtEpochSeconds = null,
        )
        assertEquals("Tap to resume", compactSubtitle(context, manualPause, now))
    }

    @Test
    fun givenWidgetIntents_whenCreated_thenAlwaysCarryExplicitDestination() {
        val overview = openAppIntent(context)
        val activity = openAppIntent(context, MainActivity.DESTINATION_ACTIVITY)
        assertEquals(MainActivity.DESTINATION_OVERVIEW, overview.getStringExtra(MainActivity.EXTRA_DESTINATION))
        assertEquals(MainActivity.DESTINATION_ACTIVITY, activity.getStringExtra(MainActivity.EXTRA_DESTINATION))
    }

    @Test
    fun givenWidgetActionIntents_whenCreated_thenCarryDistinctActionsAndUris() {
        val pauseRoot = widgetActionIntent(context, 7, ACTION_PAUSE_ROOT)
        val pauseVpn = widgetActionIntent(context, 7, ACTION_PAUSE_VPN)
        val updateRoot = widgetActionIntent(context, 7, ACTION_UPDATE_ROOT)
        val otherWidget = widgetActionIntent(context, 8, ACTION_PAUSE_ROOT)

        assertEquals(WidgetActionReceiver::class.java.name, pauseRoot.component?.className)
        assertNotEquals(pauseRoot.action, pauseVpn.action)
        assertNotEquals(pauseRoot.action, updateRoot.action)
        assertNotEquals(pauseRoot.data, pauseVpn.data)
        assertNotEquals(pauseRoot.data, updateRoot.data)
        assertNotEquals(pauseRoot.data, otherWidget.data)
    }

    @Test
    fun givenSystemFontScale_whenCappingOneRowWidgetText_thenPreservesNormalScaleAndCapsMaxScale() {
        assertEquals(13f, cappedWidgetSp(13f, maxDp = 16f, fontScale = 1.0f).value)
        assertEquals(8f, cappedWidgetSp(13f, maxDp = 16f, fontScale = 2.0f).value)
        assertEquals(13f, cappedWidgetSp(13f, maxDp = 16f, fontScale = 0.85f).value)
    }

    @Test
    fun givenPrimaryActions_whenResolvingIcon_thenUsesDistinctIconsForPausePlayAndOpenApp() {
        assertEquals(R.drawable.ic_widget_pause, primaryActionIcon(WidgetPrimaryAction.Pause))
        assertEquals(R.drawable.ic_widget_play, primaryActionIcon(WidgetPrimaryAction.Resume))
        assertEquals(R.drawable.ic_widget_play, primaryActionIcon(WidgetPrimaryAction.StartVpn))
        assertEquals(R.drawable.ic_widget_open_app, primaryActionIcon(WidgetPrimaryAction.OpenApp))
    }
}
