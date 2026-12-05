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

import android.content.Context
import android.os.Build
import androidx.annotation.ColorRes
import androidx.annotation.DrawableRes
import androidx.compose.material3.ColorScheme
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.glance.action.Action
import androidx.glance.unit.ColorProvider
import li.mercury.adblocker.R
import li.mercury.adblocker.core.designsystem.component.MarkState
import li.mercury.adblocker.core.designsystem.theme.adBlockerColorScheme
import li.mercury.adblocker.core.model.FilterMethod
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.model.ThemeMode
import li.mercury.adblocker.core.ui.formatClockTime
import li.mercury.adblocker.core.ui.formatCount
import li.mercury.adblocker.core.ui.relativeTime
import java.time.Instant

// Verified minimum sizes: every control keeps a 48 dp touch target with >= 94 dp text room at minimum width.
internal val COMPACT_WIDGET_SIZE = DpSize(160.dp, 56.dp)
internal val MEDIUM_WIDGET_SIZE = DpSize(210.dp, 56.dp)
internal val WIDE_WIDGET_SIZE = DpSize(280.dp, 56.dp)
internal val TALL_WIDGET_SIZE = DpSize(240.dp, 152.dp)

internal fun isTwoLineRowStatus(status: WidgetStatus): Boolean = status == WidgetStatus.NoApps || status == WidgetStatus.Failed

internal data class WidgetPalette(
    val fixedScheme: ColorScheme?,
    @DrawableRes val markDrawable: Int?,
    val cardBackground: ColorProvider,
    val onCard: ColorProvider,
    val secondaryText: ColorProvider,
    val primaryButton: ColorProvider,
    val onPrimaryButton: ColorProvider,
    val secondaryButton: ColorProvider,
    val onSecondaryButton: ColorProvider,
    val disabledOnSecondaryButton: ColorProvider,
    val innerCard: ColorProvider,
    val onInnerCard: ColorProvider,
    val innerCardSecondary: ColorProvider,
)

/**
 * Resolves widget colors. Every combination that can react to system night mode
 * or Material You wallpaper changes uses resource-backed [ColorProvider] IDs and
 * vector mark drawables so the launcher updates colors automatically even while
 * the app process is cold. Fixed Light/Dark brand themes use static values.
 */
