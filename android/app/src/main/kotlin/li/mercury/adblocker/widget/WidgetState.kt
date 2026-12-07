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

import androidx.datastore.preferences.core.MutablePreferences
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.intPreferencesKey
import androidx.datastore.preferences.core.longPreferencesKey
import androidx.datastore.preferences.core.stringPreferencesKey
import li.mercury.adblocker.core.data.repository.CachedOverview
import li.mercury.adblocker.core.designsystem.component.MarkState
import li.mercury.adblocker.core.model.DaemonStatus
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.ThemeMode
import li.mercury.adblocker.core.model.UserData
import li.mercury.adblocker.core.model.VpnState
import li.mercury.adblocker.tile.TileClick
import li.mercury.adblocker.tile.tileView
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/** High-level protection status displayed on the home screen widget. */
internal enum class WidgetStatus {
    Onboarding,
    Filtering,
    Paused,
    NoApps,
    Starting,
    Stopped,
    Failed,
    Unavailable,
}

/** Primary action triggered by the widget's main control. */
internal enum class WidgetPrimaryAction {
    Pause,
    Resume,
    StartVpn,
    OpenApp,
    None,
}

/** Whether the widget's toggle carries out [action]: on is filtering, off is paused or stopped. */
internal fun isToggleAction(action: WidgetPrimaryAction): Boolean = action == WidgetPrimaryAction.Pause ||
    action == WidgetPrimaryAction.Resume ||
    action == WidgetPrimaryAction.StartVpn

/**
 * What turning the toggle to [checked] asks of [snapshot]'s state: off pauses
 * filtering, on resumes or starts it. Null when the state offers no such
 * change, as when it changed after the widget was rendered.
 */
internal fun toggleActionFor(snapshot: WidgetSnapshot, checked: Boolean): WidgetPrimaryAction? = snapshot.primaryAction.takeIf {
    isToggleAction(it) && checked == (it != WidgetPrimaryAction.Pause)
}

/**
 * A tap on the toggle that is being carried out, or that has just failed.
 * The launcher turns the toggle as soon as it is tapped; while the action
 * runs, the widget keeps it turned and says so, and after a failure it turns
 * back and says that.
 */
internal data class WidgetActionNote(
    val action: WidgetPrimaryAction,
    val failed: Boolean,
    val atEpochSeconds: Long,
) {
    val endsAt: Instant
        get() = Instant.ofEpochSecond(atEpochSeconds + if (failed) FAILED_NOTE_SECONDS else PENDING_NOTE_SECONDS)
}

/** How long a pending action is shown if nothing confirms or refutes it, as when the process dies. */
internal const val PENDING_NOTE_SECONDS = 15L

/** How long the widget says that an action failed. */
internal const val FAILED_NOTE_SECONDS = 60L

/**
 * Whether [shown] was rendered while a tap was being carried out that no
 * longer is, [inFlight] being the one this process is carrying out: the state
 * it shows may be the one the tap changed, as when the process ended before
 * the outcome was read.
 */
internal fun showsStateBeforeTap(shown: WidgetSnapshot, inFlight: WidgetActionNote?): Boolean = shown.note?.failed == false && inFlight?.failed != false

/**
 * The overview with today's counts from [previous] where only the status was
 * read since, as Quick Settings reads it, as long as they are of the same day.
 */
internal fun CachedOverview.withCountsFrom(previous: WidgetSnapshot): CachedOverview {
    if (blockedToday != null || previous.method != method || previous.blockedToday == null) return this
    val date = previous.snapshotDate?.let { runCatching { LocalDate.parse(it) }.getOrNull() } ?: return this
    val zone = previous.snapshotZone?.let { runCatching { ZoneId.of(it) }.getOrNull() } ?: return this
    if (capturedAt.atZone(zone).toLocalDate() != date) return this
    return copy(blockedToday = previous.blockedToday, week = previous.week, localDate = date, zoneId = zone)
}

/** Maximum age of an unverified persisted Root status before falling back to Unavailable. */
internal const val ROOT_SNAPSHOT_FRESHNESS_SECONDS = 3_600L

/** Persisted Root statuses that degrade to Unavailable when unverified past the freshness cutoff. */
internal val ROOT_EXPIRING_STATUSES = setOf(
    WidgetStatus.Filtering,
    WidgetStatus.Paused,
    WidgetStatus.NoApps,
    WidgetStatus.Stopped,
)

/**
 * Privacy-safe snapshot rendered by the home screen widget. Holds status and
 * aggregate counts only — never hosts, URLs, or package names.
 */
