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

package li.mercury.adblocker.widget

import android.app.KeyguardManager
import android.appwidget.AppWidgetManager
import android.content.BroadcastReceiver
import android.content.Context
import androidx.glance.GlanceId
import androidx.glance.appwidget.GlanceAppWidgetManager
import androidx.glance.appwidget.state.getAppWidgetState
import androidx.glance.appwidget.state.updateAppWidgetState
import androidx.glance.appwidget.updateAll
import androidx.glance.state.PreferencesGlanceStateDefinition
import androidx.work.ExistingWorkPolicy
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkManager
import dagger.hilt.EntryPoint
import dagger.hilt.InstallIn
import dagger.hilt.android.qualifiers.ApplicationContext
import dagger.hilt.components.SingletonComponent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.distinctUntilChangedBy
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import li.mercury.adblocker.core.common.di.ApplicationScope
import li.mercury.adblocker.core.common.result.suspendRunCatching
import li.mercury.adblocker.core.data.repository.CachedOverview
import li.mercury.adblocker.core.data.repository.DaemonRepository
import li.mercury.adblocker.core.data.repository.DataChanges
import li.mercury.adblocker.core.data.repository.ListUpdateScheduler
import li.mercury.adblocker.core.data.repository.ListsRepository
import li.mercury.adblocker.core.data.repository.OverviewRepository
import li.mercury.adblocker.core.data.repository.UserDataRepository
import li.mercury.adblocker.core.data.repository.WidgetListUpdateStatus
import li.mercury.adblocker.core.data.vpn.VpnController
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.UserData
import li.mercury.adblocker.core.model.VpnState
import timber.log.Timber
import java.time.Clock
import java.time.Duration
import java.time.Instant
import java.time.ZoneId
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import javax.inject.Inject
import javax.inject.Provider
import javax.inject.Singleton

@EntryPoint
@InstallIn(SingletonComponent::class)
internal interface WidgetEntryPoint {
    fun widgetUpdater(): WidgetUpdater
}

/**
 * Keeps placed home screen widgets synchronized with filtering state without
 * polling, refresh loops, or unasked root commands.
 */
