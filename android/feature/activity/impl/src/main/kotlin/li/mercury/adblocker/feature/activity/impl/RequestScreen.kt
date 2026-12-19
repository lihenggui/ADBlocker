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

import android.content.ClipData
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.designsystem.motion.rememberScreenTransitions
import li.mercury.adblocker.core.model.DecisionStage
import li.mercury.adblocker.core.model.LocalAction
import li.mercury.adblocker.core.model.PassReason
import li.mercury.adblocker.core.model.RequestEvent
import li.mercury.adblocker.core.model.Verdict
import li.mercury.adblocker.core.ui.AppIcon
import li.mercury.adblocker.core.ui.AppSnackbarHost
import li.mercury.adblocker.core.ui.BundledExclusionsSheet
import li.mercury.adblocker.core.ui.LocalShowsDetailBesideList
import li.mercury.adblocker.core.ui.appLabelArgument
import li.mercury.adblocker.core.ui.formatClockTime
import li.mercury.adblocker.core.ui.isolateLtr
import li.mercury.adblocker.core.ui.profileAppLabel

/**
 * One request: in a modal bottom sheet over the list on phones, in the
 * detail pane beside it on wide screens. What decided, and what to do about
 * it, where the problem is seen.
 */
@Composable
fun RequestScreen(onClose: () -> Unit, viewModel: RequestViewModel, modifier: Modifier = Modifier) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    // Done in the sheet: close it. Beside the list, the pane stays.
    val beside = LocalShowsDetailBesideList.current
    LaunchedEffect(state.done, beside) { if (state.done && !beside) onClose() }
    // The request is kept in memory only: after the process ended it is gone.
    LaunchedEffect(state.gone) { if (state.gone) onClose() }
    val request = state.request ?: return
    val temporary = temporaryController()
    val draft by viewModel.draft.collectAsStateWithLifecycle()
    val bundled by viewModel.bundledExclusions.collectAsStateWithLifecycle()
    val transitions = rememberScreenTransitions()
    BackHandler(enabled = draft != null) { viewModel.edit(DraftAction.Close) }
    Box(modifier) {
        AnimatedContent(
            targetState = draft,
            contentKey = { it != null },
            transitionSpec = { if (targetState != null) transitions.forward else transitions.backward },
            label = "requestRule",
        ) { editor ->
            if (editor != null) {
                GuidedRuleEditor(editor, state.app?.label, viewModel::edit)
            } else {
                RequestContent(
                    request = request,
                    state = state,
                    actions = RequestActionCallbacks(
                        onFilterApp = viewModel::filterByApp,
                        onInspectBuiltIn = viewModel::openBundledExclusions,
                        onTest = viewModel::testCurrentRules,
                        onTrust = viewModel::trustSite,
                        onBlock = viewModel::blockHost,
                        onBlockInApp = viewModel::blockHostInApp,
                        onTemporary = {
                            TemporaryDraft.from(request, state.app?.label)?.let { temporary.act(TemporaryAction.Edit(it)) }
                        },
                        onCreate = { viewModel.edit(DraftAction.Open) },
                        onAllow = viewModel::allowHost,
                        onAllowInApp = viewModel::allowHostInApp,
                        onExcludeHttps = viewModel::excludeFromHttps,
                        onRemove = viewModel::removeRule,
                        onForget = viewModel::forgetPinned,
                    ),
                )
            }
        }
        AppSnackbarHost(Modifier.align(Alignment.BottomCenter))
    }
    if (bundled.open) {
        BundledExclusionsSheet(
            state = bundled.result,
            query = bundled.query,
            source = bundled.source,
            userExclusions = bundled.userExclusions,
            onQueryChange = viewModel::setBundledQuery,
            onSourceChange = viewModel::setBundledSource,
            onForceDecrypt = viewModel::forceDecryptHost,
            onRetryUserExclusions = viewModel::retryBundledExclusions,
            onDismiss = viewModel::closeBundledExclusions,
        )
    }
}

