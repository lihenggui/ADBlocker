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
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import li.mercury.adblocker.core.common.dispatchers.ADBlockerDispatchers.DEFAULT
import li.mercury.adblocker.core.common.dispatchers.Dispatcher
import li.mercury.adblocker.core.data.AbdClient
import li.mercury.adblocker.core.data.fixedAbdClient
import li.mercury.adblocker.core.data.transport.AbdTransport
import li.mercury.adblocker.core.data.transport.EngineTransport
import li.mercury.adblocker.core.data.transport.RootTransport
import li.mercury.adblocker.core.model.DaemonStatus
import li.mercury.adblocker.core.model.FilterList
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.StatsSummary
import java.time.Clock
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import javax.inject.Inject
import javax.inject.Provider
import javax.inject.Singleton

data class OverviewSnapshot(val status: DaemonStatus, val stats: StatsSummary, val lists: List<FilterList>)

/** Aggregate snapshot captured from an already-authorized read, with its method, local date, and zone. */
data class CachedOverview(
    val method: FilterMethod,
    val status: DaemonStatus,
    /** Today's total blocked count when read from stats; null when only status was read. */
    val blockedToday: Long?,
    /** The last seven days' totals, oldest first, today last, with [blockedToday]. */
    val week: List<Long>? = null,
    val localDate: LocalDate?,
    val zoneId: ZoneId?,
    val capturedAt: Instant,
)

private val EmptyLatestOverview: StateFlow<CachedOverview?> = MutableStateFlow(null)

interface OverviewRepository {
    /** Most recent aggregate overview read in this process; never triggers a new read by itself. */
    val latest: StateFlow<CachedOverview?> get() = EmptyLatestOverview

    /** Emits when an external authorized read (e.g. Overview, QS tile, or list update) updates [latest]. */
    val externalUpdates: Flow<Unit> get() = emptyFlow()

    suspend fun snapshot(): OverviewSnapshot

    /** Reads the overview bound to [expected], returning null if the active method changed. */
    suspend fun snapshotForMethod(expected: FilterMethod): CachedOverview? = null

    /** Updates cached daemon status from an already-authorized status read without fabricating counts. */
    fun recordAuthorizedStatus(method: FilterMethod, status: DaemonStatus) {}

    /** Updates cached list-update timestamp after a clean list update without extra daemon I/O. */
    fun recordListsUpdated(method: FilterMethod, updatedAt: Instant) {}

    /** Most recent clean list-update timestamp recorded in this process for [method], if any. */
    fun listsUpdatedAt(method: FilterMethod): Instant? = null
}

@Singleton
internal class AbdOverviewRepository(
    private val abd: AbdClient,
    private val transportOf: (FilterMethod) -> AbdTransport,
    private val userData: UserDataRepository,
    private val clock: Provider<Clock>,
    private val defaultDispatcher: CoroutineDispatcher,
) : OverviewRepository {
    @Inject
    constructor(
        abd: AbdClient,
        root: RootTransport,
        engine: EngineTransport,
        userData: UserDataRepository,
        clock: Provider<Clock>,
        @Dispatcher(DEFAULT) defaultDispatcher: CoroutineDispatcher,
    ) : this(
        abd = abd,
        transportOf = { method ->
            when (method) {
                FilterMethod.Root -> root
                FilterMethod.Vpn -> engine
            }
        },
        userData = userData,
        clock = clock,
        defaultDispatcher = defaultDispatcher,
    )

    private val _latest = MutableStateFlow<CachedOverview?>(null)
    override val latest: StateFlow<CachedOverview?> = _latest.asStateFlow()

    private val listsUpdatedByMethod = MutableStateFlow<Map<FilterMethod, Instant>>(emptyMap())

    private val _externalUpdates = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    override val externalUpdates: Flow<Unit> = _externalUpdates.asSharedFlow()

    override suspend fun snapshot(): OverviewSnapshot = withContext(defaultDispatcher) {
        val method = userData.userData.first().method
        // Use the fixed transport for `method` so the cached label always matches the backend queried.
        readAndCache(transportOf(method).fixedAbdClient(), method, notifyExternal = true).first
    }

    override suspend fun snapshotForMethod(expected: FilterMethod): CachedOverview? = withContext(defaultDispatcher) {
        val settings = userData.userData.first()
        if (!settings.onboardingDone || settings.method != expected) return@withContext null
        readAndCache(transportOf(expected).fixedAbdClient(), expected, notifyExternal = false).second
    }

    override fun recordAuthorizedStatus(method: FilterMethod, status: DaemonStatus) {
        val now = clock.get().instant()
        val previous = _latest.value?.takeIf { it.method == method }
        _latest.value = CachedOverview(
            method = method,
            status = status,
            blockedToday = previous?.blockedToday,
            week = previous?.week,
            localDate = previous?.localDate,
            zoneId = previous?.zoneId,
            capturedAt = now,
        )
        _externalUpdates.tryEmit(Unit)
    }

    override fun recordListsUpdated(method: FilterMethod, updatedAt: Instant) {
        listsUpdatedByMethod.update { it + (method to updatedAt) }
        val previous = _latest.value?.takeIf { it.method == method }
        if (previous != null) {
            _latest.value = previous.copy(status = previous.status.copy(listsUpdated = updatedAt))
        }
        _externalUpdates.tryEmit(Unit)
    }

    override fun listsUpdatedAt(method: FilterMethod): Instant? = listsUpdatedByMethod.value[method]

    private suspend fun readAndCache(
        client: AbdClient,
        method: FilterMethod,
        notifyExternal: Boolean,
    ): Pair<OverviewSnapshot, CachedOverview> {
        // Freeze clock and zone before I/O so the day cutoffs and cached date always match.
        val currentClock = clock.get()
        val now = currentClock.instant()
        val zone = currentClock.zone
        val period = StatsPeriod(Clock.fixed(now, zone))
        val overview = client.overview(period.dayStarts)
        val snapshot = OverviewSnapshot(overview.status, period.summarize(overview.stats), overview.lists)
        val cached = CachedOverview(
            method = method,
            status = snapshot.status,
            blockedToday = snapshot.stats.today.total,
            week = snapshot.stats.week.map { it.blocked.total },
            localDate = now.atZone(zone).toLocalDate(),
            zoneId = zone,
            capturedAt = now,
        )
        _latest.value = cached
        if (notifyExternal) _externalUpdates.tryEmit(Unit)
        return snapshot to cached
    }
}
