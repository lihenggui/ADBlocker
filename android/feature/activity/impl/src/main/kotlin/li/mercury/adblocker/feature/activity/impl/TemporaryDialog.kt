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
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.BasicAlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.hilt.lifecycle.viewmodel.compose.hiltViewModel
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.TemporaryEntry
import li.mercury.adblocker.core.model.TemporaryIssue
import li.mercury.adblocker.core.model.TemporaryMode
import li.mercury.adblocker.core.ui.FadeThrough
import li.mercury.adblocker.core.ui.animatedRow
import li.mercury.adblocker.core.ui.isolateLtr
import li.mercury.adblocker.core.ui.profileAppLabel
import li.mercury.adblocker.core.ui.R as UiR

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun temporaryController(): TemporaryController {
    val controller = hiltViewModel<TemporaryViewModel>().controller
    val panel by controller.panel.collectAsStateWithLifecycle()
    LifecycleResumeEffect(controller) {
        controller.refreshManager()
        onPauseOrDispose {}
    }
    panel?.let { snapshot ->
        val lifecycle = LocalLifecycleOwner.current.lifecycle
        LaunchedEffect(snapshot, lifecycle) {
            lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) { controller.countdown(snapshot) }
        }
        BasicAlertDialog(onDismissRequest = { controller.act(TemporaryAction.Close) }) {
            TemporaryContent(snapshot, controller::act)
        }
    }
    return controller
}

