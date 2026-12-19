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

package li.mercury.adblocker.feature.activity.impl

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.AppIdentity
import li.mercury.adblocker.core.model.InstalledApp
import li.mercury.adblocker.core.ui.AdaptiveSheet
import li.mercury.adblocker.core.ui.AppIcon
import li.mercury.adblocker.core.ui.SectionHeader
import li.mercury.adblocker.core.ui.SegmentedGroup
import li.mercury.adblocker.core.ui.SegmentedItem
import li.mercury.adblocker.core.ui.formatCount
import li.mercury.adblocker.core.ui.profileAppLabel
import li.mercury.adblocker.core.ui.segmentedItems
import java.text.Collator

internal data class ActivityAppOption(
    val appKey: String,
    val app: InstalledApp?,
    val eventCount: Int,
) {
    val identity: AppIdentity get() = AppIdentity.fromKey(appKey)
    val displayLabel: String get() = app?.label ?: identity.packageName.removePrefix("@")
}

internal fun buildAppPickerGroups(state: ActivityUiState): Pair<List<ActivityAppOption>, List<ActivityAppOption>> {
    val collator = Collator.getInstance()
    val byKey = state.apps.valueOrNull?.byKey.orEmpty()
    val counts = state.events.groupingBy { it.appKey }.eachCount()
    val active = counts.entries
        .map { (key, count) -> ActivityAppOption(key, byKey[key], count) }
        .sortedWith(compareByDescending<ActivityAppOption> { it.eventCount }.thenBy(collator) { it.displayLabel })
    val activeKeys = active.mapTo(HashSet(), ActivityAppOption::appKey)
    val others = state.apps.valueOrNull?.filtered.orEmpty()
        .filter { it.appKey !in activeKeys && (it.hasInternet || it.appKey == state.packageName) }
        .map { ActivityAppOption(it.appKey, it, 0) }
        .toMutableList()
    val selected = state.packageName
    if (selected != null && selected !in activeKeys && others.none { it.appKey == selected }) {
        others.add(ActivityAppOption(selected, byKey[selected], 0))
        others.sortWith(compareBy(collator) { it.displayLabel })
    }
    return active to others
}

@Composable
internal fun AppPickerSheet(
    state: ActivityUiState,
    onSelect: (String?) -> Unit,
    onDismiss: () -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    val trimmed = query.trim()
    val (allActive, allOthers) = remember(state.events, state.apps, state.packageName) { buildAppPickerGroups(state) }
    val active = remember(allActive, trimmed) { allActive.matching(trimmed) }
    val others = remember(allOthers, trimmed) { allOthers.matching(trimmed) }

    AdaptiveSheet(
        onDismiss = onDismiss,
        title = stringResource(R.string.feature_activity_filter_by_app),
        scrollable = false,
    ) {
        AppPickerSearchField(query = query, onQueryChange = { query = it })
        AppPickerList(
            trimmedQuery = trimmed,
            selectedKey = state.packageName,
            active = active,
            others = others,
            onSelect = {
                onSelect(it)
                onDismiss()
            },
            modifier = Modifier.weight(1f, fill = false),
        )
    }
}

