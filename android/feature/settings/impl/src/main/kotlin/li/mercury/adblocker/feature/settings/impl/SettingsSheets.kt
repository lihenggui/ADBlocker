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

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.SizeTransform
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.retain.retain
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.designsystem.motion.rememberScreenTransitions
import li.mercury.adblocker.core.model.CertificateOption
import li.mercury.adblocker.core.model.InstalledApp
import li.mercury.adblocker.core.model.PinnedHost
import li.mercury.adblocker.core.ui.AdaptiveSheet
import li.mercury.adblocker.core.ui.AppIcon
import li.mercury.adblocker.core.ui.AppSnackbarHost
import li.mercury.adblocker.core.ui.CertificateItem
import li.mercury.adblocker.core.ui.SectionHeader
import li.mercury.adblocker.core.ui.SegmentedGroup
import li.mercury.adblocker.core.ui.SegmentedItem
import li.mercury.adblocker.core.ui.SheetHeading
import li.mercury.adblocker.core.ui.animatedRow
import li.mercury.adblocker.core.ui.profileAppLabel
import li.mercury.adblocker.core.ui.rememberPredictiveBackTransition
import li.mercury.adblocker.core.ui.segmentedItems
import java.text.Collator

/** What the sheet of the refused hosts does. */
data class PinnedActions(
    /** Forgets one host of an app, or all of them. */
    val onForget: (packageName: String, host: String?) -> Unit = { _, _ -> },
    val onForgetAll: () -> Unit = {},
    val onAcceptCertificate: (packages: Set<String>) -> Unit = {},
    val onRejectCertificate: (packageName: String) -> Unit = {},
    val onDismissCertificateRequest: () -> Unit = {},
)

/**
 * The hosts that apps would not accept our certificate for, by app, each to
 * be forgotten on its own, or all at once after a confirmation. They are read
 * from the daemon when shown, and never kept. An app in [certificates] has the
 * switch that lets it accept our certificate. Several apps can be chosen for
 * it on a page of their own. [apps] are those installed, by package.
 */
@Composable
internal fun PinnedSheet(
    pinned: List<PinnedHost>,
    apps: Map<String, InstalledApp>,
    certificates: Map<String, CertificateOption>,
    actions: PinnedActions,
    onDismiss: () -> Unit,
) {
    AdaptiveSheet(onDismiss = onDismiss, title = null, scrollable = false) {
        Box(Modifier.weight(1f, fill = false)) { PinnedPages(pinned, apps, certificates, actions, onDismiss) }
        // Below the pages, as the offer to stop apps stays until it is answered.
        AppSnackbarHost()
    }
}

private enum class PinnedPage { Hosts, Apps }

@Composable
internal fun PinnedPages(
    pinned: List<PinnedHost>,
    apps: Map<String, InstalledApp>,
    certificates: Map<String, CertificateOption>,
    actions: PinnedActions,
    onDismiss: () -> Unit,
) {
    val byApp = remember(pinned, apps) { pinned.groupBy(PinnedHost::appKey).toList().sortedWith(byName(apps)) }
    val rejecting = remember(byApp, certificates) { byApp.map { it.first }.filter { certificates[it]?.accepts == false } }
    // Retained, since the saved state must not name apps.
    var page by retain { mutableStateOf(PinnedPage.Hosts) }
    // Empty at first, since some apps stop working with the module loaded.
    var picked by retain { mutableStateOf(emptySet<String>()) }
    LaunchedEffect(rejecting) {
        // An app switched off later must not be chosen already, nor reopen the page.
        picked = picked intersect rejecting.toSet()
        if (rejecting.isEmpty()) page = PinnedPage.Hosts
    }
    val onBack = { page = PinnedPage.Hosts }
    val transition = rememberPredictiveBackTransition(page, PinnedPage.Hosts.takeIf { page == PinnedPage.Apps }, onBack)
    val transitions = rememberScreenTransitions()
    val motion = MaterialTheme.motionScheme
    transition.AnimatedContent(
        transitionSpec = {
            (if (targetState == PinnedPage.Apps) transitions.pageForward else transitions.pageBackward) using
                SizeTransform { _, _ -> motion.defaultSpatialSpec() }
        },
    ) { shown ->
        when (shown) {
            PinnedPage.Hosts -> PinnedHosts(byApp, apps, certificates, actions, severalReject = rejecting.size > 1, onChooseApps = { page = PinnedPage.Apps }, onDismiss)

            PinnedPage.Apps -> CertificateAppsPage(
                packages = rejecting,
                apps = apps,
                chosen = picked intersect rejecting.toSet(),
                onChoose = { picked = it },
                onRequest = {
                    val asked = picked intersect rejecting.toSet()
                    picked = emptySet()
                    onBack()
                    // Empty if tapped again as the page leaves.
                    if (asked.isNotEmpty()) actions.onAcceptCertificate(asked)
                },
                onBack = onBack,
            )
        }
    }
}

