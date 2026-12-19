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

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LoadingIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.BundledExclusionEntry
import li.mercury.adblocker.core.model.BundledExclusionSource
import li.mercury.adblocker.core.model.BundledExclusions
import li.mercury.adblocker.core.model.HttpsExclusionPolicy
import li.mercury.adblocker.core.model.LoadFailure
import li.mercury.adblocker.core.model.ReadState
import li.mercury.adblocker.core.model.clampBundledExclusionQuery

/**
 * Read-only browser and search sheet for bundled HTTPS exclusion rules.
 * Entries stay read-only; concrete hosts can be overridden with `!host`
 * after an explicit confirmation.
 */
@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun BundledExclusionsSheet(
    state: ReadState<BundledExclusions>,
    query: String,
    source: String?,
    userExclusions: ReadState<List<String>>,
    onQueryChange: (String) -> Unit,
    onSourceChange: (String?) -> Unit,
    onForceDecrypt: (String) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    onRetryUserExclusions: () -> Unit = {},
) {
    var pendingOverride by remember { mutableStateOf<BundledExclusionEntry?>(null) }
    val policy = remember(userExclusions) { userExclusions.valueOrNull?.let(::HttpsExclusionPolicy) }
    AdaptiveSheet(
        onDismiss = onDismiss,
        title = stringResource(R.string.core_ui_bundled_exclusions_title),
        modifier = modifier,
        scrollable = false,
    ) {
        BundledExclusionsControls(state.valueOrNull?.sources.orEmpty(), query, source, onQueryChange, onSourceChange)
        BundledExclusionsBody(
            state = state,
            selectedSource = source,
            userExclusions = userExclusions,
            policy = policy,
            onRequestOverride = { pendingOverride = it },
            onRetryUserExclusions = onRetryUserExclusions,
            modifier = Modifier.weight(1f, fill = false),
        )
    }
    pendingOverride?.let { entry ->
        val host = entry.overrideHost
        if (host != null) {
            ForceDecryptDialog(
                host = host,
                sourceLabel = bundledExclusionSourceName(entry.source),
                onConfirm = {
                    pendingOverride = null
                    onForceDecrypt(host)
                    // Dismiss the sheet so the screen's snackbar (Undo or error) is visible.
                    onDismiss()
                },
                onDismiss = { pendingOverride = null },
            )
        }
    }
}

