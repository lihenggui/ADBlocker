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
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import li.mercury.adblocker.core.designsystem.theme.ADBlockerTheme
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.DnsMode
import li.mercury.adblocker.core.model.ProxyConfig
import li.mercury.adblocker.core.model.ProxyMode
import li.mercury.adblocker.core.model.StealthConfig
import li.mercury.adblocker.core.model.UserscriptSummary
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class SettingsSheetsTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    @Test
    fun dnsSheetComposesInsideAdaptiveSheetWithoutNestedScrollCrash() {
        composeRule.setContent {
            ADBlockerTheme {
                DnsSheet(
                    current = DnsConfig(mode = DnsMode.Doh, server = "https://cloudflare-dns.com/dns-query"),
                    isRootMode = true,
                    onSave = {},
                    onDismiss = {},
                )
            }
        }
        composeRule.onNodeWithText("Cloudflare DoH").assertIsDisplayed()
    }

    @Test
    fun stealthSheetComposesInsideAdaptiveSheetWithoutNestedScrollCrash() {
        composeRule.setContent {
            ADBlockerTheme {
                StealthSheet(
                    current = StealthConfig(sendGpc = true),
                    onSave = {},
                    onDismiss = {},
                )
            }
        }
        composeRule.onNodeWithText("Save").assertIsDisplayed()
    }

    @Test
    fun userscriptsSheetComposesInsideAdaptiveSheetWithoutNestedScrollCrash() {
        composeRule.setContent {
            ADBlockerTheme {
                UserscriptsSheet(
                    scripts = listOf(
                        UserscriptSummary(
                            id = "demo",
                            name = "Demo Script",
                            version = "1.0",
                            description = "Cleans overlays",
                            enabled = true,
                            runAt = "document-end",
                            matchCount = 1,
                        ),
                    ),
                    busy = false,
                    onImport = {},
                    onToggle = { _, _ -> },
                    onRemove = {},
                    onDismiss = {},
                )
            }
        }
        composeRule.onNodeWithText("Demo Script (1.0)").assertIsDisplayed()
    }

    @Test
    fun proxySheetComposesInsideAdaptiveSheetWithoutNestedScrollCrash() {
        composeRule.setContent {
            ADBlockerTheme {
                ProxySheet(
                    current = ProxyConfig(mode = ProxyMode.Socks5, host = "127.0.0.1", port = 1080),
                    onSave = { _, _ -> },
                    onDismiss = {},
                )
            }
        }
        composeRule.onNodeWithText("SOCKS5").assertIsDisplayed()
    }
}