internal fun resolvePalette(context: Context, snapshot: WidgetSnapshot): WidgetPalette {
    val filtering = snapshot.status == WidgetStatus.Filtering
    val dynamicCapable = snapshot.useDynamicColor && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
    return when {
        snapshot.themeMode == ThemeMode.System && dynamicCapable -> resourcePalette(
            filtering = filtering,
            mark = systemDynamicMark(snapshot.markState),
            container = R.color.widget_preview_container,
            onContainer = R.color.widget_preview_on_container,
            onContainerMuted = R.color.widget_preview_on_container_muted,
            primary = R.color.widget_preview_primary,
            onPrimary = R.color.widget_preview_on_primary,
            tonal = R.color.widget_preview_tonal,
            onTonal = R.color.widget_preview_on_tonal,
            surface = R.color.widget_surface_container,
            surfaceHigh = R.color.widget_surface_container_high,
            onSurfaceVariant = R.color.widget_on_surface_variant,
            disabledOnTonal = R.color.widget_disabled_on_tonal,
            disabledOnSurfaceVariant = R.color.widget_disabled_on_surface_variant,
        )

        snapshot.themeMode == ThemeMode.System -> resourcePalette(
            filtering = filtering,
            mark = systemBrandMark(snapshot.markState),
            container = R.color.widget_brand_container,
            onContainer = R.color.widget_brand_on_container,
            onContainerMuted = R.color.widget_brand_on_container_muted,
            primary = R.color.widget_brand_primary,
            onPrimary = R.color.widget_brand_on_primary,
            tonal = R.color.widget_brand_tonal,
            onTonal = R.color.widget_brand_on_tonal,
            surface = R.color.widget_brand_surface_container,
            surfaceHigh = R.color.widget_brand_surface_container_high,
            onSurfaceVariant = R.color.widget_brand_on_surface_variant,
            disabledOnTonal = R.color.widget_brand_disabled_on_tonal,
            disabledOnSurfaceVariant = R.color.widget_brand_disabled_on_surface_variant,
        )

        snapshot.themeMode == ThemeMode.Light && dynamicCapable -> resourcePalette(
            filtering = filtering,
            mark = lightDynamicMark(snapshot.markState),
            container = R.color.widget_light_dyn_container,
            onContainer = R.color.widget_light_dyn_on_container,
            onContainerMuted = R.color.widget_light_dyn_on_container_muted,
            primary = R.color.widget_light_dyn_primary,
            onPrimary = R.color.widget_light_dyn_on_primary,
            tonal = R.color.widget_light_dyn_tonal,
            onTonal = R.color.widget_light_dyn_on_tonal,
            surface = R.color.widget_light_dyn_surface_container,
            surfaceHigh = R.color.widget_light_dyn_surface_container_high,
            onSurfaceVariant = R.color.widget_light_dyn_on_surface_variant,
            disabledOnTonal = R.color.widget_light_dyn_disabled_on_tonal,
            disabledOnSurfaceVariant = R.color.widget_light_dyn_disabled_on_surface_variant,
        )

        snapshot.themeMode == ThemeMode.Dark && dynamicCapable -> resourcePalette(
            filtering = filtering,
            mark = darkDynamicMark(snapshot.markState),
            container = R.color.widget_dark_dyn_container,
            onContainer = R.color.widget_dark_dyn_on_container,
            onContainerMuted = R.color.widget_dark_dyn_on_container_muted,
            primary = R.color.widget_dark_dyn_primary,
            onPrimary = R.color.widget_dark_dyn_on_primary,
            tonal = R.color.widget_dark_dyn_tonal,
            onTonal = R.color.widget_dark_dyn_on_tonal,
            surface = R.color.widget_dark_dyn_surface_container,
            surfaceHigh = R.color.widget_dark_dyn_surface_container_high,
            onSurfaceVariant = R.color.widget_dark_dyn_on_surface_variant,
            disabledOnTonal = R.color.widget_dark_dyn_disabled_on_tonal,
            disabledOnSurfaceVariant = R.color.widget_dark_dyn_disabled_on_surface_variant,
        )

        else -> fixedBrandPalette(context, dark = snapshot.themeMode == ThemeMode.Dark, filtering = filtering)
    }
}

private fun resourcePalette(
    filtering: Boolean,
    @DrawableRes mark: Int,
    @ColorRes container: Int,
    @ColorRes onContainer: Int,
    @ColorRes onContainerMuted: Int,
    @ColorRes primary: Int,
    @ColorRes onPrimary: Int,
    @ColorRes tonal: Int,
    @ColorRes onTonal: Int,
    @ColorRes surface: Int,
    @ColorRes surfaceHigh: Int,
    @ColorRes onSurfaceVariant: Int,
    @ColorRes disabledOnTonal: Int,
    @ColorRes disabledOnSurfaceVariant: Int,
): WidgetPalette = WidgetPalette(
    fixedScheme = null,
    markDrawable = mark,
    cardBackground = ColorProvider(if (filtering) container else surface),
    onCard = ColorProvider(if (filtering) onContainer else onTonal),
    secondaryText = ColorProvider(if (filtering) onContainerMuted else onSurfaceVariant),
    primaryButton = ColorProvider(primary),
    onPrimaryButton = ColorProvider(onPrimary),
    secondaryButton = ColorProvider(if (filtering) tonal else surfaceHigh),
    onSecondaryButton = ColorProvider(if (filtering) onTonal else onSurfaceVariant),
    disabledOnSecondaryButton = ColorProvider(if (filtering) disabledOnTonal else disabledOnSurfaceVariant),
    innerCard = ColorProvider(tonal),
    onInnerCard = ColorProvider(onTonal),
    innerCardSecondary = ColorProvider(onSurfaceVariant),
)

