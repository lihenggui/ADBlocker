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
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.ProxyConfig
import li.mercury.adblocker.core.model.ProxyMode
import li.mercury.adblocker.core.model.ProxyPasswordUpdate
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.ui.AdaptiveSheet
import li.mercury.adblocker.core.ui.ConnectedChoice
import li.mercury.adblocker.core.ui.ExpandChevron
import li.mercury.adblocker.core.ui.Reveal
import li.mercury.adblocker.core.ui.SegmentedGroup
import li.mercury.adblocker.core.ui.SegmentedItem
import li.mercury.adblocker.core.ui.SegmentedToggleItem

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun ColumnScope.ProxySettingsRow(
    config: ReadState<ProxyConfig>,
    busy: Boolean,
    onOpen: () -> Unit,
) {
    val ready = config is ReadState.Available
    val summary = when (config) {
        ReadState.Pending -> stringResource(R.string.feature_settings_pinned_checking)

        is ReadState.Unavailable -> stringResource(R.string.feature_settings_pinned_unavailable)

        is ReadState.Available -> when (config.value.mode) {
            ProxyMode.Off -> stringResource(R.string.feature_settings_proxy_mode_off)
            ProxyMode.Socks5 -> "SOCKS5 · ${config.value.host.orEmpty()}:${config.value.port}"
            ProxyMode.Http -> "HTTP · ${config.value.host.orEmpty()}:${config.value.port}"
        }
    }
    SegmentedGroup(1, Modifier.padding(top = 8.dp)) {
        SegmentedItem(
            index = 0,
            count = 1,
            headline = stringResource(R.string.feature_settings_proxy_title),
            supporting = { Text(summary) },
            leading = { Icon(AdbIcons.VpnLock, contentDescription = null, Modifier.size(20.dp)) },
            trailing = if (ready) {
                { Icon(AdbIcons.ChevronRight, contentDescription = null) }
            } else {
                null
            },
            onClick = onOpen.takeIf { ready && !busy },
        )
    }
}

private class ProxyFormState(
    val current: ProxyConfig,
    initialMode: ProxyMode,
    initialHost: String,
    initialPort: String,
    initialUser: String,
    initialBypass: String,
    initialUdpFallback: Boolean,
    initialShowMore: Boolean,
) {
    var mode by mutableStateOf(initialMode)
    var host by mutableStateOf(initialHost)
    var portText by mutableStateOf(initialPort)
    var username by mutableStateOf(initialUser)
    var usernameEdited by mutableStateOf(false)
    var password by mutableStateOf("")
    var clearPassword by mutableStateOf(false)
    var bypass by mutableStateOf(initialBypass)
    var udpFallback by mutableStateOf(initialUdpFallback)
    var showMore by mutableStateOf(initialShowMore)

    val parsedPort: Int? get() = portText.trim().toIntOrNull()
    val endpointChanged: Boolean
        get() = mode != current.mode || host.trim() != current.host.orEmpty() || (parsedPort ?: 0) != current.port
    val effectiveUser: String get() = if (endpointChanged && !usernameEdited) "" else username
    val hasSavedPassword: Boolean get() = current.hasPassword && !clearPassword && !endpointChanged
    val valid: Boolean
        get() = mode == ProxyMode.Off || (host.isNotBlank() && parsedPort != null && parsedPort in 1..65535)

    fun buildSave(): Pair<ProxyConfig, ProxyPasswordUpdate> = buildProxySave(
        current,
        mode,
        host,
        parsedPort,
        effectiveUser,
        password,
        clearPassword || endpointChanged,
        bypass,
        udpFallback,
    )
}

@Composable
internal fun ProxySheet(
    current: ProxyConfig,
    onSave: (ProxyConfig, ProxyPasswordUpdate) -> Unit,
    onDismiss: () -> Unit,
) {
    // Keep draft password in memory only; never persist secrets in Android saved state.
    val form = remember(current) {
        ProxyFormState(
            current = current,
            initialMode = current.mode,
            initialHost = current.host.orEmpty(),
            initialPort = if (current.port > 0) current.port.toString() else "1080",
            initialUser = current.username.orEmpty(),
            initialBypass = current.bypass.joinToString(","),
            initialUdpFallback = current.udpDirectFallback,
            initialShowMore = !current.username.isNullOrEmpty() || current.hasPassword || current.bypass.isNotEmpty(),
        )
    }

    AdaptiveSheet(onDismiss = onDismiss, title = stringResource(R.string.feature_settings_proxy_title)) {
        Column(
            Modifier.padding(horizontal = 24.dp).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(
                stringResource(R.string.feature_settings_proxy_summary),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            ConnectedChoice(
                options = ProxyMode.entries,
                selected = form.mode,
                onSelect = { form.mode = it },
                label = { stringResource(proxyModeLabel(it)) },
            )
            Reveal(visible = form.mode != ProxyMode.Off) {
                ProxyConfigFields(form)
            }
            ProxySheetActions(
                valid = form.valid,
                onDismiss = onDismiss,
                onConfirm = {
                    val (cfg, update) = form.buildSave()
                    onSave(cfg, update)
                    onDismiss()
                },
            )
        }
    }
}

@Composable
private fun ProxySheetActions(
    valid: Boolean,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
        TextButton(onClick = onDismiss) { Text(stringResource(R.string.feature_settings_cancel)) }
        Button(onClick = onConfirm, enabled = valid) { Text(stringResource(R.string.feature_settings_dns_save)) }
    }
}

