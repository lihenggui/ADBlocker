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
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.height
import li.mercury.adblocker.core.designsystem.theme.ADBlockerTheme
import li.mercury.adblocker.core.model.DnsBlockMode
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.DnsMode
import li.mercury.adblocker.core.model.ThemeMode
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
    fun givenCompact360dpPhone_whenDnsSheetRendered_thenLabelsFitAndExposeAccessibleNames() {
        composeRule.setContent {
            ADBlockerTheme {
                DnsSheet(
                    current = DnsConfig(mode = DnsMode.System, blockResponse = DnsBlockMode.Nxdomain),
                    isRootMode = true,
                    onSave = {},
                    onDismiss = {},
                )
            }
        }
        composeRule.onNodeWithText("System DNS").assertNoVisualOverflow()
        composeRule.onNodeWithText("DoT", useUnmergedTree = true).assertNoVisualOverflow()
        composeRule.onNodeWithText("DoH", useUnmergedTree = true).assertNoVisualOverflow()
        composeRule.onNodeWithText("0.0.0.0").assertNoVisualOverflow()
        composeRule.onNodeWithText("NXDOMAIN").assertNoVisualOverflow()
        composeRule.onNodeWithText("REFUSED").assertNoVisualOverflow()

        composeRule.onNodeWithContentDescription("DNS-over-TLS").assertIsDisplayed().performClick()
        composeRule.onNodeWithText("DNS-over-TLS").assertIsDisplayed()
        composeRule.onNodeWithText("DoT", useUnmergedTree = true).assertNoVisualOverflow()

        composeRule.onNodeWithContentDescription("DNS-over-HTTPS").assertIsDisplayed().performClick()
        composeRule.onNodeWithText("DNS-over-HTTPS").assertIsDisplayed()
        composeRule.onNodeWithText("DoH", useUnmergedTree = true).assertNoVisualOverflow()
    }

    @Test
    @Config(qualifiers = "w360dp-h800dp-xhdpi", fontScale = 1.5f)
    fun givenCompact360dpPhoneLargeFont_whenDnsSheetRendered_thenLabelsFitWithoutOverflow() {
        composeRule.setContent {
            ADBlockerTheme {
                DnsSheet(
                    current = DnsConfig(mode = DnsMode.System, blockResponse = DnsBlockMode.Nxdomain),
                    isRootMode = true,
                    onSave = {},
                    onDismiss = {},
                )
            }
        }
        val systemLayout = composeRule.onNodeWithText("System DNS").assertNoVisualOverflow()
        assertTrue("Modal sheet should render at >= 1.5x font scale", systemLayout.layoutInput.density.fontScale >= 1.5f)
        composeRule.onNodeWithText("DoT", useUnmergedTree = true).assertNoVisualOverflow()
        composeRule.onNodeWithText("DoH", useUnmergedTree = true).assertNoVisualOverflow()
        composeRule.onNodeWithText("NXDOMAIN").assertNoVisualOverflow()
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
