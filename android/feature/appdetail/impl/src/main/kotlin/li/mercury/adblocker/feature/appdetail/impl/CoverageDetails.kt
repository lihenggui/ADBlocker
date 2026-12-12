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

package li.mercury.adblocker.feature.appdetail.impl

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons
import li.mercury.adblocker.core.model.AppCount
import li.mercury.adblocker.core.model.BlockedCount
import li.mercury.adblocker.core.model.FilteringCoverage
import li.mercury.adblocker.core.model.PassReason
import li.mercury.adblocker.core.ui.Reveal
import li.mercury.adblocker.core.ui.formatCount

@Composable
internal fun CoverageDetails(counts: AppCount?, onOpenActivity: () -> Unit, modifier: Modifier = Modifier) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    CoverageContent(counts, expanded, { expanded = !expanded }, onOpenActivity, modifier)
}

@Composable
internal fun CoverageContent(counts: AppCount?, expanded: Boolean, onToggle: () -> Unit, onOpenActivity: () -> Unit, modifier: Modifier = Modifier) {
    val rotation by animateFloatAsState(
        if (expanded) 180f else 0f,
        animationSpec = MaterialTheme.motionScheme.defaultSpatialSpec(),
        label = "filterDetails",
    )
    val summary = when {
        counts == null -> R.string.feature_appdetail_coverage_empty
        counts.coverage == null -> R.string.feature_appdetail_coverage_legacy
        else -> R.string.feature_appdetail_coverage_title
    }
    val canExpand = counts?.coverage != null
    val description = stringResource(if (expanded) R.string.feature_appdetail_coverage_open else R.string.feature_appdetail_coverage_closed)
    Column(modifier.fillMaxWidth()) {
        HorizontalDivider(Modifier.padding(horizontal = 16.dp))
        val toggle = if (canExpand) {
            Modifier.clickable(role = Role.Button, onClick = onToggle).semantics { stateDescription = description }
        } else {
            Modifier
        }
        Row(
            Modifier.fillMaxWidth().then(toggle).heightIn(min = 56.dp).padding(horizontal = 16.dp, vertical = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                stringResource(summary),
                modifier = Modifier.weight(1f),
                style = if (canExpand) MaterialTheme.typography.titleSmall else MaterialTheme.typography.bodyMedium,
                color = if (canExpand) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (canExpand) Icon(AdbIcons.ExpandMore, null, Modifier.rotate(rotation), tint = MaterialTheme.colorScheme.primary)
        }
        Reveal(expanded && canExpand) {
            counts?.coverage?.let { coverage ->
                CoverageReport(counts.week, coverage, onOpenActivity)
            }
        }
    }
}

@Composable
private fun CoverageReport(blocked: BlockedCount, coverage: FilteringCoverage, onOpenActivity: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Surface(shape = MaterialTheme.shapes.large, color = MaterialTheme.colorScheme.surface) {
            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Metric(R.string.feature_appdetail_coverage_hosts, blocked.hosts)
                Metric(R.string.feature_appdetail_coverage_blocked, blocked.requests)
                Metric(R.string.feature_appdetail_coverage_allowed, coverage.requestsAllowed)
                HorizontalDivider()
                Metric(R.string.feature_appdetail_coverage_decrypted, coverage.decrypted)
                if (!coverage.partial || coverage.encrypted > 0) {
                    Metric(R.string.feature_appdetail_coverage_encrypted, coverage.encrypted)
                }
            }
        }
        if (coverage.encrypted > 0) {
            Text(
                stringResource(R.string.feature_appdetail_coverage_why),
                modifier = Modifier.padding(start = 4.dp, top = 8.dp).semantics { heading() },
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.primary,
            )
            for ((reason, n) in coverage.tlsPassthrough.entries.sortedWith(compareByDescending<Map.Entry<PassReason, Long>> { it.value }.thenBy { it.key })) {
                Metric(reason.label(), n, Modifier.padding(horizontal = 4.dp))
            }
        }
        if (coverage.partial) CoverageNote(R.string.feature_appdetail_coverage_partial)
        CoverageNote(R.string.feature_appdetail_coverage_note)
        TextButton(onClick = onOpenActivity, modifier = Modifier.align(Alignment.End)) {
            Text(stringResource(R.string.feature_appdetail_requests))
        }
    }
}

@Composable
private fun CoverageNote(label: Int) {
    Text(stringResource(label), Modifier.padding(horizontal = 4.dp), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable
private fun Metric(label: Int, n: Long, modifier: Modifier = Modifier) {
    Row(
        modifier.fillMaxWidth().semantics(mergeDescendants = true) {},
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(stringResource(label), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1.7f))
        Text(
            formatCount(n),
            style = MaterialTheme.typography.titleSmall.copy(fontFeatureSettings = "tnum"),
            modifier = Modifier.weight(1f),
            textAlign = TextAlign.End,
        )
    }
}

private fun PassReason.label() = when (this) {
    PassReason.Pinned -> R.string.feature_appdetail_coverage_pinned
    PassReason.DomainOnly -> R.string.feature_appdetail_coverage_domain
    PassReason.ExclusionsPending -> R.string.feature_appdetail_coverage_wait
    PassReason.Excluded -> R.string.feature_appdetail_coverage_excluded
    PassReason.Trusted -> R.string.feature_appdetail_coverage_trusted
    PassReason.Temporary -> R.string.feature_appdetail_coverage_temporary
    PassReason.Sensitive -> R.string.feature_appdetail_coverage_sensitive
    PassReason.NoName -> R.string.feature_appdetail_coverage_noname
    PassReason.Untrusted -> R.string.feature_appdetail_coverage_untrusted
    PassReason.Unverified -> R.string.feature_appdetail_coverage_unverified
    PassReason.Other -> R.string.feature_appdetail_coverage_other
}
