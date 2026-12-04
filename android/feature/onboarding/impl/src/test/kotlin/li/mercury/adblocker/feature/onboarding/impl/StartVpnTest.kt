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

package li.mercury.adblocker.feature.onboarding.impl

import androidx.activity.ComponentActivity
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import li.mercury.adblocker.core.designsystem.theme.ADBlockerTheme
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.FilteringScope
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import kotlin.test.assertEquals

@RunWith(RobolectricTestRunner::class)
@Config(qualifiers = "w420dp-h900dp")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class StartVpnTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    @Test
    fun givenAllAppsWithoutExplicitPicks_whenVpnInstallIsShown_thenOffersToStartFiltering() {
        val state = OnboardingUiState(
            method = FilterMethod.Vpn,
            step = OnboardingStep.Install,
            filteringScope = FilteringScope.All,
            picks = emptySet(),
        )
        var starts = 0
        compose.setContent {
            ADBlockerTheme {
                OnboardingScreen(
                    state = state,
                    onNext = {},
                    onBack = {},
                    onRetryChecks = {},
                    onAcknowledge = {},
                    onTogglePick = {},
                    onToggleList = {},
                    onRetryInstall = {},
                    onFinish = {},
                    onStartVpn = { starts++ },
                )
            }
        }

        val activity = compose.activity
        val start = hasText(activity.getString(R.string.feature_onboarding_step_start))
        val action = compose.onNode(start and hasClickAction())
        compose.onNode(start and !hasClickAction()).assertIsDisplayed()
        action.assertIsDisplayed()
        compose.onNodeWithText(activity.getString(R.string.feature_onboarding_start_text)).assertIsDisplayed()
        compose.onNodeWithText(activity.getString(R.string.feature_onboarding_grant_notifications)).assertIsDisplayed()
        compose.onNodeWithText(activity.getString(R.string.feature_onboarding_grant_vpn)).assertIsDisplayed()
        val lists = state.lists.count { it.value }
        compose.onNodeWithText(activity.resources.getQuantityString(R.plurals.feature_onboarding_step_lists, lists, lists)).assertIsDisplayed()
        compose.onNodeWithText(activity.getString(R.string.feature_onboarding_filter_later_title)).assertDoesNotExist()
        compose.onNodeWithText(activity.getString(R.string.feature_onboarding_save_setup)).assertDoesNotExist()

        action.performClick()
        compose.runOnIdle { assertEquals(1, starts) }
    }

    @Test
    fun givenUserAppsWithoutExplicitPicks_whenVpnInstallIsShown_thenOffersToStartFiltering() {
        val state = OnboardingUiState(
            method = FilterMethod.Vpn,
            step = OnboardingStep.Install,
            filteringScope = FilteringScope.User,
            picks = emptySet(),
        )
        var starts = 0
        compose.setContent {
            ADBlockerTheme {
                OnboardingScreen(
                    state = state,
                    onNext = {},
                    onBack = {},
                    onRetryChecks = {},
                    onAcknowledge = {},
                    onTogglePick = {},
                    onToggleList = {},
                    onRetryInstall = {},
                    onFinish = {},
                    onStartVpn = { starts++ },
                )
            }
        }

        val activity = compose.activity
        val action = compose.onNode(hasText(activity.getString(R.string.feature_onboarding_step_start)) and hasClickAction())
        action.assertIsDisplayed()
        action.performClick()
        compose.runOnIdle { assertEquals(1, starts) }
    }

    @Test
    fun givenBackgroundDownloadInVpnMode_whenDoneShown_thenFinishIsImmediatelyEnabled() {
        val state = OnboardingUiState(
            method = FilterMethod.Vpn,
            step = OnboardingStep.Install,
            picks = setOf("com.example.browser"),
            install = InstallState.Done(active = true, apps = 1, lists = ListsDownload.Downloading(0.4f)),
        )
        var finished = 0
        compose.setContent {
            ADBlockerTheme {
                OnboardingScreen(
                    state = state,
                    onNext = {},
                    onBack = {},
                    onRetryChecks = {},
                    onAcknowledge = {},
                    onTogglePick = {},
                    onToggleList = {},
                    onRetryInstall = {},
                    onFinish = { finished++ },
                )
            }
        }

        val activity = compose.activity
        compose.onNodeWithText(activity.getString(R.string.feature_onboarding_lists_downloading_text)).assertIsDisplayed()
        val finish = compose.onNodeWithText(activity.getString(R.string.feature_onboarding_finish))
        finish.assertIsEnabled()
        finish.performClick()
        compose.runOnIdle { assertEquals(1, finished) }
    }

    @Test
    fun givenBackgroundDownloadInRootMode_whenDoneShown_thenFinishIsImmediatelyEnabled() {
        val state = OnboardingUiState(
            method = FilterMethod.Root,
            step = OnboardingStep.Install,
            picks = setOf("com.example.browser"),
            install = InstallState.Done(active = true, apps = 1, lists = ListsDownload.Downloading(0.4f)),
        )
        var finished = 0
        compose.setContent {
            ADBlockerTheme {
                OnboardingScreen(
                    state = state,
                    onNext = {},
                    onBack = {},
                    onRetryChecks = {},
                    onAcknowledge = {},
                    onTogglePick = {},
                    onToggleList = {},
                    onRetryInstall = {},
                    onFinish = { finished++ },
                )
            }
        }

        val activity = compose.activity
        compose.onNodeWithText(activity.getString(R.string.feature_onboarding_lists_downloading_text)).assertIsDisplayed()
        val finish = compose.onNodeWithText(activity.getString(R.string.feature_onboarding_finish))
        finish.assertIsEnabled()
        finish.performClick()
        compose.runOnIdle { assertEquals(1, finished) }
    }
}