internal class RequestActionCallbacks(
    val onFilterApp: () -> Unit = {},
    val onInspectBuiltIn: () -> Unit = {},
    val onTest: () -> Unit = {},
    val onTrust: () -> Unit,
    val onBlock: () -> Unit,
    val onBlockInApp: () -> Unit,
    val onTemporary: () -> Unit = {},
    val onCreate: () -> Unit = {},
    val onAllow: () -> Unit,
    val onAllowInApp: () -> Unit,
    val onExcludeHttps: () -> Unit = {},
    val onRemove: () -> Unit,
    val onForget: () -> Unit,
)

@Composable
internal fun RequestContent(
    request: RequestEvent,
    state: RequestUiState,
    actions: RequestActionCallbacks,
    modifier: Modifier = Modifier,
) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    Column(modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 24.dp).padding(top = 8.dp, bottom = 24.dp).navigationBarsPadding()) {
        RequestVerdict(request)
        SelectionContainer {
            Column {
                Text(request.host, style = MaterialTheme.typography.headlineSmall.copy(fontFamily = FontFamily.Monospace), modifier = Modifier.padding(top = 16.dp))
                request.url?.let {
                    Text(it, style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace), color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        Spacer(Modifier.padding(top = 12.dp))
        RequestFacts(request, state, actions.onFilterApp)
        CurrentRules(state, actions.onTest)
        RequestActions(
            request = request,
            state = state,
            actions = actions,
            onCopy = {
                scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText(request.host, request.url ?: request.host))) }
            },
        )
    }
}