internal data class WidgetSnapshot(
    val status: WidgetStatus = WidgetStatus.Unavailable,
    val primaryAction: WidgetPrimaryAction = WidgetPrimaryAction.OpenApp,
    val method: FilterMethod = FilterMethod.Root,
    val blockedToday: Long? = null,
    /** Blocked in each of the last seven days, oldest first, today last; of the same day as [blockedToday]. */
    val week: List<Long>? = null,
    val snapshotDate: String? = null,
    val snapshotZone: String? = null,
    val capturedAtEpochSeconds: Long? = null,
    val filteredApps: Int? = null,
    val filteringScope: FilteringScope = FilteringScope.Chosen,
    val resumeAtEpochSeconds: Long? = null,
    val listsUpdating: Boolean = false,
    val themeMode: ThemeMode = ThemeMode.System,
    val useDynamicColor: Boolean = true,
    val note: WidgetActionNote? = null,
) {
    val markState: MarkState
        get() = when (status) {
            WidgetStatus.Filtering -> MarkState.Filtering
            WidgetStatus.Paused, WidgetStatus.NoApps, WidgetStatus.Starting, WidgetStatus.Onboarding, WidgetStatus.Unavailable -> MarkState.Paused
            WidgetStatus.Stopped, WidgetStatus.Failed -> MarkState.Stopped
        }

    fun activeResumeAt(now: Instant): Instant? = resumeAtEpochSeconds
        ?.let(Instant::ofEpochSecond)
        ?.takeIf { it.isAfter(now) }

    /** Whether the toggle is on: filtering, or about to be. */
    val toggleChecked: Boolean
        get() = when {
            note != null && !note.failed -> note.action != WidgetPrimaryAction.Pause
            else -> primaryAction == WidgetPrimaryAction.Pause
        }

    /**
     * Adjusts persisted data against the current clock, date, and time zone so
     * counts from another day/zone are dropped, expired timed pauses do not stay
     * stuck on "Paused", stale or future-dated Root states degrade to Unavailable,
     * and a note on a tap is dropped once it is old or the state has moved on.
     */
    fun effectiveAt(now: Instant, zone: ZoneId): WidgetSnapshot {
        val today = now.atZone(zone).toLocalDate().toString()
        val sameDayAndZone = snapshotDate == today && snapshotZone == zone.id
        val counted = if (sameDayAndZone) this else copy(blockedToday = null, week = null)
        val state = when {
            isStaleRootSnapshot(now) -> counted.copy(
                status = WidgetStatus.Unavailable,
                primaryAction = WidgetPrimaryAction.OpenApp,
                resumeAtEpochSeconds = null,
            )

            isExpiredPause(now) -> {
                val activeStatus = if (hasRoutedApps(filteredApps)) WidgetStatus.Filtering else WidgetStatus.NoApps
                counted.copy(
                    status = activeStatus,
                    primaryAction = if (activeStatus == WidgetStatus.Filtering) WidgetPrimaryAction.Pause else WidgetPrimaryAction.OpenApp,
                    resumeAtEpochSeconds = null,
                )
            }

            else -> counted
        }
        val note = state.note ?: return state
        val current = note.action == state.primaryAction &&
            note.atEpochSeconds <= now.epochSecond &&
            now.isBefore(note.endsAt)
        return if (current) state else state.copy(note = null)
    }

    private fun isExpiredPause(now: Instant): Boolean = status == WidgetStatus.Paused &&
        resumeAtEpochSeconds != null &&
        !Instant.ofEpochSecond(resumeAtEpochSeconds).isAfter(now)

    private fun isStaleRootSnapshot(now: Instant): Boolean {
        if (method != FilterMethod.Root) return false
        if (status !in ROOT_EXPIRING_STATUSES) return false
        val captured = capturedAtEpochSeconds ?: return true
        val age = now.epochSecond - captured
        return age < 0L || age > ROOT_SNAPSHOT_FRESHNESS_SECONDS
    }
}

internal fun buildWidgetSnapshot(
    userData: UserData,
    daemon: DaemonStatus?,
    vpn: VpnState,
    engineAvailable: Boolean,
    consentGiven: Boolean,
    blockedToday: Long?,
    week: List<Long>? = null,
    snapshotDate: LocalDate?,
    snapshotZone: ZoneId? = null,
    capturedAt: Instant? = null,
    listsUpdating: Boolean,
    vpnStartFailed: Boolean = false,
): WidgetSnapshot {
    if (!userData.onboardingDone) {
        return WidgetSnapshot(
            status = WidgetStatus.Onboarding,
            primaryAction = WidgetPrimaryAction.OpenApp,
            method = userData.method,
            themeMode = userData.themeMode,
            useDynamicColor = userData.useDynamicColor,
        )
    }
    val (status, action) = resolveStatusAndAction(
        method = userData.method,
        daemon = daemon,
        vpn = vpn,
        engineAvailable = engineAvailable,
        consentGiven = consentGiven,
        vpnStartFailed = vpnStartFailed,
    )
    val appsCount = daemon?.filteringApps ?: daemon?.apps
    val scope = daemon?.filteringScope ?: FilteringScope.Chosen
    return WidgetSnapshot(
        status = status,
        primaryAction = action,
        method = userData.method,
        blockedToday = blockedToday,
        week = week?.takeIf { it.size == WEEK_DAYS },
        snapshotDate = snapshotDate?.toString(),
        snapshotZone = snapshotZone?.id,
        capturedAtEpochSeconds = capturedAt?.epochSecond,
        filteredApps = appsCount,
        filteringScope = scope,
        resumeAtEpochSeconds = if (status == WidgetStatus.Paused) daemon?.resumeAt?.epochSecond else null,
        listsUpdating = listsUpdating,
        themeMode = userData.themeMode,
        useDynamicColor = userData.useDynamicColor,
    )
}

