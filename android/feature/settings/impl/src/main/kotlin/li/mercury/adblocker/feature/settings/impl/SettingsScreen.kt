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

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MediumFlexibleTopAppBar
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.TopAppBarScrollBehavior
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.ModuleState
import li.mercury.adblocker.core.model.ProxyConfig
import li.mercury.adblocker.core.model.ProxyPasswordUpdate
import li.mercury.adblocker.core.model.ThemeMode
import li.mercury.adblocker.core.model.UpdateInterval
import li.mercury.adblocker.core.ui.AppSnackbarHost
import li.mercury.adblocker.core.ui.CertificateRequestDialog
import li.mercury.adblocker.core.ui.LocalCompactWindow
import li.mercury.adblocker.core.ui.MaxContentWidth
import li.mercury.adblocker.core.ui.MessageEffect
import li.mercury.adblocker.core.ui.pageMargin

/** Where the source code lives, shown under About. */
private const val SOURCE_URL = "https://github.com/lihenggui/ADBlocker"

private const val SECURITY_URL = "$SOURCE_URL/blob/main/SECURITY.md#hiding-page-elements"
private const val SECURITY_URL_RU = "$SOURCE_URL/blob/main/SECURITY.ru.md#скрытие-элементов-страниц"

private enum class SettingsSheet { Pinned, Proxy }

@Composable
fun SettingsScreen(
    onBack: () -> Unit,
    onOpenHttps: () -> Unit,
    onOpenDns: () -> Unit,
    onOpenStealth: () -> Unit,
    onOpenUserscripts: () -> Unit,
    viewModel: SettingsViewModel,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    MessageEffect(viewModel.pendingMessages, viewModel::onMessageShown)
    MessageEffect(viewModel.sharedMessages, viewModel::onSharedMessageShown)
    val logs = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) { uri -> uri?.let(viewModel::exportLogs) }
    val backupExport = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri -> uri?.let(viewModel::exportBackup) }
    val backupImport = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri -> uri?.let(viewModel::importBackup) }
    SettingsScreen(
        state = state,
        onBack = onBack,
        onThemeMode = viewModel::setThemeMode,
        onDynamicColor = viewModel::setUseDynamicColor,
        onUpdateInterval = viewModel::setUpdateInterval,
        onWifiOnly = viewModel::setUpdateOnWifiOnly,
        onShowSystemApps = viewModel::setShowSystemApps,
        onFilteringScope = viewModel::setFilteringScope,
        onUrlFiltering = viewModel::setUrlFiltering,
        onForgetAllPins = viewModel::forgetAllPinned,
        onExportLogs = { logs.launch("adblocker-log.txt") },
        onExportBackup = { backupExport.launch("adblocker-backup.json") },
        onImportBackup = { backupImport.launch(arrayOf("application/json", "text/plain", "*/*")) },
        onOpenDns = onOpenDns,
        onOpenStealth = onOpenStealth,
        onOpenUserscripts = onOpenUserscripts,
        onSaveProxy = viewModel::saveProxyConfig,
        modifier = modifier,
        onCosmetic = viewModel::setCosmetic,
        onForgetPin = viewModel::forgetPinned,
        onCertificateChange = viewModel::setCertificateAccepted,
        onDismissCertificateRequest = viewModel::dismissCertificateRequest,
        rootActions = RootActions(
            onRestart = viewModel::restartService,
            onTurnOnAgain = viewModel::turnOnAgain,
            onSetUp = viewModel::setUpRootMode,
            onUpdate = viewModel::updateRootMode,
            onRemove = viewModel::removeRootMode,
            onCheckAgain = viewModel::refresh,
            onSwitchToVpn = viewModel::switchToVpn,
        ),
        vpnActions = VpnActions(
            onCheckRoot = { viewModel.checkRoot() },
            onSwitchToRoot = viewModel::switchToRoot,
            onCancelRootSwitch = viewModel::cancelRootSwitch,
            onOpenHttps = onOpenHttps,
            onTurnOffUrlFiltering = viewModel::turnOffUrlFiltering,
        ),
    )
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
internal fun SettingsScreen(
    state: SettingsUiState,
    onBack: () -> Unit,
    onThemeMode: (ThemeMode) -> Unit,
    onDynamicColor: (Boolean) -> Unit,
    onUpdateInterval: (UpdateInterval) -> Unit,
    onWifiOnly: (Boolean) -> Unit,
    onShowSystemApps: (Boolean) -> Unit,
    onUrlFiltering: (Boolean) -> Unit,
    onForgetAllPins: () -> Unit,
    onExportLogs: () -> Unit,
    modifier: Modifier = Modifier,
    onExportBackup: () -> Unit = {},
    onImportBackup: () -> Unit = {},
    onOpenDns: () -> Unit = {},
    onOpenStealth: () -> Unit = {},
    onOpenUserscripts: () -> Unit = {},
    onSaveProxy: (ProxyConfig, ProxyPasswordUpdate) -> Unit = { _, _ -> },
    onFilteringScope: (FilteringScope) -> Unit = {},
    onCosmetic: (Boolean) -> Unit = {},
    onForgetPin: (packageName: String, host: String?) -> Unit = { _, _ -> },
    onCertificateChange: (packageName: String, accept: Boolean) -> Unit = { _, _ -> },
    onDismissCertificateRequest: () -> Unit = {},
    rootActions: RootActions = RootActions(),
    vpnActions: VpnActions = VpnActions(),
) {
    val scrollBehavior = TopAppBarDefaults.exitUntilCollapsedScrollBehavior()
    var choosingInterval by rememberSaveable { mutableStateOf(false) }
    var activeSheet by rememberSaveable { mutableStateOf<SettingsSheet?>(null) }
    val context = LocalContext.current
    val openCosmeticSecurity = { context.openLink(context.securityUrl()) }
    val data = state.userData
    val service = state.service
    val pinnedShown = activeSheet == SettingsSheet.Pinned && !service.pinned.valueOrNull.isNullOrEmpty()
    Scaffold(
        modifier = modifier.nestedScroll(scrollBehavior.nestedScrollConnection),
        topBar = { SettingsBar(scrollBehavior, onBack) },
        // The sheet shows the messages while it covers this one.
        snackbarHost = { if (!pinnedShown) AppSnackbarHost() },
    ) { padding ->
        Column(
            Modifier.padding(padding).fillMaxSize().wrapContentWidth().widthIn(max = MaxContentWidth)
                .verticalScroll(rememberScrollState()).padding(horizontal = pageMargin(LocalCompactWindow.current)),
        ) {
            val usesVpn = data.capabilities.usesVpn
            if (usesVpn) {
                VpnSettings(state, vpnActions, rootActions.onRemove, onUrlFiltering, onCosmetic, openCosmeticSecurity) { activeSheet = SettingsSheet.Pinned }
            } else {
                RootModuleNotice(state, rootActions)
                if (service.module == ModuleState.NotInstalled && service.vpnAvailable) {
                    RootMethodRows(service.busy, rootActions.onSwitchToVpn)
                }
            }
            AppearanceRows(data.themeMode, data.useDynamicColor, onThemeMode, onDynamicColor)
            UpdateRows(data.updateInterval, data.updateOnWifiOnly, choosingInterval, { choosingInterval = it }, onUpdateInterval, onWifiOnly)
            AppListSettingsRows(service, data.showSystemApps, onFilteringScope, onShowSystemApps)
            val readContext = state.settingReadContext()
            DnsSettingsSection(
                config = service.dnsConfig,
                busy = service.busy,
                onOpen = onOpenDns,
                proxyConfig = service.proxyConfig.takeIf { usesVpn },
                onOpenProxy = { activeSheet = SettingsSheet.Proxy },
                readContext = readContext,
            )
            PrivacySettingsSection(
                stealth = service.stealthConfig,
                userscripts = service.userscripts,
                busy = service.busy,
                onOpenStealth = onOpenStealth,
                onOpenUserscripts = onOpenUserscripts,
                readContext = readContext,
            )
            if (!usesVpn) {
                RootHttpsRows(service, onUrlFiltering, onCosmetic, openCosmeticSecurity)
                ModuleService(state, rootActions) { activeSheet = SettingsSheet.Pinned }
            }
            DataAndAboutRows(state.appVersion, onExportBackup, onImportBackup, onExportLogs) { context.openLink(SOURCE_URL) }
            Spacer(Modifier.height(32.dp))
        }
    }
    SettingsModalSheet(activeSheet, state, onForgetPin, onCertificateChange, onForgetAllPins, onSaveProxy) { activeSheet = null }
    service.certificateRequest?.let { CertificateRequestDialog(it, service.pinnedLabels[it.packageName] ?: it.packageName, onDismissCertificateRequest) }
}