@Composable
internal fun TemporaryContent(state: TemporaryPanel, act: (TemporaryAction) -> Unit, modifier: Modifier = Modifier) {
    Surface(modifier.fillMaxWidth(), shape = MaterialTheme.shapes.extraLarge) {
        FadeThrough(state, { it.draft != null }, label = "temporaryPanel") { panel ->
            if (panel.draft == null) {
                GrantedExceptions(panel, act)
            } else {
                Column(Modifier.verticalScroll(rememberScrollState()).padding(20.dp)) {
                    PanelHeader(R.string.feature_activity_temp_new, panel.busy, act)
                    TemporaryOptions(panel.draft, panel.busy, act)
                    TemporarySubmit(panel, act)
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun PanelHeader(title: Int, busy: Boolean, act: (TemporaryAction) -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Icon(AdbIcons.Schedule, null, tint = MaterialTheme.colorScheme.primary)
        Text(stringResource(title), style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f).semantics { heading() })
        if (busy) {
            LoadingIndicator(Modifier.size(48.dp))
        } else {
            IconButton(onClick = { act(TemporaryAction.Close) }) {
                Icon(AdbIcons.Close, stringResource(android.R.string.cancel))
            }
        }
    }
}

@Composable
private fun TemporaryOptions(draft: TemporaryDraft, busy: Boolean, act: (TemporaryAction) -> Unit) {
    Column {
        val app = draft.app
        val modes = listOfNotNull(
            TemporaryMode.AllowPath.takeIf { draft.path != null },
            TemporaryMode.AllowHost,
            TemporaryMode.SkipHttps.takeIf { draft.https },
        )
        Spacer(Modifier.height(12.dp))
        Surface(color = MaterialTheme.colorScheme.secondaryContainer, shape = MaterialTheme.shapes.large) {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(profileAppLabel(draft.label ?: app.packageName, app.packageName, app.profileSerial != null, app.isSharedGroup), style = MaterialTheme.typography.titleSmall)
                Text(isolateLtr(app.key), style = MaterialTheme.typography.bodySmall)
                FadeThrough(draft.grant().address ?: draft.host, { it }, label = "temporaryTarget") {
                    Text(isolateLtr(it), style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace))
                }
                if (app.isSharedGroup) Text(stringResource(R.string.feature_activity_temp_shared), style = MaterialTheme.typography.bodySmall)
            }
        }
        Column(Modifier.selectableGroup().padding(vertical = 8.dp)) {
            for (mode in modes) {
                val selected = mode == draft.mode
                Row(
                    Modifier.fillMaxWidth().selectable(selected, enabled = !busy, role = Role.RadioButton) {
                        act(TemporaryAction.Edit(draft.copy(mode = mode)))
                    }.padding(vertical = 12.dp, horizontal = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    RadioButton(selected, onClick = null, enabled = !busy)
                    Text(stringResource(mode.label()), style = MaterialTheme.typography.bodyLarge)
                }
            }
        }
        FadeThrough(draft.mode, { it }, label = "temporaryHelp") {
            val help = when (it) {
                TemporaryMode.AllowPath -> R.string.feature_activity_temp_path_help
                TemporaryMode.AllowHost -> R.string.feature_activity_temp_host_help
                TemporaryMode.SkipHttps -> R.string.feature_activity_temp_skip_help
            }
            Hint(stringResource(help))
        }
        Spacer(Modifier.height(16.dp))
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.selectableGroup()) {
            for (duration in listOf(5, 15, 60)) {
                val selected = duration == draft.minutes
                FilterChip(
                    selected = selected,
                    enabled = !busy,
                    onClick = { act(TemporaryAction.Edit(draft.copy(minutes = duration))) },
                    label = {
                        val spoken = minutes(duration)
                        Text(stringResource(R.string.feature_activity_temp_short_minutes, duration), Modifier.clearAndSetSemantics { contentDescription = spoken })
                    },
                    leadingIcon = if (selected) {
                        { Icon(AdbIcons.Check, null, Modifier.size(FilterChipDefaults.IconSize)) }
                    } else {
                        null
                    },
                )
            }
        }
    }
}

@Composable
private fun TemporarySubmit(state: TemporaryPanel, act: (TemporaryAction) -> Unit) {
    Column {
        Hint(stringResource(R.string.feature_activity_temp_lifetime))
        state.issue?.let {
            val message = when (it) {
                TemporaryIssue.Conflict -> R.string.feature_activity_temp_conflict
                TemporaryIssue.Inactive -> R.string.feature_activity_temp_inactive
                TemporaryIssue.Full -> R.string.feature_activity_temp_full
            }
            Text(stringResource(message), color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(top = 12.dp).semantics { liveRegion = LiveRegionMode.Polite })
            TextButton({ act(TemporaryAction.Manage) }) { Text(stringResource(R.string.feature_activity_temp_list)) }
        }
        Spacer(Modifier.height(12.dp))
        Button({ act(TemporaryAction.Apply) }, enabled = !state.busy, modifier = Modifier.fillMaxWidth()) {
            Text(stringResource(R.string.feature_activity_temp_apply))
        }
    }
}

@Composable
private fun GrantedExceptions(state: TemporaryPanel, act: (TemporaryAction) -> Unit) {
    val motion = MaterialTheme.motionScheme
    LazyColumn(contentPadding = PaddingValues(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        item(key = "header") { PanelHeader(R.string.feature_activity_temp_list, state.busy, act) }
        when {
            state.unavailable -> item {
                Text(stringResource(R.string.feature_activity_temp_unavailable), color = MaterialTheme.colorScheme.error, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                TextButton({ act(TemporaryAction.Manage) }) { Text(stringResource(UiR.string.core_ui_retry)) }
            }

            state.entries.isEmpty() && !state.busy -> item { Hint(stringResource(R.string.feature_activity_temp_empty)) }

            state.entries.isNotEmpty() -> item { Hint(stringResource(R.string.feature_activity_temp_lifetime)) }
        }
        items(state.entries, key = { it.id }) { entry ->
            GrantedRow(entry, state.busy, act, Modifier.animatedRow(this, motion))
        }
    }
}

@Composable
private fun GrantedRow(entry: TemporaryEntry, busy: Boolean, act: (TemporaryAction) -> Unit, modifier: Modifier = Modifier) {
    Surface(modifier.fillMaxWidth(), color = MaterialTheme.colorScheme.surfaceContainer, shape = MaterialTheme.shapes.large) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(stringResource(entry.mode.label()), style = MaterialTheme.typography.titleMedium)
            Text(isolateLtr(entry.address ?: entry.host), style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace))
            Hint(isolateLtr(entry.app.key))
            Text(
                stringResource(R.string.feature_activity_temp_left, minutes(((entry.remainingMs + 59_999) / 60_000).toInt())),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.primary,
            )
            TextButton({ act(TemporaryAction.Revoke(entry.id)) }, enabled = !busy, modifier = Modifier.align(Alignment.End)) {
                Text(stringResource(R.string.feature_activity_temp_revoke))
            }
        }
    }
}

@Composable
private fun Hint(text: String) {
    Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun minutes(count: Int) = pluralStringResource(UiR.plurals.core_ui_minutes, count, count)

private fun TemporaryMode.label() = when (this) {
    TemporaryMode.AllowPath -> R.string.feature_activity_temp_path
    TemporaryMode.AllowHost -> R.string.feature_activity_temp_host
    TemporaryMode.SkipHttps -> R.string.feature_activity_temp_skip
}
