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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import li.mercury.adblocker.core.designsystem.theme.ADBlockerTheme
import li.mercury.adblocker.core.model.CertificateOption
import li.mercury.adblocker.core.model.InstalledApp
import li.mercury.adblocker.core.model.PinnedHost
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import java.time.Instant

@RunWith(RobolectricTestRunner::class)
class PinnedPagesTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    private var rejecting by mutableStateOf(listOf("news", "shop", "mail"))
    private val asked = mutableListOf<Set<String>>()

    @Before
    fun show() = composeRule.setContent {
        ADBlockerTheme {
            Column {
                PinnedPages(
                    pinned = rejecting.map { PinnedHost(it, "$it.example", Instant.EPOCH) },
                    apps = rejecting.associateWith { InstalledApp(it, NAMES.getValue(it), icon = null, isSystem = false) },
                    certificates = rejecting.associateWith { CertificateOption(accepts = false) },
                    actions = PinnedActions(onAcceptCertificate = { asked += it }),
                    onDismiss = {},
                )
            }
        }
    }

    private fun open() = composeRule.onNodeWithText("Let apps accept the certificate").performClick()

    private fun assertInOrder(vararg names: String) {
        val tops = names.map { composeRule.onNodeWithText(it).getUnclippedBoundsInRoot().top }
        assertEquals(tops.sorted(), tops)
    }

    private fun assertOnHosts() {
        composeRule.onAllNodesWithText("Select all").assertCountEquals(0)
        composeRule.onNodeWithText("Forget all").assertIsDisplayed()
    }

    @Test
    fun givenSeveralApps_whenChoosing_thenNoneIsChosenAndOnlyTheChosenAreAskedFor() {
        open()
        composeRule.onNodeWithText("Request approval").assertIsNotEnabled()
        composeRule.onNodeWithText("Meadow").assertIsOff().performClick().assertIsOn()
        composeRule.onNodeWithText("Zephyr").performClick()

        composeRule.onNodeWithText("Request approval (2)").assertIsEnabled().performClick()

        assertEquals(listOf(setOf("news", "mail")), asked)
        assertOnHosts()
    }

    @Test
    fun givenAppsInAnotherOrder_whenChoosing_thenTheyAreListedByName() {
        open()

        assertInOrder("Atlas", "Meadow", "Zephyr")
    }

    @Test
    fun givenAppsInAnotherOrder_whenShown_thenTheirHostsAreListedByName() = assertInOrder("Atlas", "Meadow")

    @Test
    fun givenAnApp_whenChoosing_thenItsPackageIsShown() {
        open()

        composeRule.onNodeWithText("Zephyr").assertTextContains("mail")
    }

    @Test
    fun givenAskedApps_whenChoosingAgain_thenNoneIsChosen() {
        open()
        composeRule.onNodeWithText("Zephyr").performClick()
        composeRule.onNodeWithText("Request approval (1)").performClick()

        open()

        composeRule.onNodeWithText("Zephyr").assertIsOff()
    }

    @Test
    fun givenSelectAll_whenTappedTwice_thenAllAndThenNoneAreChosen() {
        open()
        composeRule.onNodeWithText("Atlas").performClick()
        composeRule.onNodeWithText("Select all")
            .assert(SemanticsMatcher.expectValue(SemanticsProperties.ToggleableState, ToggleableState.Indeterminate))
            .performClick()
            .assertIsOn()
        composeRule.onNodeWithText("Meadow").assertIsOn()

        composeRule.onNodeWithText("Select all").performClick().assertIsOff()
        composeRule.onNodeWithText("Atlas").assertIsOff()
        composeRule.onNodeWithText("Request approval").assertIsNotEnabled()
    }

    @Test
    fun givenAChosenApp_whenItLeavesTheList_thenItIsNotAskedFor() {
        open()
        composeRule.onNodeWithText("Select all").performClick()

        rejecting = listOf("news")
        composeRule.onNodeWithText("Request approval (1)").performClick()

        assertEquals(listOf(setOf("news")), asked)
        rejecting = listOf("news", "shop")
        open()
        composeRule.onNodeWithText("Atlas").assertIsOff()
    }

    @Test
    fun givenThePage_whenGoingBack_thenTheHostsAreShownAndTheChoiceIsKept() {
        open()
        composeRule.onNodeWithText("Meadow").performClick()
        composeRule.onNodeWithContentDescription("Back").performClick()
        assertOnHosts()

        open()
        composeRule.onNodeWithText("Meadow").assertIsOn()
        composeRule.runOnUiThread { composeRule.activity.onBackPressedDispatcher.onBackPressed() }
        assertOnHosts()
        assertEquals(emptyList<Set<String>>(), asked)
    }

    @Test
    fun givenThePage_whenNoAppIsLeft_thenItClosesForGood() {
        open()
        rejecting = emptyList()
        composeRule.onAllNodesWithText("Select all").assertCountEquals(0)

        rejecting = listOf("news", "shop")
        assertOnHosts()
    }

    @Test
    fun givenOneApp_whenShown_thenItsSwitchIsTheOnlyWay() {
        rejecting = listOf("news")

        composeRule.onAllNodesWithText("Let apps accept the certificate").assertCountEquals(0)
        composeRule.onNodeWithText("Forget all").assertIsDisplayed()
    }

    private companion object {
        /** Sorted differently from the packages. */
        val NAMES = mapOf("news" to "Meadow", "shop" to "Atlas", "mail" to "Zephyr")
    }
}
