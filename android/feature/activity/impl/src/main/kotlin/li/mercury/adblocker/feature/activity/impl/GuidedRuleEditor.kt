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

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.ui.FadeThrough
import li.mercury.adblocker.core.ui.MaxContentWidth
import li.mercury.adblocker.core.ui.Reveal
import li.mercury.adblocker.core.ui.isolateLtr

@Composable
internal fun GuidedRuleEditor(
    draft: GuidedRule,
    appLabel: String?,
    onAction: (DraftAction) -> Unit,
    modifier: Modifier = Modifier,
) {
    val line = draft.line()
    Column(modifier.widthIn(max = MaxContentWidth).fillMaxWidth().navigationBarsPadding()) {
        Row(Modifier.padding(start = 8.dp, top = 4.dp, end = 24.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = { onAction(DraftAction.Close) }, enabled = !draft.saving) {
                Icon(AdbIcons.ArrowBack, contentDescription = stringResource(R.string.feature_activity_back))
            }
            Text(stringResource(R.string.feature_activity_create_rule), Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
        }
        Column(
            Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(horizontal = 24.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            RuleSubject(draft)
            Column {
                FieldLabel(stringResource(R.string.feature_activity_action))
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Option(stringResource(R.string.feature_activity_block), !draft.allow, !draft.saving) { onAction(DraftAction.Decision(false)) }
                    Option(stringResource(R.string.feature_activity_allow), draft.allow, !draft.saving) { onAction(DraftAction.Decision(true)) }
                }
            }
            ScopeOptions(draft, appLabel, onAction)
            MatchOptions(draft, onAction)
            if (line != null) Syntax(line)
            Hint(stringResource(R.string.feature_activity_persist))
        }
        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
        SubmitRule(draft, line != null, onAction)
    }
}

@Composable
private fun RuleSubject(draft: GuidedRule) {
    Surface(color = MaterialTheme.colorScheme.surfaceContainerHigh, shape = MaterialTheme.shapes.large, modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            val destination = draft.target?.takeIf { draft.usePath }?.address?.substringAfter("://")?.substringBefore('/') ?: draft.host
            Text(isolateLtr(destination), fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.titleMedium)
            FadeThrough(draft, { it.usePath to it.pairs }, label = "ruleSubject") { state ->
                val target = state.target?.takeIf { state.usePath }
                if (target == null) {
                    Hint(stringResource(R.string.feature_activity_domain))
                } else {
                    val scheme = target.address.substringBefore("://").uppercase()
                    val parameters = state.pairs.sorted().joinToString("&")
                    val suffix = if (parameters.isEmpty()) "" else "?$parameters"
                    val text = "$scheme · ${target.path}$suffix"
                    Text(isolateLtr(text), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.primary, fontFamily = FontFamily.Monospace)
                }
            }
        }
    }
}

@Composable
private fun ScopeOptions(draft: GuidedRule, label: String?, onAction: (DraftAction) -> Unit) {
    Column {
        FieldLabel(stringResource(R.string.feature_activity_scope))
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            draft.app?.let { app ->
                Option(label ?: isolateLtr(app), draft.audience == RuleAudience.Package, !draft.saving) {
                    onAction(DraftAction.Audience(RuleAudience.Package))
                }
            }
            Option(stringResource(R.string.feature_activity_all_filtered), draft.audience == RuleAudience.All, !draft.saving) {
                onAction(DraftAction.Audience(RuleAudience.All))
            }
        }
        when {
            draft.app == null -> Hint(stringResource(R.string.feature_activity_shared))
            draft.audience == RuleAudience.Package -> Hint(stringResource(R.string.feature_activity_profiles, isolateLtr(draft.app)))
        }
    }
}

