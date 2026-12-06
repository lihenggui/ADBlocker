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
    val snapshotDate: String? = null,
    val snapshotZone: String? = null,
    val capturedAtEpochSeconds: Long? = null,
    val filteredApps: Int? = null,
    val filteringScope: FilteringScope = FilteringScope.Chosen,
    val resumeAtEpochSeconds: Long? = null,
    val listsUpdatedEpochSeconds: Long? = null,
    val listsUpdating: Boolean = false,
    val listsUpdateFailed: Boolean = false,
    val themeMode: ThemeMode = ThemeMode.System,
    val useDynamicColor: Boolean = true,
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

    val listsUpdatedAt: Instant?
        get() = listsUpdatedEpochSeconds?.let(Instant::ofEpochSecond)

    /**
     * Adjusts persisted data against the current clock, date, and time zone so
     * counts from another day/zone are dropped, expired timed pauses do not stay
     * stuck on "Paused", and stale or future-dated Root states degrade to Unavailable.
     */
    fun effectiveAt(now: Instant, zone: ZoneId): WidgetSnapshot {
        val today = now.atZone(zone).toLocalDate().toString()
        val sameDayAndZone = snapshotDate == today && snapshotZone == zone.id
        val freshCount = if (sameDayAndZone) blockedToday else null
        if (isStaleRootSnapshot(now)) {
            return copy(
                status = WidgetStatus.Unavailable,
                primaryAction = WidgetPrimaryAction.OpenApp,
                blockedToday = freshCount,
                resumeAtEpochSeconds = null,
            )
        }
        val expiredPause = status == WidgetStatus.Paused &&
            resumeAtEpochSeconds != null &&
            !Instant.ofEpochSecond(resumeAtEpochSeconds).isAfter(now)
        if (!expiredPause) {
            return if (freshCount == blockedToday) this else copy(blockedToday = freshCount)
        }
        val activeStatus = if (hasRoutedApps(filteredApps)) WidgetStatus.Filtering else WidgetStatus.NoApps
        val activeAction = if (activeStatus == WidgetStatus.Filtering) WidgetPrimaryAction.Pause else WidgetPrimaryAction.OpenApp
        return copy(
            status = activeStatus,
            primaryAction = activeAction,
            blockedToday = freshCount,
            resumeAtEpochSeconds = null,
        )
    }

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
    snapshotDate: LocalDate?,
    snapshotZone: ZoneId? = null,
    capturedAt: Instant? = null,
    listsUpdating: Boolean,
    listsUpdateFailed: Boolean = false,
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
        snapshotDate = snapshotDate?.toString(),
        snapshotZone = snapshotZone?.id,
        capturedAtEpochSeconds = capturedAt?.epochSecond,
        filteredApps = appsCount,
        filteringScope = scope,
        resumeAtEpochSeconds = if (status == WidgetStatus.Paused) daemon?.resumeAt?.epochSecond else null,
        listsUpdatedEpochSeconds = daemon?.listsUpdated?.epochSecond,
        listsUpdating = listsUpdating,
        listsUpdateFailed = listsUpdateFailed && !listsUpdating,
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

internal object WidgetPrefKeys {
    val STATUS = stringPreferencesKey("widget_status")
    val ACTION = stringPreferencesKey("widget_action")
    val METHOD = stringPreferencesKey("widget_method")
    val BLOCKED_TODAY = longPreferencesKey("widget_blocked_today")
    val SNAPSHOT_DATE = stringPreferencesKey("widget_snapshot_date")
    val SNAPSHOT_ZONE = stringPreferencesKey("widget_snapshot_zone")
    val CAPTURED_AT = longPreferencesKey("widget_captured_at")
    val FILTERED_APPS = intPreferencesKey("widget_filtered_apps")
    val SCOPE = stringPreferencesKey("widget_scope")
    val RESUME_AT = longPreferencesKey("widget_resume_at")
    val LISTS_UPDATED = longPreferencesKey("widget_lists_updated")
    val LISTS_UPDATING = booleanPreferencesKey("widget_lists_updating")
    val LISTS_UPDATE_FAILED = booleanPreferencesKey("widget_lists_update_failed")
    val THEME_MODE = stringPreferencesKey("widget_theme_mode")
    val DYNAMIC_COLOR = booleanPreferencesKey("widget_dynamic_color")
}

