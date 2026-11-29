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

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.DnsBlockMode
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.DnsMode
import li.mercury.adblocker.core.ui.AdaptiveSheet
import li.mercury.adblocker.core.ui.SectionHeader
import li.mercury.adblocker.core.ui.SegmentedGroup
import li.mercury.adblocker.core.ui.SegmentedItem

private data class DnsPreset(val label: String, val mode: DnsMode, val server: String, val bootstrap: String)

private val DNS_PRESETS = listOf(
    DnsPreset("Cloudflare DoH", DnsMode.Doh, "https://cloudflare-dns.com/dns-query", "1.1.1.1,1.0.0.1"),
    DnsPreset("Quad9 DoH", DnsMode.Doh, "https://dns.quad9.net/dns-query", "9.9.9.9,149.112.112.112"),
    DnsPreset("AdGuard DoH", DnsMode.Doh, "https://dns.adguard-dns.com/dns-query", "94.140.14.14,94.140.15.15"),
    DnsPreset("Google DoT", DnsMode.Dot, "dns.google", "8.8.8.8,8.8.4.4"),
)

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun ColumnScope.DnsSettingsSection(config: DnsConfig, busy: Boolean, onOpen: () -> Unit) {
    val summary = when (config.mode) {
        DnsMode.System -> stringResource(R.string.feature_settings_dns_mode_system)
        DnsMode.Dot -> config.server?.let { "DoT · $it" } ?: stringResource(R.string.feature_settings_dns_mode_dot)
        DnsMode.Doh -> config.server?.let { "DoH · ${it.removePrefix("https://").substringBefore('/')}" } ?: stringResource(R.string.feature_settings_dns_mode_doh)
    }
    SectionHeader(stringResource(R.string.feature_settings_dns_section))
    SegmentedGroup(1) {
        SegmentedItem(
            index = 0,
            count = 1,
            headline = stringResource(R.string.feature_settings_dns_title),
            supporting = { Text(summary) },
            leading = { Icon(AdbIcons.Dns, contentDescription = null, Modifier.size(20.dp)) },
            trailing = { Icon(AdbIcons.ChevronRight, contentDescription = null) },
            onClick = onOpen.takeIf { !busy },
        )
    }
}

@Composable
internal fun DnsSheet(
    current: DnsConfig,
    isRootMode: Boolean,
    onSave: (DnsConfig) -> Unit,
    onDismiss: () -> Unit,
) {
    var mode by rememberSaveable { mutableStateOf(current.mode) }
    var server by rememberSaveable { mutableStateOf(current.server.orEmpty()) }
    var bootstrap by rememberSaveable { mutableStateOf(current.bootstrap.joinToString(",")) }
    var blockMode by rememberSaveable { mutableStateOf(current.blockResponse) }
    var cname by rememberSaveable { mutableStateOf(current.cnameUncloaking) }
    var blockDot853 by rememberSaveable { mutableStateOf(current.blockDot853) }

    AdaptiveSheet(onDismiss = onDismiss, title = stringResource(R.string.feature_settings_dns_title)) {
        Column(
            Modifier.padding(horizontal = 24.dp).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            DnsModeChips(mode) { mode = it }
            if (mode != DnsMode.System) {
                DnsPresetsRow { preset ->
                    mode = preset.mode
                    server = preset.server
                    bootstrap = preset.bootstrap
                }
                DnsServerFields(server, { server = it }, bootstrap, { bootstrap = it })
            }
            DnsBlockModeChips(blockMode) { blockMode = it }
            DnsToggleRow(stringResource(R.string.feature_settings_dns_cname), cname) { cname = it }
            if (isRootMode) {
                DnsToggleRow(stringResource(R.string.feature_settings_dns_block_dot_853), blockDot853) { blockDot853 = it }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                TextButton(onClick = onDismiss) { Text(stringResource(R.string.feature_settings_cancel)) }
                Button(
                    onClick = {
                        val ips = bootstrap.split(',').map(String::trim).filter(String::isNotEmpty)
                        onSave(
                            DnsConfig(
                                mode = mode,
                                server = server.trim().ifEmpty { null }.takeIf { mode != DnsMode.System },
                                bootstrap = if (mode == DnsMode.System) emptyList() else ips,
                                blockResponse = blockMode,
                                cnameUncloaking = cname,
                                blockDot853 = blockDot853,
                            ),
                        )
                        onDismiss()
                    },
                    enabled = mode == DnsMode.System || server.isNotBlank(),
                ) { Text(stringResource(R.string.feature_settings_dns_save)) }
            }
        }
    }
}

@Composable
private fun DnsModeChips(selected: DnsMode, onSelect: (DnsMode) -> Unit) {
    Row(Modifier.horizontalScroll(rememberScrollState()).selectableGroup(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        DnsMode.entries.forEach { m ->
            val label = when (m) {
                DnsMode.System -> R.string.feature_settings_dns_mode_system
                DnsMode.Dot -> R.string.feature_settings_dns_mode_dot
                DnsMode.Doh -> R.string.feature_settings_dns_mode_doh
            }
            FilterChip(
                selected = selected == m,
                onClick = { onSelect(m) },
                label = { Text(stringResource(label)) },
                border = FilterChipDefaults.filterChipBorder(enabled = true, selected = selected == m, borderColor = MaterialTheme.colorScheme.outline),
                modifier = Modifier.semantics { role = Role.RadioButton },
            )
        }
    }
}

@Composable
private fun DnsPresetsRow(onPick: (DnsPreset) -> Unit) {
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        DNS_PRESETS.forEach { preset ->
            OutlinedButton(onClick = { onPick(preset) }) { Text(preset.label) }
        }
    }
}

@Composable
private fun DnsServerFields(server: String, onServer: (String) -> Unit, bootstrap: String, onBootstrap: (String) -> Unit) {
    val mono = MaterialTheme.typography.bodyLarge.copy(fontFamily = FontFamily.Monospace, textDirection = TextDirection.Ltr, textAlign = TextAlign.Left)
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        TextField(
            value = server,
            onValueChange = onServer,
            label = { Text(stringResource(R.string.feature_settings_dns_server_label)) },
            singleLine = true,
            textStyle = mono,
            modifier = Modifier.fillMaxWidth(),
        )
        TextField(
            value = bootstrap,
            onValueChange = onBootstrap,
            label = { Text(stringResource(R.string.feature_settings_dns_bootstrap_label)) },
            singleLine = true,
            textStyle = mono,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun DnsBlockModeChips(selected: DnsBlockMode, onSelect: (DnsBlockMode) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(stringResource(R.string.feature_settings_dns_block_mode), style = MaterialTheme.typography.labelLarge)
        Row(Modifier.horizontalScroll(rememberScrollState()).selectableGroup(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DnsBlockMode.entries.forEach { m ->
                val label = when (m) {
                    DnsBlockMode.Zero -> "0.0.0.0"
                    DnsBlockMode.Nxdomain -> "NXDOMAIN"
                    DnsBlockMode.Refused -> "REFUSED"
                }
                FilterChip(
                    selected = selected == m,
                    onClick = { onSelect(m) },
                    label = { Text(label) },
                    border = FilterChipDefaults.filterChipBorder(enabled = true, selected = selected == m, borderColor = MaterialTheme.colorScheme.outline),
                    modifier = Modifier.semantics { role = Role.RadioButton },
                )
            }
        }
    }
}

@Composable
private fun DnsToggleRow(label: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
        Text(label, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f).padding(end = 12.dp))
        Switch(checked = checked, onCheckedChange = onChange)
    }
}