@Singleton
class WidgetUpdater @Inject constructor(
    @ApplicationContext private val context: Context,
    @ApplicationScope private val appScope: CoroutineScope,
    private val daemon: DaemonRepository,
    private val overview: OverviewRepository,
    private val lists: ListsRepository,
    private val updateScheduler: ListUpdateScheduler,
    private val userData: UserDataRepository,
    private val vpn: VpnController,
    private val dataChanges: DataChanges,
    private val clock: Provider<Clock>,
) {
    private val refreshMutex = Mutex()
    private val renderMutex = Mutex()
    private val actionInFlight = AtomicBoolean(false)

    @Volatile
    private var vpnStartFailed: Boolean = false

    @Volatile
    private var vpnConsentNeeded: Boolean = false

    @Volatile
    private var widgetWorkStatus: WidgetListUpdateStatus = WidgetListUpdateStatus()

    @OptIn(FlowPreview::class, ExperimentalCoroutinesApi::class)
    fun follow(scope: CoroutineScope) {
        val settingsChanges = userData.userData
            .map { listOf(it.onboardingDone, it.filterMethod, it.themeMode, it.useDynamicColor, it.rootSwitchPending, it.rootSwitchCancelling) }
            .distinctUntilChanged()
            .map { }
        val vpnChanges = vpn.status.distinctUntilChangedBy { it.state }.map {
            when (it.state) {
                VpnState.Starting, VpnState.On -> {
                    vpnStartFailed = false
                    vpnConsentNeeded = false
                }

                VpnState.Revoked -> {
                    vpnConsentNeeded = true
                }

                else -> Unit
            }
        }
        val listChanges = lists.updating.map { }
        val workChanges = userData.userData
            .map { it.method }
            .distinctUntilChanged()
            .flatMapLatest { method -> updateScheduler.observeWidgetUpdateState(method) }
            .map { status -> widgetWorkStatus = status }
        val externalOverviewChanges = overview.externalUpdates.map {
            vpnConsentNeeded = false
            vpnStartFailed = false
        }
        scope.launch {
            // Observe externalUpdates (not overview.latest) so widget-driven reads never loop.
            merge(dataChanges.changes, vpnChanges, listChanges, workChanges, settingsChanges, externalOverviewChanges)
                .debounce(REFRESH_DEBOUNCE_MS)
                .collect { refreshPassiveIfPlaced() }
        }
    }

    /** Schedules a passive refresh on the application scope without calling `goAsync()`. */
    fun schedulePassiveRefresh() {
        appScope.launch { refreshPassiveIfPlaced() }
    }

    /** Re-renders placed widgets (for theme, wallpaper, locale, or date changes) without I/O. */
    fun scheduleRerender(): Job = appScope.launch {
        val ids = placedIds()
        if (ids.isEmpty()) return@launch
        rerenderNow()
    }

    /** Cancels pending expiry work when the last home screen widget is removed. */
    fun cancelScheduledExpiry() {
        runCatching { WorkManager.getInstance(context).cancelUniqueWork(EXPIRY_WORK_NAME) }
            .onFailure { Timber.w("Unable to cancel widget expiry work") }
    }

    internal fun schedulePrimaryAction(appWidgetId: Int, expectedMethod: FilterMethod, action: WidgetPrimaryAction): Job? {
        if (appWidgetId == AppWidgetManager.INVALID_APPWIDGET_ID) return null
        return appScope.launch { dispatchPrimaryAction(appWidgetId, expectedMethod, action) }
    }

    internal fun scheduleUpdateLists(appWidgetId: Int, expectedMethod: FilterMethod): Job? {
        if (appWidgetId == AppWidgetManager.INVALID_APPWIDGET_ID) return null
        return appScope.launch { dispatchUpdateLists(appWidgetId, expectedMethod) }
    }

    internal fun holdPendingResult(work: Job, pendingResult: BroadcastReceiver.PendingResult) {
        appScope.launch {
            try {
                withTimeoutOrNull(BROADCAST_HOLD_TIMEOUT_MS) { work.join() }
            } finally {
                pendingResult.finish()
            }
        }
    }

    suspend fun refreshPassiveIfPlaced(fromExpiryWorker: Boolean = false) {
        val ids = placedIds()
        if (ids.isEmpty()) return
        refresh(ids, allowRootQuery = false, expectedMethod = null, fromExpiryWorker = fromExpiryWorker)
    }

    private suspend fun dispatchPrimaryAction(
        appWidgetId: Int,
        expectedMethod: FilterMethod,
        action: WidgetPrimaryAction,
    ) {
        if (action == WidgetPrimaryAction.None || action == WidgetPrimaryAction.OpenApp) return
        if (isDeviceLocked()) return
        val glanceId = resolvePlacedGlanceId(appWidgetId) ?: return
        if (!isSettledMethod(expectedMethod)) return
        val currentClock = clock.get()
        val effective = currentSnapshot(glanceId).effectiveAt(currentClock.instant(), currentClock.zone)
        if (effective.method != expectedMethod || effective.primaryAction != action) return
        if (!actionInFlight.compareAndSet(false, true)) return
        try {
            executePrimaryAction(expectedMethod, action)
        } finally {
            actionInFlight.set(false)
            val placed = placedIds()
            if (placed.isNotEmpty()) {
                refresh(placed, allowRootQuery = expectedMethod == FilterMethod.Root, expectedMethod = expectedMethod, forceRender = true)
            }
        }
    }

    private suspend fun dispatchUpdateLists(appWidgetId: Int, expectedMethod: FilterMethod) {
        if (isDeviceLocked()) return
        resolvePlacedGlanceId(appWidgetId) ?: return
        if (!isSettledMethod(expectedMethod)) return
        suspendRunCatching { updateScheduler.updateNowForMethod(expectedMethod) }
            .onFailure { Timber.w("widget list update: %s", it.javaClass.simpleName) }
        refreshPassiveIfPlaced()
    }

    private suspend fun executePrimaryAction(expectedMethod: FilterMethod, action: WidgetPrimaryAction) {
        when (action) {
            WidgetPrimaryAction.Pause -> {
                suspendRunCatching { daemon.pauseForMethod(expectedMethod, minutes = null, allowMutation = { !isDeviceLocked() }) }
                    .onFailure { Timber.w("widget pause: %s", it.javaClass.simpleName) }
            }

            WidgetPrimaryAction.Resume -> {
                suspendRunCatching { daemon.resumeForMethod(expectedMethod, allowMutation = { !isDeviceLocked() }) }
                    .onFailure { Timber.w("widget resume: %s", it.javaClass.simpleName) }
            }

            WidgetPrimaryAction.StartVpn -> {
                if (expectedMethod != FilterMethod.Vpn || isDeviceLocked() || !isSettledMethod(FilterMethod.Vpn)) return
                // Only call VpnService.prepare() after an explicit user tap, never during passive refreshes.
                if (vpn.consentIntent() != null) {
                    vpnConsentNeeded = true
                    vpnStartFailed = false
                    return
                }
                suspendRunCatching { vpn.start() }
                    .onSuccess {
                        vpnConsentNeeded = false
                        vpnStartFailed = false
                    }
                    .onFailure {
                        Timber.w("widget start vpn: %s", it.javaClass.simpleName)
                        vpnStartFailed = true
                    }
            }

            WidgetPrimaryAction.OpenApp, WidgetPrimaryAction.None -> Unit
        }
    }

    private suspend fun isSettledMethod(expectedMethod: FilterMethod): Boolean {
        val settings = userData.userData.first()
        return settings.onboardingDone &&
            settings.method == expectedMethod &&
            !settings.rootSwitchPending &&
            !settings.rootSwitchCancelling
    }

    private fun isDeviceLocked(): Boolean {
        val keyguard = context.getSystemService(KeyguardManager::class.java) ?: return false
        return keyguard.isKeyguardLocked || keyguard.isDeviceLocked
    }

    private suspend fun resolvePlacedGlanceId(appWidgetId: Int): GlanceId? = suspendRunCatching {
        val manager = GlanceAppWidgetManager(context)
        val glanceId = manager.getGlanceIdBy(appWidgetId)
        glanceId.takeIf { it in manager.getGlanceIds(ADBlockerWidget::class.java) }
    }.getOrNull()

    private suspend fun placedIds(): List<GlanceId> = suspendRunCatching {
        GlanceAppWidgetManager(context).getGlanceIds(ADBlockerWidget::class.java)
    }.getOrDefault(emptyList())

    private suspend fun currentSnapshot(glanceId: GlanceId): WidgetSnapshot = suspendRunCatching {
        getAppWidgetState(context, PreferencesGlanceStateDefinition, glanceId).toWidgetSnapshot()
    }.getOrDefault(WidgetSnapshot())

    private suspend fun rerenderNow() {
        renderMutex.withLock {
            suspendRunCatching { ADBlockerWidget().updateAll(context) }
                .onFailure { Timber.w("widget rerender: %s", it.javaClass.simpleName) }
        }
    }

    private data class LoadedSnapshot(
        val snapshot: WidgetSnapshot,
        val evaluatedAt: Instant,
        val zone: ZoneId,
    )

    private suspend fun refresh(
        ids: List<GlanceId>,
        allowRootQuery: Boolean,
        expectedMethod: FilterMethod?,
        forceRender: Boolean = false,
        fromExpiryWorker: Boolean = false,
    ) {
        refreshMutex.withLock {
            val previousById = ids.associateWith { currentSnapshot(it) }
            val fallbackPrevious = previousById.values.firstOrNull { it.capturedAtEpochSeconds != null }
                ?: previousById.values.first()
            val loaded = loadSnapshot(fallbackPrevious, previousById.values, allowRootQuery, expectedMethod)
            val snapshot = loaded.snapshot
            var anyChanged = false
            for (id in ids) {
                if (!forceRender && previousById[id] == snapshot) continue
                anyChanged = true
                suspendRunCatching {
                    updateAppWidgetState(context, PreferencesGlanceStateDefinition, id) { prefs ->
                        prefs.toMutablePreferences().apply { writeWidgetSnapshot(snapshot) }
                    }
                }.onFailure { Timber.w("widget state write: %s", it.javaClass.simpleName) }
            }
            if (forceRender || anyChanged) rerenderNow()
            // Schedule expiry using the same evaluation instant after state is written and rendered so
            // deadlines cannot slip past evaluation and a running expiry worker cannot cancel itself.
            scheduleDurableExpiry(snapshot, loaded.evaluatedAt, loaded.zone, fromExpiryWorker = fromExpiryWorker)
        }
    }

    private suspend fun loadSnapshot(
        previous: WidgetSnapshot,
        allPrevious: Collection<WidgetSnapshot>,
        allowRootQuery: Boolean,
        expectedMethod: FilterMethod?,
    ): LoadedSnapshot {
        val settings = userData.userData.first()
        if (settings.method != FilterMethod.Vpn) {
            vpnStartFailed = false
            vpnConsentNeeded = false
        }
        val vpnState = vpn.status.value.state
        val engineAvailable = settings.method == FilterMethod.Vpn && vpn.engineAvailable()
        // Never invoke VpnService.prepare() passively; doing so can tear down another active VPN.
        val consentGiven = settings.method == FilterMethod.Vpn && vpnState != VpnState.Revoked && !vpnConsentNeeded
        val workStatus = suspendRunCatching { updateScheduler.observeWidgetUpdateState(settings.method).first() }
            .getOrDefault(widgetWorkStatus)
        widgetWorkStatus = workStatus
        val updating = lists.updating.value || workStatus.active
        val updateFailed = !updating && workStatus.failed
        val cached = readOverview(settings, vpnState, allowRootQuery, expectedMethod)
        // Sample evaluation time after readOverview so freshly captured snapshots are never ahead of now.
        val currentClock = clock.get()
        val now = currentClock.instant()
        val zone = currentClock.zone
        val preservedUpdateEpoch = if (cached == null) {
            allPrevious.asSequence()
                .filter { it.method == settings.method }
                .mapNotNull { it.listsUpdatedEpochSeconds }
                .maxOrNull()
        } else {
            null
        }
        val recordedUpdateEpoch = maxEpoch(
            maxEpoch(overview.listsUpdatedAt(settings.method)?.epochSecond, workStatus.updatedAtEpochSeconds),
            preservedUpdateEpoch,
        )
        val raw = if (cached == null && settings.onboardingDone && settings.method == FilterMethod.Root && previous.method == FilterMethod.Root) {
            previous.copy(
                listsUpdatedEpochSeconds = maxEpoch(previous.listsUpdatedEpochSeconds, recordedUpdateEpoch),
                listsUpdating = updating,
                listsUpdateFailed = updateFailed,
                themeMode = settings.themeMode,
                useDynamicColor = settings.useDynamicColor,
            )
        } else {
            val built = buildWidgetSnapshot(
                userData = settings,
                daemon = cached?.status,
                vpn = vpnState,
                engineAvailable = engineAvailable,
                consentGiven = consentGiven,
                blockedToday = cached?.blockedToday,
                snapshotDate = cached?.localDate,
                snapshotZone = cached?.zoneId,
                capturedAt = cached?.capturedAt,
                listsUpdating = updating,
                listsUpdateFailed = updateFailed,
                vpnStartFailed = vpnStartFailed,
            )
            built.copy(listsUpdatedEpochSeconds = maxEpoch(built.listsUpdatedEpochSeconds, recordedUpdateEpoch))
        }
        return LoadedSnapshot(raw.effectiveAt(now, zone), now, zone)
    }

    private suspend fun readOverview(
        settings: UserData,
        vpnState: VpnState,
        allowRootQuery: Boolean,
        expectedMethod: FilterMethod?,
    ): CachedOverview? = when {
        !settings.onboardingDone -> null

        settings.method == FilterMethod.Vpn && vpnState == VpnState.On -> {
            suspendRunCatching { overview.snapshotForMethod(FilterMethod.Vpn) }
                .onFailure { Timber.w("widget vpn overview: %s", it.javaClass.simpleName) }
                .getOrNull()
        }

        settings.method == FilterMethod.Root && allowRootQuery && expectedMethod == FilterMethod.Root -> {
            suspendRunCatching { overview.snapshotForMethod(FilterMethod.Root) }
                .onFailure { Timber.w("widget root overview: %s", it.javaClass.simpleName) }
                .getOrNull()
        }

        settings.method == FilterMethod.Root -> overview.latest.value?.takeIf { it.method == FilterMethod.Root }

        else -> null
    }

    /**
     * Schedules one durable WorkManager wakeup for the earliest of timed pause
     * expiry, Root freshness cutoff, or local midnight count rollover.
     */
    private fun scheduleDurableExpiry(
        snapshot: WidgetSnapshot,
        evaluatedAt: Instant,
        zone: ZoneId,
        fromExpiryWorker: Boolean,
    ) {
        val pauseAt = snapshot.activeResumeAt(evaluatedAt)
        val staleAt = if (snapshot.method == FilterMethod.Root && snapshot.status in ROOT_EXPIRING_STATUSES) {
            snapshot.capturedAtEpochSeconds?.let { Instant.ofEpochSecond(it + ROOT_SNAPSHOT_FRESHNESS_SECONDS) }
        } else {
            null
        }
        val midnightAt = if (snapshot.blockedToday != null) {
            evaluatedAt.atZone(zone).toLocalDate().plusDays(1).atStartOfDay(zone).toInstant()
        } else {
            null
        }
        val nextAt = listOfNotNull(pauseAt, staleAt, midnightAt).minOrNull()
        if (nextAt == null) {
            // The running expiry worker is already finishing with no follow-up work needed.
            if (!fromExpiryWorker) cancelScheduledExpiry()
            return
        }
        val delayMs = Duration.between(clock.get().instant(), nextAt).toMillis().coerceAtLeast(0L) + EXPIRY_GRACE_MS
        val request = OneTimeWorkRequestBuilder<WidgetExpiryWorker>()
            .setInitialDelay(delayMs, TimeUnit.MILLISECONDS)
            .build()
        val policy = if (fromExpiryWorker) ExistingWorkPolicy.APPEND_OR_REPLACE else ExistingWorkPolicy.REPLACE
        runCatching {
            WorkManager.getInstance(context).enqueueUniqueWork(EXPIRY_WORK_NAME, policy, request)
        }.onFailure { Timber.w("Unable to schedule widget expiry work") }
    }

    private fun maxEpoch(a: Long?, b: Long?): Long? = when {
        a == null -> b
        b == null -> a
        else -> maxOf(a, b)
    }

    private companion object {
        const val REFRESH_DEBOUNCE_MS = 150L
        const val BROADCAST_HOLD_TIMEOUT_MS = 8_000L
        const val EXPIRY_GRACE_MS = 1_000L
        const val EXPIRY_WORK_NAME = "widget-expiry-refresh"
    }
}
