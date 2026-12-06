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
import androidx.annotation.DrawableRes
import androidx.compose.material3.ColorScheme
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.glance.action.Action
import androidx.glance.color.DynamicThemeColorProviders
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
import androidx.glance.color.ColorProvider as DayNightColorProvider

// Verified minimum sizes: every control keeps a 48 dp touch target with symmetric 14 dp outer margins.
internal val COMPACT_WIDGET_SIZE = DpSize(160.dp, 56.dp)
internal val MEDIUM_WIDGET_SIZE = DpSize(210.dp, 56.dp)
internal val WIDE_WIDGET_SIZE = DpSize(304.dp, 56.dp)
internal val TALL_WIDGET_SIZE = DpSize(240.dp, 152.dp)
internal val TALL_WIDE_WIDGET_SIZE = DpSize(304.dp, 152.dp)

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
    val innerCardButton: ColorProvider,
    val onInnerCard: ColorProvider,
    val innerCardSecondary: ColorProvider,
)

/**
 * Resolves widget colors using only public Glance APIs. System-following themes
 * use [DynamicThemeColorProviders] (API 31+ Material You) or day/night
 * [DayNightColorProvider] pairs with vector mark drawables so the launcher
 * updates colors automatically even while the app process is cold. Fixed Light
 * and Dark themes resolve [adBlockerColorScheme] directly.
 */
internal fun resolvePalette(context: Context, snapshot: WidgetSnapshot): WidgetPalette {
    val filtering = snapshot.status == WidgetStatus.Filtering
    val dynamicCapable = snapshot.useDynamicColor && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S
    return when {
        snapshot.themeMode == ThemeMode.System && dynamicCapable -> {
            dynamicSystemPalette(mark = systemDynamicMark(snapshot.markState), filtering = filtering)
        }

        snapshot.themeMode == ThemeMode.System -> {
            dayNightBrandPalette(context = context, mark = systemBrandMark(snapshot.markState), filtering = filtering)
        }

        else -> {
            fixedPalette(
                context = context,
                dark = snapshot.themeMode == ThemeMode.Dark,
                useDynamicColor = dynamicCapable,
                filtering = filtering,
            )
        }
    }
}

private fun dynamicSystemPalette(@DrawableRes mark: Int, filtering: Boolean): WidgetPalette {
    val colors = DynamicThemeColorProviders
    return WidgetPalette(
        fixedScheme = null,
        markDrawable = mark,
        cardBackground = if (filtering) colors.primaryContainer else colors.widgetBackground,
        onCard = if (filtering) colors.onPrimaryContainer else colors.onSurface,
        secondaryText = colors.onSurfaceVariant,
        primaryButton = colors.primary,
        onPrimaryButton = colors.onPrimary,
        secondaryButton = if (filtering) colors.surface else colors.surfaceVariant,
        onSecondaryButton = if (filtering) colors.onSurface else colors.onSurfaceVariant,
        disabledOnSecondaryButton = colors.outline,
        innerCard = colors.surface,
        innerCardButton = colors.surfaceVariant,
        onInnerCard = colors.onSurface,
        innerCardSecondary = colors.onSurfaceVariant,
    )
}

private fun dayNightBrandPalette(context: Context, @DrawableRes mark: Int, filtering: Boolean): WidgetPalette {
    val light = adBlockerColorScheme(context, darkTheme = false, useDynamicColor = false)
    val dark = adBlockerColorScheme(context, darkTheme = true, useDynamicColor = false)
    val onSecondaryLight = if (filtering) light.onSurface else light.onSurfaceVariant
    val onSecondaryDark = if (filtering) dark.onSurface else dark.onSurfaceVariant
    return WidgetPalette(
        fixedScheme = null,
        markDrawable = mark,
        cardBackground = DayNightColorProvider(
            day = if (filtering) light.primaryContainer else light.surfaceContainer,
            night = if (filtering) dark.primaryContainer else dark.surfaceContainer,
        ),
        onCard = DayNightColorProvider(
            day = if (filtering) light.onPrimaryContainer else light.onSurface,
            night = if (filtering) dark.onPrimaryContainer else dark.onSurface,
        ),
        secondaryText = DayNightColorProvider(
            day = if (filtering) light.onPrimaryContainer.copy(alpha = 0.76f) else light.onSurfaceVariant,
            night = if (filtering) dark.onPrimaryContainer.copy(alpha = 0.76f) else dark.onSurfaceVariant,
        ),
        primaryButton = DayNightColorProvider(day = light.primary, night = dark.primary),
        onPrimaryButton = DayNightColorProvider(day = light.onPrimary, night = dark.onPrimary),
        secondaryButton = DayNightColorProvider(
            day = if (filtering) light.surfaceContainerLowest else light.surfaceContainerHigh,
            night = if (filtering) dark.surfaceContainerLowest else dark.surfaceContainerHigh,
        ),
        onSecondaryButton = DayNightColorProvider(day = onSecondaryLight, night = onSecondaryDark),
        disabledOnSecondaryButton = DayNightColorProvider(
            day = onSecondaryLight.copy(alpha = DISABLED_ALPHA),
            night = onSecondaryDark.copy(alpha = DISABLED_ALPHA),
        ),
        innerCard = DayNightColorProvider(day = light.surfaceContainerLowest, night = dark.surfaceContainerLowest),
        innerCardButton = DayNightColorProvider(day = light.surfaceContainerHigh, night = dark.surfaceContainerHigh),
        onInnerCard = DayNightColorProvider(day = light.onSurface, night = dark.onSurface),
        innerCardSecondary = DayNightColorProvider(day = light.onSurfaceVariant, night = dark.onSurfaceVariant),
    )
}

private fun fixedPalette(context: Context, dark: Boolean, useDynamicColor: Boolean, filtering: Boolean): WidgetPalette {
    val scheme = adBlockerColorScheme(context, darkTheme = dark, useDynamicColor = useDynamicColor)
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
        innerCardButton = ColorProvider(scheme.surfaceContainerHigh),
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
    WidgetPrimaryAction.OpenApp -> R.drawable.ic_widget_open_app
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
