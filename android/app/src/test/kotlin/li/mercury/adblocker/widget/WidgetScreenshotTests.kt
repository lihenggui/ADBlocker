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

@file:OptIn(ExperimentalGlanceRemoteViewsApi::class)

package li.mercury.adblocker.widget

import android.widget.FrameLayout
import android.widget.RemoteViews
import androidx.activity.ComponentActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.glance.appwidget.ExperimentalGlanceRemoteViewsApi
import androidx.glance.appwidget.GlanceRemoteViews
import kotlinx.coroutines.runBlocking
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.ThemeMode
import li.mercury.adblocker.core.screenshottesting.DefaultTestDevices
import li.mercury.adblocker.core.screenshottesting.DemoClockRule
import li.mercury.adblocker.core.screenshottesting.captureForDevice
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import java.time.ZoneOffset

/** Renders the real Glance RemoteViews in each layout, and the row in each state. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class WidgetScreenshotTests {
    @get:Rule(order = 0)
    val clockRule = DemoClockRule()

    @get:Rule(order = 1)
    val composeTestRule = androidx.compose.ui.test.junit4.v2.createAndroidComposeRule<ComponentActivity>()

    @Test
    fun givenFilteringWidget_whenRenderedAcrossResponsiveSizesInLight_thenMatchesGolden() {
        captureSizes(dark = false, name = "Widget_Sizes_Light")
    }

    @Test
    fun givenFilteringWidget_whenRenderedAcrossResponsiveSizesInDark_thenMatchesGolden() {
        captureSizes(dark = true, name = "Widget_Sizes_Dark")
    }

    @Test
    fun givenRowWidget_whenRenderedAcrossStatesInLight_thenMatchesGolden() {
        captureStates(dark = false, name = "Widget_States_Light")
    }

    @Test
    fun givenRowWidget_whenRenderedAcrossStatesInDark_thenMatchesGolden() {
        captureStates(dark = true, name = "Widget_States_Dark")
    }

    private fun captureSizes(dark: Boolean, name: String) {
        val snapshot = filteringSnapshot(dark)
        val rendered = listOf(
            DpSize(76.dp, 76.dp),
            DpSize(164.dp, 76.dp),
            DpSize(340.dp, 76.dp),
            // A row in a phone's landscape home screen, with the small controls.
            DpSize(340.dp, 51.dp),
            // The tall layouts at the least size they are chosen for.
            DpSize(120.dp, 160.dp),
            DpSize(340.dp, 160.dp),
        ).map { size -> size to composeWidget(size, snapshot) }
        composeTestRule.captureForDevice("phone", DefaultTestDevices.PHONE.spec, name, darkMode = dark) {
            WidgetGallery(rendered)
        }
    }

    private fun captureStates(dark: Boolean, name: String) {
        val now = clockRule.now
        val filtering = filteringSnapshot(dark)
        val paused = filtering.copy(status = WidgetStatus.Paused, primaryAction = WidgetPrimaryAction.Resume)
        val other = WidgetSnapshot(themeMode = filtering.themeMode, useDynamicColor = false)
        // An indeterminate progress indicator is captured at whatever frame it reached: Updating and Starting are left out.
        val snapshots = listOf(
            filtering.copy(note = WidgetActionNote(WidgetPrimaryAction.Pause, failed = false, atEpochSeconds = now.epochSecond)),
            filtering.copy(note = WidgetActionNote(WidgetPrimaryAction.Pause, failed = true, atEpochSeconds = now.epochSecond)),
            paused.copy(resumeAtEpochSeconds = now.plusSeconds(3_600).epochSecond),
            other.copy(status = WidgetStatus.Stopped, primaryAction = WidgetPrimaryAction.StartVpn, method = FilterMethod.Vpn),
            other.copy(status = WidgetStatus.Failed, primaryAction = WidgetPrimaryAction.OpenApp, method = FilterMethod.Vpn),
            other.copy(status = WidgetStatus.NoApps, primaryAction = WidgetPrimaryAction.OpenApp, method = FilterMethod.Root),
            other.copy(status = WidgetStatus.Onboarding, primaryAction = WidgetPrimaryAction.OpenApp),
        )
        val rowSize = DpSize(340.dp, 72.dp)
        val rendered = snapshots.map { snapshot -> rowSize to composeWidget(rowSize, snapshot) }
        composeTestRule.captureForDevice("phone", DefaultTestDevices.PHONE.spec, name, darkMode = dark) {
            WidgetGallery(rendered)
        }
    }

    private fun filteringSnapshot(dark: Boolean): WidgetSnapshot {
        val now = clockRule.now
        return WidgetSnapshot(
            status = WidgetStatus.Filtering,
            primaryAction = WidgetPrimaryAction.Pause,
            method = FilterMethod.Vpn,
            blockedToday = 1_248L,
            week = listOf(1_820L, 2_410L, 1_390L, 2_960L, 2_150L, 1_710L, 1_248L),
            snapshotDate = now.atZone(ZoneOffset.UTC).toLocalDate().toString(),
            snapshotZone = ZoneOffset.UTC.id,
            capturedAtEpochSeconds = now.epochSecond,
            filteredApps = 12,
            filteringScope = FilteringScope.Chosen,
            themeMode = if (dark) ThemeMode.Dark else ThemeMode.Light,
            useDynamicColor = false,
        )
    }

    private fun composeWidget(size: DpSize, snapshot: WidgetSnapshot): RemoteViews = runBlocking {
        val now = clockRule.now
        GlanceRemoteViews().compose(composeTestRule.activity, size) {
            WidgetContent(appWidgetId = 1, snapshot = snapshot, now = now)
        }.remoteViews
    }
}

@Composable
private fun WidgetGallery(items: List<Pair<DpSize, RemoteViews>>) {
    Column(
        modifier = Modifier
            .background(MaterialTheme.colorScheme.surfaceContainerLow)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        items.forEach { (size, remoteViews) ->
            AndroidView(
                factory = { ctx ->
                    FrameLayout(ctx).apply {
                        addView(remoteViews.apply(ctx, this))
                    }
                },
                modifier = Modifier.size(size.width, size.height),
            )
        }
    }
}
