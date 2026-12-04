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

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.UserscriptSummary
import li.mercury.adblocker.core.ui.AdaptiveSheet
import li.mercury.adblocker.core.ui.FadeThrough
import li.mercury.adblocker.core.ui.MessageEffect
import li.mercury.adblocker.core.ui.Reveal
import li.mercury.adblocker.core.ui.SectionHeader
import li.mercury.adblocker.core.ui.SegmentedGroup
import li.mercury.adblocker.core.ui.segmentedColors

@Composable
fun UserscriptsSettingsScreen(
    onBack: () -> Unit,
    onOpenHttps: () -> Unit,
    viewModel: AdvancedSettingsViewModel,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    MessageEffect(viewModel.pendingMessages, viewModel::onMessageShown)
    val scriptImport = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri?.let(viewModel::importUserscript)
    }
    UserscriptsSettingsScreen(
        scripts = state.userscripts,
        urlFiltering = state.status.valueOrNull?.urlFiltering,
        cosmetic = state.status.valueOrNull?.cosmetic,
        needsVpnCertificate = state.needsVpnCertificate,
        importing = state.userscriptImporting,
        enablingPrerequisites = state.enablingPrerequisites,
        removingIds = state.removingUserscripts,
        readContext = state.readContext,
        onImport = { scriptImport.launch(arrayOf("application/javascript", "text/javascript", "text/plain", "*/*")) },
        onToggle = viewModel::setUserscriptEnabled,
        onRemove = viewModel::removeUserscript,
        onEnablePrerequisites = viewModel::enableUserscriptPrerequisites,
        onOpenHttps = onOpenHttps,
        onBack = onBack,
        modifier = modifier,
    )
}

@Composable
internal fun UserscriptsSettingsScreen(
    scripts: ReadState<List<UserscriptSummary>>,
    urlFiltering: Boolean?,
    cosmetic: Boolean?,
    needsVpnCertificate: Boolean,
    importing: Boolean,
    enablingPrerequisites: Boolean,
    removingIds: Set<String>,
    onImport: () -> Unit,
    onToggle: (id: String, enabled: Boolean) -> Unit,
    onRemove: (id: String) -> Unit,
    onEnablePrerequisites: () -> Unit,
    onOpenHttps: () -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    readContext: SettingReadContext = SettingReadContext(),
) {
    var selectedId by rememberSaveable { mutableStateOf<String?>(null) }
    LaunchedEffect(scripts) {
        val current = scripts.valueOrNull ?: return@LaunchedEffect
        if (selectedId != null && current.none { it.id == selectedId }) {
            selectedId = null
        }
    }
    val selectedScript = scripts.valueOrNull?.firstOrNull { it.id == selectedId && it.id !in removingIds }
    SettingsSubScreenScaffold(
        title = stringResource(R.string.feature_settings_userscripts_title),
        onBack = onBack,
        modifier = modifier,
    ) {
        FadeThrough(scripts, kind = { it::class }, label = "userscriptsScreen") { state ->
            val list = state.valueOrNull
            if (list == null) {
                SubScreenReadStatus(state, readContext)
            } else {
                UserscriptsContent(
                    scripts = list,
                    urlFiltering = urlFiltering,
                    cosmetic = cosmetic,
                    needsVpnCertificate = needsVpnCertificate,
                    importing = importing,
                    enablingPrerequisites = enablingPrerequisites,
                    removingIds = removingIds,
                    onImport = onImport,
                    onToggle = onToggle,
                    onInspect = { selectedId = it },
                    onEnablePrerequisites = onEnablePrerequisites,
                    onOpenHttps = onOpenHttps,
                )
            }
        }
    }
    if (selectedScript != null) {
        UserscriptDetailSheet(
            script = selectedScript,
            removing = selectedScript.id in removingIds,
            onRemove = {
                selectedId = null
                onRemove(selectedScript.id)
            },
            onDismiss = { selectedId = null },
        )
    }
}

