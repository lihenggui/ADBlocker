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

package li.mercury.adblocker.core.testing

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import li.mercury.adblocker.core.data.repository.HookScopeRepository
import li.mercury.adblocker.core.model.HookScope
import java.time.Instant

/** A framework in memory, not connected until [connect]. As in a real one, [answer] changes the scope whether or not anyone waits for it. */
class TestHookScopeRepository : HookScopeRepository {
    private val scope = MutableStateFlow<HookScope?>(null)
    private var question: CompletableDeferred<Set<String>>? = null

    var loaded = emptyMap<String, Instant>()
    var running: Set<String>? = emptySet()
    val requested = mutableListOf<Set<String>>()
    val forceStopped = mutableListOf<String>()

    override val changes: Flow<Unit> = scope.drop(1).map {}

    fun connect(vararg packages: String) {
        scope.value = HookScope("Vector", packages.toSet())
    }

    fun answer(approved: Boolean) {
        val asked = checkNotNull(requested.lastOrNull()) { "Nothing was asked" }
        answer(if (approved) asked else emptySet())
    }

    fun answer(approved: Set<String>) {
        scope.update { it?.copy(packages = it.packages + approved) }
        question?.complete(approved)
    }

    override suspend fun scope(): HookScope? = scope.value

    override suspend fun loadedSince(packages: Set<String>): Map<String, Instant> = loaded.filterKeys(packages::contains)

    override suspend fun request(packages: Set<String>): Set<String> {
        requested += packages
        return CompletableDeferred<Set<String>>().also { question = it }.await()
    }

    override suspend fun remove(packageName: String) = scope.update { it?.copy(packages = it.packages - packageName) }

    override suspend fun running(packages: Set<String>): Set<String> = packages intersect checkNotNull(running) { "The processes cannot be read" }

    override suspend fun forceStop(packageName: String) {
        forceStopped += packageName
    }
}
