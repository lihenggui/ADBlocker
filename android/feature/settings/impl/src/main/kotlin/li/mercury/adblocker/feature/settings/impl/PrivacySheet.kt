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

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SegmentedListItem
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.StealthConfig
import li.mercury.adblocker.core.model.UserscriptSummary
import li.mercury.adblocker.core.ui.AdaptiveSheet
import li.mercury.adblocker.core.ui.FadeThrough
import li.mercury.adblocker.core.ui.SectionHeader
import li.mercury.adblocker.core.ui.SegmentedGroup
import li.mercury.adblocker.core.ui.SegmentedItem
import li.mercury.adblocker.core.ui.SegmentedToggleItem
import li.mercury.adblocker.core.ui.segmentedColors

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun ColumnScope.PrivacySettingsSection(
    stealth: ReadState<StealthConfig>,
    userscripts: ReadState<List<UserscriptSummary>>,
    busy: Boolean,
    onOpenStealth: () -> Unit,
    onOpenUserscripts: () -> Unit,
) {
    val stealthReady = stealth is ReadState.Available
    val stealthSummary = when (stealth) {
        ReadState.Pending -> stringResource(R.string.feature_settings_pinned_checking)

        is ReadState.Unavailable -> stringResource(R.string.feature_settings_pinned_unavailable)

        is ReadState.Available -> if (stealth.value.activeCount == 0) {
            stringResource(R.string.feature_settings_stealth_off)
        } else {
            stringResource(R.string.feature_settings_stealth_active, stealth.value.activeCount)
        }
    }
    val scriptsReady = userscripts is ReadState.Available
    val scriptsSummary = when (userscripts) {
        ReadState.Pending -> stringResource(R.string.feature_settings_pinned_checking)

        is ReadState.Unavailable -> stringResource(R.string.feature_settings_pinned_unavailable)

        is ReadState.Available -> if (userscripts.value.isEmpty()) {
            stringResource(R.string.feature_settings_userscripts_empty)
        } else {
            stringResource(R.string.feature_settings_userscripts_count, userscripts.value.count { it.enabled }, userscripts.value.size)
        }
    }
    SectionHeader(stringResource(R.string.feature_settings_privacy_section))
    SegmentedGroup(2) {
        SegmentedItem(
            index = 0,
            count = 2,
            headline = stringResource(R.string.feature_settings_stealth_title),
            supporting = { Text(stealthSummary) },
            leading = { Icon(AdbIcons.VisibilityOff, contentDescription = null, Modifier.size(20.dp)) },
            trailing = if (stealthReady) {
                { Icon(AdbIcons.ChevronRight, contentDescription = null) }
            } else {
                null
            },
            onClick = onOpenStealth.takeIf { stealthReady && !busy },
        )
        SegmentedItem(
            index = 1,
            count = 2,
            headline = stringResource(R.string.feature_settings_userscripts_title),
            supporting = { Text(scriptsSummary) },
            leading = { Icon(AdbIcons.Code, contentDescription = null, Modifier.size(20.dp)) },
            trailing = if (scriptsReady) {
                { Icon(AdbIcons.ChevronRight, contentDescription = null) }
            } else {
                null
            },
            onClick = onOpenUserscripts.takeIf { scriptsReady && !busy },
        )
    }
}

