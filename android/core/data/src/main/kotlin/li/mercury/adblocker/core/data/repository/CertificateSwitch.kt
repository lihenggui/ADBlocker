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

import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.model.CertificateOption
import li.mercury.adblocker.core.model.CertificateRequest
import li.mercury.adblocker.core.model.HookEffect
import li.mercury.adblocker.core.model.PinnedHost
import javax.inject.Inject

/**
 * Lets personal apps accept our certificate by enabling the LSPosed module for
 * them, for the switches of one screen. The hosts an app refused are forgotten
 * once every process without the module has ended.
 */
class CertificateSwitch @Inject constructor(private val hook: HookScopeRepository, private val apps: AppsRepository) {
    private val current = MutableStateFlow<Question?>(null)
    private val refusals = MutableSharedFlow<Unit>(extraBufferCapacity = 1)

    /** The question that waits for an answer, or was refused, until it is [dismiss]ed or the apps are enabled after all. */
    val request: Flow<CertificateRequest?> = current.map { it?.request }

    /** Told when [options] may have changed, and after a refusal, as the user can also have enabled the apps in the framework. */
    val changes: Flow<Unit> = merge(hook.changes, refusals)

    /** The switch of each of [packages], given the hosts they refused; none where the module cannot be enabled from here. Closes the question or the refusal once all its apps are enabled. */
    suspend fun options(packages: Set<String>, pinned: List<PinnedHost>): Map<String, CertificateOption> {
        val enabled = hook.scope()?.packages ?: return emptyMap()
        current.update { question -> question?.takeUnless { enabled.containsAll(it.request.packages) } }
        val refused = pinned.filter { it.profileSerial == null && it.packageName in enabled }.groupBy(PinnedHost::packageName)
        val loaded = suspendRunCatching("hooked processes") { hook.loadedSince(refused.keys) }.getOrDefault(emptyMap())
        return packages.associateWith { name ->
            val since = loaded[name]
            CertificateOption(accepts = name in enabled, stillRejects = since != null && refused.getValue(name).any { it.since >= since })
        }
    }

    /** Asks the user to allow it for [packages]. Returns the effect on the apps they allowed, or null if there are none. */
    suspend fun accept(packages: Set<String>): HookEffect? {
        val approved = ask(packages)
        if (approved.isEmpty()) return null
        val running = running(approved)
        forgetRefusals(approved - running)
        return effect(approved, running)
    }

    suspend fun remove(packageName: String): HookEffect {
        hook.remove(packageName)
        val changed = setOf(packageName)
        return effect(changed, running(changed))
    }

    /** Stops apps, whose next start follows their switches. Ends at the first failure, which is the root shell's. */
    suspend fun forceStop(packages: Set<String>) {
        val stopped = mutableSetOf<String>()
        try {
            for (name in packages) {
                hook.forceStop(name)
                stopped += name
            }
        } finally {
            // Also if the user left the screen, as these apps have ended.
            withContext(NonCancellable) { if (stopped.isNotEmpty()) forgetRefusals(stopped intersect hook.scope()?.packages.orEmpty()) }
        }
    }

    private fun effect(changed: Set<String>, running: Set<String>) = if (running.isEmpty()) HookEffect.NextStart(changed) else HookEffect.AfterRestart(running)

    /** Those of the [changed] apps that are running: all of them if the processes cannot be read. */
    private suspend fun running(changed: Set<String>): Set<String> = suspendRunCatching("app processes") { hook.running(changed) }.getOrDefault(changed)

    /** Best effort. If it fails, the daemon still tries each host again when the app starts, at most once a day after a refusal. */
    private suspend fun forgetRefusals(packages: Set<String>) {
        if (packages.isNotEmpty()) suspendRunCatching("forget refused hosts") { apps.forgetPinned(packages) }
    }

    /** Closes the question or the refusal. The user can still answer the framework. */
    fun dismiss() {
        current.value = null
    }

    private suspend fun ask(packages: Set<String>): Set<String> {
        val framework = hook.scope()?.framework ?: return emptySet()
        val request = CertificateRequest(packages, framework)
        val waiting = Question(request)
        if (!current.compareAndSet(null, waiting)) return emptySet()
        var approved: Set<String>? = null
        try {
            approved = hook.request(packages)
        } finally {
            current.compareAndSet(waiting, Question(request.copy(refused = true)).takeIf { approved?.isEmpty() == true })
        }
        if (approved.isEmpty()) refusals.tryEmit(Unit)
        return approved
    }

    /** Not a data class: apps can be asked about again before the call for a dismissed question returns. */
    private class Question(val request: CertificateRequest)
}