private fun resolveStatusAndAction(
    method: FilterMethod,
    daemon: DaemonStatus?,
    vpn: VpnState,
    engineAvailable: Boolean,
    consentGiven: Boolean,
    vpnStartFailed: Boolean,
): Pair<WidgetStatus, WidgetPrimaryAction> {
    if (method == FilterMethod.Vpn && (vpn == VpnState.Failed || vpnStartFailed)) {
        return WidgetStatus.Failed to WidgetPrimaryAction.OpenApp
    }
    if (method == FilterMethod.Root && daemon == null) {
        return WidgetStatus.Unavailable to WidgetPrimaryAction.OpenApp
    }
    if (method == FilterMethod.Vpn && vpn == VpnState.On) {
        if (daemon == null) return WidgetStatus.Unavailable to WidgetPrimaryAction.OpenApp
        if (!daemon.running) {
            val appsCount = daemon.filteringApps ?: daemon.apps
            return (if (hasRoutedApps(appsCount)) WidgetStatus.Stopped else WidgetStatus.NoApps) to WidgetPrimaryAction.OpenApp
        }
    }
    val tile = tileView(
        method = method,
        daemon = daemon,
        vpn = vpn,
        engineAvailable = engineAvailable,
        consentGiven = consentGiven,
    )
    return when (tile.click) {
        TileClick.Pause -> {
            val appsCount = daemon?.filteringApps ?: daemon?.apps
            if (hasRoutedApps(appsCount)) {
                WidgetStatus.Filtering to WidgetPrimaryAction.Pause
            } else {
                WidgetStatus.NoApps to WidgetPrimaryAction.OpenApp
            }
        }

        TileClick.Resume -> WidgetStatus.Paused to WidgetPrimaryAction.Resume

        TileClick.StartVpn -> WidgetStatus.Stopped to WidgetPrimaryAction.StartVpn

        TileClick.OpenApp -> WidgetStatus.Stopped to WidgetPrimaryAction.OpenApp

        TileClick.None -> if (method == FilterMethod.Vpn && vpn == VpnState.Starting) {
            WidgetStatus.Starting to WidgetPrimaryAction.None
        } else {
            WidgetStatus.Stopped to WidgetPrimaryAction.OpenApp
        }
    }
}

private fun hasRoutedApps(appsCount: Int?): Boolean = appsCount != null && appsCount > 0

internal const val WEEK_DAYS = 7

internal object WidgetPrefKeys {
    val STATUS = stringPreferencesKey("widget_status")
    val ACTION = stringPreferencesKey("widget_action")
    val METHOD = stringPreferencesKey("widget_method")
    val BLOCKED_TODAY = longPreferencesKey("widget_blocked_today")
    val WEEK = stringPreferencesKey("widget_week")
    val SNAPSHOT_DATE = stringPreferencesKey("widget_snapshot_date")
    val SNAPSHOT_ZONE = stringPreferencesKey("widget_snapshot_zone")
    val CAPTURED_AT = longPreferencesKey("widget_captured_at")
    val FILTERED_APPS = intPreferencesKey("widget_filtered_apps")
    val SCOPE = stringPreferencesKey("widget_scope")
    val RESUME_AT = longPreferencesKey("widget_resume_at")
    val LISTS_UPDATING = booleanPreferencesKey("widget_lists_updating")
    val THEME_MODE = stringPreferencesKey("widget_theme_mode")
    val DYNAMIC_COLOR = booleanPreferencesKey("widget_dynamic_color")
    val NOTE_ACTION = stringPreferencesKey("widget_note_action")
    val NOTE_FAILED = booleanPreferencesKey("widget_note_failed")
    val NOTE_AT = longPreferencesKey("widget_note_at")