private fun fixedBrandPalette(context: Context, dark: Boolean, filtering: Boolean): WidgetPalette {
    val scheme = adBlockerColorScheme(context, darkTheme = dark, useDynamicColor = false)
    val onSecondary = if (filtering) scheme.onSurface else scheme.onSurfaceVariant
    return WidgetPalette(
        fixedScheme = scheme,
        markDrawable = null,
        cardBackground = ColorProvider(if (filtering) scheme.primaryContainer else scheme.surfaceContainer),
        onCard = ColorProvider(if (filtering) scheme.onPrimaryContainer else scheme.onSurface),
        secondaryText = ColorProvider(if (filtering) scheme.onPrimaryContainer.copy(alpha = 0.76f) else scheme.onSurfaceVariant),
        primaryButton = ColorProvider(scheme.primary),
        onPrimaryButton = ColorProvider(scheme.onPrimary),
        secondaryButton = ColorProvider(if (filtering) scheme.surfaceContainerLowest else scheme.surfaceContainerHigh),
        onSecondaryButton = ColorProvider(onSecondary),
        disabledOnSecondaryButton = ColorProvider(onSecondary.copy(alpha = DISABLED_ALPHA)),
        innerCard = ColorProvider(scheme.surfaceContainerLowest),
        onInnerCard = ColorProvider(scheme.onSurface),
        innerCardSecondary = ColorProvider(scheme.onSurfaceVariant),
    )
}

@DrawableRes
private fun systemDynamicMark(state: MarkState): Int = when (state) {
    MarkState.Filtering -> R.drawable.ic_widget_mark_filtering
    MarkState.Paused -> R.drawable.ic_widget_mark_paused
    MarkState.Stopped -> R.drawable.ic_widget_mark_stopped
}

@DrawableRes
private fun systemBrandMark(state: MarkState): Int = when (state) {
    MarkState.Filtering -> R.drawable.ic_widget_mark_brand_filtering
    MarkState.Paused -> R.drawable.ic_widget_mark_brand_paused
    MarkState.Stopped -> R.drawable.ic_widget_mark_stopped
}

@DrawableRes
private fun lightDynamicMark(state: MarkState): Int = when (state) {
    MarkState.Filtering -> R.drawable.ic_widget_mark_light_dyn_filtering
    MarkState.Paused -> R.drawable.ic_widget_mark_light_dyn_paused
    MarkState.Stopped -> R.drawable.ic_widget_mark_stopped
}

@DrawableRes
private fun darkDynamicMark(state: MarkState): Int = when (state) {
    MarkState.Filtering -> R.drawable.ic_widget_mark_dark_dyn_filtering
    MarkState.Paused -> R.drawable.ic_widget_mark_dark_dyn_paused
    MarkState.Stopped -> R.drawable.ic_widget_mark_stopped
}

internal fun primaryClickAction(context: Context, appWidgetId: Int, snapshot: WidgetSnapshot): Action? = when (snapshot.primaryAction) {
    WidgetPrimaryAction.None -> null

    WidgetPrimaryAction.OpenApp -> openAppAction(context)

    WidgetPrimaryAction.Pause -> widgetBroadcastAction(
        context = context,
        appWidgetId = appWidgetId,
        actionName = if (snapshot.method == FilterMethod.Root) ACTION_PAUSE_ROOT else ACTION_PAUSE_VPN,
    )

    WidgetPrimaryAction.Resume -> widgetBroadcastAction(
        context = context,
        appWidgetId = appWidgetId,
        actionName = if (snapshot.method == FilterMethod.Root) ACTION_RESUME_ROOT else ACTION_RESUME_VPN,
    )

    WidgetPrimaryAction.StartVpn -> widgetBroadcastAction(context, appWidgetId, ACTION_START_VPN)
}

internal fun updateListsClickAction(context: Context, appWidgetId: Int, snapshot: WidgetSnapshot): Action? = if (snapshot.listsUpdating) {
    null
} else {
    widgetBroadcastAction(
        context = context,
        appWidgetId = appWidgetId,
        actionName = if (snapshot.method == FilterMethod.Root) ACTION_UPDATE_ROOT else ACTION_UPDATE_VPN,
    )
}

