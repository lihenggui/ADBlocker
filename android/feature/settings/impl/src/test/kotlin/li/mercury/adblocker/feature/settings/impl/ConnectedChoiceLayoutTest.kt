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

package li.mercury.adblocker.feature.settings.impl

import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasAnyDescendant
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import li.mercury.adblocker.core.designsystem.theme.ADBlockerTheme
import li.mercury.adblocker.core.model.DnsBlockMode
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.DnsMode
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.ThemeMode
import li.mercury.adblocker.core.ui.FilteringScopeChoice
import li.mercury.adblocker.core.ui.LocalSnackbarHostState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w360dp-h800dp-xhdpi")
class ConnectedChoiceLayoutTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    @Test
    fun givenCompact360dpPhone_whenAppearanceThemeChoiceRendered_thenLabelsFitWithoutOverflow() {
        composeRule.setContent {
            ADBlockerTheme {
                Column(Modifier.padding(horizontal = 16.dp)) {
                    AppearanceRows(
                        themeMode = ThemeMode.System,
                        dynamicColor = true,
                        onThemeMode = {},
                        onDynamicColor = {},
                    )
                }
            }
        }
        composeRule.onNodeWithText("System").assertNoVisualOverflow()
        composeRule.onNodeWithText("Light").assertNoVisualOverflow()
        composeRule.onNodeWithText("Dark").assertNoVisualOverflow()
    }

    @Test
    fun givenCompact360dpPhone_whenFilteringScopeChoiceRendered_thenAllThreeOptionsFitAndSwitch() {
        composeRule.setContent {
            ADBlockerTheme {
                var scope by remember { mutableStateOf(FilteringScope.Chosen) }
                Column(Modifier.padding(horizontal = 16.dp)) {
                    FilteringScopeChoice(selected = scope, onSelect = { scope = it })
                }
            }
        }
        composeRule.onNodeWithText("Chosen apps").assertNoVisualOverflow()
        composeRule.onNodeWithText("User apps").assertNoVisualOverflow()
        composeRule.onNodeWithText("All apps").assertNoVisualOverflow()

        composeRule.onNodeWithText("User apps").performClick()
        composeRule.onNodeWithText("Filters personal user-installed apps, including new installs. Exclude apps from the Apps page. Work apps still use individual selection.").assertIsDisplayed()

        composeRule.onNodeWithText("All apps").performClick()
        composeRule.onNodeWithText("Filters personal apps, including new installs. Exclude apps from the Apps page. Work apps still use individual selection.").assertIsDisplayed()
    }

    @Test
    @Config(qualifiers = "ja-w360dp-h800dp-xhdpi", fontScale = 1.5f)
    fun givenCompact360dpPhoneJapaneseLargeFont_whenAppearanceThemeChoiceRendered_thenSegmentsWrapWithEqualHeight() {
        composeRule.setContent {
            ADBlockerTheme {
                Column(Modifier.padding(horizontal = 16.dp)) {
                    AppearanceRows(
                        themeMode = ThemeMode.System,
                        dynamicColor = true,
                        onThemeMode = {},
                        onDynamicColor = {},
                    )
                }
            }
        }
        val systemLayout = composeRule.onNodeWithText("システムに合わせる").assertNoVisualOverflow()
        assertTrue("Long Japanese label should wrap across multiple lines", systemLayout.lineCount >= 2)
        assertTrue("Expected >= 1.5x font scale", systemLayout.layoutInput.density.fontScale >= 1.5f)
        composeRule.onNodeWithText("ライト").assertNoVisualOverflow()
        composeRule.onNodeWithText("ダーク").assertNoVisualOverflow()

        val systemHeight = radioButtonWithText("システムに合わせる").getUnclippedBoundsInRoot().height
        val lightHeight = radioButtonWithText("ライト").getUnclippedBoundsInRoot().height
        val darkHeight = radioButtonWithText("ダーク").getUnclippedBoundsInRoot().height
        assertEquals(systemHeight, lightHeight)
        assertEquals(systemHeight, darkHeight)
    }

    @Test
    fun givenCompact360dpPhone_whenDnsSettingsScreenRendered_thenLabelsFitAndExposeAccessibleNames() {
        val initial = DnsConfig(mode = DnsMode.System, blockResponse = DnsBlockMode.Nxdomain)
        composeRule.setContent {
            ADBlockerTheme {
                CompositionLocalProvider(LocalSnackbarHostState provides remember { SnackbarHostState() }) {
                    var draft by remember { mutableStateOf(DnsDraft.from(initial)) }
                    DnsSettingsScreen(
                        config = ReadState.Available(initial),
                        draft = draft,
                        isRootMode = true,
                        saving = false,
                        onEditDraft = { draft = it(draft) },
                        onSave = {},
                        onBack = {},
                    )
                }
            }
        }
        composeRule.onNodeWithText("System DNS").assertNoVisualOverflow()
        composeRule.onNodeWithText("DoT", useUnmergedTree = true).assertNoVisualOverflow()
        composeRule.onNodeWithText("DoH", useUnmergedTree = true).assertNoVisualOverflow()
        composeRule.onNodeWithText("0.0.0.0").performScrollTo().assertNoVisualOverflow()
        composeRule.onNodeWithText("NXDOMAIN").performScrollTo().assertNoVisualOverflow()
        composeRule.onNodeWithText("REFUSED").performScrollTo().assertNoVisualOverflow()

        composeRule.onNodeWithContentDescription("DNS-over-TLS").performScrollTo().assertIsDisplayed().performClick()
        composeRule.onNodeWithText("DoT", useUnmergedTree = true).assertNoVisualOverflow()
        composeRule.onNodeWithText("Encrypts DNS over TLS (port 853) with lower overhead").assertIsDisplayed()

        composeRule.onNodeWithContentDescription("DNS-over-HTTPS").performScrollTo().assertIsDisplayed().performClick()
        composeRule.onNodeWithText("DoH", useUnmergedTree = true).assertNoVisualOverflow()
        composeRule.onNodeWithText("Encrypts DNS over HTTPS; works reliably on public Wi-Fi").assertIsDisplayed()
    }

    @Test
    @Config(qualifiers = "w360dp-h800dp-xhdpi", fontScale = 1.5f)
    fun givenCompact360dpPhoneLargeFont_whenDnsSettingsScreenRendered_thenLabelsFitWithoutOverflow() {
        val initial = DnsConfig(mode = DnsMode.System, blockResponse = DnsBlockMode.Nxdomain)
        composeRule.setContent {
            ADBlockerTheme {
                CompositionLocalProvider(LocalSnackbarHostState provides remember { SnackbarHostState() }) {
                    var draft by remember { mutableStateOf(DnsDraft.from(initial)) }
                    DnsSettingsScreen(
                        config = ReadState.Available(initial),
                        draft = draft,
                        isRootMode = true,
                        saving = false,
                        onEditDraft = { draft = it(draft) },
                        onSave = {},
                        onBack = {},
                    )
                }
            }
        }
        val systemLayout = composeRule.onNodeWithText("System DNS").assertNoVisualOverflow()
        assertTrue("DNS screen should render at >= 1.5x font scale", systemLayout.layoutInput.density.fontScale >= 1.5f)
        composeRule.onNodeWithText("DoT", useUnmergedTree = true).assertNoVisualOverflow()
        composeRule.onNodeWithText("DoH", useUnmergedTree = true).assertNoVisualOverflow()
        composeRule.onNodeWithText("NXDOMAIN").performScrollTo().assertNoVisualOverflow()
    }

    private fun radioButtonWithText(text: String) = composeRule.onNode(
        SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.RadioButton) and
            hasAnyDescendant(hasText(text)),
        useUnmergedTree = true,
    )

    private fun SemanticsNodeInteraction.assertNoVisualOverflow(): TextLayoutResult {
        assertIsDisplayed()
        val results = mutableListOf<TextLayoutResult>()
        val action = fetchSemanticsNode().config[SemanticsActions.GetTextLayoutResult].action
        assertTrue("Text node exposes layout result", action?.invoke(results) == true && results.isNotEmpty())
        assertFalse("Text should not overflow visually", results.first().hasVisualOverflow)
        return results.first()
    }
}
