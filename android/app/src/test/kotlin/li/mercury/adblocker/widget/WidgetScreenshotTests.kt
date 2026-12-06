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

/** Renders the real Glance RemoteViews across responsive sizes and protection states. */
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
    fun givenWideWidget_whenRenderedAcrossStatesInLight_thenMatchesGolden() {
        captureStates(dark = false, name = "Widget_States_Light")
    }

    @Test
    fun givenWideWidget_whenRenderedAcrossStatesInDark_thenMatchesGolden() {
        captureStates(dark = true, name = "Widget_States_Dark")
    }

    private fun captureSizes(dark: Boolean, name: String) {
        val snapshot = filteringSnapshot(dark)
        val rendered = listOf(
            DpSize(164.dp, 68.dp),
            DpSize(228.dp, 68.dp),
            DpSize(328.dp, 68.dp),
            DpSize(268.dp, 164.dp),
            DpSize(328.dp, 164.dp),
        ).map { size -> size to composeWidget(size, snapshot) }
        composeTestRule.captureForDevice("phone", DefaultTestDevices.PHONE.spec, name, darkMode = dark) {
            WidgetGallery(rendered)
        }
    }

    private fun captureStates(dark: Boolean, name: String) {
        val theme = if (dark) ThemeMode.Dark else ThemeMode.Light
        val now = clockRule.now
        val snapshots = listOf(
            WidgetSnapshot(
                status = WidgetStatus.Paused,
                primaryAction = WidgetPrimaryAction.Resume,
                method = FilterMethod.Vpn,
                themeMode = theme,
                useDynamicColor = false,
            ),
            WidgetSnapshot(
                status = WidgetStatus.Paused,
                primaryAction = WidgetPrimaryAction.Resume,
                method = FilterMethod.Vpn,
                resumeAtEpochSeconds = now.plusSeconds(3_600).epochSecond,
                themeMode = theme,
                useDynamicColor = false,
            ),
            WidgetSnapshot(
                status = WidgetStatus.NoApps,
                primaryAction = WidgetPrimaryAction.OpenApp,
                method = FilterMethod.Vpn,
                themeMode = theme,
                useDynamicColor = false,
            ),
            WidgetSnapshot(
                status = WidgetStatus.Stopped,
                primaryAction = WidgetPrimaryAction.StartVpn,
                method = FilterMethod.Vpn,
                themeMode = theme,
                useDynamicColor = false,
            ),
            WidgetSnapshot(
                status = WidgetStatus.Failed,
                primaryAction = WidgetPrimaryAction.OpenApp,
                method = FilterMethod.Vpn,
                themeMode = theme,
                useDynamicColor = false,
            ),
            WidgetSnapshot(
                status = WidgetStatus.Unavailable,
                primaryAction = WidgetPrimaryAction.OpenApp,
                method = FilterMethod.Root,
                themeMode = theme,
                useDynamicColor = false,
            ),
            WidgetSnapshot(
                status = WidgetStatus.Onboarding,
                primaryAction = WidgetPrimaryAction.OpenApp,
                method = FilterMethod.Vpn,
                themeMode = theme,
                useDynamicColor = false,
            ),
        )
        val widePreviewSize = DpSize(328.dp, 68.dp)
        val rendered = snapshots.map { snapshot -> widePreviewSize to composeWidget(widePreviewSize, snapshot) }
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
            snapshotDate = now.atZone(ZoneOffset.UTC).toLocalDate().toString(),
            snapshotZone = ZoneOffset.UTC.id,
            capturedAtEpochSeconds = now.epochSecond,
            filteredApps = 12,
            filteringScope = FilteringScope.Chosen,
            listsUpdatedEpochSeconds = now.minusSeconds(7_200).epochSecond,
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