@Composable
private fun SettingsModalSheet(
    sheet: SettingsSheet?,
    state: SettingsUiState,
    onForgetPin: (packageName: String, host: String?) -> Unit,
    onCertificateChange: (packageName: String, accept: Boolean) -> Unit,
    onForgetAllPins: () -> Unit,
    onSaveProxy: (ProxyConfig, ProxyPasswordUpdate) -> Unit,
    onDismiss: () -> Unit,
) {
    val service = state.service
    when (sheet) {
        SettingsSheet.Pinned -> service.pinned.valueOrNull?.takeIf { it.isNotEmpty() }?.let { pinned ->
            PinnedSheet(pinned, service.pinnedLabels, service.certificates, onForgetPin, onCertificateChange, onForgetAllPins, onDismiss)
        }

        SettingsSheet.Proxy -> service.proxyConfig.valueOrNull?.let { proxy ->
            ProxySheet(proxy, onSaveProxy, onDismiss)
        }

        null -> Unit
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun SettingsBar(scrollBehavior: TopAppBarScrollBehavior, onBack: () -> Unit) {
    MediumFlexibleTopAppBar(
        title = { Text(stringResource(R.string.feature_settings_title)) },
        navigationIcon = {
            IconButton(onClick = onBack) { Icon(AdbIcons.ArrowBack, contentDescription = stringResource(R.string.feature_settings_back)) }
        },
        scrollBehavior = scrollBehavior,
    )
}

private fun Context.securityUrl(): String = if (resources.configuration.locales[0]?.language == "ru") SECURITY_URL_RU else SECURITY_URL

private fun Context.openLink(url: String) {
    try {
        startActivity(Intent(Intent.ACTION_VIEW, url.toUri()))
    } catch (_: ActivityNotFoundException) {
        // Devices without a browser stay on the settings page.
    }
}