@Composable
private fun MatchOptions(draft: GuidedRule, onAction: (DraftAction) -> Unit) {
    Column {
        FieldLabel(stringResource(R.string.feature_activity_match))
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Option(stringResource(R.string.feature_activity_domain), !draft.usePath, !draft.saving) { onAction(DraftAction.Path(false)) }
            if (draft.target != null) {
                Option(stringResource(R.string.feature_activity_path), draft.usePath, !draft.saving) { onAction(DraftAction.Path(true)) }
            }
        }
        if (draft.target == null) Hint(stringResource(R.string.feature_activity_no_path))
        Reveal(draft.usePath) {
            val target = draft.target ?: return@Reveal
            Column {
                Hint(stringResource(R.string.feature_activity_path_hint))
                if (target.pairs.isNotEmpty()) {
                    FieldLabel(stringResource(R.string.feature_activity_parameters, draft.pairs.size, MAX_SELECTED_PAIRS), Modifier.padding(top = 14.dp))
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        for (pair in target.pairs) {
                            val selected = pair in draft.pairs
                            Option(isolateLtr(pair), selected, !draft.saving && (selected || draft.pairs.size < MAX_SELECTED_PAIRS)) {
                                onAction(DraftAction.Parameter(pair))
                            }
                        }
                    }
                }
                if (target.omitted) Hint(stringResource(R.string.feature_activity_omitted))
            }
        }
    }
}

@Composable
private fun Option(label: String, selected: Boolean, enabled: Boolean, onClick: () -> Unit) {
    FilterChip(
        selected = selected,
        onClick = onClick,
        enabled = enabled,
        label = { Text(label) },
        leadingIcon = if (selected) {
            { Icon(AdbIcons.Check, contentDescription = null, Modifier.size(FilterChipDefaults.IconSize)) }
        } else {
            null
        },
    )
}

@Composable
private fun Syntax(line: String) {
    var expanded by remember { mutableStateOf(false) }
    val rotation by animateFloatAsState(if (expanded) 180f else 0f, MaterialTheme.motionScheme.defaultSpatialSpec(), label = "syntax")
    Column {
        TextButton(onClick = { expanded = !expanded }) {
            Icon(AdbIcons.Code, null, Modifier.size(ButtonDefaults.IconSize))
            Spacer(Modifier.width(ButtonDefaults.IconSpacing))
            Text(stringResource(if (expanded) R.string.feature_activity_hide_rule else R.string.feature_activity_show_rule), Modifier.weight(1f, fill = false))
            Icon(AdbIcons.ExpandMore, null, Modifier.rotate(rotation))
        }
        Reveal(expanded) {
            Surface(Modifier.fillMaxWidth(), shape = MaterialTheme.shapes.medium, color = MaterialTheme.colorScheme.surfaceContainerHigh) {
                SelectionContainer {
                    Text(isolateLtr(line), Modifier.padding(12.dp), fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyMedium)
                }
            }
        }
    }
}

@Composable
private fun Outcome(test: RuleTest) {
    val resource = when (test) {
        RuleTest.Matched -> R.string.feature_activity_match_ok
        RuleTest.Miss -> R.string.feature_activity_match_miss
        RuleTest.Failed -> R.string.feature_activity_test_failed
        RuleTest.SaveFailed -> R.string.feature_activity_failed
        RuleTest.Exists -> R.string.feature_activity_rule_exists
        else -> return
    }
    val ok = test == RuleTest.Matched || test == RuleTest.Exists
    Text(
        stringResource(resource),
        Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        style = MaterialTheme.typography.bodyMedium,
        color = if (ok) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.error,
    )
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun SubmitRule(draft: GuidedRule, available: Boolean, onAction: (DraftAction) -> Unit) {
    val testing = draft.test == RuleTest.Testing
    Column(Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 8.dp)) {
        FadeThrough(draft.test, { it }, label = "draftOutcome") { test -> Outcome(test) }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            FilledTonalButton(
                onClick = { onAction(DraftAction.Test) },
                enabled = available && !testing && !draft.saving && draft.test != RuleTest.Exists,
                modifier = Modifier.weight(1f).heightIn(min = 48.dp),
            ) {
                if (testing) LoadingIndicator(Modifier.size(ButtonDefaults.IconSize))
                Text(stringResource(R.string.feature_activity_test_draft))
            }
            Button(
                onClick = { onAction(DraftAction.Save) },
                enabled = draft.canSave,
                modifier = Modifier.weight(1f).heightIn(min = 48.dp),
            ) {
                if (draft.saving) LoadingIndicator(Modifier.size(ButtonDefaults.IconSize))
                Text(stringResource(R.string.feature_activity_save_rule))
            }
        }
    }
}

@Composable
private fun FieldLabel(text: String, modifier: Modifier = Modifier) {
    Text(text, modifier.semantics { heading() }, style = MaterialTheme.typography.titleSmall)
}

@Composable
private fun Hint(text: String) {
    Text(text, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
}