@Composable
internal fun StealthSheet(
    current: StealthConfig,
    onSave: (StealthConfig) -> Unit,
    onDismiss: () -> Unit,
) {
    var hideReferer by rememberSaveable(current) { mutableStateOf(current.hideReferer) }
    var stripParams by rememberSaveable(current) { mutableStateOf(current.stripTrackingParams) }
    var stripClientData by rememberSaveable(current) { mutableStateOf(current.stripClientData) }
    var sendGpc by rememberSaveable(current) { mutableStateOf(current.sendGpc) }
    var blockThirdPartyCookies by rememberSaveable(current) { mutableStateOf(current.blockThirdPartyCookies) }

    AdaptiveSheet(onDismiss = onDismiss, title = stringResource(R.string.feature_settings_stealth_title)) {
        Column(
            Modifier.padding(horizontal = 24.dp).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(
                stringResource(R.string.feature_settings_stealth_summary),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            StealthToggleGroup(
                items = listOf(
                    StealthItem(R.string.feature_settings_stealth_hide_referer, hideReferer) { hideReferer = it },
                    StealthItem(R.string.feature_settings_stealth_strip_params, stripParams) { stripParams = it },
                    StealthItem(R.string.feature_settings_stealth_strip_client_data, stripClientData) { stripClientData = it },
                    StealthItem(R.string.feature_settings_stealth_send_gpc, sendGpc) { sendGpc = it },
                    StealthItem(R.string.feature_settings_stealth_block_3p_cookies, blockThirdPartyCookies) { blockThirdPartyCookies = it },
                ),
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                TextButton(onClick = onDismiss) { Text(stringResource(R.string.feature_settings_cancel)) }
                Button(
                    onClick = {
                        onSave(
                            StealthConfig(
                                hideReferer = hideReferer,
                                stripTrackingParams = stripParams,
                                stripClientData = stripClientData,
                                sendGpc = sendGpc,
                                blockThirdPartyCookies = blockThirdPartyCookies,
                            ),
                        )
                        onDismiss()
                    },
                ) { Text(stringResource(R.string.feature_settings_dns_save)) }
            }
        }
    }
}

private data class StealthItem(val label: Int, val checked: Boolean, val onChange: (Boolean) -> Unit)

@Composable
private fun StealthToggleGroup(items: List<StealthItem>) {
    SegmentedGroup(items.size) { index ->
        val item = items[index]
        SegmentedToggleItem(
            index = index,
            count = items.size,
            headline = stringResource(item.label),
            headlineLines = 2,
            checked = item.checked,
            onCheckedChange = item.onChange,
            trailing = { SettingSwitch(item.checked) },
        )
    }
}

@Composable
internal fun UserscriptsSheet(
    scripts: List<UserscriptSummary>,
    busy: Boolean,
    onImport: () -> Unit,
    onToggle: (id: String, enabled: Boolean) -> Unit,
    onRemove: (id: String) -> Unit,
    onDismiss: () -> Unit,
) {
    AdaptiveSheet(onDismiss = onDismiss, title = stringResource(R.string.feature_settings_userscripts_title)) {
        Column(
            Modifier.padding(horizontal = 24.dp).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(
                stringResource(R.string.feature_settings_userscripts_summary),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            FilledTonalButton(onClick = onImport, enabled = !busy, modifier = Modifier.fillMaxWidth()) {
                Icon(AdbIcons.Add, contentDescription = null, Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.feature_settings_userscripts_import))
            }
            FadeThrough(scripts, kind = { it.isEmpty() }, label = "userscriptsList") { list ->
                if (list.isEmpty()) {
                    Text(
                        stringResource(R.string.feature_settings_userscripts_empty),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    SegmentedGroup(list.size) { index ->
                        UserscriptRow(index, list.size, list[index], busy, onToggle, onRemove)
                    }
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = onDismiss) { Text(stringResource(R.string.feature_settings_cancel)) }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun UserscriptRow(
    index: Int,
    count: Int,
    script: UserscriptSummary,
    busy: Boolean,
    onToggle: (id: String, enabled: Boolean) -> Unit,
    onRemove: (id: String) -> Unit,
) {
    val title = script.version?.let { "${script.name} ($it)" } ?: script.name
    val detail = script.description?.takeIf { it.isNotBlank() } ?: "${script.runAt} · ${script.matchCount}"
    SegmentedListItem(
        shapes = ListItemDefaults.segmentedShapes(index, count),
        colors = segmentedColors(),
        content = { Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        supportingContent = { Text(detail, maxLines = 2, overflow = TextOverflow.Ellipsis) },
        trailingContent = {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Switch(
                    checked = script.enabled,
                    enabled = !busy,
                    onCheckedChange = { onToggle(script.id, it) },
                    thumbContent = if (script.enabled) {
                        { Icon(AdbIcons.Check, contentDescription = null, Modifier.size(SwitchDefaults.IconSize)) }
                    } else {
                        null
                    },
                )
                IconButton(onClick = { onRemove(script.id) }, enabled = !busy) {
                    Icon(AdbIcons.Delete, contentDescription = stringResource(R.string.feature_settings_userscripts_remove))
                }
            }
        },
    )
}
