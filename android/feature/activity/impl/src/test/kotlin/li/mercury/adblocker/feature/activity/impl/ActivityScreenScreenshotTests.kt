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

package li.mercury.adblocker.feature.activity.impl

import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.DeviceConfigurationOverride
import androidx.compose.ui.test.FontScale
import androidx.compose.ui.test.assertHasClickAction
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.model.DecisionStage
import li.mercury.adblocker.core.model.DnsObservation
import li.mercury.adblocker.core.model.DnsOutcome
import li.mercury.adblocker.core.model.DnsTransport
import li.mercury.adblocker.core.model.LoadFailure
import li.mercury.adblocker.core.model.LocalAction
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.RuleCheckResult
import li.mercury.adblocker.core.model.RuleSource
import li.mercury.adblocker.core.model.TemporaryEntry
import li.mercury.adblocker.core.model.Verdict
import li.mercury.adblocker.core.screenshottesting.DefaultTestDevices
import li.mercury.adblocker.core.screenshottesting.DemoApp
import li.mercury.adblocker.core.screenshottesting.DemoClockRule
import li.mercury.adblocker.core.screenshottesting.DemoData
import li.mercury.adblocker.core.screenshottesting.captureForDevice
import li.mercury.adblocker.core.screenshottesting.captureMultiDevice
import li.mercury.adblocker.core.ui.appLabelArgument
import li.mercury.adblocker.core.ui.isolateLtr
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class ActivityScreenScreenshotTests {
    private val clock = DemoClockRule()
    private val composeTestRule = createAndroidComposeRule<ComponentActivity>()
    private val requestActions = RequestActionCallbacks(
        onTrust = {},
        onBlock = {},
        onBlockInApp = {},
        onAllow = {},
        onAllowInApp = {},
        onRemove = {},
        onForget = {},
    )

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(clock).around(composeTestRule)

    private fun capturePhone(name: String, darkMode: Boolean = false, body: @Composable () -> Unit) {
        composeTestRule.captureForDevice(if (darkMode) "phone_dark" else "phone", DefaultTestDevices.PHONE.spec, name, darkMode = darkMode, body = body)
    }

    private val state
        get() = ActivityUiState(
            events = DemoData.requests,
            recording = RecordingStatus.Stopped,
            apps = ReadState.Available(
                ActivityApps(
                    byKey = DemoData.entries.associate { it.appKey to it.app },
                    filtered = DemoData.entries.filter { it.isFiltered }.map { it.app },
                ),
            ),
            idle = ReadState.Available(false),
        )

    private fun lookup(id: Long, host: String, verdict: Verdict, dns: DnsObservation) = DemoData.requests.first().copy(id = id, verdict = verdict, host = host, url = null, page = null, kind = null, stage = DecisionStage.Dns, dns = dns)

    @Test
    fun givenDnsActivity_whenFiltered_thenResponsesAndFailuresAreDistinct() {
        val events = listOf(
            lookup(1, "ads.example", Verdict.HostBlocked, DnsObservation(DnsTransport.Udp, 1, DnsOutcome.Blocked, 0, 0)),
            lookup(2, "news.example", Verdict.DnsReply, DnsObservation(DnsTransport.Tcp, 28, DnsOutcome.Reply, 18, 3)),
            lookup(3, "metrics.example", Verdict.DnsFailed, DnsObservation(DnsTransport.Udp, 65, DnsOutcome.Failed, 1000, null)),
            lookup(4, "static.example", Verdict.DnsReply, DnsObservation(DnsTransport.Udp, 1, DnsOutcome.Truncated, 32, 0)),
        )
        capturePhone("DnsActivity") {
            Activity(state.copy(events = events, shown = events, verdict = VerdictFilter.Dns))
        }
    }

    @Test
    @Config(qualifiers = "zh-rCN")
    fun givenBlockedDnsAlias_whenShownInLargeType_thenExplainsTheBlockWithoutOfferingToAllowTheWrongName() {
        val event = lookup(1, "images.example", Verdict.HostBlocked, DnsObservation(DnsTransport.Udp, 28, DnsOutcome.AliasBlocked, 21, 0))
        capturePhone("DnsAlias_zh", darkMode = true) {
            DeviceConfigurationOverride(DeviceConfigurationOverride.FontScale(1.35f)) {
                Surface { RequestContent(event, RequestUiState(request = event, app = DemoApp.News.installedApp), requestActions) }
            }
        }
        composeTestRule.onNodeWithText(composeTestRule.activity.getString(R.string.feature_activity_temp_new)).assertDoesNotExist()
    }

    @Test
    fun givenMetadataUnavailable_whenRecordingIsShown_thenRequestsRemainVisible() {
        val unavailable = ReadState.Unavailable(LoadFailure.TimedOut)
        capturePhone("ActivityMetadataUnavailable") {
            Activity(state.copy(recording = RecordingStatus.Recording, apps = unavailable, idle = unavailable))
        }
    }

    @Test
    fun givenRequests_whenShownOnEachDevice_thenMatchesGolden() {
        composeTestRule.captureMultiDevice("Activity") { Activity(state) }
    }

    @Test
    @Config(qualifiers = "zh-rCN")
    fun givenRequests_whenShownInChinese_thenMatchesGolden() {
        composeTestRule.captureForDevice("phone_zh", DefaultTestDevices.PHONE.spec, "Activity") { Activity(state) }
    }

    @Test
    fun givenRecording_whenShownInDarkTheme_thenOffersToStop() {
        capturePhone("Activity", darkMode = true) { Activity(state.copy(recording = RecordingStatus.Recording)) }
        composeTestRule.onNodeWithContentDescription(composeTestRule.activity.getString(R.string.feature_activity_stop_recording)).assertHasClickAction()
    }

    @Test
    fun givenNothingYet_whenShown_thenOffersToStartRecording() {
        capturePhone("ActivityEmpty") { Activity(ActivityUiState()) }
        composeTestRule.onNodeWithContentDescription(composeTestRule.activity.getString(R.string.feature_activity_start_recording)).assertHasClickAction()
    }

    @Test
    fun givenBlockedRequest_whenOpened_thenNamesTheRuleAndOffersToAllowTheHost() {
        val event = DemoData.requests.first().copy(method = "POST", stage = DecisionStage.Request, generation = "def0")
        val rule = RuleCheckResult(generation = "def0", blocked = true, rule = "||adnet.example^\$third-party", source = RuleSource.List(DemoData.EASYLIST))
        capturePhone("Request") {
            RequestContent(event, RequestUiState(request = event, app = DemoApp.News.installedApp, rule = rule), requestActions)
        }
        composeTestRule.onNodeWithText(composeTestRule.activity.getString(R.string.feature_activity_allow_in_all_apps)).assertHasClickAction()
    }

    @Test
    @Config(qualifiers = "zh-rCN")
    fun givenChangedRules_whenAResponseIsTested_thenBothVerdictsRemainVisible() {
        val event = DemoData.requests.first().copy(
            verdict = Verdict.Blocked,
            method = "POST",
            stage = DecisionStage.Response,
            generation = "ab12",
        )
        val rule = RuleCheckResult(blocked = false, rule = null, source = null, generation = "de34")
        capturePhone("RequestChanged_zh", darkMode = true) {
            DeviceConfigurationOverride(DeviceConfigurationOverride.FontScale(1.4f)) {
                Surface {
                    RequestContent(event, RequestUiState(request = event, app = DemoApp.News.installedApp, rule = rule), requestActions)
                }
            }
        }
        val activity = composeTestRule.activity
        for (text in listOf(R.string.feature_activity_rules_changed, R.string.feature_activity_verdict_blocked, R.string.feature_activity_verdict_allowed)) {
            composeTestRule.onNodeWithText(activity.getString(text), substring = true).assertExists()
        }
    }

    @Test
    fun givenATemporaryDraft_whenDisplayed_thenItsProfileAndExactTargetAreVisible() {
        val event = allowedEvent.copy(profileSerial = 37, url = "https://" + allowedEvent.host + "/feed?token=hidden")
        val draft = checkNotNull(TemporaryDraft.from(event, DemoApp.News.installedApp.label))
        composeTestRule.captureMultiDevice("TemporaryDraft") {
            Box(Modifier.padding(18.dp), contentAlignment = Alignment.Center) {
                TemporaryContent(TemporaryPanel(draft = draft), {}, Modifier.widthIn(max = 420.dp))
            }
        }
        composeTestRule.onNodeWithText("37:", substring = true).assertExists()
        composeTestRule.onNodeWithText("token=", substring = true).assertDoesNotExist()
        composeTestRule.onNodeWithText(composeTestRule.activity.getString(R.string.feature_activity_temp_apply)).assertIsEnabled()
    }

    @Test
    @Config(qualifiers = "zh-rCN")
    fun givenTemporaryGrants_whenTextIsLarge_thenRevocationIsReachable() {
        val draft = checkNotNull(TemporaryDraft.from(allowedEvent.copy(url = "https://" + allowedEvent.host + "/feed"), null))
        val entry = TemporaryEntry("id", draft.app, draft.host, draft.mode, draft.path, 245_000)
        capturePhone("TemporaryList_zh", darkMode = true) {
            DeviceConfigurationOverride(DeviceConfigurationOverride.FontScale(1.4f)) {
                Box(Modifier.padding(16.dp)) { TemporaryContent(TemporaryPanel(entries = listOf(entry)), {}) }
            }
        }
        composeTestRule.onNodeWithText(composeTestRule.activity.getString(R.string.feature_activity_temp_revoke)).assertHasClickAction()
    }

    private fun editorDraft(): GuidedRule {
        val event = allowedEvent.copy(url = "https://" + allowedEvent.host + "/feed?type=ad&format=video&token=hidden")
        return checkNotNull(GuidedRule.from(event)).copy(pairs = setOf("type=ad"))
    }

    @Test
    fun givenADraft_whenShownOnEachDevice_thenItRequiresATestBeforeSaving() {
        val draft = editorDraft()
        composeTestRule.captureMultiDevice("GuidedRule") {
            Surface { GuidedRuleEditor(draft, DemoApp.News.installedApp.label, {}) }
        }
        val activity = composeTestRule.activity
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_save_rule)).assertIsNotEnabled()
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_test_draft)).assertIsEnabled()
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_show_rule)).performClick()
        composeTestRule.onNodeWithText("match-case", substring = true).assertExists()
        composeTestRule.onNodeWithText("token=", substring = true).assertDoesNotExist()
    }

    @Test
    @Config(qualifiers = "zh-rCN")
    fun givenAPassingDraft_whenShownInChinese_thenSaveIsAvailable() {
        val draft = editorDraft().copy(test = RuleTest.Matched, allow = true)
        capturePhone("GuidedRule_zh", darkMode = true) {
            DeviceConfigurationOverride(DeviceConfigurationOverride.FontScale(1.35f)) {
                Surface { GuidedRuleEditor(draft, DemoApp.News.installedApp.label, {}) }
            }
        }
        composeTestRule.onNodeWithText(composeTestRule.activity.getString(R.string.feature_activity_save_rule)).assertIsEnabled()
    }

    @Test
    fun givenAllowedRequest_whenOpened_thenOffersToBlockItsHostOrTrustTheSite() {
        capturePhone("RequestAllowed") { AllowedRequest() }
        val activity = composeTestRule.activity
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_block_in_all_apps)).assertHasClickAction()
        val site = checkNotNull(siteOf(allowedEvent.host))
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_trust_site, isolateLtr(site))).assertHasClickAction()
    }

    @Test
    fun givenBlockedByMyGlobalRule_whenOpened_thenOffersRemoveAllowInAppAndCopy() {
        val event = DemoData.requests.first { it.verdict == Verdict.Blocked }.copy(
            method = "POST",
            stage = DecisionStage.Response,
            action = LocalAction.Substitute,
            generation = "abcd",
        )
        val app = DemoApp.News.installedApp
        val rule = RuleCheckResult(blocked = true, rule = "||adnet.example^", source = RuleSource.UserRules, hasExceptionField = true, generation = "def0")
        capturePhone("RequestBlockedByMyRule") {
            RequestContent(event, RequestUiState(request = event, app = app, rule = rule), requestActions)
        }
        val activity = composeTestRule.activity
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_rules_changed)).assertExists()
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_test_rules), substring = true).assertHasClickAction()
        val appLabel = appLabelArgument(app.label, checkNotNull(event.identity.rulePackage))
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_remove_rule)).assertHasClickAction()
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_allow_in_app, appLabel)).assertHasClickAction()
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_copy)).assertHasClickAction()
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_allow_in_all_apps)).assertDoesNotExist()
    }

    @Test
    fun givenAllowedByMyException_whenOpened_thenShowsTheExceptionAndOffersRemoveTrustAndCopy() {
        val event = allowedEvent
        val exception = "@@||${event.host}^\$app=${event.packageName}"
        val rule = RuleCheckResult(
            blocked = false,
            rule = "||${event.host}^",
            source = RuleSource.List(DemoData.EASYLIST),
            exception = exception,
            exceptionSource = RuleSource.UserRules,
            hasExceptionField = true,
        )
        capturePhone("RequestAllowedByMyRule") {
            RequestContent(event, RequestUiState(request = event, app = DemoApp.News.installedApp, rule = rule), requestActions)
        }
        val activity = composeTestRule.activity
        composeTestRule.onNodeWithText(exception).assertExists()
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_remove_rule)).assertHasClickAction()
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_copy)).assertHasClickAction()
        val site = checkNotNull(siteOf(event.host))
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_trust_site, isolateLtr(site))).assertHasClickAction()
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_block_in_all_apps)).assertDoesNotExist()
    }

    @Test
    fun givenARuleFromAnImportedFile_whenTested_thenItsFileIsNamedBesideTheTitle() {
        val event = DemoData.requests.first()
        val rule = RuleCheckResult(blocked = true, rule = "||${event.host}^", source = RuleSource.List("local://ads-2.txt"))
        composeTestRule.setContent {
            RequestContent(event, RequestUiState(request = event, app = null, rule = rule, listTitle = "Ads"), requestActions)
        }
        composeTestRule.onNodeWithText("Ads").assertExists()
        composeTestRule.onNodeWithText("ads-2.txt").assertExists()
    }

    @Composable
    private fun AllowedRequest() {
        val event = allowedEvent
        RequestContent(event, RequestUiState(request = event, app = DemoApp.News.installedApp), requestActions)
    }

    private val allowedEvent
        get() = DemoData.requests.first { it.verdict == Verdict.Allowed && it.packageName == DemoApp.News.packageName }

    @Test
    fun givenBankRequest_whenOpened_thenSaysWhyItWasNotDecrypted() {
        val event = DemoData.requests.first { it.packageName == DemoApp.Bank.packageName }
        capturePhone("RequestPassed") {
            RequestContent(event, RequestUiState(request = event, app = DemoApp.Bank.installedApp), requestActions)
        }
        composeTestRule.onNodeWithText(composeTestRule.activity.getString(R.string.feature_activity_create_rule)).assertHasClickAction()
    }

    @Test
    fun givenHostBlocked_whenOpened_thenExplainsTheRefusalAndOffersToAllowTheHost() {
        capturePhone("RequestHostBlocked") { HostBlockedRequest() }
        val activity = composeTestRule.activity
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_allow_in_app, DemoApp.Puzzle.installedApp.label)).assertHasClickAction()
        composeTestRule.onNodeWithText(activity.getString(R.string.feature_activity_allow_in_all_apps)).assertHasClickAction()
    }

    @Composable
    private fun HostBlockedRequest() {
        val event = DemoData.requests.first { it.verdict == Verdict.HostBlocked }
        RequestContent(event, RequestUiState(request = event, app = DemoApp.Puzzle.installedApp), requestActions)
    }

    @Test
    fun givenAnAppsRequests_whenShownBesideItsPage_thenListsThem() {
        val events = DemoData.requests.filter { it.packageName == DemoApp.News.packageName }
        capturePhone("AppRequestsPane") { AppRequestsPane(AppRequestsUiState(app = DemoApp.News.installedApp, events = events), onOpenActivity = {}) }
    }

    @Composable
    private fun Activity(state: ActivityUiState) {
        ActivityScreen(state = state, selectedId = null, onVerdict = {}, onApp = {}, onStartRecording = {}, onStopRecording = {}, onOpenRequest = {}, onOpenSettings = {})
    }
}
