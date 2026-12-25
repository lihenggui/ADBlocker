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

package li.mercury.adblocker.ui

import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.adaptive.ExperimentalMaterial3AdaptiveApi
import androidx.compose.material3.adaptive.Posture
import androidx.compose.material3.adaptive.WindowAdaptiveInfo
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.window.core.layout.WindowSizeClass
import androidx.window.core.layout.computeWindowSizeClass
import li.mercury.adblocker.core.designsystem.theme.ADBlockerTheme
import li.mercury.adblocker.core.navigation.Navigator
import li.mercury.adblocker.core.navigation.rememberNavigationState
import li.mercury.adblocker.core.ui.AppSnackbarHost
import li.mercury.adblocker.core.ui.LocalHostsSnackbar
import li.mercury.adblocker.core.ui.LocalMessageScope
import li.mercury.adblocker.core.ui.LocalSnackbarHostState
import li.mercury.adblocker.core.ui.MessageEffect
import li.mercury.adblocker.core.ui.MessageQueue
import li.mercury.adblocker.core.ui.UiMessage
import li.mercury.adblocker.feature.activity.api.navigation.ActivityNavKey
import li.mercury.adblocker.feature.apps.api.navigation.AppsNavKey
import li.mercury.adblocker.feature.filters.api.navigation.FiltersNavKey
import li.mercury.adblocker.feature.overview.api.navigation.OverviewNavKey
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class SnackbarLifetimeTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val host = SnackbarHostState()
    private val messages = MessageQueue()
    private val screenPresent = mutableStateOf(true)
    private val text get() = compose.activity.getString(android.R.string.ok)
    private val action get() = compose.activity.getString(android.R.string.cancel)

    @Test
    fun givenAConfirmationFromTheCoveredPane_whenItCloses_thenOnlyTheFrontHostKeepsTheConfirmation() {
        showPanes()
        compose.runOnIdle { messages.show(UiMessage(android.R.string.ok)) }
        compose.onNodeWithText(text).assertExists()
        compose.runOnIdle {
            assertTrue(messages.pending.value.isEmpty())
            screenPresent.value = false
        }
        compose.onNodeWithText(text).assertExists()
    }

    @Test
    fun givenAnActionableSnackbar_whenItsScreenCloses_thenUndoIsDismissed() {
        var actions = 0
        showPanes()
        val message = UiMessage(android.R.string.ok, actionLabel = android.R.string.cancel) { actions++ }
        compose.runOnIdle { messages.show(message) }
        compose.onNodeWithText(action).performClick()
        compose.runOnIdle {
            assertEquals(1, actions)
            messages.show(message)
        }
        compose.onNodeWithText(action).assertExists()
        compose.runOnIdle { screenPresent.value = false }
        compose.runOnIdle {
            assertNull(host.currentSnackbarData)
            assertTrue(messages.pending.value.isEmpty())
            assertEquals(1, actions)
        }
    }

    @Test
    fun givenActivityOwnsTheUndo_whenTheSheetCloses_thenTheListCanStillUndo() {
        var actions = 0
        showPanes(messagesOwnedByList = true)
        compose.runOnIdle {
            messages.show(UiMessage(android.R.string.ok, actionLabel = android.R.string.cancel) { actions++ })
            screenPresent.value = false
        }
        compose.onNodeWithText(action).performClick()
        compose.runOnIdle {
            assertEquals(1, actions)
            assertTrue(messages.pending.value.isEmpty())
        }
    }

    @OptIn(ExperimentalMaterial3AdaptiveApi::class)
    @Test
    fun givenAConfirmation_whenAnotherTabIsOpened_thenItStillLeavesOnTime() {
        lateinit var navigator: Navigator
        compose.mainClock.autoAdvance = false
        compose.setContent {
            ADBlockerTheme(useDynamicColor = false) {
                val topLevelKeys = remember { TOP_LEVEL_DESTINATIONS.map { it.key }.toSet() }
                val state = rememberNavigationState(startKey = OverviewNavKey, topLevelKeys = topLevelKeys)
                navigator = remember(state) { Navigator(state) }
                ADBlockerShell(state, navigator, WindowAdaptiveInfo(WindowSizeClass.BREAKPOINTS_V2.computeWindowSizeClass(412, 915), Posture())) {
                    entry<OverviewNavKey> {
                        MessageEffect(messages.pending, messages::onMessageShown)
                        AppSnackbarHost()
                    }
                    entry<FiltersNavKey> { AppSnackbarHost() }
                    entry<AppsNavKey> {}
                    entry<ActivityNavKey> {}
                }
            }
        }
        messages.show(UiMessage(android.R.string.ok))
        compose.mainClock.advanceTimeBy(3_000)
        compose.onNodeWithText(text).assertExists()
        compose.runOnUiThread { navigator.navigate(FiltersNavKey) }
        compose.mainClock.advanceTimeBy(500)
        compose.onNodeWithText(text).assertExists()
        compose.mainClock.advanceTimeBy(1_500)
        compose.onNodeWithText(text).assertDoesNotExist()
    }

    private fun showPanes(messagesOwnedByList: Boolean = false) {
        compose.setContent {
            ADBlockerTheme(useDynamicColor = false) {
                CompositionLocalProvider(
                    LocalSnackbarHostState provides host,
                    LocalMessageScope provides rememberCoroutineScope(),
                ) {
                    Box {
                        if (screenPresent.value) {
                            CompositionLocalProvider(LocalHostsSnackbar provides false) {
                                if (!messagesOwnedByList) MessageEffect(messages.pending, messages::onMessageShown)
                                AppSnackbarHost()
                            }
                        }
                        if (messagesOwnedByList) MessageEffect(messages.pending, messages::onMessageShown)
                        AppSnackbarHost()
                    }
                }
            }
        }
    }
}