@Composable
private fun UserscriptsContent(
    scripts: List<UserscriptSummary>,
    urlFiltering: Boolean?,
    cosmetic: Boolean?,
    needsVpnCertificate: Boolean,
    importing: Boolean,
    enablingPrerequisites: Boolean,
    removingIds: Set<String>,
    onImport: () -> Unit,
    onToggle: (id: String, enabled: Boolean) -> Unit,
    onInspect: (id: String) -> Unit,
    onEnablePrerequisites: () -> Unit,
    onOpenHttps: () -> Unit,
) {
    val bannerText = when {
        needsVpnCertificate -> R.string.feature_settings_userscripts_needs_certificate
        urlFiltering == false && cosmetic == false -> R.string.feature_settings_userscripts_needs_both
        urlFiltering == false -> R.string.feature_settings_userscripts_needs_url_filtering
        cosmetic == false -> R.string.feature_settings_userscripts_needs_cosmetic
        else -> null
    }
    Column {
        Spacer(Modifier.height(4.dp))
        Reveal(visible = bannerText != null) {
            bannerText?.let { text ->
                PrerequisiteNoticeBanner(
                    text = stringResource(text),
                    actionLabel = stringResource(
                        if (needsVpnCertificate) R.string.feature_settings_prereq_setup else R.string.feature_settings_prereq_turn_on,
                    ),
                    enabled = !enablingPrerequisites,
                    onAction = if (needsVpnCertificate) onOpenHttps else onEnablePrerequisites,
                )
            }
        }
        Text(
            text = stringResource(R.string.feature_settings_userscripts_summary),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 6.dp),
        )
        Spacer(Modifier.height(6.dp))
        FilledTonalButton(onClick = onImport, enabled = !importing, modifier = Modifier.fillMaxWidth()) {
            Icon(AdbIcons.Add, contentDescription = null, Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.feature_settings_userscripts_import))
        }
        FadeThrough(scripts, kind = { it.isEmpty() }, label = "userscriptsList") { list ->
            if (list.isEmpty()) {
                UserscriptsEmptyCard()
            } else {
                Column {
                    SectionHeader(stringResource(R.string.feature_settings_userscripts_installed), trailing = list.size.toString())
                    SegmentedGroup(list.size) { index ->
                        val script = list[index]
                        UserscriptRow(
                            index = index,
                            count = list.size,
                            script = script,
                            removing = script.id in removingIds,
                            onToggle = onToggle,
                            onInspect = onInspect,
                        )
                    }
                    Text(
                        text = stringResource(R.string.feature_settings_userscripts_tap_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.fillMaxWidth().padding(top = 18.dp, start = 12.dp, end = 12.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun UserscriptsEmptyCard() {
    Surface(
        shape = RoundedCornerShape(24.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        modifier = Modifier.fillMaxWidth().padding(top = 16.dp),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 24.dp, vertical = 28.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Surface(
                shape = RoundedCornerShape(topStart = 20.dp, topEnd = 28.dp, bottomEnd = 20.dp, bottomStart = 26.dp),
                color = MaterialTheme.colorScheme.secondaryContainer,
                contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                modifier = Modifier.size(56.dp),
            ) {
                Box(contentAlignment = Alignment.Center) {
                    Icon(AdbIcons.Code, contentDescription = null, modifier = Modifier.size(26.dp))
                }
            }
            Spacer(Modifier.height(4.dp))
            Text(
                text = stringResource(R.string.feature_settings_userscripts_empty),
                style = MaterialTheme.typography.titleMedium,
            )
            Text(
                text = stringResource(R.string.feature_settings_userscripts_empty_hint),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun UserscriptRow(
    index: Int,
    count: Int,
    script: UserscriptSummary,
    removing: Boolean,
    onToggle: (id: String, enabled: Boolean) -> Unit,
    onInspect: (id: String) -> Unit,
) {
    val meta = userscriptMetaSummary(script)
    val detail = script.description?.takeIf { it.isNotBlank() } ?: meta
    SegmentedListItem(
        selected = false,
        enabled = !removing,
        onClick = { onInspect(script.id) },
        shapes = ListItemDefaults.segmentedShapes(index, count),
        colors = segmentedColors(),
        content = {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    text = script.name,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                script.version?.takeIf { it.isNotBlank() }?.let { version ->
                    UserscriptVersionPill(version)
                }
            }
        },
        supportingContent = { Text(detail, maxLines = 2, overflow = TextOverflow.Ellipsis) },
        trailingContent = {
            Switch(
                checked = script.enabled,
                enabled = !removing,
                onCheckedChange = { onToggle(script.id, it) },
                thumbContent = if (script.enabled) {
                    { Icon(AdbIcons.Check, contentDescription = null, Modifier.size(SwitchDefaults.IconSize)) }
                } else {
                    null
                },
                modifier = Modifier.semantics { contentDescription = script.name },
            )
        },
    )
}

@Composable
private fun UserscriptVersionPill(version: String) {
    val label = if (version.startsWith('v', ignoreCase = true)) version else "v$version"
    Surface(
        shape = CircleShape,
        color = MaterialTheme.colorScheme.surfaceContainerHighest,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.widthIn(max = 88.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun UserscriptDetailSheet(
    script: UserscriptSummary,
    removing: Boolean,
    onRemove: () -> Unit,
    onDismiss: () -> Unit,
) {
    val title = script.version?.takeIf { it.isNotBlank() }?.let { "${script.name} ($it)" } ?: script.name
    AdaptiveSheet(onDismiss = onDismiss, title = title) {
        Column(
            modifier = Modifier.padding(horizontal = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            script.description?.takeIf { it.isNotBlank() }?.let { desc ->
                Text(
                    text = desc,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                UserscriptInfoChip(
                    pluralStringResource(R.plurals.feature_settings_userscripts_matches, script.matchCount, script.matchCount),
                )
                UserscriptInfoChip(userscriptTimingLabel(script.runAt))
            }
            FilledTonalButton(
                onClick = onRemove,
                enabled = !removing,
                colors = ButtonDefaults.filledTonalButtonColors(
                    containerColor = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                ),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Icon(AdbIcons.Delete, contentDescription = null, Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.feature_settings_userscripts_remove))
            }
        }
    }
}

@Composable
private fun UserscriptInfoChip(text: String) {
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.labelMedium,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
        )
    }
}

@Composable
private fun userscriptMetaSummary(script: UserscriptSummary): String {
    val matches = pluralStringResource(R.plurals.feature_settings_userscripts_matches, script.matchCount, script.matchCount)
    val timing = userscriptTimingLabel(script.runAt)
    return stringResource(R.string.feature_settings_state_detail, matches, timing)
}

@Composable
private fun userscriptTimingLabel(runAt: String): String = when (runAt) {
    "document-start" -> stringResource(R.string.feature_settings_userscripts_run_start)
    "document-idle" -> stringResource(R.string.feature_settings_userscripts_run_idle)
    else -> stringResource(R.string.feature_settings_userscripts_run_end)
}
