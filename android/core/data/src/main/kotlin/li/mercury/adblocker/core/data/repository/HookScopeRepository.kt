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

package li.mercury.adblocker.core.data.repository

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import li.mercury.adblocker.core.common.di.CurrentUserId
import li.mercury.adblocker.core.common.dispatchers.ADBlockerDispatchers.IO
import li.mercury.adblocker.core.common.dispatchers.Dispatcher
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.apps.AppProcess
import li.mercury.adblocker.core.data.apps.AppProcesses
import li.mercury.adblocker.core.data.hook.HookFramework
import li.mercury.adblocker.core.data.hook.HookFrameworkSource
import li.mercury.adblocker.core.model.HookScope
import java.time.Instant
import javax.inject.Inject
import javax.inject.Singleton
import kotlin.time.Duration.Companion.minutes

/**
 * The personal apps that the LSPosed module in this APK is enabled for, which
 * then accept our certificate. Apps are named by their package.
 */
interface HookScopeRepository {
    /** Told when a framework connects or leaves, and when the scope is changed from here. */
    val changes: Flow<Unit>

    /** Null in VPN mode, where the module does nothing, for a secondary user, and without a connected framework. */
    suspend fun scope(): HookScope?

    /**
     * Since when every process of these apps has had the module loaded. Apps
     * that are not running, or not entirely so, are left out, as are all of
     * them where the framework cannot tell.
     */
    suspend fun loadedSince(packages: Set<String>): Map<String, Instant>

    /**
     * Has the framework ask the user to enable the module for apps, in one
     * question or, in older frameworks, one for each app. Returns those
     * allowed once every question is answered, the first answer is a refusal,
     * or none comes for two minutes. A later answer still takes effect.
     */
    suspend fun request(packages: Set<String>): Set<String>

    suspend fun remove(packageName: String)

    /** Those of [packages] that are running. Includes apps that Android does not show us. */
    suspend fun running(packages: Set<String>): Set<String>

    suspend fun forceStop(packageName: String)
}

@Singleton
internal class DefaultHookScopeRepository @Inject constructor(
    private val source: HookFrameworkSource,
    private val processes: AppProcesses,
    private val userData: UserDataRepository,
    @CurrentUserId private val userId: Int,
    @Dispatcher(IO) private val io: CoroutineDispatcher,
) : HookScopeRepository {
    private val revision = MutableStateFlow(0)

    override val changes: Flow<Unit> = merge(source.framework.drop(1).map {}, revision.drop(1).map {})

    override suspend fun scope(): HookScope? = withContext(io) {
        if (userId != 0 || !userData.userData.first().capabilities.managesModule) return@withContext null
        val framework = source.framework.value ?: return@withContext null
        suspendRunCatching("hook scope") { HookScope(framework.name, framework.scope()) }.getOrNull()
    }

    override suspend fun loadedSince(packages: Set<String>): Map<String, Instant> = withContext(io) {
        if (packages.isEmpty()) return@withContext emptyMap()
        val hooked = source.framework.value?.hookedProcesses().orEmpty()
        if (hooked.isEmpty()) return@withContext emptyMap()
        processes.running(packages).filterValues { running -> running.isNotEmpty() && running.all { it.pid in hooked } }
            .mapValues { (_, running) -> running.maxOf(AppProcess::startedAt) }
    }

    override suspend fun request(packages: Set<String>): Set<String> = withContext(io) {
        val framework = connected()
        val answers = Channel<Set<String>>(packages.size)
        framework.requestScope(packages) { approved ->
            // Told from here, as the user can answer when nobody waits any longer.
            if (approved.isNotEmpty()) revision.update { it + 1 }
            answers.trySend(approved intersect packages)
        }
        val left = source.framework.filter { it != framework }.map<_, Set<String>> { throw AbdException.CommandFailed("the hook framework left") }
        var allowed = emptySet<String>()
        repeat(packages.size) {
            allowed += withTimeoutOrNull(ANSWER_TIMEOUT) { merge(flow { emit(answers.receive()) }, left).first() } ?: return@withContext allowed
            // A refusal does not say which app it is for. As the first answer, it can be the only one.
            if (allowed == packages || allowed.isEmpty()) return@withContext allowed
        }
        allowed
    }

    override suspend fun remove(packageName: String) = withContext(io) {
        connected().removeScope(packageName)
        revision.update { it + 1 }
    }

    override suspend fun running(packages: Set<String>): Set<String> = withContext(io) {
        val known = processes.running(packages)
        packages.filter { known[it]?.isNotEmpty() ?: true }.toSet()
    }

    override suspend fun forceStop(packageName: String) = processes.forceStop(packageName)

    private fun connected(): HookFramework = source.framework.value ?: throw AbdException.CommandFailed("no hook framework")

    private companion object {
        val ANSWER_TIMEOUT = 2.minutes
    }
}
