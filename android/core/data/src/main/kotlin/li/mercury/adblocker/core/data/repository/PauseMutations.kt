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

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import li.mercury.adblocker.core.common.di.ApplicationScope
import li.mercury.adblocker.core.common.result.launchCatching
import java.time.Clock
import java.time.Instant
import java.util.concurrent.atomic.AtomicLong
import javax.inject.Inject
import javax.inject.Provider
import javax.inject.Singleton

/** Optimistic global pause override held until readback reaches [minVersion]. */
data class PendingGlobalPause(
    val token: Long,
    val paused: Boolean,
    val resumeAt: Instant?,
    val committed: Boolean = false,
    val minVersion: Long = 0L,
) {
    fun appliesTo(pauseVersion: Long): Boolean = !committed || pauseVersion < minVersion
}

/** Optimistic per-app pause override held until readback reaches [minVersion]. */
data class PendingAppPause(
    val token: Long,
    val pausedUntil: Instant?,
    val committed: Boolean = false,
    val minVersion: Long = 0L,
) {
    fun appliesTo(appVersion: Long): Boolean = !committed || appVersion < minVersion
}

/**
 * Coordinates global and per-app pause/resume writes in the application scope
 * so leaving a screen never cancels a queued follow-up write after an earlier
 * command has already been dispatched.
 */
@Singleton
class PauseMutations @Inject constructor(
    private val daemon: DaemonRepository,
    private val apps: AppsRepository,
    private val changes: DataChanges,
    private val clock: Provider<Clock>,
    @ApplicationScope private val appScope: CoroutineScope,
) {
    private val nextToken = AtomicLong(0L)
    private val globalMutex = Mutex()
    private val appMutex = Mutex()

    private val _globalPause = MutableStateFlow<PendingGlobalPause?>(null)
    val globalPause: StateFlow<PendingGlobalPause?> = _globalPause.asStateFlow()

    private val _appPauses = MutableStateFlow<Map<String, PendingAppPause>>(emptyMap())
    val appPauses: StateFlow<Map<String, PendingAppPause>> = _appPauses.asStateFlow()

    fun pauseGlobal(minutes: Int?, onFailure: (Throwable) -> Unit) {
        val resumeAt = minutes?.let { clock.get().instant().plusSeconds(it * SECONDS_PER_MINUTE) }
        changeGlobal(paused = true, resumeAt = resumeAt, onFailure = onFailure) { daemon.pause(minutes) }
    }

    fun resumeGlobal(onFailure: (Throwable) -> Unit) {
        changeGlobal(paused = false, resumeAt = null, onFailure = onFailure) { daemon.resume() }
    }

    fun pauseApp(target: String, minutes: Int, onSuccess: () -> Unit, onFailure: (Throwable) -> Unit) {
        val pausedUntil = clock.get().instant().plusSeconds(minutes * SECONDS_PER_MINUTE)
        changeApp(target, pausedUntil, onSuccess, onFailure) { apps.pause(target, minutes) }
    }

    fun resumeApp(target: String, onFailure: (Throwable) -> Unit) {
        changeApp(target, pausedUntil = null, onSuccess = {}, onFailure = onFailure) { apps.resume(target) }
    }

    private fun changeGlobal(
        paused: Boolean,
        resumeAt: Instant?,
        onFailure: (Throwable) -> Unit,
        write: suspend () -> Unit,
    ) {
        val token = nextToken.incrementAndGet()
        _globalPause.value = PendingGlobalPause(token = token, paused = paused, resumeAt = resumeAt)
        appScope.launchCatching("global pause", onFailure = onFailure) {
            globalMutex.withLock {
                // A newer tap superseded this intent before it started writing.
                if (_globalPause.value?.token != token) return@withLock
                val versionBefore = changes.pauseVersion
                try {
                    write()
                } catch (e: Throwable) {
                    _globalPause.update { current -> if (current?.token == token) null else current }
                    throw e
                }
                val versionAfter = changes.pauseVersion
                val minVersion = if (versionAfter > versionBefore) versionAfter else versionBefore + 1
                _globalPause.update { current ->
                    if (current?.token == token) current.copy(committed = true, minVersion = minVersion) else current
                }
            }
        }
    }

    private fun changeApp(
        target: String,
        pausedUntil: Instant?,
        onSuccess: () -> Unit,
        onFailure: (Throwable) -> Unit,
        write: suspend () -> Unit,
    ) {
        val token = nextToken.incrementAndGet()
        _appPauses.update { it + (target to PendingAppPause(token = token, pausedUntil = pausedUntil)) }
        appScope.launchCatching("app pause", onFailure = onFailure) {
            appMutex.withLock {
                if (_appPauses.value[target]?.token != token) return@withLock
                val versionBefore = changes.appVersion
                try {
                    write()
                } catch (e: Throwable) {
                    _appPauses.update { current -> if (current[target]?.token == token) current - target else current }
                    throw e
                }
                val versionAfter = changes.appVersion
                val minVersion = if (versionAfter > versionBefore) versionAfter else versionBefore + 1
                var stillLatest = false
                _appPauses.update { current ->
                    val pending = current[target]
                    if (pending?.token == token) {
                        stillLatest = true
                        current + (target to pending.copy(committed = true, minVersion = minVersion))
                    } else {
                        current
                    }
                }
                if (stillLatest) onSuccess()
            }
        }
    }

    private companion object {
        const val SECONDS_PER_MINUTE = 60L
    }
}
