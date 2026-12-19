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

package li.mercury.adblocker.core.data.protocol

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import li.mercury.adblocker.core.model.BundledExclusionEntry
import li.mercury.adblocker.core.model.BundledExclusionSource
import li.mercury.adblocker.core.model.BundledExclusions

@Serializable
private class BundledExclusionsDto(
    val ready: Boolean,
    val total: Int,
    val sources: List<BundledExclusionSourceDto>,
    val matched: Int,
    val entries: List<BundledExclusionEntryDto>,
)

@Serializable
private class BundledExclusionSourceDto(
    val id: String,
    val count: Int,
    val ready: Boolean? = null,
)

@Serializable
private class BundledExclusionEntryDto(
    val rule: String,
    val source: String,
    @SerialName("override_host") val overrideHost: String? = null,
)

fun parseBundledHttpsExclusions(text: String): BundledExclusions = reading("bundled https exclusions") {
    val dto = json.decodeFromString<BundledExclusionsDto>(text)
    require(dto.total >= 0 && dto.matched >= 0)
    BundledExclusions(
        ready = dto.ready,
        total = dto.total,
        sources = dto.sources.map {
            require(it.id.isNotEmpty() && it.count >= 0)
            BundledExclusionSource(it.id, it.count, it.ready ?: (it.count > 0))
        },
        matched = dto.matched,
        entries = dto.entries.map {
            require(it.rule.isNotEmpty() && it.source.isNotEmpty())
            BundledExclusionEntry(it.rule, it.source, it.overrideHost?.takeIf(String::isNotEmpty))
        },
    )
}

@Serializable
private class ListUrlDto(
    val url: String,
)

fun parseListUrl(text: String): String = reading("list replace") {
    val dto = json.decodeFromString<ListUrlDto>(text)
    require(dto.url.isNotEmpty())
    dto.url
}
