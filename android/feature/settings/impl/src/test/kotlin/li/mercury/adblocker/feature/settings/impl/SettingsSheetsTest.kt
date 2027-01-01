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
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.width
import li.mercury.adblocker.core.designsystem.theme.ADBlockerTheme
import li.mercury.adblocker.core.model.DnsBlockMode
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.DnsMode
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.LoadFailure
import li.mercury.adblocker.core.model.ModuleState
import li.mercury.adblocker.core.model.PinnedHost
import li.mercury.adblocker.core.model.ProxyConfig
import li.mercury.adblocker.core.model.ProxyMode
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.StealthConfig
import li.mercury.adblocker.core.model.UserData
import li.mercury.adblocker.core.model.UserscriptSummary
import li.mercury.adblocker.core.ui.LocalSnackbarHostState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.time.Instant

@RunWith(RobolectricTestRunner::class)
class SettingsSheetsTest {
    @get:Rule
    val composeRule = createAndroidComposeRule<ComponentActivity>()

    @Test
    fun givenEncryptedDns_whenDnsSettingsScreenOpened_thenPresetsAndCollapsibleAdvancedWork() {
        val initial = DnsConfig(mode = DnsMode.Doh, server = "https://cloudflare-dns.com/dns-query", bootstrap = listOf("1.1.1.1", "1.0.0.1"))
        var saved: DnsConfig? = null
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
                        onSave = { saved = draft.buildConfig() },
                        onBack = {},
                    )
                }
            }
        }
        composeRule.onNodeWithText("Cloudflare · Fast").assertIsDisplayed()
        composeRule.onNodeWithText("Advanced options").performScrollTo().performClick()
        composeRule.onNodeWithText("NXDOMAIN").performScrollTo().performClick()
        composeRule.onNodeWithText("Save DNS settings").assertIsDisplayed().performClick()
        assertEquals("https://cloudflare-dns.com/dns-query", saved?.server)
        assertEquals(DnsBlockMode.Nxdomain, saved?.blockResponse)
    }

    @Test
    fun givenPendingDnsThenNonDefaultLoaded_whenDnsSettingsScreenBecomesAvailable_thenExpandsAdvancedSection() {
        var configState by mutableStateOf<ReadState<DnsConfig>>(ReadState.Pending)
        var draftState by mutableStateOf<DnsDraft?>(null)
        composeRule.setContent {
            ADBlockerTheme {
                CompositionLocalProvider(LocalSnackbarHostState provides remember { SnackbarHostState() }) {
                    DnsSettingsScreen(
                        config = configState,
                        draft = draftState,
                        isRootMode = true,
                        saving = false,
                        onEditDraft = { draftState = draftState?.let(it) },
                        onSave = {},
                        onBack = {},
                    )
                }
            }
        }
        val loaded = DnsConfig(mode = DnsMode.System, blockResponse = DnsBlockMode.Nxdomain)
        configState = ReadState.Available(loaded)
        draftState = DnsDraft.from(loaded)
        composeRule.onNodeWithText("NXDOMAIN").performScrollTo().assertIsDisplayed()
    }

    @Test
    fun givenStealthScreen_whenRecommendedClickedAndUrlFilteringOff_thenShowsBannerAndAppliesPreset() {
        var saved: Pair<StealthConfig, Boolean>? = null
        var enabledUrl = false
        composeRule.setContent {
            ADBlockerTheme {
                CompositionLocalProvider(LocalSnackbarHostState provides remember { SnackbarHostState() }) {
                    StealthSettingsScreen(
                        config = ReadState.Available(StealthConfig()),
                        urlFiltering = false,
                        needsVpnCertificate = false,
                        enablingPrerequisite = false,
                        onUpdate = { announce, transform -> saved = transform(StealthConfig()) to announce },
                        onEnableUrlFiltering = { enabledUrl = true },
                        onOpenHttps = {},
                        onBack = {},
                    )
                }
            }
        }
        composeRule.onNodeWithText("Turn on").assertIsDisplayed().performClick()
        assertTrue(enabledUrl)
        composeRule.onNodeWithText("Recommended").assertIsDisplayed().performClick()
        assertEquals(RECOMMENDED_STEALTH to true, saved)
    }

    @Test
    fun givenUserscriptsScreen_whenScriptRemovedAndReimported_thenDetailSheetDoesNotReopen() {
        val script = UserscriptSummary(
            id = "demo",
            name = "Demo Script",
            version = "1.0",
            description = "Cleans overlays",
            enabled = true,
            runAt = "document-end",
            matchCount = 2,
        )
        var scriptsState by mutableStateOf<ReadState<List<UserscriptSummary>>>(ReadState.Available(listOf(script)))
        var removedId: String? = null
        composeRule.setContent {
            ADBlockerTheme {
                CompositionLocalProvider(LocalSnackbarHostState provides remember { SnackbarHostState() }) {
                    UserscriptsSettingsScreen(
                        scripts = scriptsState,
                        urlFiltering = true,
                        cosmetic = false,
                        needsVpnCertificate = false,
                        importing = false,
                        enablingPrerequisites = false,
                        removingIds = emptySet(),
                        onImport = {},
                        onToggle = { _, _ -> },
                        onRemove = {
                            removedId = it
                            scriptsState = ReadState.Available(emptyList())
                        },
                        onEnablePrerequisites = {},
                        onOpenHttps = {},
                        onBack = {},
                    )
                }
            }
        }
        composeRule.onNodeWithText("Turn on page element hiding to run userscripts").assertIsDisplayed()
        composeRule.onNodeWithText("Demo Script").assertIsDisplayed().performClick()
        composeRule.onNodeWithText("2 include patterns").assertIsDisplayed()
        composeRule.onNodeWithText("Remove userscript").assertIsDisplayed().performClick()
        assertEquals("demo", removedId)

        // Reimporting with the same ID must not reopen the dismissed detail sheet.
        scriptsState = ReadState.Available(listOf(script))
        composeRule.onAllNodesWithText("Remove userscript").assertCountEquals(0)
    }

    @Test
    fun givenTheListOfRefusedHosts_whenItIsEmptiedAndAnotherIsRefused_thenItDoesNotOpenAgain() {
        val pin = PinnedHost("com.example.news", "news.example", Instant.EPOCH)
        var pinned by mutableStateOf<ReadState<List<PinnedHost>>>(ReadState.Available(listOf(pin)))
        composeRule.setContent {
            ADBlockerTheme {
                CompositionLocalProvider(LocalSnackbarHostState provides remember { SnackbarHostState() }) {
                    SettingsScreen(
                        state = SettingsUiState(UserData(filterMethod = FilterMethod.Root), ServiceInfo(module = ModuleState.Ready, pinned = pinned)),
                        onBack = {},
                        onThemeMode = {},
                        onDynamicColor = {},
                        onUpdateInterval = {},
                        onWifiOnly = {},
                        onShowSystemApps = {},
                        onUrlFiltering = {},
                        onExportLogs = {},
                    )
                }
            }
        }
        composeRule.onNodeWithText("Domains that reject the certificate").performScrollTo().performClick()
        composeRule.onNodeWithText("Forget all").assertIsDisplayed()

        // A failed read says nothing of the list.
        pinned = ReadState.Unavailable(LoadFailure.TimedOut)
        composeRule.onAllNodesWithText("Forget all").assertCountEquals(0)
        pinned = ReadState.Available(listOf(pin))
        composeRule.onNodeWithText("Forget all").assertIsDisplayed()

        pinned = ReadState.Available(emptyList())
        composeRule.onAllNodesWithText("Forget all").assertCountEquals(0)
        pinned = ReadState.Available(listOf(pin))
        composeRule.onAllNodesWithText("Forget all").assertCountEquals(0)
    }

    @Test
    @Config(qualifiers = "w320dp-h800dp-xhdpi", fontScale = 1.5f)
    fun givenCompactPhoneAndLongUserscriptVersion_whenRendered_thenScriptNameRetainsVisibleWidth() {
        val script = UserscriptSummary(
            id = "wide",
            name = "Helper",
            version = "WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW",
            enabled = true,
            runAt = "document-end",
            matchCount = 1,
        )
        composeRule.setContent {
            ADBlockerTheme {
                CompositionLocalProvider(LocalSnackbarHostState provides remember { SnackbarHostState() }) {
                    UserscriptsSettingsScreen(
                        scripts = ReadState.Available(listOf(script)),
                        urlFiltering = true,
                        cosmetic = true,
                        needsVpnCertificate = false,
                        importing = false,
                        enablingPrerequisites = false,
                        removingIds = emptySet(),
                        onImport = {},
                        onToggle = { _, _ -> },
                        onRemove = {},
                        onEnablePrerequisites = {},
                        onOpenHttps = {},
                        onBack = {},
                    )
                }
            }
        }
        val nameWidth = composeRule.onNodeWithText("Helper").assertIsDisplayed().getUnclippedBoundsInRoot().width
        assertTrue("Script name should retain readable width, got $nameWidth", nameWidth >= 40.dp)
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

    @Test
    fun pendingSettingsShowGenericLoadingCopy() {
        composeRule.setContent {
            ADBlockerTheme {
                Column {
                    DnsSettingsSection(
                        config = ReadState.Pending,
                        busy = false,
                        onOpen = {},
                        proxyConfig = ReadState.Pending,
                        onOpenProxy = {},
                    )
                    PrivacySettingsSection(
                        stealth = ReadState.Pending,
                        userscripts = ReadState.Pending,
                        busy = false,
                        onOpenStealth = {},
                        onOpenUserscripts = {},
                    )
                }
            }
        }
        composeRule.onAllNodesWithText("Loading…").assertCountEquals(4)
        composeRule.onAllNodesWithText("Checking domains…").assertCountEquals(0)
    }

    @Test
    fun outdatedModuleWaitingForRestartExplainsRestartRequired() {
        val context = SettingReadContext(module = ModuleState.NeedsRestart, stagedInManager = true)
        composeRule.setContent {
            ADBlockerTheme {
                Column {
                    DnsSettingsSection(
                        config = ReadState.Unavailable(LoadFailure.ModuleOutdated),
                        busy = false,
                        onOpen = {},
                        readContext = context,
                    )
                    PrivacySettingsSection(
                        stealth = ReadState.Unavailable(LoadFailure.ModuleOutdated),
                        userscripts = ReadState.Unavailable(LoadFailure.ModuleOutdated),
                        busy = false,
                        onOpenStealth = {},
                        onOpenUserscripts = {},
                        readContext = context,
                    )
                }
            }
        }
        composeRule.onAllNodesWithText("Restart the device to finish the update").assertCountEquals(3)
        composeRule.onAllNodesWithText("Domain list unavailable").assertCountEquals(0)
    }

    @Test
    fun outdatedMismatchedModuleAndGenericFailuresShowAccurateSummaries() {
        composeRule.setContent {
            ADBlockerTheme {
                Column {
                    DnsSettingsSection(
                        config = ReadState.Unavailable(LoadFailure.ModuleOutdated),
                        busy = false,
                        onOpen = {},
                        readContext = SettingReadContext(module = ModuleState.Mismatched),
                    )
                    PrivacySettingsSection(
                        stealth = ReadState.Unavailable(LoadFailure.Failed),
                        userscripts = ReadState.Unavailable(LoadFailure.NoRoot),
                        busy = false,
                        onOpenStealth = {},
                        onOpenUserscripts = {},
                    )
                }
            }
        }
        composeRule.onNodeWithText("Requires a running, up-to-date filtering service").assertIsDisplayed()
        composeRule.onNodeWithText("Unavailable").assertIsDisplayed()
        composeRule.onNodeWithText("Root access not detected").assertIsDisplayed()
        composeRule.onAllNodesWithText("Domain list unavailable").assertCountEquals(0)
    }

    @Test
    fun updatingRootModeShowsUpdatingSummary() {
        composeRule.setContent {
            ADBlockerTheme {
                Column {
                    DnsSettingsSection(
                        config = ReadState.Unavailable(LoadFailure.ModuleOutdated),
                        busy = false,
                        onOpen = {},
                        readContext = SettingReadContext(module = ModuleState.Mismatched, updating = true),
                    )
                }
            }
        }
        composeRule.onNodeWithText("Updating root mode…").assertIsDisplayed()
    }
}
