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

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.StealthConfig
import li.mercury.adblocker.core.model.UserscriptSummary
import li.mercury.adblocker.core.ui.FadeThrough
import li.mercury.adblocker.core.ui.MessageEffect
import li.mercury.adblocker.core.ui.Reveal
import li.mercury.adblocker.core.ui.RollingNumber
import li.mercury.adblocker.core.ui.SectionHeader
import li.mercury.adblocker.core.ui.SegmentedGroup
import li.mercury.adblocker.core.ui.SegmentedItem
import li.mercury.adblocker.core.ui.SegmentedToggleItem

internal val RECOMMENDED_STEALTH = StealthConfig(
    stripTrackingParams = true,
    sendGpc = true,
    stripClientData = true,
)

private const val STEALTH_OPTION_COUNT = 5

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun ColumnScope.PrivacySettingsSection(
    stealth: ReadState<StealthConfig>,
    userscripts: ReadState<List<UserscriptSummary>>,
    busy: Boolean,
    onOpenStealth: () -> Unit,
    onOpenUserscripts: () -> Unit,
    readContext: SettingReadContext = SettingReadContext(),
) {
    val stealthReady = stealth is ReadState.Available
    val stealthSummary = settingReadSummary(stealth, readContext) { config ->
        when {
            config.activeCount == 0 -> stringResource(R.string.feature_settings_stealth_off)
            config == RECOMMENDED_STEALTH -> stringResource(R.string.feature_settings_stealth_active_recommended, config.activeCount)
            else -> stringResource(R.string.feature_settings_stealth_active, config.activeCount)
        }
    }
    val scriptsReady = userscripts is ReadState.Available
    val scriptsSummary = settingReadSummary(userscripts, readContext) { list ->
        if (list.isEmpty()) {
            stringResource(R.string.feature_settings_userscripts_empty)
        } else {
            stringResource(R.string.feature_settings_userscripts_count, list.count { it.enabled }, list.size)
        }
    }
    SectionHeader(stringResource(R.string.feature_settings_privacy_section))
    SegmentedGroup(2) { index ->
        when (index) {
            0 -> SegmentedItem(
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

            else -> SegmentedItem(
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
}

@Composable
fun StealthSettingsScreen(
    onBack: () -> Unit,
    onOpenHttps: () -> Unit,
    viewModel: AdvancedSettingsViewModel,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    MessageEffect(viewModel.pendingMessages, viewModel::onMessageShown)
    StealthSettingsScreen(
        config = state.stealthConfig,
        urlFiltering = state.status.valueOrNull?.urlFiltering,
        needsVpnCertificate = state.needsVpnCertificate,
        enablingPrerequisite = state.enablingPrerequisites,
        readContext = state.readContext,
        onUpdate = viewModel::updateStealth,
        onEnableUrlFiltering = viewModel::enableUrlFiltering,
        onOpenHttps = onOpenHttps,
        onBack = onBack,
        modifier = modifier,
    )
}

@Composable
internal fun StealthSettingsScreen(
    config: ReadState<StealthConfig>,
    urlFiltering: Boolean?,
    needsVpnCertificate: Boolean,
    enablingPrerequisite: Boolean,
    onUpdate: (Boolean, (StealthConfig) -> StealthConfig) -> Unit,
    onEnableUrlFiltering: () -> Unit,
    onOpenHttps: () -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
    readContext: SettingReadContext = SettingReadContext(),
) {
    SettingsSubScreenScaffold(
        title = stringResource(R.string.feature_settings_stealth_title),
        onBack = onBack,
        modifier = modifier,
    ) {
        FadeThrough(config, kind = { it::class }, label = "stealthScreen") { state ->
            val current = state.valueOrNull
            if (current == null) {
                SubScreenReadStatus(state, readContext)
            } else {
                StealthSettingsContent(
                    current = current,
                    urlFiltering = urlFiltering,
                    needsVpnCertificate = needsVpnCertificate,
                    enablingPrerequisite = enablingPrerequisite,
                    onUpdate = onUpdate,
                    onEnableUrlFiltering = onEnableUrlFiltering,
                    onOpenHttps = onOpenHttps,
                )
            }
        }
    }
}

@Composable
private fun StealthSettingsContent(
    current: StealthConfig,
    urlFiltering: Boolean?,
    needsVpnCertificate: Boolean,
    enablingPrerequisite: Boolean,
    onUpdate: (Boolean, (StealthConfig) -> StealthConfig) -> Unit,
    onEnableUrlFiltering: () -> Unit,
    onOpenHttps: () -> Unit,
) {
    // URL filtering is required for both cleartext HTTP and decrypted HTTPS; check it first.
    val urlOff = urlFiltering == false
    val showBanner = urlOff || needsVpnCertificate
    Column {
        Spacer(Modifier.height(4.dp))
        Reveal(visible = showBanner) {
            PrerequisiteNoticeBanner(
                text = stringResource(
                    if (urlOff) {
                        R.string.feature_settings_stealth_needs_url_filtering
                    } else {
                        R.string.feature_settings_stealth_needs_certificate
                    },
                ),
                actionLabel = stringResource(
                    if (urlOff) R.string.feature_settings_prereq_turn_on else R.string.feature_settings_prereq_setup,
                ),
                enabled = !enablingPrerequisite,
                onAction = if (urlOff) onEnableUrlFiltering else onOpenHttps,
            )
        }
        StealthQuickBar(current = current, onApply = { target -> onUpdate(true) { target } })
        StealthBasicProtectionSection(current, onUpdate)
        StealthStrongProtectionSection(current, onUpdate)
        Text(
            text = stringResource(R.string.feature_settings_stealth_exempt_note),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().padding(top = 18.dp, start = 12.dp, end = 12.dp),
        )
    }
}

@Composable
private fun StealthBasicProtectionSection(
    current: StealthConfig,
    onUpdate: (Boolean, (StealthConfig) -> StealthConfig) -> Unit,
) {
    SectionHeader(
        title = stringResource(R.string.feature_settings_stealth_group_basic),
        trailing = stringResource(R.string.feature_settings_stealth_group_basic_hint),
    )
    StealthToggleGroup(
        items = listOf(
            StealthItem(
                label = R.string.feature_settings_stealth_strip_params,
                supporting = R.string.feature_settings_stealth_strip_params_text,
                checked = current.stripTrackingParams,
                onChange = { checked -> onUpdate(false) { it.copy(stripTrackingParams = checked) } },
            ),
            StealthItem(
                label = R.string.feature_settings_stealth_send_gpc,
                supporting = R.string.feature_settings_stealth_send_gpc_text,
                checked = current.sendGpc,
                onChange = { checked -> onUpdate(false) { it.copy(sendGpc = checked) } },
            ),
            StealthItem(
                label = R.string.feature_settings_stealth_strip_client_data,
                supporting = R.string.feature_settings_stealth_strip_client_data_text,
                checked = current.stripClientData,
                onChange = { checked -> onUpdate(false) { it.copy(stripClientData = checked) } },
            ),
        ),
    )
}

@Composable
private fun StealthStrongProtectionSection(
    current: StealthConfig,
    onUpdate: (Boolean, (StealthConfig) -> StealthConfig) -> Unit,
) {
    SectionHeader(
        title = stringResource(R.string.feature_settings_stealth_group_strong),
        trailing = stringResource(R.string.feature_settings_stealth_group_strong_hint),
    )
    StealthToggleGroup(
        items = listOf(
            StealthItem(
                label = R.string.feature_settings_stealth_hide_referer,
                supporting = R.string.feature_settings_stealth_hide_referer_text,
                checked = current.hideReferer,
                onChange = { checked -> onUpdate(false) { it.copy(hideReferer = checked) } },
            ),
            StealthItem(
                label = R.string.feature_settings_stealth_block_3p_cookies,
                supporting = R.string.feature_settings_stealth_block_3p_cookies_text,
                checked = current.blockThirdPartyCookies,
                onChange = { checked -> onUpdate(false) { it.copy(blockThirdPartyCookies = checked) } },
            ),
        ),
    )
}

@Composable
private fun StealthQuickBar(current: StealthConfig, onApply: (StealthConfig) -> Unit) {
    val recommended = current == RECOMMENDED_STEALTH
    val allOff = current.activeCount == 0
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        FilterChip(
            selected = recommended,
            onClick = { onApply(RECOMMENDED_STEALTH) },
            label = { Text(stringResource(R.string.feature_settings_stealth_preset_recommended)) },
            leadingIcon = if (recommended) {
                { Icon(AdbIcons.Check, contentDescription = null, Modifier.size(FilterChipDefaults.IconSize)) }
            } else {
                null
            },
        )
        FilterChip(
            selected = allOff,
            onClick = { onApply(StealthConfig()) },
            label = { Text(stringResource(R.string.feature_settings_stealth_preset_off)) },
        )
        Spacer(Modifier.weight(1f))
        Surface(
            shape = CircleShape,
            color = MaterialTheme.colorScheme.surfaceContainer,
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                RollingNumber(
                    text = current.activeCount.toString(),
                    style = MaterialTheme.typography.labelLarge.copy(color = MaterialTheme.colorScheme.primary),
                )
                Text(
                    text = " / $STEALTH_OPTION_COUNT",
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

private data class StealthItem(
    @StringRes val label: Int,
    @StringRes val supporting: Int,
    val checked: Boolean,
    val onChange: (Boolean) -> Unit,
)

@Composable
private fun StealthToggleGroup(items: List<StealthItem>) {
    SegmentedGroup(items.size) { index ->
        val item = items[index]
        SegmentedToggleItem(
            index = index,
            count = items.size,
            headline = stringResource(item.label),
            supporting = { Text(stringResource(item.supporting)) },
            headlineLines = 2,
            checked = item.checked,
            onCheckedChange = item.onChange,
            trailing = { SettingSwitch(item.checked) },
        )
    }
}
