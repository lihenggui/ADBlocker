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

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.data.CatalogEntry
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.ListCategory
import li.mercury.adblocker.core.ui.AdaptiveSheet
import li.mercury.adblocker.core.ui.animatedRow
import li.mercury.adblocker.core.ui.categoryName
import li.mercury.adblocker.core.ui.segmentedItems

@Composable
internal fun CatalogSheet(
    entries: List<CatalogEntry>,
    onSubscribe: (CatalogEntry) -> Unit,
    onDismiss: () -> Unit,
) {
    var selectedCategory by rememberSaveable { mutableStateOf<ListCategory?>(null) }
    val categories = remember(entries) { entries.map(CatalogEntry::category).distinct() }
    val activeCategory = selectedCategory?.takeIf { it in categories }
    val shown = remember(entries, activeCategory) {
        if (activeCategory == null) entries else entries.filter { it.category == activeCategory }
    }
    val motion = MaterialTheme.motionScheme
    AdaptiveSheet(
        onDismiss = onDismiss,
        title = stringResource(R.string.feature_filters_catalog_title),
        scrollable = false,
    ) {
        if (categories.size > 1) {
            CatalogCategoryChips(categories, activeCategory) { selectedCategory = it }
        }
        LazyColumn(
            contentPadding = PaddingValues(start = 24.dp, end = 24.dp, top = 8.dp, bottom = 24.dp),
            modifier = Modifier.weight(1f, fill = false).fillMaxWidth(),
        ) {
            if (shown.isEmpty()) {
                item(key = "empty") {
                    Text(
                        stringResource(R.string.feature_filters_catalog_empty),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(vertical = 16.dp),
                    )
                }
            } else {
                segmentedItems(shown, key = { "cat-${it.url}" }) { index, count, entry ->
                    CatalogRow(entry, index, count, onSubscribe)
                }
                if (shown.any(CatalogEntry::cosmetic)) {
                    item(key = "cosmetic-note") {
                        Text(
                            stringResource(R.string.feature_filters_cosmetic_note),
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.animatedRow(this, motion).padding(top = 12.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun CatalogCategoryChips(
    categories: List<ListCategory>,
    selected: ListCategory?,
    onSelect: (ListCategory?) -> Unit,
) {
    Row(
        Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 24.dp).padding(bottom = 8.dp).selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        CatalogCategoryChip(
            label = stringResource(R.string.feature_filters_catalog_all),
            selected = selected == null,
            onClick = { onSelect(null) },
        )
        for (category in categories) {
            CatalogCategoryChip(
                label = stringResource(categoryName(category)),
                selected = selected == category,
                onClick = { onSelect(category) },
            )
        }
    }
}

@Composable
private fun CatalogCategoryChip(label: String, selected: Boolean, onClick: () -> Unit) {
    FilterChip(
        selected = selected,
        onClick = onClick,
        label = { Text(label) },
        leadingIcon = if (selected) {
            { Icon(AdbIcons.Check, contentDescription = null, Modifier.size(FilterChipDefaults.IconSize)) }
        } else {
            null
        },
        border = FilterChipDefaults.filterChipBorder(enabled = true, selected = selected, borderColor = MaterialTheme.colorScheme.outline),
        modifier = Modifier.semantics { role = Role.RadioButton },
    )
}
