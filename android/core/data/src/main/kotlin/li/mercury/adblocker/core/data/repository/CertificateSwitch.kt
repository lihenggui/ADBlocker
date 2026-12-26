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

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.update
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.model.CertificateOption
import li.mercury.adblocker.core.model.CertificateRequest
import li.mercury.adblocker.core.model.HookEffect
import li.mercury.adblocker.core.model.PinnedHost
import javax.inject.Inject

/** Lets personal apps accept our certificate by enabling the LSPosed module for them, for the switches of one screen. */
class CertificateSwitch @Inject constructor(private val hook: HookScopeRepository) {
    private val current = MutableStateFlow<Question?>(null)
    private val refusals = MutableSharedFlow<Unit>(extraBufferCapacity = 1)

    /** The question that waits for an answer, or was refused, until it is [dismiss]ed or the app is enabled after all. */
    val request: Flow<CertificateRequest?> = current.map { it?.request }

    /** Told when [options] may have changed, and after a refusal: the app can be enabled even so, by an earlier request or in the framework. */
    val changes: Flow<Unit> = merge(hook.changes, refusals)

    /** The switch of each of [packages], given the hosts they refused; none where the module cannot be enabled from here. Ends the refusal of an app that is enabled by now. */
    suspend fun options(packages: Set<String>, pinned: List<PinnedHost>): Map<String, CertificateOption> {
        val enabled = hook.scope()?.packages ?: return emptyMap()
        current.update { question -> question?.takeUnless { it.request.refused && it.request.packageName in enabled } }
        val refused = pinned.filter { it.profileSerial == null && it.packageName in enabled }.groupBy(PinnedHost::packageName)
        val loaded = suspendRunCatching("hooked processes") { hook.loadedSince(refused.keys) }.getOrDefault(emptyMap())
        return packages.associateWith { name ->
            val since = loaded[name]
            CertificateOption(accepts = name in enabled, stillRejects = since != null && refused.getValue(name).any { it.since >= since })
        }
    }

    /** Returns null if nothing changed: the user did not allow it, or dismissed the question. */
    suspend fun set(packageName: String, accept: Boolean): HookEffect? {
        if (!accept) {
            hook.remove(packageName)
        } else if (!ask(packageName)) {
            return null
        }
        // The change is made. If the processes cannot be read, the restart is the safe thing to say.
        val running = suspendRunCatching("app processes") { hook.isRunning(packageName) }.getOrDefault(true)
        return if (running) HookEffect.AfterRestart else HookEffect.NextStart
    }

    suspend fun forceStop(packageName: String) = hook.forceStop(packageName)

    /** Stops waiting, or closes the refusal. */
    fun dismiss() {
        current.value = null
    }

    private suspend fun ask(packageName: String): Boolean {
        val framework = hook.scope()?.framework ?: return false
        val request = CertificateRequest(packageName, framework)
        val waiting = Question(request)
        if (!current.compareAndSet(null, waiting)) return false
        var approved: Boolean? = null
        try {
            approved = merge(
                flow<Boolean?> { emit(hook.request(packageName)) },
                current.filter { it !== waiting }.map { null },
            ).first()
        } finally {
            current.compareAndSet(waiting, Question(request.copy(refused = true)).takeIf { approved == false })
        }
        if (approved == false) refusals.tryEmit(Unit)
        return approved == true
    }

    /** Not a data class: an app can be asked about again before the call for a dismissed question returns. */
    private class Question(val request: CertificateRequest)
}
