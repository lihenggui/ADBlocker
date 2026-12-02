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
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.DnsBlockMode
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.DnsMode
import li.mercury.adblocker.core.model.ProxyConfig
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.ui.AdaptiveSheet
import li.mercury.adblocker.core.ui.ConnectedChoice
import li.mercury.adblocker.core.ui.Reveal
import li.mercury.adblocker.core.ui.SectionHeader
import li.mercury.adblocker.core.ui.SegmentedGroup
import li.mercury.adblocker.core.ui.SegmentedItem
import li.mercury.adblocker.core.ui.SegmentedToggleItem

private data class DnsPreset(val label: String, val mode: DnsMode, val server: String, val bootstrap: String)

private val DNS_PRESETS = listOf(
    DnsPreset("Cloudflare DoH", DnsMode.Doh, "https://cloudflare-dns.com/dns-query", "1.1.1.1,1.0.0.1"),
    DnsPreset("Quad9 DoH", DnsMode.Doh, "https://dns.quad9.net/dns-query", "9.9.9.9,149.112.112.112"),
    DnsPreset("AdGuard DoH", DnsMode.Doh, "https://dns.adguard-dns.com/dns-query", "94.140.14.14,94.140.15.15"),
    DnsPreset("Google DoT", DnsMode.Dot, "dns.google", "8.8.8.8,8.8.4.4"),
)

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun ColumnScope.DnsSettingsSection(
    config: ReadState<DnsConfig>,
    busy: Boolean,
    onOpen: () -> Unit,
    proxyConfig: ReadState<ProxyConfig>? = null,
    onOpenProxy: () -> Unit = {},
    readContext: SettingReadContext = SettingReadContext(),
) {
    val ready = config is ReadState.Available
    val summary = settingReadSummary(config, readContext) { dns ->
        when (dns.mode) {
            DnsMode.System -> stringResource(R.string.feature_settings_dns_mode_system)
            DnsMode.Dot -> dns.server?.let { "DoT · $it" } ?: stringResource(R.string.feature_settings_dns_mode_dot)
            DnsMode.Doh -> dns.server?.let { "DoH · ${it.removePrefix("https://").substringBefore('/')}" } ?: stringResource(R.string.feature_settings_dns_mode_doh)
        }
    }
    val count = if (proxyConfig != null) 2 else 1
    SectionHeader(stringResource(R.string.feature_settings_dns_section))
    SegmentedGroup(count) { index ->
        when (index) {
            0 -> SegmentedItem(
                index = 0,
                count = count,
                headline = stringResource(R.string.feature_settings_dns_title),
                supporting = { Text(summary) },
                leading = { Icon(AdbIcons.Dns, contentDescription = null, Modifier.size(20.dp)) },
                trailing = if (ready) {
                    { Icon(AdbIcons.ChevronRight, contentDescription = null) }
                } else {
                    null
                },
                onClick = onOpen.takeIf { ready && !busy },
            )

            else -> ProxySettingsItem(
                index = 1,
                count = count,
                config = proxyConfig ?: ReadState.Pending,
                busy = busy,
                onOpen = onOpenProxy,
                readContext = readContext,
            )
        }
    }
}

@Composable
internal fun DnsSheet(
    current: DnsConfig,
    isRootMode: Boolean,
    onSave: (DnsConfig) -> Unit,
    onDismiss: () -> Unit,
) {
    var mode by rememberSaveable(current) { mutableStateOf(current.mode) }
    var lastEncryptedMode by rememberSaveable(current) {
        mutableStateOf(if (current.mode == DnsMode.Dot) DnsMode.Dot else DnsMode.Doh)
    }
    var server by rememberSaveable(current) { mutableStateOf(current.server.orEmpty()) }
    var bootstrap by rememberSaveable(current) { mutableStateOf(current.bootstrap.joinToString(",")) }
    var blockMode by rememberSaveable(current) { mutableStateOf(current.blockResponse) }
    var cname by rememberSaveable(current) { mutableStateOf(current.cnameUncloaking) }
    var blockDot853 by rememberSaveable(current) { mutableStateOf(current.blockDot853) }

    AdaptiveSheet(onDismiss = onDismiss, title = stringResource(R.string.feature_settings_dns_title)) {
        Column(
            Modifier.padding(horizontal = 24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            ConnectedChoice(
                options = DnsMode.entries,
                selected = mode,
                onSelect = {
                    mode = it
                    if (it != DnsMode.System) lastEncryptedMode = it
                },
                label = { stringResource(dnsModeChoiceLabel(it)) },
                optionContentDescription = {
                    if (it == DnsMode.System) null else stringResource(dnsModeLabel(it))
                },
            )
            Reveal(visible = mode != DnsMode.System) {
                val encryptedMode = if (mode != DnsMode.System) mode else lastEncryptedMode
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(
                        stringResource(dnsModeLabel(encryptedMode)),
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    DnsPresetsRow { preset ->
                        mode = preset.mode
                        lastEncryptedMode = preset.mode
                        server = preset.server
                        bootstrap = preset.bootstrap
                    }
                    DnsServerFields(encryptedMode, server, { server = it }, bootstrap, { bootstrap = it })
                }
            }
            DnsBlockModeChoice(blockMode) { blockMode = it }
            DnsToggleGroup(isRootMode, cname, { cname = it }, blockDot853, { blockDot853 = it })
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

private fun dnsModeLabel(mode: DnsMode) = when (mode) {
    DnsMode.System -> R.string.feature_settings_dns_mode_system
    DnsMode.Dot -> R.string.feature_settings_dns_mode_dot
    DnsMode.Doh -> R.string.feature_settings_dns_mode_doh
}

// Short protocol tags keep the 3-way choice unambiguous on compact phones;
// the full protocol name is exposed via semantics and shown below once selected.
private fun dnsModeChoiceLabel(mode: DnsMode) = when (mode) {
    DnsMode.System -> R.string.feature_settings_dns_mode_system
    DnsMode.Dot -> R.string.feature_settings_dns_mode_dot_short
    DnsMode.Doh -> R.string.feature_settings_dns_mode_doh_short
}

@Composable
private fun DnsPresetsRow(onPick: (DnsPreset) -> Unit) {
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        DNS_PRESETS.forEach { preset ->
            FilledTonalButton(onClick = { onPick(preset) }) { Text(preset.label) }
        }
    }
}

@Composable
private fun DnsServerFields(
    mode: DnsMode,
    server: String,
    onServer: (String) -> Unit,
    bootstrap: String,
    onBootstrap: (String) -> Unit,
) {
    val ltrMono = MaterialTheme.typography.bodyMedium.copy(
        fontFamily = FontFamily.Monospace,
        textDirection = TextDirection.Ltr,
        textAlign = TextAlign.Start,
    )
    val serverPlaceholder = if (mode == DnsMode.Dot) "dns.google" else "https://cloudflare-dns.com/dns-query"
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        OutlinedTextField(
            value = server,
            onValueChange = onServer,
            label = { Text(stringResource(R.string.feature_settings_dns_server_label)) },
            placeholder = { Text(serverPlaceholder) },
            textStyle = ltrMono,
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = bootstrap,
            onValueChange = onBootstrap,
            label = { Text(stringResource(R.string.feature_settings_dns_bootstrap_label)) },
            placeholder = { Text("1.1.1.1,1.0.0.1") },
            textStyle = ltrMono,
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun DnsBlockModeChoice(selected: DnsBlockMode, onSelect: (DnsBlockMode) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            stringResource(R.string.feature_settings_dns_block_mode),
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        ConnectedChoice(
            options = DnsBlockMode.entries,
            selected = selected,
            onSelect = onSelect,
            label = {
                when (it) {
                    DnsBlockMode.Zero -> "0.0.0.0"
                    DnsBlockMode.Nxdomain -> "NXDOMAIN"
                    DnsBlockMode.Refused -> "REFUSED"
                }
            },
        )
    }
}

@Composable
private fun DnsToggleGroup(
    isRootMode: Boolean,
    cname: Boolean,
    onCname: (Boolean) -> Unit,
    blockDot853: Boolean,
    onBlockDot853: (Boolean) -> Unit,
) {
    val count = if (isRootMode) 2 else 1
    SegmentedGroup(count) { index ->
        when (index) {
            0 -> SegmentedToggleItem(
                index = 0,
                count = count,
                headline = stringResource(R.string.feature_settings_dns_cname),
                headlineLines = 2,
                checked = cname,
                onCheckedChange = onCname,
                trailing = { SettingSwitch(cname) },
            )

            else -> SegmentedToggleItem(
                index = 1,
                count = count,
                headline = stringResource(R.string.feature_settings_dns_block_dot_853),
                headlineLines = 2,
                checked = blockDot853,
                onCheckedChange = onBlockDot853,
                trailing = { SettingSwitch(blockDot853) },
            )
        }
    }
}
