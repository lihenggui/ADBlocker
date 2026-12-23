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

import li.mercury.adblocker.core.data.CatalogEntry
import li.mercury.adblocker.core.model.FilterList

/** What a query finds in each part of the page. */
data class FiltersSearchResults(
    val subscribed: List<FilterList>,
    val catalog: List<CatalogEntry>,
    /** With their place among the user's rules, which tells two equal ones apart. */
    val rules: List<IndexedValue<String>>,
    val trusted: List<String>,
) {
    val isEmpty: Boolean get() = subscribed.isEmpty() && catalog.isEmpty() && rules.isEmpty() && trusted.isEmpty()
}

/** Null when [query] asks for nothing. */
internal fun FiltersUiState.search(query: String): FiltersSearchResults? {
    if (query.isEmpty()) return null
    fun matches(text: String) = text.contains(query, ignoreCase = true)
    return FiltersSearchResults(
        subscribed = lists.filter { matches(listTitle(it)) || matches(it.url) },
        catalog = catalog.filter { matches(it.title) || matches(it.url) },
        rules = userRules.lines.withIndex().filter { matches(it.value) },
        trusted = trusted.filter(::matches),
    )
}