@Composable
private fun BundledExclusionsControls(
    sources: List<BundledExclusionSource>,
    query: String,
    selectedSource: String?,
    onQueryChange: (String) -> Unit,
    onSourceChange: (String?) -> Unit,
) {
    Column(Modifier.padding(horizontal = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(
            stringResource(R.string.core_ui_bundled_exclusions_note),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        TextField(
            value = query,
            onValueChange = { onQueryChange(clampBundledExclusionQuery(it)) },
            placeholder = { Text(stringResource(R.string.core_ui_bundled_exclusions_search_hint)) },
            leadingIcon = { Icon(AdbIcons.Search, contentDescription = null) },
            trailingIcon = if (query.isNotEmpty()) {
                {
                    IconButton(onClick = { onQueryChange("") }) {
                        Icon(AdbIcons.Close, contentDescription = stringResource(R.string.core_ui_clear_search))
                    }
                }
            } else {
                null
            },
            singleLine = true,
            textStyle = MaterialTheme.typography.bodyLarge.copy(
                fontFamily = FontFamily.Monospace,
                textDirection = TextDirection.Ltr,
                textAlign = TextAlign.Left,
            ),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Search),
            modifier = Modifier.fillMaxWidth(),
        )
        if (sources.isNotEmpty()) {
            SourceFilterChips(sources, selectedSource, onSourceChange)
        }
    }
}

@Composable
private fun SourceFilterChips(
    sources: List<BundledExclusionSource>,
    selectedSource: String?,
    onSourceChange: (String?) -> Unit,
) {
    Row(Modifier.horizontalScroll(rememberScrollState()).selectableGroup(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        SourceChip(
            label = stringResource(R.string.core_ui_bundled_exclusions_all),
            selected = selectedSource == null,
            onClick = { onSourceChange(null) },
        )
        for (source in sources) {
            SourceChip(
                label = bundledExclusionSourceName(source.id),
                selected = selectedSource == source.id,
                onClick = { onSourceChange(source.id) },
            )
        }
    }
}

@Composable
private fun SourceChip(label: String, selected: Boolean, onClick: () -> Unit) {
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

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
private fun BundledExclusionsBody(
    state: ReadState<BundledExclusions>,
    selectedSource: String?,
    userExclusions: ReadState<List<String>>,
    policy: HttpsExclusionPolicy?,
    onRequestOverride: (BundledExclusionEntry) -> Unit,
    onRetryUserExclusions: () -> Unit,
    modifier: Modifier = Modifier,
) {
    when (state) {
        ReadState.Pending -> Box(modifier.fillMaxWidth().padding(32.dp), contentAlignment = Alignment.Center) {
            LoadingIndicator()
        }

        is ReadState.Unavailable -> Text(
            if (state.failure == LoadFailure.ModuleOutdated) {
                stringResource(R.string.core_ui_bundled_exclusions_unavailable)
            } else {
                failureText(state.failure)
            },
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = modifier.padding(horizontal = 24.dp, vertical = 20.dp),
        )

        is ReadState.Available -> BundledExclusionsList(
            bundled = state.value,
            selectedSource = selectedSource,
            userExclusions = userExclusions,
            policy = policy,
            onRequestOverride = onRequestOverride,
            onRetryUserExclusions = onRetryUserExclusions,
            modifier = modifier,
        )
    }
}

@Composable
private fun BundledExclusionsList(
    bundled: BundledExclusions,
    selectedSource: String?,
    userExclusions: ReadState<List<String>>,
    policy: HttpsExclusionPolicy?,
    onRequestOverride: (BundledExclusionEntry) -> Unit,
    onRetryUserExclusions: () -> Unit,
    modifier: Modifier = Modifier,
) {
    LazyColumn(
        contentPadding = PaddingValues(start = 24.dp, end = 24.dp, top = 12.dp, bottom = 24.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        if (!bundled.ready && bundled.total > 0) {
            item(key = "partial") {
                val readyCount = bundled.sources.count { it.ready }
                Text(
                    stringResource(R.string.core_ui_bundled_exclusions_partial, readyCount, bundled.sources.size),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(bottom = 8.dp),
                )
            }
        }
        if (userExclusions is ReadState.Unavailable) {
            item(key = "user-policy-unavailable") {
                UserPolicyUnavailableNotice(userExclusions.failure, onRetryUserExclusions)
            }
        }
        if (bundled.entries.isEmpty()) {
            item(key = "empty") {
                val selectedMissing = !bundled.ready &&
                    selectedSource != null &&
                    bundled.sources.firstOrNull { it.id == selectedSource }?.ready == false
                val text = when {
                    bundled.total == 0 -> R.string.core_ui_bundled_exclusions_empty
                    selectedMissing -> R.string.core_ui_bundled_exclusions_source_pending
                    else -> R.string.core_ui_bundled_exclusions_no_matches
                }
                Text(
                    stringResource(text),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(vertical = 16.dp),
                )
            }
            return@LazyColumn
        }
        if (bundled.matched > bundled.entries.size) {
            item(key = "truncated") {
                Text(
                    pluralStringResource(
                        R.plurals.core_ui_bundled_exclusions_showing,
                        bundled.matched,
                        bundled.entries.size,
                        formatCount(bundled.matched),
                    ),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(bottom = 8.dp),
                )
            }
        }
        segmentedItems(bundled.entries, key = { "${it.source}:${it.rule}" }) { index, count, entry ->
            BundledExclusionRow(
                entry = entry,
                index = index,
                count = count,
                policy = policy,
                onRequestOverride = { onRequestOverride(entry) },
            )
        }
    }
}

@Composable
private fun UserPolicyUnavailableNotice(failure: LoadFailure, onRetry: () -> Unit) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            stringResource(R.string.core_ui_bundled_exclusions_user_policy_unavailable, failureText(failure)),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.weight(1f),
        )
        TextButton(onClick = onRetry) {
            Text(stringResource(R.string.core_ui_retry))
        }
    }
}

@Composable
private fun BundledExclusionRow(
    entry: BundledExclusionEntry,
    index: Int,
    count: Int,
    policy: HttpsExclusionPolicy?,
    onRequestOverride: () -> Unit,
) {
    val sourceLabel = bundledExclusionSourceName(entry.source)
    val host = entry.overrideHost
    val canOverride = host != null && policy != null
    val overridden = canOverride && policy.isOverridden(host)
    SegmentedItem(
        index = index,
        count = count,
        headline = entry.rule,
        headlineStyle = MaterialTheme.typography.bodyLarge.copy(fontFamily = FontFamily.Monospace),
        headlineLines = Int.MAX_VALUE,
        supporting = {
            Text(
                stringResource(R.string.core_ui_bundled_exclusions_entry_source, sourceLabel),
                modifier = Modifier.alpha(READONLY_ALPHA),
            )
        },
        leading = { Icon(AdbIcons.Lock, contentDescription = null, Modifier.size(20.dp).alpha(READONLY_ALPHA)) },
        trailing = if (canOverride) {
            {
                TextButton(onClick = onRequestOverride, enabled = !overridden) {
                    Text(
                        stringResource(
                            if (overridden) R.string.core_ui_bundled_exclusions_overridden else R.string.core_ui_bundled_exclusions_force_decrypt,
                        ),
                    )
                }
            }
        } else {
            null
        },
    )
}

@Composable
private fun ForceDecryptDialog(
    host: String,
    sourceLabel: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.core_ui_force_decrypt_title)) },
        text = {
            Text(stringResource(R.string.core_ui_force_decrypt_text, isolateLtr(host), sourceLabel, isolateLtr("!$host")))
        },
        confirmButton = {
            Button(onClick = onConfirm) { Text(stringResource(R.string.core_ui_force_decrypt_confirm)) }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.core_ui_cancel)) }
        },
    )
}

@Composable
fun bundledExclusionSourceName(id: String): String = when (id) {
    "banks" -> stringResource(R.string.core_ui_bundled_source_banks)
    "sensitive" -> stringResource(R.string.core_ui_bundled_source_sensitive)
    "android" -> stringResource(R.string.core_ui_bundled_source_android)
    "firefox" -> stringResource(R.string.core_ui_bundled_source_firefox)
    "issues" -> stringResource(R.string.core_ui_bundled_source_issues)
    else -> id
}

private const val READONLY_ALPHA = 0.72f