@Composable
private fun RequestVerdict(request: RequestEvent) {
    val (icon, label) = verdictLook(request.verdict, request.dns)
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, itemVerticalAlignment = Alignment.CenterVertically) {
        // The verdict on its own container: primary for a block, tertiary for
        // what was not decrypted, neutral for what was let through.
        val (pillContainer, pillContent) = when (request.verdict) {
            Verdict.Blocked, Verdict.HostBlocked -> MaterialTheme.colorScheme.primaryContainer to MaterialTheme.colorScheme.onPrimaryContainer
            Verdict.Passed -> MaterialTheme.colorScheme.tertiaryContainer to MaterialTheme.colorScheme.onTertiaryContainer
            Verdict.DnsFailed -> MaterialTheme.colorScheme.errorContainer to MaterialTheme.colorScheme.onErrorContainer
            Verdict.DnsReply, Verdict.Allowed -> MaterialTheme.colorScheme.surfaceContainerHighest to MaterialTheme.colorScheme.onSurfaceVariant
        }
        Surface(shape = MaterialTheme.shapes.small, color = pillContainer, contentColor = pillContent) {
            Row(Modifier.heightIn(min = 32.dp).padding(start = 8.dp, end = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(icon, contentDescription = null, Modifier.size(18.dp))
                Spacer(Modifier.width(6.dp))
                Text(stringResource(label), style = MaterialTheme.typography.labelLarge)
            }
        }
        Text(
            formatClockTime(LocalContext.current, request.time, includeSeconds = true),
            style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace, fontFeatureSettings = "tnum"),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun RequestFacts(request: RequestEvent, state: RequestUiState, onFilterApp: () -> Unit) {
    val reason = request.reason
    Fact(
        label = stringResource(R.string.feature_activity_app),
        onClick = onFilterApp,
        clickLabel = stringResource(R.string.feature_activity_filter_this_app),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            val label = state.app?.label ?: request.packageName.removePrefix("@")
            AppIcon(state.app, label, size = 24.dp)
            Text(
                profileAppLabel(label, request.packageName, request.profileSerial != null, request.packageName.startsWith('@')),
                modifier = Modifier.weight(1f),
            )
            Icon(AdbIcons.ChevronRight, contentDescription = null, Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    request.dns?.let {
        DnsFacts(it)
        return
    }
    DecisionFacts(request)
    request.kind?.let { Fact(stringResource(R.string.feature_activity_kind)) { Text(kindName(it)) } }
    request.page?.let { Fact(stringResource(R.string.feature_activity_page)) { Text(it, fontFamily = FontFamily.Monospace) } }
    request.matchedRule?.let { rule ->
        Fact(stringResource(R.string.feature_activity_rule)) {
            SelectionContainer { Text(rule, fontFamily = FontFamily.Monospace) }
        }
    }
    // Why a connection was refused whole, or handed on unread.
    when {
        request.verdict == Verdict.HostBlocked -> Fact(stringResource(R.string.feature_activity_why)) { Text(stringResource(R.string.feature_activity_reason_host_blocked)) }
        reason != null -> Fact(stringResource(R.string.feature_activity_why)) { Text(stringResource(reasonText(reason))) }
    }
}

@Composable
private fun DecisionFacts(request: RequestEvent) {
    val stage = when (request.stage) {
        DecisionStage.Dns -> R.string.feature_activity_dns
        DecisionStage.Connection -> R.string.feature_activity_connection
        DecisionStage.Request -> R.string.feature_activity_request
        DecisionStage.Response -> R.string.feature_activity_response
        null -> null
    }
    if (stage != null || request.method != null) {
        Fact(stringResource(R.string.feature_activity_stage)) {
            Text(listOfNotNull(request.method?.let(::isolateLtr), stage?.let { stringResource(it) }).joinToString(" · "))
        }
    }
    if (request.action != null || request.rewritten) {
        Fact(stringResource(R.string.feature_activity_action)) {
            if (request.rewritten) Text(stringResource(R.string.feature_activity_rewritten))
            when (request.action) {
                LocalAction.Temporary -> Text(stringResource(R.string.feature_activity_temp_applied))
                LocalAction.Redirect -> Text(stringResource(R.string.feature_activity_redirected))
                LocalAction.Substitute -> Text(stringResource(R.string.feature_activity_substituted))
                null -> Unit
            }
        }
    }
}

@Composable
private fun RequestActions(
    request: RequestEvent,
    state: RequestUiState,
    actions: RequestActionCallbacks,
    onCopy: () -> Unit,
) {
    val app = state.rulePackage?.let { appLabelArgument(state.app?.label ?: it, it) }
    FlowRow(Modifier.padding(top = 20.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (state.ruleToRemove != null) {
            FilledActionButton(AdbIcons.Delete, stringResource(R.string.feature_activity_remove_rule), actions.onRemove)
        }
        when (request.verdict) {
            Verdict.Blocked, Verdict.HostBlocked -> {
                if (state.allowHostInApp != null && app != null) {
                    FilledActionButton(AdbIcons.CheckCircle, stringResource(R.string.feature_activity_allow_in_app, app), actions.onAllowInApp)
                }
                if (state.allowHost != null && app != null) {
                    FilledTonalButton(onClick = actions.onAllow) { Text(stringResource(R.string.feature_activity_allow_in_all_apps)) }
                } else if (state.allowHost != null) {
                    FilledActionButton(AdbIcons.CheckCircle, stringResource(R.string.feature_activity_allow_host), actions.onAllow)
                }
            }

            Verdict.Allowed -> {
                if (state.canBlock) {
                    BlockActions(app, actions)
                }
                state.trustSite?.let { site ->
                    OutlinedButton(onClick = actions.onTrust) {
                        ActionLabel(AdbIcons.VerifiedUser, stringResource(R.string.feature_activity_trust_site, isolateLtr(site)))
                    }
                }
            }

            Verdict.DnsReply, Verdict.DnsFailed -> Unit

            Verdict.Passed -> {
                if (request.reason == PassReason.Pinned) {
                    FilledTonalButton(onClick = actions.onForget) { Text(stringResource(R.string.feature_activity_forget)) }
                }
                if (state.canInspectBundledExclusions) {
                    OutlinedButton(onClick = actions.onInspectBuiltIn) {
                        ActionLabel(AdbIcons.Security, stringResource(R.string.feature_activity_view_bundled_exclusions))
                    }
                }
            }
        }
        if (request.canOfferTemporary && exceptionHost(request.host) != null) {
            OutlinedButton(onClick = actions.onTemporary) {
                ActionLabel(AdbIcons.Schedule, stringResource(R.string.feature_activity_temp_new))
            }
        }
        if (state.canCreateRule) {
            OutlinedButton(onClick = actions.onCreate) {
                ActionLabel(AdbIcons.Tune, stringResource(R.string.feature_activity_create_rule))
            }
        }
        if (state.excludeHttpsHost != null) {
            OutlinedButton(onClick = actions.onExcludeHttps) {
                ActionLabel(AdbIcons.LockOpen, stringResource(R.string.feature_activity_exclude_https))
            }
        }
        OutlinedButton(onClick = onCopy) {
            ActionLabel(AdbIcons.ContentCopy, stringResource(R.string.feature_activity_copy))
        }
    }
}

@Composable
private fun BlockActions(app: String?, actions: RequestActionCallbacks) {
    if (app != null) {
        FilledActionButton(AdbIcons.Block, stringResource(R.string.feature_activity_block_in_app, app), actions.onBlockInApp)
        FilledTonalButton(onClick = actions.onBlock) { Text(stringResource(R.string.feature_activity_block_in_all_apps)) }
    } else {
        FilledActionButton(AdbIcons.Block, stringResource(R.string.feature_activity_block_host), actions.onBlock)
    }
}

@Composable
private fun FilledActionButton(icon: ImageVector, label: String, onClick: () -> Unit) {
    Button(onClick = onClick) { ActionLabel(icon, label) }
}

@Composable
private fun ActionLabel(icon: ImageVector, label: String) {
    Row(horizontalArrangement = Arrangement.spacedBy(ButtonDefaults.IconSpacing), verticalAlignment = Alignment.CenterVertically) {
        Icon(icon, contentDescription = null, Modifier.size(ButtonDefaults.IconSize))
        Text(label)
    }
}

@Composable
private fun Fact(
    label: String,
    onClick: (() -> Unit)? = null,
    clickLabel: String? = null,
    value: @Composable () -> Unit,
) {
    Column {
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        val rowModifier = if (onClick != null) {
            Modifier.fillMaxWidth().clip(MaterialTheme.shapes.small)
                .clickable(onClick = onClick, onClickLabel = clickLabel, role = Role.Button)
                .padding(vertical = 10.dp)
        } else {
            Modifier.fillMaxWidth().padding(vertical = 10.dp)
        }
        Row(rowModifier, verticalAlignment = Alignment.CenterVertically) {
            Text(label, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.width(96.dp))
            Column(Modifier.weight(1f)) {
                CompositionLocalProvider(LocalTextStyle provides MaterialTheme.typography.bodyMedium) { value() }
            }
        }
    }
}

private fun reasonText(reason: PassReason) = when (reason) {
    PassReason.Temporary -> R.string.feature_activity_temp_applied
    PassReason.Pinned -> R.string.feature_activity_reason_pinned
    PassReason.ExclusionsPending -> R.string.feature_activity_reason_exclusions_pending
    PassReason.DomainOnly -> R.string.feature_activity_reason_hosts_only
    PassReason.Excluded -> R.string.feature_activity_reason_excluded
    PassReason.Trusted -> R.string.feature_activity_reason_trusted
    PassReason.Sensitive -> R.string.feature_activity_reason_sensitive
    PassReason.NoName -> R.string.feature_activity_reason_no_name
    PassReason.Untrusted -> R.string.feature_activity_reason_untrusted
    PassReason.Unverified -> R.string.feature_activity_reason_unverified
    PassReason.Other -> R.string.feature_activity_reason_other
}