    /**
     * Counts forced renders. Glance renders again only when the state
     * changes, and after a tap the launcher has turned the toggle itself:
     * when the widget refuses the tap, the same state must be rendered again
     * to turn it back.
     */
    val RENDER_EPOCH = longPreferencesKey("widget_render_epoch")
}

internal fun Preferences.toWidgetSnapshot(): WidgetSnapshot = WidgetSnapshot(
    status = this[WidgetPrefKeys.STATUS].enumOrDefault(WidgetStatus.Unavailable),
    primaryAction = this[WidgetPrefKeys.ACTION].enumOrDefault(WidgetPrimaryAction.OpenApp),
    method = this[WidgetPrefKeys.METHOD].enumOrDefault(FilterMethod.Root),
    blockedToday = this[WidgetPrefKeys.BLOCKED_TODAY],
    week = this[WidgetPrefKeys.WEEK]?.split(',')?.mapNotNull { it.toLongOrNull() }?.takeIf { it.size == WEEK_DAYS },
    snapshotDate = this[WidgetPrefKeys.SNAPSHOT_DATE],
    snapshotZone = this[WidgetPrefKeys.SNAPSHOT_ZONE],
    capturedAtEpochSeconds = this[WidgetPrefKeys.CAPTURED_AT],
    filteredApps = this[WidgetPrefKeys.FILTERED_APPS],
    filteringScope = this[WidgetPrefKeys.SCOPE].enumOrDefault(FilteringScope.Chosen),
    resumeAtEpochSeconds = this[WidgetPrefKeys.RESUME_AT],
    listsUpdating = this[WidgetPrefKeys.LISTS_UPDATING] ?: false,
    themeMode = this[WidgetPrefKeys.THEME_MODE].enumOrDefault(ThemeMode.System),
    useDynamicColor = this[WidgetPrefKeys.DYNAMIC_COLOR] ?: true,
    note = readNote(),
)

private fun Preferences.readNote(): WidgetActionNote? {
    val action = this[WidgetPrefKeys.NOTE_ACTION]?.let { name -> WidgetPrimaryAction.entries.firstOrNull { it.name == name } }
    val at = this[WidgetPrefKeys.NOTE_AT]
    if (action == null || at == null) return null
    return WidgetActionNote(action, failed = this[WidgetPrefKeys.NOTE_FAILED] ?: false, atEpochSeconds = at)
}

internal fun MutablePreferences.writeWidgetSnapshot(snapshot: WidgetSnapshot) {
    this[WidgetPrefKeys.STATUS] = snapshot.status.name
    this[WidgetPrefKeys.ACTION] = snapshot.primaryAction.name
    this[WidgetPrefKeys.METHOD] = snapshot.method.name
    setOrRemove(WidgetPrefKeys.BLOCKED_TODAY, snapshot.blockedToday)
    setOrRemove(WidgetPrefKeys.WEEK, snapshot.week?.joinToString(","))
    setOrRemove(WidgetPrefKeys.SNAPSHOT_DATE, snapshot.snapshotDate)
    setOrRemove(WidgetPrefKeys.SNAPSHOT_ZONE, snapshot.snapshotZone)
    setOrRemove(WidgetPrefKeys.CAPTURED_AT, snapshot.capturedAtEpochSeconds)
    setOrRemove(WidgetPrefKeys.FILTERED_APPS, snapshot.filteredApps)
    this[WidgetPrefKeys.SCOPE] = snapshot.filteringScope.name
    setOrRemove(WidgetPrefKeys.RESUME_AT, snapshot.resumeAtEpochSeconds)
    this[WidgetPrefKeys.LISTS_UPDATING] = snapshot.listsUpdating
    this[WidgetPrefKeys.THEME_MODE] = snapshot.themeMode.name
    this[WidgetPrefKeys.DYNAMIC_COLOR] = snapshot.useDynamicColor
    writeNote(snapshot.note)
}

internal fun MutablePreferences.writeNote(note: WidgetActionNote?) {
    setOrRemove(WidgetPrefKeys.NOTE_ACTION, note?.action?.name)
    setOrRemove(WidgetPrefKeys.NOTE_FAILED, note?.failed)
    setOrRemove(WidgetPrefKeys.NOTE_AT, note?.atEpochSeconds)
}

internal fun MutablePreferences.bumpRenderEpoch() {
    this[WidgetPrefKeys.RENDER_EPOCH] = (this[WidgetPrefKeys.RENDER_EPOCH] ?: 0L) + 1
}

private fun <T> MutablePreferences.setOrRemove(key: Preferences.Key<T>, value: T?) {
    if (value == null) remove(key) else this[key] = value
}

private inline fun <reified E : Enum<E>> String?.enumOrDefault(default: E): E = this?.let { name -> enumValues<E>().firstOrNull { it.name == name } } ?: default
