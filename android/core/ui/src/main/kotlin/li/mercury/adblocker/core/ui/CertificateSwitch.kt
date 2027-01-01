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

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearWavyProgressIndicator
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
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
        headlineLines = 3,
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

/** Says where to allow the [request], or what to do after a refusal. [label] names an app by its package. */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun CertificateRequestDialog(request: CertificateRequest, label: (String) -> String, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        // The bell is what to look for: the request is answered in the notification shade.
        icon = {
            FadeThrough(request.refused, { it }, contentAlignment = Alignment.Center, label = "icon") { refused ->
                Icon(if (refused) AdbIcons.Info else AdbIcons.Notifications, contentDescription = null)
            }
        },
        title = {
            FadeThrough(request.refused, { it }, contentAlignment = Alignment.Center, label = "title") { refused ->
                Text(stringResource(if (refused) R.string.core_ui_certificate_refused else R.string.core_ui_certificate_waiting), modifier = Modifier.announced(refused), textAlign = TextAlign.Center)
            }
        },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                FadeThrough(request, CertificateRequest::refused, label = "text") { shown -> Text(requestText(shown, label), Modifier.announced(shown.refused)) }
                Reveal(!request.refused) { LinearWavyProgressIndicator(Modifier.fillMaxWidth().padding(top = 24.dp)) }
            }
        },
        // Closing the dialog does not withdraw the request, so this is no "Cancel".
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.core_ui_ok)) } },
    )
}

/** Has TalkBack read a refusal, which replaces the question while the dialog is open. */
private fun Modifier.announced(refused: Boolean): Modifier = if (refused) semantics { liveRegion = LiveRegionMode.Polite } else this

@Composable
private fun requestText(request: CertificateRequest, label: (String) -> String): String {
    val app = request.packages.singleOrNull()?.let(label)
    return when {
        request.refused && app != null -> stringResource(R.string.core_ui_certificate_refused_text, app, request.framework)
        request.refused -> stringResource(R.string.core_ui_certificate_apps_refused_text, request.framework)
        app != null -> stringResource(R.string.core_ui_certificate_waiting_text)
        else -> stringResource(R.string.core_ui_certificate_apps_waiting_text)
    }
}

/** Says when changed switches take effect, and offers [onForceStop] if apps have to restart. [label] names an app by its package. */
fun certificateMessage(effect: HookEffect, label: (String) -> String, onForceStop: () -> Unit): UiMessage {
    val app = effect.packages.singleOrNull()?.let(label)
    return when (effect) {
        is HookEffect.AfterRestart -> {
            val text = if (app == null) R.string.core_ui_certificate_apps_after_restart else R.string.core_ui_certificate_after_restart
            UiMessage(text, listOfNotNull(app), actionLabel = R.string.core_ui_force_stop) { onForceStop() }
        }

        is HookEffect.NextStart -> {
            val text = if (app == null) R.string.core_ui_certificate_apps_next_start else R.string.core_ui_certificate_next_start
            UiMessage(text, listOfNotNull(app))
        }
    }
}