/** By the names of the apps, as in the other app lists. */
private fun byName(apps: Map<String, InstalledApp>): Comparator<Pair<String, List<PinnedHost>>> = compareBy<Pair<String, List<PinnedHost>>, Any>(Collator.getInstance()) { (key) -> apps[key]?.label ?: key }.thenBy { it.first }

@Composable
private fun PinnedHosts(
    pinned: List<Pair<String, List<PinnedHost>>>,
    apps: Map<String, InstalledApp>,
    certificates: Map<String, CertificateOption>,
    actions: PinnedActions,
    severalReject: Boolean,
    onChooseApps: () -> Unit,
    onDismiss: () -> Unit,
) {
    var forgetting by rememberSaveable { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth()) {
        SheetHeading(stringResource(R.string.feature_settings_pinned))
        LazyColumn(Modifier.weight(1f, fill = false).fillMaxWidth(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp)) {
            item(key = "text") { SheetText(stringResource(R.string.feature_settings_pinned_text)) }
            item(key = "actions") { PinnedBulkActions(onChooseApps.takeIf { severalReject }, onForgetAll = { forgetting = true }) }
            for ((appKey, hosts) in pinned) {
                pinnedApp(appKey, hosts, apps[appKey], certificates[appKey], actions)
            }
        }
    }
    if (forgetting) {
        ForgetAllDialog(
            onForget = {
                actions.onForgetAll()
                onDismiss()
            },
            onDismiss = { forgetting = false },
        )
    }
}

/** What a page of the sheet is about, under its heading. */
@Composable
internal fun SheetText(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(start = 8.dp, end = 8.dp, bottom = 16.dp),
    )
}

/** The actions on several apps. [onChooseApps] is null for a single app, which has its own switch. */
@Composable
private fun PinnedBulkActions(onChooseApps: (() -> Unit)?, onForgetAll: () -> Unit) {
    val count = if (onChooseApps == null) 1 else 2
    SegmentedGroup(count) { index ->
        if (onChooseApps != null && index == 0) {
            SegmentedItem(
                index = index,
                count = count,
                headline = stringResource(R.string.feature_settings_certificate_apps),
                leading = { Icon(AdbIcons.VerifiedUser, contentDescription = null, Modifier.size(20.dp)) },
                trailing = { Icon(AdbIcons.ChevronRight, contentDescription = null) },
                headlineLines = 2,
                onClick = onChooseApps,
            )
        } else {
            SegmentedItem(
                index = index,
                count = count,
                headline = stringResource(R.string.feature_settings_forget_all),
                leading = { Icon(AdbIcons.Delete, contentDescription = null, Modifier.size(20.dp)) },
                onClick = onForgetAll,
            )
        }
    }
}

/** An app with the [hosts] it refused, and its certificate switch where it has one. */
private fun LazyListScope.pinnedApp(appKey: String, hosts: List<PinnedHost>, app: InstalledApp?, certificate: CertificateOption?, actions: PinnedActions) {
    val packageName = hosts.first().packageName
    item(key = "app-$appKey") {
        val label = pinnedLabel(hosts.first(), app)
        Box(Modifier.animatedRow(this, MaterialTheme.motionScheme)) {
            SectionHeader(label, trailing = hosts.size.toString(), leading = { AppIcon(app, label, size = 24.dp) })
        }
    }
    // The last row, without a host, is the switch.
    val rows = hosts.map(PinnedHost::host) + listOfNotNull(certificate).map { null }
    segmentedItems(rows, key = { host -> if (host == null) "certificate-$appKey" else "host-$appKey-$host" }) { index, count, host ->
        if (host != null) {
            SegmentedItem(
                index = index,
                count = count,
                headline = host,
                headlineStyle = MaterialTheme.typography.bodyLarge.copy(fontFamily = FontFamily.Monospace),
                trailing = { TextButton(onClick = { actions.onForget(appKey, host) }) { Text(stringResource(R.string.feature_settings_forget)) } },
            )
        } else if (certificate != null) {
            CertificateItem(index, count, certificate, onChange = { accept ->
                if (accept) actions.onAcceptCertificate(setOf(packageName)) else actions.onRejectCertificate(packageName)
            })
        }
    }
}

@Composable
private fun pinnedLabel(host: PinnedHost, app: InstalledApp?): String {
    val name = host.packageName
    return when {
        name.startsWith('@') -> profileAppLabel(name.removePrefix("@"), name, host.profileSerial != null, sharedGroup = true)
        host.profileSerial != null -> profileAppLabel(name, name, work = true)
        else -> app?.label ?: name
    }
}

@Composable
private fun ForgetAllDialog(onForget: () -> Unit, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.feature_settings_forget_all_title)) },
        text = { Text(stringResource(R.string.feature_settings_forget_all_text)) },
        confirmButton = {
            TextButton(onClick = {
                onDismiss()
                onForget()
            }) { Text(stringResource(R.string.feature_settings_forget_all)) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.feature_settings_cancel)) } },
    )
}