internal fun Preferences.toWidgetSnapshot(): WidgetSnapshot = WidgetSnapshot(
    status = this[WidgetPrefKeys.STATUS].enumOrDefault(WidgetStatus.Unavailable),
    primaryAction = this[WidgetPrefKeys.ACTION].enumOrDefault(WidgetPrimaryAction.OpenApp),
    method = this[WidgetPrefKeys.METHOD].enumOrDefault(FilterMethod.Root),
    blockedToday = this[WidgetPrefKeys.BLOCKED_TODAY],
    snapshotDate = this[WidgetPrefKeys.SNAPSHOT_DATE],
    snapshotZone = this[WidgetPrefKeys.SNAPSHOT_ZONE],
    capturedAtEpochSeconds = this[WidgetPrefKeys.CAPTURED_AT],
    filteredApps = this[WidgetPrefKeys.FILTERED_APPS],
    filteringScope = this[WidgetPrefKeys.SCOPE].enumOrDefault(FilteringScope.Chosen),
    resumeAtEpochSeconds = this[WidgetPrefKeys.RESUME_AT],
    listsUpdatedEpochSeconds = this[WidgetPrefKeys.LISTS_UPDATED],
    listsUpdating = this[WidgetPrefKeys.LISTS_UPDATING] ?: false,
    listsUpdateFailed = this[WidgetPrefKeys.LISTS_UPDATE_FAILED] ?: false,
    themeMode = this[WidgetPrefKeys.THEME_MODE].enumOrDefault(ThemeMode.System),
    useDynamicColor = this[WidgetPrefKeys.DYNAMIC_COLOR] ?: true,
)

internal fun MutablePreferences.writeWidgetSnapshot(snapshot: WidgetSnapshot) {
    this[WidgetPrefKeys.STATUS] = snapshot.status.name
    this[WidgetPrefKeys.ACTION] = snapshot.primaryAction.name
    this[WidgetPrefKeys.METHOD] = snapshot.method.name
    setOrRemove(WidgetPrefKeys.BLOCKED_TODAY, snapshot.blockedToday)
    setOrRemove(WidgetPrefKeys.SNAPSHOT_DATE, snapshot.snapshotDate)
    setOrRemove(WidgetPrefKeys.SNAPSHOT_ZONE, snapshot.snapshotZone)
    setOrRemove(WidgetPrefKeys.CAPTURED_AT, snapshot.capturedAtEpochSeconds)
    setOrRemove(WidgetPrefKeys.FILTERED_APPS, snapshot.filteredApps)
    this[WidgetPrefKeys.SCOPE] = snapshot.filteringScope.name
    setOrRemove(WidgetPrefKeys.RESUME_AT, snapshot.resumeAtEpochSeconds)
    setOrRemove(WidgetPrefKeys.LISTS_UPDATED, snapshot.listsUpdatedEpochSeconds)
    this[WidgetPrefKeys.LISTS_UPDATING] = snapshot.listsUpdating
    this[WidgetPrefKeys.LISTS_UPDATE_FAILED] = snapshot.listsUpdateFailed
    this[WidgetPrefKeys.THEME_MODE] = snapshot.themeMode.name
    this[WidgetPrefKeys.DYNAMIC_COLOR] = snapshot.useDynamicColor
}

private fun <T> MutablePreferences.setOrRemove(key: Preferences.Key<T>, value: T?) {
    if (value == null) remove(key) else this[key] = value
}

private inline fun <reified E : Enum<E>> String?.enumOrDefault(default: E): E = this?.let { name -> enumValues<E>().firstOrNull { it.name == name } } ?: default
