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
import kotlinx.coroutines.flow.flowOf
import li.mercury.adblocker.core.model.FilterMethod

/** Status of the most recent widget-initiated list update work for one filtering method. */
data class WidgetListUpdateStatus(
    val active: Boolean = false,
    val failed: Boolean = false,
    val updatedAtEpochSeconds: Long? = null,
)

/**
 * The background list update, which sync:work carries out with WorkManager.
 * Features ask for an update through this, as Now in Android's SyncManager,
 * without depending on sync:work.
 */
interface ListUpdateScheduler {
    /** Live status of the widget-initiated list update work for [method]. */
    fun observeWidgetUpdateState(method: FilterMethod): Flow<WidgetListUpdateStatus> = flowOf(WidgetListUpdateStatus())

    /**
     * Updates the lists once, as soon as there is a network the settings
     * allow: unmetered only when updates are set to Wi-Fi only.
     */
    suspend fun updateSoon()

    /** Checks once per installed version whether any newly added default list awaits its first download. */
    suspend fun downloadMissing() = Unit

    /** Refreshes the root module's lists after a handoff publishes or restores them. */
    suspend fun updateRootSoon()

    /** Refreshes the active method's lists after a configuration restore, even if an update is already running. */
    suspend fun updateAfterRestore() = updateSoon()

    /**
     * Enqueues a durable, user-initiated one-time update bound to [expectedMethod]
     * on any connected network. Duplicate requests while work is queued or running
     * for the same method are coalesced by WorkManager.
     */
    suspend fun updateNowForMethod(expectedMethod: FilterMethod): Boolean {
        updateSoon()
        return true
    }

    /** Cancels a pending one-time background update once an in-process update has succeeded. */
    suspend fun cancelPendingUpdate() = Unit
}
