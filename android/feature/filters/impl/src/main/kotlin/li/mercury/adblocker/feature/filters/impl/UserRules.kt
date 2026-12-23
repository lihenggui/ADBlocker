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

/** The user's rules, a line each and without the blank ones. */
data class UserRules(val lines: List<String> = emptyList()) {
    /** How many there are, without the comments. */
    val count: Int = lines.count { !it.startsWith('!') }

    companion object {
        fun of(text: String) = UserRules(text.lineSequence().filter { it.isNotBlank() }.toList())
    }
}
