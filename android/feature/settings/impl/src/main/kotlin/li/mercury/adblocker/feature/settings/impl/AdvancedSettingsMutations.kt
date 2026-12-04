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

package li.mercury.adblocker.feature.settings.impl

import android.net.Uri
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import li.mercury.adblocker.core.common.di.ApplicationScope
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.AbdException
import li.mercury.adblocker.core.data.repository.DaemonRepository
import li.mercury.adblocker.core.data.repository.DiagnosticsRepository
import li.mercury.adblocker.core.data.repository.UserDataRepository
import li.mercury.adblocker.core.model.DnsConfig
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.StealthConfig
import li.mercury.adblocker.core.ui.MessageQueue
import li.mercury.adblocker.core.ui.UiMessage
import java.util.concurrent.atomic.AtomicLong
import javax.inject.Inject
import javax.inject.Singleton

/** Optimistic value kept until each observer's own readback catches up to [settledRevision]. */
data class OptimisticValue<T>(
    val value: T,
    val settledRevision: Long? = null,
) {
    fun appliesTo(readRevision: Long): Boolean = settledRevision == null || readRevision < settledRevision
}

/**
 * Coordinates accepted writes from the DNS, Stealth and Userscripts sub-screens
 * in the application scope so navigating back never cancels an accepted write or
 * drops its snackbar outcome.
 */
