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

import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.merge
import li.mercury.adblocker.core.data.apps.InstalledAppsSource
import java.util.concurrent.atomic.AtomicLong
import javax.inject.Inject
import javax.inject.Singleton

/**
 * Told whenever the app changes the daemon's state, so that every screen
 * showing that state reads it again: an app chosen on its page is shown as
 * filtered in the list behind it.
 */
@Singleton
class DataChanges private constructor(installed: Flow<Unit>?) {
    @Inject constructor(apps: InstalledAppsSource) : this(apps.changes)

    constructor() : this(null)

    private val allFlow = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    private val appFlow = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    private val pauseFlow = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    private val allGeneration = AtomicLong(0L)
    private val pauseGeneration = AtomicLong(0L)

    /** Every daemon or installed-app change, including global pause and resume. */
    val changes: Flow<Unit> = installed?.let { merge(allFlow, it) } ?: allFlow.asSharedFlow()

    /** Daemon or installed-app changes other than global pause and resume. */
    val appChanges: Flow<Unit> = installed?.let { merge(appFlow, it) } ?: appFlow.asSharedFlow()

    /** Global pause or resume changes only. */
    val pauseChanges: Flow<Unit> = pauseFlow.asSharedFlow()

    /** Monotonic count of [notifyChanged] notifications. */
    val appVersion: Long get() = allGeneration.get()

    /** Monotonic count of [notifyPauseChanged] notifications. */
    val pauseVersion: Long get() = pauseGeneration.get()

    fun notifyChanged() {
        allGeneration.incrementAndGet()
        allFlow.tryEmit(Unit)
        appFlow.tryEmit(Unit)
    }

    fun notifyPauseChanged() {
        pauseGeneration.incrementAndGet()
        allFlow.tryEmit(Unit)
        pauseFlow.tryEmit(Unit)
    }

    /**
     * Runs [change], then tells of it whether it worked or not: one that
     * failed half way may have changed something all the same, and the
     * screens must show what the daemon has, not what was asked of it.
     */
    inline fun <T> changing(change: () -> T): T = try {
        change()
    } finally {
        notifyChanged()
    }

    /** Runs a global pause or resume [change], notifying pause observers in a `finally`. */
    inline fun <T> changingPause(change: () -> T): T = try {
        change()
    } finally {
        notifyPauseChanged()
    }
}
