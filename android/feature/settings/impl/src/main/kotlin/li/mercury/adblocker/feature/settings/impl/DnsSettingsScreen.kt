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
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.DnsBlockMode
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.DnsMode
import li.mercury.adblocker.core.model.ProxyConfig
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.ui.ConnectedChoice
import li.mercury.adblocker.core.ui.ExpandChevron
import li.mercury.adblocker.core.ui.FadeThrough
import li.mercury.adblocker.core.ui.LocalCompactWindow
import li.mercury.adblocker.core.ui.MaxContentWidth
import li.mercury.adblocker.core.ui.MessageEffect
import li.mercury.adblocker.core.ui.Reveal
import li.mercury.adblocker.core.ui.SectionHeader
import li.mercury.adblocker.core.ui.SegmentedGroup
import li.mercury.adblocker.core.ui.SegmentedItem
import li.mercury.adblocker.core.ui.SegmentedToggleItem
import li.mercury.adblocker.core.ui.pageMargin

private val DNS_MODES = listOf(DnsMode.System, DnsMode.Doh, DnsMode.Dot)

private const val ADVANCED_UNSET = -1
private const val ADVANCED_COLLAPSED = 0
private const val ADVANCED_EXPANDED = 1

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
        val preset = matchPreset(dns.mode, dns.server, dns.bootstrap)
        when (dns.mode) {
            DnsMode.System -> stringResource(R.string.feature_settings_dns_mode_system)

            DnsMode.Dot -> preset?.let { "DoT · ${it.name}" } ?: dns.server?.let { "DoT · $it" } ?: stringResource(R.string.feature_settings_dns_mode_dot)

            DnsMode.Doh -> preset?.let { "DoH · ${it.name}" }
                ?: dns.server?.let { "DoH · ${it.removePrefix("https://").substringBefore('/')}" }
                ?: stringResource(R.string.feature_settings_dns_mode_doh)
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
fun DnsSettingsScreen(
    onBack: () -> Unit,
    viewModel: AdvancedSettingsViewModel,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    MessageEffect(viewModel.pendingMessages, viewModel::onMessageShown)
    DnsSettingsScreen(
        config = state.dnsConfig,
        draft = state.dnsDraft,
        isRootMode = state.isRootMode,
        saving = state.dnsSaving,
        readContext = state.readContext,
        onEditDraft = viewModel::editDnsDraft,
        onSave = viewModel::saveDns,
        onBack = onBack,
        modifier = modifier,
    )
}

@Composable
internal fun DnsSettingsScreen(
    config: ReadState<DnsConfig>,
    draft: DnsDraft?,
    isRootMode: Boolean,
    saving: Boolean,
    onEditDraft: ((DnsDraft) -> DnsDraft) -> Unit,
    onSave: () -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    readContext: SettingReadContext = SettingReadContext(),
) {
    val baseline = config.valueOrNull
    var advancedState by rememberSaveable { mutableIntStateOf(ADVANCED_UNSET) }
    LaunchedEffect(baseline, isRootMode) {
        if (baseline != null && advancedState == ADVANCED_UNSET) {
            val nonDefault = baseline.blockResponse != DnsBlockMode.Zero || (isRootMode && baseline.blockDot853)
            advancedState = if (nonDefault) ADVANCED_EXPANDED else ADVANCED_COLLAPSED
        }
    }
    val showAdvanced = advancedState == ADVANCED_EXPANDED
    val dirty = draft != null && baseline != null && draft.isDirtyComparedTo(baseline)
    SettingsSubScreenScaffold(
        title = stringResource(R.string.feature_settings_dns_title),
        onBack = onBack,
        modifier = modifier,
        bottomBar = {
            DnsSaveBar(
                visible = dirty,
                enabled = draft != null && draft.isValid && !saving,
                onSave = onSave,
            )
        },
    ) {
        FadeThrough(config, kind = { it is ReadState.Available && draft != null }, label = "dnsScreen") { state ->
            if (state !is ReadState.Available || draft == null) {
                SubScreenReadStatus(state, readContext)
            } else {
                DnsSettingsContent(
                    draft = draft,
                    isRootMode = isRootMode,
                    enabled = !saving,
                    showAdvanced = showAdvanced,
                    onEditDraft = onEditDraft,
                    onAdvancedClick = { advancedState = if (showAdvanced) ADVANCED_COLLAPSED else ADVANCED_EXPANDED },
                )
            }
        }
    }
}

@Composable
private fun DnsSettingsContent(
    draft: DnsDraft,
    isRootMode: Boolean,
    enabled: Boolean,
    showAdvanced: Boolean,
    onEditDraft: ((DnsDraft) -> DnsDraft) -> Unit,
    onAdvancedClick: () -> Unit,
) {
    Column {
        Spacer(Modifier.height(4.dp))
        ConnectedChoice(
            options = DNS_MODES,
            selected = draft.mode,
            onSelect = { next -> if (enabled) onEditDraft { it.withMode(next) } },
            label = { stringResource(dnsModeChoiceLabel(it)) },
            optionContentDescription = {
                if (it == DnsMode.System) null else stringResource(dnsModeLabel(it))
            },
        )
        FadeThrough(draft.mode, kind = { it }, label = "dnsModeCaption") { selected ->
            Text(
                text = stringResource(dnsModeCaption(selected)),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
            )
        }
        Reveal(visible = draft.mode != DnsMode.System) {
            DnsProviderSection(draft, enabled, onEditDraft)
        }
        SectionHeader(stringResource(R.string.feature_settings_dns_protection_section))
        SegmentedGroup(1) {
            SegmentedToggleItem(
                index = 0,
                count = 1,
                headline = stringResource(R.string.feature_settings_dns_cname),
                supporting = { Text(stringResource(R.string.feature_settings_dns_cname_text)) },
                headlineLines = 2,
                checked = draft.cname,
                enabled = enabled,
                onCheckedChange = { checked -> onEditDraft { it.copy(cname = checked) } },
                trailing = { SettingSwitch(draft.cname, enabled = enabled) },
            )
        }
        Spacer(Modifier.height(16.dp))
        DnsAdvancedSection(draft, isRootMode, enabled, showAdvanced, onEditDraft, onAdvancedClick)
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DnsProviderSection(
    draft: DnsDraft,
    enabled: Boolean,
    onEditDraft: ((DnsDraft) -> DnsDraft) -> Unit,
) {
    val encryptedMode = draft.encryptedMode
    val presets = remember(encryptedMode) { presetsFor(encryptedMode) }
    val hostPreview = draft.selectedPreset?.host ?: stringResource(R.string.feature_settings_dns_custom)
    Column {
        SectionHeader(stringResource(R.string.feature_settings_dns_provider), trailing = hostPreview)
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            presets.forEach { preset ->
                val selected = !draft.isCustom && draft.selectedPreset?.id == preset.id
                FilterChip(
                    selected = selected,
                    enabled = enabled,
                    onClick = { onEditDraft { it.applyPreset(preset) } },
                    label = { Text("${preset.name} · ${stringResource(preset.tag)}") },
                    leadingIcon = if (selected) {
                        { Icon(AdbIcons.Check, contentDescription = null, Modifier.size(FilterChipDefaults.IconSize)) }
                    } else {
                        null
                    },
                )
            }
            FilterChip(
                selected = draft.isCustom,
                enabled = enabled,
                onClick = { onEditDraft(DnsDraft::selectCustom) },
                label = { Text(stringResource(R.string.feature_settings_dns_custom)) },
                leadingIcon = if (draft.isCustom) {
                    { Icon(AdbIcons.Check, contentDescription = null, Modifier.size(FilterChipDefaults.IconSize)) }
                } else {
                    null
                },
            )
        }
        Reveal(visible = draft.isCustom) {
            DnsServerFields(draft = draft, enabled = enabled, onEditDraft = onEditDraft)
        }
    }
}

@Composable
private fun DnsAdvancedSection(
    draft: DnsDraft,
    isRootMode: Boolean,
    enabled: Boolean,
    expanded: Boolean,
    onEditDraft: ((DnsDraft) -> DnsDraft) -> Unit,
    onToggle: () -> Unit,
) {
    val blockLabel = blockModeLabel(draft.blockMode)
    val summary = if (isRootMode) {
        val dotState = stringResource(if (draft.blockDot853) R.string.feature_settings_state_on else R.string.feature_settings_state_off)
        stringResource(R.string.feature_settings_dns_advanced_summary_root, blockLabel, dotState)
    } else {
        stringResource(R.string.feature_settings_dns_advanced_summary, blockLabel)
    }
    Column {
        SegmentedGroup(1) {
            SegmentedItem(
                index = 0,
                count = 1,
                headline = stringResource(R.string.feature_settings_dns_advanced_title),
                supporting = { Text(summary) },
                leading = { Icon(AdbIcons.Tune, contentDescription = null, Modifier.size(20.dp)) },
                trailing = { ExpandChevron(expanded = expanded) },
                onClick = onToggle,
            )
        }
        Reveal(visible = expanded) {
            Column {
                SectionHeader(
                    title = stringResource(R.string.feature_settings_dns_block_mode),
                    trailing = stringResource(R.string.feature_settings_dns_keep_default),
                )
                ConnectedChoice(
                    options = DnsBlockMode.entries,
                    selected = draft.blockMode,
                    onSelect = { next -> if (enabled) onEditDraft { it.copy(blockMode = next) } },
                    label = { blockModeLabel(it) },
                )
                FadeThrough(draft.blockMode, kind = { it }, label = "dnsBlockCaption") { selected ->
                    Text(
                        text = stringResource(dnsBlockCaption(selected)),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                }
                if (isRootMode) {
                    Spacer(Modifier.height(6.dp))
                    SegmentedGroup(1) {
                        SegmentedToggleItem(
                            index = 0,
                            count = 1,
                            headline = stringResource(R.string.feature_settings_dns_block_dot_853),
                            supporting = { Text(stringResource(R.string.feature_settings_dns_block_dot_853_text)) },
                            headlineLines = 2,
                            checked = draft.blockDot853,
                            enabled = enabled,
                            onCheckedChange = { checked -> onEditDraft { it.copy(blockDot853 = checked) } },
                            trailing = { SettingSwitch(draft.blockDot853, enabled = enabled) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun DnsSaveBar(visible: Boolean, enabled: Boolean, onSave: () -> Unit) {
    Reveal(visible = visible) {
        Surface(color = MaterialTheme.colorScheme.surface) {
            Button(
                onClick = onSave,
                enabled = enabled,
                modifier = Modifier
                    .fillMaxWidth()
                    .wrapContentWidth()
                    .widthIn(max = MaxContentWidth)
                    .navigationBarsPadding()
                    .padding(horizontal = pageMargin(LocalCompactWindow.current), vertical = 12.dp)
                    .fillMaxWidth(),
            ) {
                Text(stringResource(R.string.feature_settings_dns_save_action))
            }
        }
    }
}

@Composable
private fun DnsServerFields(
    draft: DnsDraft,
    enabled: Boolean,
    onEditDraft: ((DnsDraft) -> DnsDraft) -> Unit,
) {
    val ltrMono = MaterialTheme.typography.bodyMedium.copy(
        fontFamily = FontFamily.Monospace,
        textDirection = TextDirection.Ltr,
        textAlign = TextAlign.Start,
    )
    val serverPlaceholder = if (draft.encryptedMode == DnsMode.Dot) "dns.google" else "https://cloudflare-dns.com/dns-query"
    val serverIssue = draft.serverIssue
    val bootstrapIssue = draft.bootstrapIssue
    Column(
        modifier = Modifier.padding(top = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        OutlinedTextField(
            value = draft.server,
            onValueChange = { next -> onEditDraft { it.withServer(next) } },
            enabled = enabled,
            isError = serverIssue != null,
            label = { Text(stringResource(R.string.feature_settings_dns_server_label)) },
            placeholder = { Text(serverPlaceholder) },
            supportingText = serverIssue?.let { issue ->
                {
                    Text(
                        stringResource(
                            if (issue == DnsServerIssue.InvalidDoh) R.string.feature_settings_dns_server_invalid_doh else R.string.feature_settings_dns_server_invalid_dot,
                        ),
                    )
                }
            },
            textStyle = ltrMono,
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
        OutlinedTextField(
            value = draft.bootstrap,
            onValueChange = { next -> onEditDraft { it.withBootstrap(next) } },
            enabled = enabled,
            isError = bootstrapIssue != null && (draft.bootstrap.isNotBlank() || draft.server.isNotBlank()),
            label = { Text(stringResource(R.string.feature_settings_dns_bootstrap_label)) },
            placeholder = { Text("1.1.1.1, 1.0.0.1") },
            supportingText = {
                Text(
                    stringResource(
                        when (bootstrapIssue) {
                            DnsBootstrapIssue.InvalidIp -> R.string.feature_settings_dns_bootstrap_invalid
                            DnsBootstrapIssue.TooMany -> R.string.feature_settings_dns_bootstrap_too_many
                            DnsBootstrapIssue.RequiredForHostname, null -> R.string.feature_settings_dns_bootstrap_hint
                        },
                    ),
                )
            },
            textStyle = ltrMono,
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

private fun blockModeLabel(mode: DnsBlockMode) = when (mode) {
    DnsBlockMode.Zero -> "0.0.0.0"
    DnsBlockMode.Nxdomain -> "NXDOMAIN"
    DnsBlockMode.Refused -> "REFUSED"
}

private fun dnsModeLabel(mode: DnsMode) = when (mode) {
    DnsMode.System -> R.string.feature_settings_dns_mode_system
    DnsMode.Dot -> R.string.feature_settings_dns_mode_dot
    DnsMode.Doh -> R.string.feature_settings_dns_mode_doh
}

// Short protocol tags keep the 3-way choice unambiguous on compact phones;
// the full protocol name is exposed via semantics.
private fun dnsModeChoiceLabel(mode: DnsMode) = when (mode) {
    DnsMode.System -> R.string.feature_settings_dns_mode_system
    DnsMode.Dot -> R.string.feature_settings_dns_mode_dot_short
    DnsMode.Doh -> R.string.feature_settings_dns_mode_doh_short
}

private fun dnsModeCaption(mode: DnsMode) = when (mode) {
    DnsMode.System -> R.string.feature_settings_dns_mode_system_hint
    DnsMode.Doh -> R.string.feature_settings_dns_mode_doh_hint
    DnsMode.Dot -> R.string.feature_settings_dns_mode_dot_hint
}

private fun dnsBlockCaption(mode: DnsBlockMode) = when (mode) {
    DnsBlockMode.Zero -> R.string.feature_settings_dns_block_zero_hint
    DnsBlockMode.Nxdomain -> R.string.feature_settings_dns_block_nxdomain_hint
    DnsBlockMode.Refused -> R.string.feature_settings_dns_block_refused_hint
}
