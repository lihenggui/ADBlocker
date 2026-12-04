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
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.model.FilteringScope

@Composable
fun FilteringScopeChoice(selected: FilteringScope, onSelect: (FilteringScope) -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true) {
    // Keep the last automatic scope while collapsing so the description does not flash to another scope's text.
    var lastAutomatic by remember {
        mutableStateOf(if (selected == FilteringScope.User) FilteringScope.User else FilteringScope.All)
    }
    if (selected.isAutomatic) lastAutomatic = selected
    Column(modifier.fillMaxWidth()) {
        SectionHeader(stringResource(R.string.core_ui_filtering_scope))
        ConnectedChoice(
            options = FilteringScope.entries,
            selected = selected,
            onSelect = onSelect,
            label = {
                stringResource(
                    when (it) {
                        FilteringScope.Chosen -> R.string.core_ui_scope_chosen
                        FilteringScope.User -> R.string.core_ui_scope_user
                        FilteringScope.All -> R.string.core_ui_scope_all
                    },
                )
            },
            enabled = enabled,
        )
        Reveal(selected.isAutomatic) {
            FadeThrough(lastAutomatic, { it }, label = "scope description") { scope ->
                Text(
                    stringResource(if (scope == FilteringScope.User) R.string.core_ui_scope_user_text else R.string.core_ui_scope_all_text),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }
        }
    }
}
