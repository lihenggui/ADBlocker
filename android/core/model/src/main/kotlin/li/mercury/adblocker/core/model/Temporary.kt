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

package li.mercury.adblocker.core.model

enum class TemporaryMode { AllowHost, AllowPath, SkipHttps }

enum class TemporaryIssue { Conflict, Full, Inactive }

sealed interface TemporaryChange {
    data object List : TemporaryChange
    data class Revoke(val id: String) : TemporaryChange
    data class Grant(
        val app: AppIdentity,
        val host: String,
        val mode: TemporaryMode,
        val address: String?,
        val minutes: Int,
    ) : TemporaryChange
}

data class TemporaryEntry(
    val id: String,
    val app: AppIdentity,
    val host: String,
    val mode: TemporaryMode,
    val address: String?,
    val remainingMs: Long,
)

data class TemporaryState(val entries: List<TemporaryEntry>, val issue: TemporaryIssue?)
