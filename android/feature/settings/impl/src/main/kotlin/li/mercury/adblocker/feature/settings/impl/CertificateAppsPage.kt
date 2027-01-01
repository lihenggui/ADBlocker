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

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.Checkbox
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TriStateCheckbox
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.InstalledApp
import li.mercury.adblocker.core.ui.AppIcon
import li.mercury.adblocker.core.ui.SegmentedToggleItem
import li.mercury.adblocker.core.ui.SheetHeading
import li.mercury.adblocker.core.ui.StepAction
import li.mercury.adblocker.core.ui.segmentedItems

/** Has the user choose which of [packages], listed in their order, accept our certificate. */
@Composable
internal fun CertificateAppsPage(
    packages: List<String>,
    apps: Map<String, InstalledApp>,
    chosen: Set<String>,
    onChoose: (Set<String>) -> Unit,
    onRequest: () -> Unit,
    onBack: () -> Unit,
) {
    Column(Modifier.fillMaxWidth()) {
        SheetHeading(
            stringResource(R.string.feature_settings_certificate_apps),
            navigationIcon = {
                IconButton(onClick = onBack) { Icon(AdbIcons.ArrowBack, contentDescription = stringResource(R.string.feature_settings_back)) }
            },
        )
        LazyColumn(Modifier.weight(1f, fill = false).fillMaxWidth(), contentPadding = PaddingValues(horizontal = 16.dp)) {
            item(key = "text") { SheetText(stringResource(R.string.feature_settings_certificate_apps_text)) }
            item(key = "all") {
                SelectAll(chosen.size, packages.size, onChange = { all -> onChoose(if (all) packages.toSet() else emptySet()) }, Modifier.padding(bottom = 8.dp))
            }
            segmentedItems(packages, key = { "app-$it" }) { index, count, name ->
                AppChoice(index, count, name, apps[name], picked = name in chosen, onChange = { onChoose(if (it) chosen + name else chosen - name) })
            }
        }
        Box(Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 16.dp), contentAlignment = Alignment.Center) {
            StepAction(
                if (chosen.isEmpty()) {
                    stringResource(R.string.feature_settings_certificate_apps_request)
                } else {
                    stringResource(R.string.feature_settings_certificate_apps_request_count, chosen.size)
                },
                onClick = onRequest,
                // Across a phone, but no long bar in a wider window.
                modifier = Modifier.widthIn(max = 400.dp),
                enabled = chosen.isNotEmpty(),
            )
        }
    }
}

/** The parent of the other checkboxes: a tap chooses all, or none if all are chosen. */
@Composable
private fun SelectAll(chosen: Int, count: Int, onChange: (Boolean) -> Unit, modifier: Modifier = Modifier) {
    val state = when (chosen) {
        0 -> ToggleableState.Off
        count -> ToggleableState.On
        else -> ToggleableState.Indeterminate
    }
    SegmentedToggleItem(
        index = 0,
        count = 1,
        headline = stringResource(R.string.feature_settings_certificate_apps_all),
        checked = state == ToggleableState.On,
        onCheckedChange = onChange,
        // The row knows only on and off.
        modifier = modifier.semantics { toggleableState = state },
        trailing = { TriStateCheckbox(state, onClick = null) },
    )
}

@Composable
private fun AppChoice(index: Int, count: Int, name: String, app: InstalledApp?, picked: Boolean, onChange: (Boolean) -> Unit) {
    val label = app?.label ?: name
    SegmentedToggleItem(
        index = index,
        count = count,
        headline = label,
        checked = picked,
        onCheckedChange = onChange,
        supporting = if (label != name) {
            { Text(name, fontFamily = FontFamily.Monospace, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        } else {
            null
        },
        leading = { AppIcon(app, label) },
        showsSelection = true,
        trailing = { Checkbox(checked = picked, onCheckedChange = null) },
    )
}