@Composable
private fun AppPickerSearchField(query: String, onQueryChange: (String) -> Unit) {
    Column(Modifier.padding(horizontal = 24.dp).padding(bottom = 8.dp)) {
        TextField(
            value = query,
            onValueChange = onQueryChange,
            placeholder = { Text(stringResource(R.string.feature_activity_app_search_hint)) },
            leadingIcon = { Icon(AdbIcons.Search, contentDescription = null) },
            trailingIcon = if (query.isNotEmpty()) {
                {
                    IconButton(onClick = { onQueryChange("") }) {
                        Icon(AdbIcons.Close, contentDescription = stringResource(R.string.feature_activity_clear_search))
                    }
                }
            } else {
                null
            },
            singleLine = true,
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun AppPickerList(
    trimmedQuery: String,
    selectedKey: String?,
    active: List<ActivityAppOption>,
    others: List<ActivityAppOption>,
    onSelect: (String?) -> Unit,
    modifier: Modifier = Modifier,
) {
    LazyColumn(
        contentPadding = PaddingValues(start = 24.dp, end = 24.dp, top = 4.dp, bottom = 24.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        if (trimmedQuery.isEmpty()) {
            item(key = "all-apps") {
                SegmentedGroup(1) {
                    SegmentedItem(
                        index = 0,
                        count = 1,
                        headline = stringResource(R.string.feature_activity_all_apps),
                        leading = { Icon(AdbIcons.Apps, contentDescription = null, Modifier.size(24.dp)) },
                        trailing = if (selectedKey == null) {
                            { Icon(AdbIcons.Check, contentDescription = null) }
                        } else {
                            null
                        },
                        selected = selectedKey == null,
                        onClick = { onSelect(null) },
                    )
                }
            }
        }
        appPickerSection(
            keyPrefix = "active",
            titleRes = R.string.feature_activity_apps_in_recording,
            options = active,
            selectedKey = selectedKey,
            showCount = true,
            onSelect = onSelect,
        )
        appPickerSection(
            keyPrefix = "other",
            titleRes = R.string.feature_activity_other_filtered_apps,
            options = others,
            selectedKey = selectedKey,
            showCount = false,
            onSelect = onSelect,
        )
        if (trimmedQuery.isNotEmpty() && active.isEmpty() && others.isEmpty()) {
            item(key = "none") {
                Text(
                    stringResource(R.string.feature_activity_app_search_none),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(vertical = 16.dp),
                )
            }
        }
    }
}

private fun LazyListScope.appPickerSection(
    keyPrefix: String,
    titleRes: Int,
    options: List<ActivityAppOption>,
    selectedKey: String?,
    showCount: Boolean,
    onSelect: (String) -> Unit,
) {
    if (options.isEmpty()) return
    item(key = "$keyPrefix-header") {
        SectionHeader(stringResource(titleRes), trailing = options.size.toString())
    }
    segmentedItems(options, key = { "$keyPrefix-${it.appKey}" }) { index, count, option ->
        AppPickerRow(option, index, count, selected = option.appKey == selectedKey, showCount = showCount) {
            onSelect(option.appKey)
        }
    }
}

@Composable
private fun AppPickerRow(
    option: ActivityAppOption,
    index: Int,
    count: Int,
    selected: Boolean,
    showCount: Boolean,
    onClick: () -> Unit,
) {
    val identity = option.identity
    val label = profileAppLabel(option.displayLabel, identity.packageName, identity.profileSerial != null, identity.isSharedGroup)
    SegmentedItem(
        index = index,
        count = count,
        headline = label,
        supporting = if (option.displayLabel != identity.packageName) {
            { Text(identity.packageName, fontFamily = FontFamily.Monospace, maxLines = 1) }
        } else {
            null
        },
        leading = { AppIcon(option.app, option.displayLabel, size = 24.dp) },
        trailing = when {
            showCount -> {
                {
                    Surface(
                        shape = MaterialTheme.shapes.small,
                        color = if (selected) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceContainerHighest,
                        contentColor = if (selected) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurfaceVariant,
                    ) {
                        Text(
                            formatCount(option.eventCount),
                            style = MaterialTheme.typography.labelMedium,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        )
                    }
                }
            }

            selected -> {
                { Icon(AdbIcons.Check, contentDescription = null) }
            }

            else -> null
        },
        selected = selected,
        onClick = onClick,
    )
}

private fun List<ActivityAppOption>.matching(query: String): List<ActivityAppOption> {
    if (query.isEmpty()) return this
    return filter { option ->
        option.displayLabel.contains(query, ignoreCase = true) ||
            option.identity.packageName.contains(query, ignoreCase = true)
    }
}
