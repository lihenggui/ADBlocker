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

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.data.FilterCatalog
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.RuleSource
import li.mercury.adblocker.core.model.Verdict
import li.mercury.adblocker.core.ui.FadeThrough
import li.mercury.adblocker.core.ui.isolateLtr

/** A local simulation. The verdict in the sheet header always belongs to the recording. */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun CurrentRules(state: RequestUiState, onTest: () -> Unit) {
    val request = state.request ?: return
    val modifier = Modifier.fillMaxWidth().padding(top = 12.dp)
    if (request.incomplete) {
        Text(stringResource(R.string.feature_activity_incomplete), modifier, style = MaterialTheme.typography.bodyMedium)
        return
    }
    if (!state.canCheck) return
    Column(modifier, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        FilledTonalButton(onClick = onTest, enabled = !state.ruleCheckPending) {
            Row(horizontalArrangement = Arrangement.spacedBy(ButtonDefaults.IconSpacing), verticalAlignment = Alignment.CenterVertically) {
                if (state.ruleCheckPending) {
                    LoadingIndicator(Modifier.size(ButtonDefaults.IconSize))
                } else {
                    Icon(AdbIcons.Science, contentDescription = null, Modifier.size(ButtonDefaults.IconSize))
                }
                val label = stringResource(R.string.feature_activity_test_rules)
                Text(if (request.url == null) label else label + " · " + isolateLtr(request.method ?: "GET"))
            }
        }
        FadeThrough(state, { it.rule to it.ruleCheckUnavailable }, label = "currentRules") { result ->
            if (result.rule != null || result.ruleCheckUnavailable) TestResult(result)
        }
    }
}

@Composable
private fun TestResult(state: RequestUiState) {
    Surface(
        modifier = Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
        shape = MaterialTheme.shapes.large,
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            val generation = state.request?.generation
            val result = state.rule
            if (result != null) {
                val verdict = when {
                    !result.blocked -> Verdict.Allowed
                    state.request?.url == null -> Verdict.HostBlocked
                    else -> Verdict.Blocked
                }
                val (icon, label) = verdictLook(verdict)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(icon, contentDescription = null, Modifier.size(20.dp), tint = MaterialTheme.colorScheme.primary)
                    Text(stringResource(R.string.feature_activity_test_result, stringResource(label)), style = MaterialTheme.typography.titleSmall)
                }
                if (generation != null && result.generation != null) {
                    val text = if (result.generation == generation) R.string.feature_activity_rules_same else R.string.feature_activity_rules_changed
                    Text(stringResource(text), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
                }
                state.displayedRule?.let { rule ->
                    SelectionContainer { Text(rule, style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace)) }
                    state.displayedRuleSource?.let { source ->
                        val name = when (source) {
                            RuleSource.UserRules -> stringResource(R.string.feature_activity_my_rules)
                            is RuleSource.List -> FilterCatalog.title(source.url, state.listTitle)
                        }
                        Text(name, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        val address = (source as? RuleSource.List)?.url?.removePrefix("local://")
                        if (address != null && address != name) {
                            SelectionContainer {
                                Text(address, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
            }
            if (state.ruleCheckUnavailable) {
                Text(stringResource(R.string.feature_activity_rule_unavailable), style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}
