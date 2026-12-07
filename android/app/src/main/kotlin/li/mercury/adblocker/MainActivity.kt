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

package li.mercury.adblocker

import android.content.Intent
import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import androidx.hilt.lifecycle.viewmodel.compose.hiltViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation3.runtime.NavKey
import dagger.hilt.android.AndroidEntryPoint
import li.mercury.adblocker.core.designsystem.motion.rememberScreenTransitions
import li.mercury.adblocker.core.designsystem.theme.ADBlockerTheme
import li.mercury.adblocker.core.model.ThemeMode
import li.mercury.adblocker.feature.activity.api.navigation.ActivityNavKey
import li.mercury.adblocker.feature.apps.api.navigation.AppsNavKey
import li.mercury.adblocker.feature.onboarding.impl.OnboardingScreen
import li.mercury.adblocker.feature.overview.api.navigation.OverviewNavKey
import li.mercury.adblocker.ui.ADBlockerApp
import li.mercury.adblocker.widget.WidgetUpdater
import javax.inject.Inject

@AndroidEntryPoint
class MainActivity : ComponentActivity() {
    private val viewModel: MainActivityViewModel by viewModels()

    @Inject
    lateinit var widgetUpdater: WidgetUpdater

    private var requestedDestinationKey by mutableStateOf<String?>(null)

    override fun onStart() {
        super.onStart()
        viewModel.applyPendingSetup()
    }

    override fun onStop() {
        super.onStop()
        widgetUpdater.schedulePassiveRefresh()
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        if (requestedDestinationKey != null) {
            outState.putString(STATE_DESTINATION, requestedDestinationKey)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        destinationKeyFrom(intent)?.let { requestedDestinationKey = it }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        // The splash screen stays until the settings are read, so that the
        // first frame has the right colors and the right screen.
        installSplashScreen().setKeepOnScreenCondition { viewModel.userData.value == null }
        super.onCreate(savedInstanceState)
        requestedDestinationKey = if (savedInstanceState == null) {
            destinationKeyFrom(intent)
        } else {
            savedInstanceState.getString(STATE_DESTINATION)
        }
        enableEdgeToEdge()
        setContent {
            // Collection begins at STARTED, while the splash is still holding the first draw.
            val userData by viewModel.userData.collectAsStateWithLifecycle()
            val settings = userData ?: return@setContent
            val dark = when (settings.themeMode) {
                ThemeMode.System -> isSystemInDarkTheme()
                ThemeMode.Light -> false
                ThemeMode.Dark -> true
            }
            DisposableEffect(dark) {
                enableEdgeToEdge(
                    statusBarStyle = SystemBarStyle.auto(Color.TRANSPARENT, Color.TRANSPARENT) { dark },
                    navigationBarStyle = SystemBarStyle.auto(LIGHT_NAVIGATION_SCRIM, DARK_NAVIGATION_SCRIM) { dark },
                )
                onDispose {}
            }
            ADBlockerTheme(darkTheme = dark, useDynamicColor = settings.useDynamicColor) {
                // Onboarding is not a destination: there is nothing to go back
                // to from it, and nothing to return to it for. Leaving it is
                // a move between top-level places: one fades out, then the other in.
                val transitions = rememberScreenTransitions()
                AnimatedContent(
                    targetState = settings.onboardingDone,
                    transitionSpec = { transitions.topLevel },
                    label = "onboarding",
                ) { done ->
                    if (done) {
                        ADBlockerApp(
                            listPaneWide = settings.listPaneWide,
                            onListPaneWide = viewModel::setListPaneWide,
                            requestedDestination = destinationFor(requestedDestinationKey),
                            onHandleDestination = { requestedDestinationKey = null },
                        )
                    } else {
                        OnboardingScreen(viewModel = hiltViewModel())
                    }
                }
            }
        }
    }

    private fun destinationKeyFrom(intent: Intent?): String? = intent?.getStringExtra(EXTRA_DESTINATION)?.takeIf { destinationFor(it) != null }

    private fun destinationFor(key: String?): NavKey? = when (key) {
        DESTINATION_OVERVIEW -> OverviewNavKey
        DESTINATION_ACTIVITY -> ActivityNavKey
        DESTINATION_APPS -> AppsNavKey
        else -> null
    }

    companion object {
        const val EXTRA_DESTINATION = "li.mercury.adblocker.extra.DESTINATION"
        const val DESTINATION_OVERVIEW = "overview"
        const val DESTINATION_ACTIVITY = "activity"
        const val DESTINATION_APPS = "apps"

        private const val STATE_DESTINATION = "requested_destination"

        // Match the scrims used by Activity's default edge-to-edge styles.
        private val LIGHT_NAVIGATION_SCRIM = Color.argb(230, 255, 255, 255)
        private val DARK_NAVIGATION_SCRIM = Color.argb(128, 27, 27, 27)
    }
}