private fun buildProxySave(
    current: ProxyConfig,
    mode: ProxyMode,
    host: String,
    port: Int?,
    username: String,
    password: String,
    clearPassword: Boolean,
    bypass: String,
    udpFallback: Boolean,
): Pair<ProxyConfig, ProxyPasswordUpdate> {
    val update = when {
        password.isNotEmpty() -> ProxyPasswordUpdate.Set(password)
        clearPassword -> ProxyPasswordUpdate.Clear
        else -> ProxyPasswordUpdate.Keep
    }
    val config = ProxyConfig(
        mode = mode,
        host = host.trim().ifEmpty { null },
        port = port?.takeIf { it in 1..65535 } ?: 0,
        username = username.trim().ifEmpty { null },
        hasPassword = when (update) {
            is ProxyPasswordUpdate.Set -> true
            ProxyPasswordUpdate.Clear -> false
            ProxyPasswordUpdate.Keep -> current.hasPassword
        },
        bypass = bypass.split(',').map(String::trim).filter(String::isNotEmpty),
        udpDirectFallback = udpFallback,
    )
    return config to update
}

private fun proxyModeLabel(mode: ProxyMode) = when (mode) {
    ProxyMode.Off -> R.string.feature_settings_proxy_mode_off
    ProxyMode.Socks5 -> R.string.feature_settings_proxy_mode_socks5
    ProxyMode.Http -> R.string.feature_settings_proxy_mode_http
}

@Composable
private fun ProxyConfigFields(form: ProxyFormState) {
    val ltrMono = MaterialTheme.typography.bodyMedium.copy(
        fontFamily = FontFamily.Monospace,
        textDirection = TextDirection.Ltr,
        textAlign = TextAlign.Start,
    )
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedTextField(
                value = form.host,
                onValueChange = { form.host = it },
                label = { Text(stringResource(R.string.feature_settings_proxy_host_label)) },
                placeholder = { Text("127.0.0.1") },
                textStyle = ltrMono,
                singleLine = true,
                modifier = Modifier.weight(1f),
            )
            OutlinedTextField(
                value = form.portText,
                onValueChange = { form.portText = it.filter(Char::isDigit).take(5) },
                label = { Text(stringResource(R.string.feature_settings_proxy_port_label)) },
                textStyle = ltrMono,
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                modifier = Modifier.width(104.dp),
            )
        }
        SegmentedGroup(1) {
            SegmentedItem(
                index = 0,
                count = 1,
                headline = stringResource(R.string.feature_settings_proxy_advanced_label),
                trailing = { ExpandChevron(expanded = form.showMore) },
                onClick = { form.showMore = !form.showMore },
            )
        }
        Reveal(visible = form.showMore) {
            ProxyAdvancedFields(ltrMono = ltrMono, form = form)
        }
        SegmentedGroup(1) {
            SegmentedToggleItem(
                index = 0,
                count = 1,
                headline = stringResource(R.string.feature_settings_proxy_udp_fallback),
                headlineLines = 2,
                checked = form.udpFallback,
                onCheckedChange = { form.udpFallback = it },
                trailing = { SettingSwitch(form.udpFallback) },
            )
        }
    }
}

@Composable
private fun ProxyAdvancedFields(
    ltrMono: androidx.compose.ui.text.TextStyle,
    form: ProxyFormState,
) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        OutlinedTextField(
            value = form.effectiveUser,
            onValueChange = {
                form.username = it
                form.usernameEdited = true
            },
            label = { Text(stringResource(R.string.feature_settings_proxy_username_label)) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = form.password,
            onValueChange = {
                form.password = it
                form.clearPassword = false
            },
            label = { Text(stringResource(R.string.feature_settings_proxy_password_label)) },
            placeholder = if (form.hasSavedPassword) {
                { Text(stringResource(R.string.feature_settings_proxy_password_saved)) }
            } else {
                null
            },
            visualTransformation = PasswordVisualTransformation(),
            singleLine = true,
            trailingIcon = if (form.hasSavedPassword && form.password.isEmpty()) {
                {
                    TextButton(onClick = {
                        form.password = ""
                        form.clearPassword = true
                    }) { Text(stringResource(R.string.feature_settings_proxy_clear_password)) }
                }
            } else {
                null
            },
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = form.bypass,
            onValueChange = { form.bypass = it },
            label = { Text(stringResource(R.string.feature_settings_proxy_bypass_label)) },
            placeholder = { Text("203.0.113.0/24") },
            textStyle = ltrMono,
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}