internal fun statusTitle(context: Context, status: WidgetStatus): String = when (status) {
    WidgetStatus.Onboarding, WidgetStatus.Unavailable -> context.getString(R.string.app_name)
    WidgetStatus.Filtering -> context.getString(R.string.widget_status_filtering)
    WidgetStatus.Paused -> context.getString(R.string.tile_paused)
    WidgetStatus.NoApps -> context.getString(R.string.widget_status_no_apps)
    WidgetStatus.Starting -> context.getString(R.string.widget_status_starting)
    WidgetStatus.Stopped -> context.getString(R.string.tile_stopped)
    WidgetStatus.Failed -> context.getString(R.string.widget_status_failed)
}

internal fun compactSubtitle(context: Context, snapshot: WidgetSnapshot, now: Instant): String? = when (snapshot.status) {
    WidgetStatus.Onboarding -> context.getString(R.string.widget_finish_setup)

    WidgetStatus.Filtering -> context.getString(R.string.widget_blocked_today_label)

    WidgetStatus.Paused -> snapshot.activeResumeAt(now)?.let {
        context.getString(R.string.widget_paused_until, formatClockTime(context, it))
    } ?: context.getString(R.string.widget_tap_to_resume)

    WidgetStatus.NoApps, WidgetStatus.Failed, WidgetStatus.Unavailable -> context.getString(R.string.widget_open_app)

    WidgetStatus.Starting -> null

    WidgetStatus.Stopped -> if (snapshot.primaryAction == WidgetPrimaryAction.StartVpn) {
        context.getString(R.string.widget_tap_to_start)
    } else {
        context.getString(R.string.widget_open_app)
    }
}

internal fun wideSubtitle(context: Context, snapshot: WidgetSnapshot, now: Instant): String? = when (snapshot.status) {
    WidgetStatus.Filtering -> snapshot.blockedToday?.let {
        val locale = context.resources.configuration.locales[0]
        context.getString(R.string.widget_blocked_today_inline, formatCount(it, locale))
    }

    else -> compactSubtitle(context, snapshot, now)
}

internal fun tallHeaderSubtitle(context: Context, snapshot: WidgetSnapshot, now: Instant): String? = when (snapshot.status) {
    WidgetStatus.Filtering -> when (snapshot.filteringScope) {
        FilteringScope.All -> context.getString(R.string.widget_scope_all)

        FilteringScope.User -> context.getString(R.string.widget_scope_user)

        FilteringScope.Chosen -> snapshot.filteredApps?.takeIf { it > 0 }?.let { count ->
            context.resources.getQuantityString(R.plurals.widget_filtered_apps, count, count)
        }
    }

    else -> compactSubtitle(context, snapshot, now)
}

internal fun listsUpdatedCaption(context: Context, snapshot: WidgetSnapshot, now: Instant): String? {
    if (snapshot.listsUpdating) return context.getString(R.string.widget_updating)
    if (snapshot.listsUpdateFailed) return context.getString(R.string.widget_update_failed)
    val updated = snapshot.listsUpdatedAt ?: return null
    val locale = context.resources.configuration.locales[0]
    return context.getString(R.string.widget_updated_at, relativeTime(updated, now, locale))
}

@DrawableRes
internal fun primaryActionIcon(action: WidgetPrimaryAction): Int = when (action) {
    WidgetPrimaryAction.Pause -> R.drawable.ic_widget_pause
    else -> R.drawable.ic_widget_play
}

internal fun primaryActionLabel(context: Context, action: WidgetPrimaryAction): String = when (action) {
    WidgetPrimaryAction.Pause -> context.getString(R.string.widget_action_pause)
    WidgetPrimaryAction.Resume -> context.getString(R.string.widget_action_resume)
    WidgetPrimaryAction.StartVpn -> context.getString(R.string.widget_action_start)
    WidgetPrimaryAction.OpenApp -> context.getString(R.string.widget_action_open)
    WidgetPrimaryAction.None -> context.getString(R.string.widget_status_starting)
}

/**
 * Caps text size in fixed-height one-row widgets so large system font scales
 * (up to 200%) keep status titles readable without clipping out of the 56 dp row.
 */
internal fun cappedWidgetSp(baseSp: Float, maxDp: Float, fontScale: Float): TextUnit {
    val scale = fontScale.coerceAtLeast(1f)
    return minOf(baseSp, maxDp / scale).sp
}

private const val DISABLED_ALPHA = 0.55f
