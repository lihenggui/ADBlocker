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

package li.mercury.adblocker.core.ui

import androidx.compose.foundation.layout.size
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.CertificateOption
import li.mercury.adblocker.core.model.CertificateRequest
import li.mercury.adblocker.core.model.HookEffect

/** The row of a [SegmentedGroup] that lets an app accept our certificate. */
@Composable
fun CertificateItem(index: Int, count: Int, option: CertificateOption, onChange: (Boolean) -> Unit, modifier: Modifier = Modifier) {
    SegmentedToggleItem(
        index = index,
        count = count,
        headline = stringResource(R.string.core_ui_certificate_accept),
        checked = option.accepts,
        onCheckedChange = onChange,
        modifier = modifier,
        supporting = if (option.stillRejects) {
            { Text(stringResource(R.string.core_ui_certificate_still_rejected)) }
        } else {
            null
        },
        headlineLines = 2,
        trailing = {
            Switch(
                checked = option.accepts,
                onCheckedChange = null,
                thumbContent = if (option.accepts) {
                    { Icon(AdbIcons.Check, contentDescription = null, Modifier.size(SwitchDefaults.IconSize)) }
                } else {
                    null
                },
            )
        },
    )
}

/** Says where to allow the [request], and then what to do if it was not allowed. */
@Composable
fun CertificateRequestDialog(request: CertificateRequest, appLabel: String, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(if (request.refused) R.string.core_ui_certificate_refused else R.string.core_ui_certificate_waiting)) },
        text = {
            Text(
                if (request.refused) {
                    stringResource(R.string.core_ui_certificate_refused_text, appLabel, request.framework)
                } else {
                    stringResource(R.string.core_ui_certificate_waiting_text, request.framework)
                },
            )
        },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(if (request.refused) R.string.core_ui_ok else R.string.core_ui_cancel)) }
        },
    )
}

/** Says when a changed switch takes effect, and offers [onForceStop] if the app has to restart for it. */
fun certificateMessage(effect: HookEffect, appLabel: String, onForceStop: () -> Unit): UiMessage = when (effect) {
    HookEffect.AfterRestart -> UiMessage(R.string.core_ui_certificate_after_restart, listOf(appLabel), actionLabel = R.string.core_ui_force_stop) { onForceStop() }
    HookEffect.NextStart -> UiMessage(R.string.core_ui_certificate_next_start, listOf(appLabel))
}