@Singleton
class AdvancedSettingsMutations @Inject constructor(
    private val daemon: DaemonRepository,
    private val diagnostics: DiagnosticsRepository,
    private val userData: UserDataRepository,
    @ApplicationScope private val appScope: CoroutineScope,
) {
    private val messages = MessageQueue()
    val pendingMessages = messages.pending

    fun onMessageShown(id: Long) = messages.onMessageShown(id)

    private val revisionCounter = AtomicLong(0L)
    val currentRevision: Long get() = revisionCounter.get()

    private val _dnsSaving = MutableStateFlow(false)
    val dnsSaving: StateFlow<Boolean> = _dnsSaving.asStateFlow()

    private val _stealthOverride = MutableStateFlow<OptimisticValue<StealthConfig>?>(null)
    val stealthOverride: StateFlow<OptimisticValue<StealthConfig>?> = _stealthOverride.asStateFlow()

    private val _userscriptOverrides = MutableStateFlow<Map<String, OptimisticValue<Boolean>>>(emptyMap())
    val userscriptOverrides: StateFlow<Map<String, OptimisticValue<Boolean>>> = _userscriptOverrides.asStateFlow()

    private val _removingUserscripts = MutableStateFlow<Set<String>>(emptySet())
    val removingUserscripts: StateFlow<Set<String>> = _removingUserscripts.asStateFlow()

    private val _userscriptImporting = MutableStateFlow(false)
    val userscriptImporting: StateFlow<Boolean> = _userscriptImporting.asStateFlow()

    private val _enablingPrerequisites = MutableStateFlow(false)
    val enablingPrerequisites: StateFlow<Boolean> = _enablingPrerequisites.asStateFlow()

    private val stealthLock = Any()
    private var stealthTarget: StealthConfig? = null
    private var stealthAnnounce = false
    private var stealthDraining = false

    private val scriptToggleLock = Any()
    private val scriptTargets = mutableMapOf<String, Boolean>()
    private val scriptJobs = mutableMapOf<String, Job>()
    private val scriptLifecycleQueue = Channel<suspend () -> Unit>(Channel.UNLIMITED)
    private var scriptLifecycleWorker: Job? = null

    private val prereqMutex = Mutex()

    @Volatile
    private var cachedDns: Pair<FilterMethod, DnsConfig>? = null

    fun rememberDns(method: FilterMethod, config: DnsConfig) {
        cachedDns = method to config
    }

    fun cachedDns(method: FilterMethod): DnsConfig? = cachedDns?.takeIf { it.first == method }?.second

    private fun enqueueScriptLifecycle(task: suspend () -> Unit) {
        scriptLifecycleQueue.trySend(task)
        synchronized(scriptToggleLock) {
            if (scriptLifecycleWorker?.isActive != true) {
                scriptLifecycleWorker = appScope.launch {
                    for (work in scriptLifecycleQueue) {
                        work()
                    }
                }
            }
        }
    }

    /** Reserves saving synchronously before dispatching so edits or repeat clicks cannot slip in. */
    fun saveDns(config: DnsConfig, onSaved: (DnsConfig) -> Unit = {}) {
        if (!_dnsSaving.compareAndSet(false, true)) return
        appScope.launch {
            try {
                suspendRunCatching("dns settings") { daemon.setDnsConfig(config) }
                    .onSuccess {
                        onSaved(config)
                        messages.show(UiMessage(R.string.feature_settings_dns_saved))
                    }
                    .onFailure(::showWriteFailure)
            } finally {
                _dnsSaving.value = false
            }
        }
    }

    /**
     * Merges [transform] into the latest desired Stealth state, ignoring a settled
     * optimistic value once the caller's own [readRevision] is at least as fresh.
     */
    fun updateStealth(
        persisted: StealthConfig,
        readRevision: Long,
        announce: Boolean,
        transform: (StealthConfig) -> StealthConfig,
    ) {
        val shouldStart = synchronized(stealthLock) {
            val retained = _stealthOverride.value?.takeIf { it.appliesTo(readRevision) }?.value
            val base = stealthTarget ?: retained ?: persisted
            val next = transform(base)
            stealthTarget = next
            if (announce) stealthAnnounce = true
            _stealthOverride.value = OptimisticValue(next, settledRevision = null)
            if (stealthDraining) {
                false
            } else {
                stealthDraining = true
                true
            }
        }
        if (shouldStart) drainStealth()
    }

    private fun drainStealth() {
        appScope.launch {
            var announcePending = false
            while (true) {
                val target = synchronized(stealthLock) {
                    val pending = stealthTarget
                    if (pending == null) {
                        stealthDraining = false
                        return@launch
                    }
                    if (stealthAnnounce) {
                        announcePending = true
                        stealthAnnounce = false
                    }
                    pending
                }
                val result = suspendRunCatching("stealth settings") { daemon.setStealthConfig(target) }
                val rev = revisionCounter.incrementAndGet()
                val finished = synchronized(stealthLock) {
                    if (stealthTarget != target) {
                        false
                    } else {
                        stealthTarget = null
                        stealthDraining = false
                        _stealthOverride.value = if (result.isSuccess) OptimisticValue(target, settledRevision = rev) else null
                        true
                    }
                }
                if (finished) {
                    result.onSuccess {
                        if (announcePending) messages.show(UiMessage(R.string.feature_settings_stealth_saved))
                    }.onFailure(::showWriteFailure)
                    return@launch
                }
            }
        }
    }

    fun importUserscript(uri: Uri, expectedMethod: FilterMethod) {
        if (!_userscriptImporting.compareAndSet(false, true)) return
        enqueueScriptLifecycle {
            try {
                if (userData.userData.first().method != expectedMethod) return@enqueueScriptLifecycle
                suspendRunCatching("userscript import") {
                    diagnostics.importUserscriptIf(uri) { userData.userData.first().method == expectedMethod }
                }
                    .onSuccess { imported ->
                        if (imported != null) messages.show(UiMessage(R.string.feature_settings_userscripts_imported))
                    }
                    .onFailure(::showWriteFailure)
            } finally {
                _userscriptImporting.value = false
            }
        }
    }

    /** Serializes per-script enable/disable writes with optimistic state until each observer reads back. */
    fun setUserscriptEnabled(id: String, enabled: Boolean) {
        if (id in _removingUserscripts.value) return
        synchronized(scriptToggleLock) {
            scriptTargets[id] = enabled
            _userscriptOverrides.update { it + (id to OptimisticValue(enabled, settledRevision = null)) }
            if (scriptJobs[id]?.isActive != true) {
                scriptJobs[id] = drainUserscriptToggle(id)
            }
        }
    }

    private fun drainUserscriptToggle(id: String): Job = appScope.launch {
        while (true) {
            val target = synchronized(scriptToggleLock) {
                val next = scriptTargets[id]
                if (next == null) {
                    scriptJobs.remove(id)
                    return@launch
                }
                next
            }
            val result = suspendRunCatching("userscript toggle") { daemon.setUserscriptEnabled(id, target) }
            val rev = revisionCounter.incrementAndGet()
            val finished = synchronized(scriptToggleLock) {
                if (scriptTargets[id] != target) {
                    false
                } else {
                    scriptTargets.remove(id)
                    scriptJobs.remove(id)
                    _userscriptOverrides.update { map ->
                        if (result.isSuccess) map + (id to OptimisticValue(target, settledRevision = rev)) else map - id
                    }
                    true
                }
            }
            if (finished) {
                result.onFailure(::showWriteFailure)
                return@launch
            }
        }
    }

    /** Discards queued toggles for [id], waits for any in-flight toggle to finish, then removes the script. */
    fun removeUserscript(id: String) {
        val added = synchronized(scriptToggleLock) {
            if (id in _removingUserscripts.value) {
                false
            } else {
                scriptTargets.remove(id)
                _userscriptOverrides.update { it - id }
                _removingUserscripts.update { it + id }
                true
            }
        }
        if (!added) return
        enqueueScriptLifecycle {
            try {
                val inflight = synchronized(scriptToggleLock) { scriptJobs[id] }
                inflight?.join()
                synchronized(scriptToggleLock) {
                    scriptTargets.remove(id)
                    _userscriptOverrides.update { it - id }
                }
                suspendRunCatching("userscript remove") { daemon.removeUserscript(id) }
                    .onSuccess { messages.show(UiMessage(R.string.feature_settings_userscripts_removed)) }
                    .onFailure(::showWriteFailure)
            } finally {
                _removingUserscripts.update { it - id }
            }
        }
    }

    fun enableHttpsPrerequisites(enableUrlFiltering: Boolean, enableCosmetic: Boolean) {
        if (!enableUrlFiltering && !enableCosmetic) return
        appScope.launch {
            prereqMutex.withLock {
                _enablingPrerequisites.value = true
                try {
                    suspendRunCatching("https prerequisites") {
                        if (enableUrlFiltering) daemon.setUrlFiltering(true)
                        if (enableCosmetic) daemon.setCosmetic(true)
                    }.onSuccess {
                        if (enableUrlFiltering) messages.show(UiMessage(R.string.feature_settings_url_filtering_on))
                    }.onFailure(::showWriteFailure)
                } finally {
                    _enablingPrerequisites.value = false
                }
            }
        }
    }

    private fun showWriteFailure(e: Throwable) {
        messages.show(UiMessage(if (e is AbdException.TimedOut) R.string.feature_settings_service_timeout else R.string.feature_settings_failed))
    }
}
