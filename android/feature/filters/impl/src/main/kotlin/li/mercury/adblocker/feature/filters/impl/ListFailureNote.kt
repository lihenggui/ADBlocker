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

package li.mercury.adblocker.feature.filters.impl

import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.model.ListFailure
import li.mercury.adblocker.core.ui.isolateLtr

@Composable
internal fun ListFailureNote(error: String, failure: ListFailure?, usesVpn: Boolean) {
    val cause = stringResource(R.string.feature_filters_list_last_error, isolateLtr(error))
    if (failure == null) {
        Text(cause, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(stringResource(failure.explanation), style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.error)
        if (failure.isNetwork) {
            val hint = if (usesVpn) R.string.feature_filters_failure_hint_vpn else R.string.feature_filters_failure_hint
            Text(stringResource(hint), style = MaterialTheme.typography.bodyMedium)
        }
        Text(cause, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@get:StringRes
private val ListFailure.explanation: Int
    get() = when (this) {
        ListFailure.Dns -> R.string.feature_filters_failure_dns
        ListFailure.Connect -> R.string.feature_filters_failure_connect
        ListFailure.Tls -> R.string.feature_filters_failure_tls
        ListFailure.Timeout -> R.string.feature_filters_failure_timeout
        ListFailure.Server -> R.string.feature_filters_failure_server
        ListFailure.Missing -> R.string.feature_filters_failure_missing
        ListFailure.Content -> R.string.feature_filters_failure_content
        ListFailure.Size -> R.string.feature_filters_failure_size
    }

private val ListFailure.isNetwork: Boolean
    get() = when (this) {
        ListFailure.Dns, ListFailure.Connect, ListFailure.Tls, ListFailure.Timeout -> true
        ListFailure.Server, ListFailure.Missing, ListFailure.Content, ListFailure.Size -> false
    }
