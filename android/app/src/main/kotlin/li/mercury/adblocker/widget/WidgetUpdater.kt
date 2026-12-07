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
import androidx.datastore.preferences.core.MutablePreferences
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
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.distinctUntilChangedBy
import kotlinx.coroutines.flow.first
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
import li.mercury.adblocker.core.data.repository.ListsRepository
import li.mercury.adblocker.core.data.repository.OverviewRepository
import li.mercury.adblocker.core.data.repository.UserDataRepository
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
import java.util.concurrent.atomic.AtomicReference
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

    /** The tap being carried out, or the one that just failed; every render shows it while it is current. */
    private val note = AtomicReference<WidgetActionNote?>(null)

    @OptIn(FlowPreview::class)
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
        val externalOverviewChanges = overview.externalUpdates.map {
            vpnConsentNeeded = false
            vpnStartFailed = false
        }
        scope.launch {
            // Observe externalUpdates (not overview.latest) so widget-driven reads never loop.
            merge(dataChanges.changes, vpnChanges, listChanges, settingsChanges, externalOverviewChanges)
                .debounce(REFRESH_DEBOUNCE_MS)
                .collect { refreshPassiveIfPlaced() }
        }
    }

    /** Schedules a passive refresh on the application scope without calling `goAsync()`. */
    fun schedulePassiveRefresh() {
        appScope.launch { refreshPassiveIfPlaced() }
    }

    /** Evaluates and renders placed widgets again, for a new locale, date, time or time zone, without root commands. */
    fun scheduleRerender(): Job = appScope.launch {
        val ids = placedIds()
        if (ids.isEmpty()) return@launch
        // Glance composes again only for a changed state, which the forced render's epoch makes it.
        refresh(ids, allowRootQuery = false, expectedMethod = null, forceRender = true)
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

    /**
     * Carries out a turn of the toggle to [checked], which the launcher has
     * already shown. A turn that does not say to what is turned back.
     */
    internal fun scheduleToggle(appWidgetId: Int, expectedMethod: FilterMethod, checked: Boolean?): Job? {
        if (appWidgetId == AppWidgetManager.INVALID_APPWIDGET_ID) return null
        return appScope.launch { dispatchToggle(appWidgetId, expectedMethod, checked) }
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

    private suspend fun dispatchToggle(appWidgetId: Int, expectedMethod: FilterMethod, checked: Boolean?) {
        val glanceId = resolvePlacedGlanceId(appWidgetId) ?: return
        val currentClock = clock.get()
        val effective = currentSnapshot(glanceId).effectiveAt(currentClock.instant(), currentClock.zone)
        val action = checked?.let { toggleActionFor(effective, it) }
        if (action == null || !dispatchPrimaryAction(appWidgetId, expectedMethod, action)) {
            // The launcher turned the toggle; render the state again to turn it back.
            renderAgain()
        }
    }

    /** Returns whether the action was carried out or attempted, rather than refused. */
    private suspend fun dispatchPrimaryAction(
        appWidgetId: Int,
        expectedMethod: FilterMethod,
        action: WidgetPrimaryAction,
    ): Boolean {
        if (!isToggleAction(action)) return false
        if (isDeviceLocked()) return false
        val glanceId = resolvePlacedGlanceId(appWidgetId) ?: return false
        if (!isSettledMethod(expectedMethod)) return false
        val currentClock = clock.get()
        val effective = currentSnapshot(glanceId).effectiveAt(currentClock.instant(), currentClock.zone)
        if (effective.method != expectedMethod || effective.primaryAction != action) return false
        if (!actionInFlight.compareAndSet(false, true)) return false
        try {
            showNote(WidgetActionNote(action, failed = false, atEpochSeconds = currentClock.instant().epochSecond))
            val done = executePrimaryAction(expectedMethod, action)
            // A pause or resume that was refused because the state had already changed is not shown as failed:
            // the note is only current while the state is still the one the tap meant to change.
            note.set(if (done) null else WidgetActionNote(action, failed = true, atEpochSeconds = clock.get().instant().epochSecond))
        } finally {
            note.updateAndGet { if (it?.failed == false) null else it }
            try {
                val placed = placedIds()
                if (placed.isNotEmpty()) {
                    refresh(placed, allowRootQuery = expectedMethod == FilterMethod.Root, expectedMethod = expectedMethod, forceRender = true)
                }
            } finally {
                // Held until the outcome is shown, so that a tap on another widget is not judged by the state before it.
                actionInFlight.set(false)
            }
        }
        return true
    }

    /**
     * Returns false when a pause or resume did not happen. Starting the VPN
     * reports its own failure, as [WidgetStatus.Failed], and needing consent
     * leaves the widget offering to open the app.
     */
    private suspend fun executePrimaryAction(expectedMethod: FilterMethod, action: WidgetPrimaryAction): Boolean = when (action) {
        WidgetPrimaryAction.Pause -> {
            suspendRunCatching { daemon.pauseForMethod(expectedMethod, minutes = null, allowMutation = { !isDeviceLocked() }) }
                .onFailure { Timber.w("widget pause: %s", it.javaClass.simpleName) }
                .getOrDefault(false)
        }

        WidgetPrimaryAction.Resume -> {
            suspendRunCatching { daemon.resumeForMethod(expectedMethod, allowMutation = { !isDeviceLocked() }) }
                .onFailure { Timber.w("widget resume: %s", it.javaClass.simpleName) }
                .getOrDefault(false)
        }

        WidgetPrimaryAction.StartVpn -> {
            startVpn(expectedMethod)
            true
        }

        WidgetPrimaryAction.OpenApp, WidgetPrimaryAction.None -> true
    }

    private suspend fun startVpn(expectedMethod: FilterMethod) {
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

    /** Shows [pending] on every placed widget at once, without reading the daemon. */
    private suspend fun showNote(pending: WidgetActionNote) {
        note.set(pending)
        refreshMutex.withLock {
            val ids = placedIds()
            for (id in ids) {
                writeState(id) { writeNote(pending) }
            }
            rerenderNow()
            // Should the process end before the tap is carried out, the note still ends on time.
            val shown = ids.firstOrNull()?.let { currentSnapshot(it) } ?: return@withLock
            val currentClock = clock.get()
            scheduleDurableExpiry(shown, currentClock.instant(), currentClock.zone, fromExpiryWorker = false)
        }
    }

    /** Renders the placed widgets again as they are, which turns a toggle the launcher turned back. */
    private suspend fun renderAgain() {
        refreshMutex.withLock {
            for (id in placedIds()) writeState(id) { bumpRenderEpoch() }
            rerenderNow()
        }
    }

    private suspend fun writeState(id: GlanceId, change: MutablePreferences.() -> Unit) {
        suspendRunCatching {
            updateAppWidgetState(context, PreferencesGlanceStateDefinition, id) { prefs ->
                prefs.toMutablePreferences().apply(change)
            }
        }.onFailure { Timber.w("widget state write: %s", it.javaClass.simpleName) }
    }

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
            val loaded = loadSnapshot(fallbackPrevious, allowRootQuery, expectedMethod)
            val snapshot = loaded.snapshot
            var anyChanged = false
            for (id in ids) {
                if (!forceRender && previousById[id] == snapshot) continue
                anyChanged = true
                writeState(id) {
                    writeWidgetSnapshot(snapshot)
                    if (forceRender) bumpRenderEpoch()
                }
            }
            if (forceRender || anyChanged) rerenderNow()
            // Schedule expiry using the same evaluation instant after state is written and rendered so
            // deadlines cannot slip past evaluation and a running expiry worker cannot cancel itself.
            scheduleDurableExpiry(snapshot, loaded.evaluatedAt, loaded.zone, fromExpiryWorker = fromExpiryWorker)
        }
    }

    private suspend fun loadSnapshot(
        previous: WidgetSnapshot,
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
        val updating = lists.updating.value
        val cached = readOverview(settings, vpnState, allowRootQuery, expectedMethod)?.withCountsFrom(previous)
        // Sample evaluation time after readOverview so freshly captured snapshots are never ahead of now.
        val currentClock = clock.get()
        val now = currentClock.instant()
        val zone = currentClock.zone
        val current = note.get()
        // What the widget showed is carried over only when it is not the state before a tap that was carried out since.
        val carried = settings.onboardingDone && settings.method == FilterMethod.Root && previous.method == FilterMethod.Root &&
            !showsStateBeforeTap(previous, current)
        val raw = if (cached == null && carried) {
            previous.copy(
                listsUpdating = updating,
                themeMode = settings.themeMode,
                useDynamicColor = settings.useDynamicColor,
            )
        } else {
            buildWidgetSnapshot(
                userData = settings,
                daemon = cached?.status,
                vpn = vpnState,
                engineAvailable = engineAvailable,
                consentGiven = consentGiven,
                blockedToday = cached?.blockedToday,
                week = cached?.week,
                snapshotDate = cached?.localDate,
                snapshotZone = cached?.zoneId,
                capturedAt = cached?.capturedAt,
                listsUpdating = updating,
                vpnStartFailed = vpnStartFailed,
            )
        }
        // A tap being carried out is shown for as long as it takes, which a root command can make longer than the note lasts.
        val shown = if (current?.failed == false) current.copy(atEpochSeconds = now.epochSecond) else current
        val effective = raw.copy(note = shown).effectiveAt(now, zone)
        // A failure the state has moved past is not shown again if the state comes back to what it was.
        if (current?.failed == true && effective.note == null) note.compareAndSet(current, null)
        return LoadedSnapshot(effective, now, zone)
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
     * expiry, Root freshness cutoff, local midnight count rollover, or the end
     * of a note on a tap.
     */
    private fun scheduleDurableExpiry(
        snapshot: WidgetSnapshot,
        evaluatedAt: Instant,
        zone: ZoneId,
        fromExpiryWorker: Boolean,
    ) {
        val pauseAt = snapshot.activeResumeAt(evaluatedAt)
        val noteEndsAt = snapshot.note?.endsAt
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
        val nextAt = listOfNotNull(pauseAt, staleAt, midnightAt, noteEndsAt).minOrNull()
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

    private companion object {
        const val REFRESH_DEBOUNCE_MS = 150L
        const val BROADCAST_HOLD_TIMEOUT_MS = 8_000L
        const val EXPIRY_GRACE_MS = 1_000L
        const val EXPIRY_WORK_NAME = "widget-expiry-refresh"
    }
}
