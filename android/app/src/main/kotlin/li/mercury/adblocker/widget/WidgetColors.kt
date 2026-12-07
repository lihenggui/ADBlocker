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

import android.annotation.SuppressLint
import android.os.Build
import androidx.annotation.ColorRes
import androidx.annotation.DrawableRes
import androidx.glance.unit.ColorProvider
import li.mercury.adblocker.R
import li.mercury.adblocker.core.designsystem.component.MarkState
import li.mercury.adblocker.core.model.ThemeMode

/**
 * The widget's six color sets (`res/values/colors.xml`): the wallpaper's
 * colors or the app's own, each in the system's light or dark theme, which
 * the launcher follows even while the app is not running, or in the one the
 * user chose in the app.
 */
internal enum class WidgetColorSet(val key: String) {
    Dynamic("dynamic"),
    Brand("brand"),
    DynamicLight("dynamic_light"),
    DynamicDark("dynamic_dark"),
    BrandLight("brand_light"),
    BrandDark("brand_dark"),
}

internal fun widgetColorSet(themeMode: ThemeMode, useDynamicColor: Boolean, sdk: Int = Build.VERSION.SDK_INT): WidgetColorSet {
    val dynamic = useDynamicColor && sdk >= Build.VERSION_CODES.S
    return when (themeMode) {
        ThemeMode.System -> if (dynamic) WidgetColorSet.Dynamic else WidgetColorSet.Brand
        ThemeMode.Light -> if (dynamic) WidgetColorSet.DynamicLight else WidgetColorSet.BrandLight
        ThemeMode.Dark -> if (dynamic) WidgetColorSet.DynamicDark else WidgetColorSet.BrandDark
    }
}

/** The resources of one color set: colors by Material role, and the status mark drawn in them. */
internal class WidgetColors(
    @param:ColorRes val background: Int,
    @param:ColorRes val onSurface: Int,
    @param:ColorRes val onSurfaceVariant: Int,
    @param:ColorRes val primary: Int,
    @param:ColorRes val onPrimary: Int,
    @param:ColorRes val secondaryContainer: Int,
    @param:ColorRes val onSecondaryContainer: Int,
    @param:ColorRes val outlineVariant: Int,
    @param:ColorRes val error: Int,
    /** Filtering when checked, paused when not; the launcher animates between them. */
    @param:DrawableRes val markSelector: Int,
    /** [markSelector] centered at 56 dp, for a toggle that fills the 1×1 widget. */
    @param:DrawableRes val markToggle: Int,
    @param:DrawableRes private val markFiltering: Int,
    @param:DrawableRes private val markPaused: Int,
    @param:DrawableRes private val markStopped: Int,
) {
    @DrawableRes
    fun mark(state: MarkState): Int = when (state) {
        MarkState.Filtering -> markFiltering
        MarkState.Paused -> markPaused
        MarkState.Stopped -> markStopped
    }

    /**
     * The color as a resource, which the launcher resolves in its own
     * configuration: so the widget follows night mode and the wallpaper's
     * colors without being rendered again. Glance keeps this provider to its
     * own themes; the public ones resolve colors when the widget is rendered.
     */
    @SuppressLint("RestrictedApi")
    fun color(@ColorRes res: Int): ColorProvider = ColorProvider(res)
}

internal fun widgetColors(set: WidgetColorSet): WidgetColors = when (set) {
    WidgetColorSet.Dynamic -> dynamicColors
    WidgetColorSet.Brand -> brandColors
    WidgetColorSet.DynamicLight -> dynamicLightColors
    WidgetColorSet.DynamicDark -> dynamicDarkColors
    WidgetColorSet.BrandLight -> brandLightColors
    WidgetColorSet.BrandDark -> brandDarkColors
}

private val dynamicColors = WidgetColors(
    background = R.color.widget_background,
    onSurface = R.color.widget_on_surface,
    onSurfaceVariant = R.color.widget_on_surface_variant,
    primary = R.color.widget_primary,
    onPrimary = R.color.widget_on_primary,
    secondaryContainer = R.color.widget_secondary_container,
    onSecondaryContainer = R.color.widget_on_secondary_container,
    outlineVariant = R.color.widget_outline_variant,
    error = R.color.widget_error,
    markSelector = R.drawable.widget_mark_dynamic,
    markToggle = R.drawable.widget_mark_dynamic_toggle,
    markFiltering = R.drawable.widget_mark_dynamic_filtering,
    markPaused = R.drawable.widget_mark_dynamic_paused,
    markStopped = R.drawable.widget_mark_dynamic_stopped,
)

private val brandColors = WidgetColors(
    background = R.color.widget_brand_background,
    onSurface = R.color.widget_brand_on_surface,
    onSurfaceVariant = R.color.widget_brand_on_surface_variant,
    primary = R.color.widget_brand_primary,
    onPrimary = R.color.widget_brand_on_primary,
    secondaryContainer = R.color.widget_brand_secondary_container,
    onSecondaryContainer = R.color.widget_brand_on_secondary_container,
    outlineVariant = R.color.widget_brand_outline_variant,
    error = R.color.widget_brand_error,
    markSelector = R.drawable.widget_mark_brand,
    markToggle = R.drawable.widget_mark_brand_toggle,
    markFiltering = R.drawable.widget_mark_brand_filtering,
    markPaused = R.drawable.widget_mark_brand_paused,
    markStopped = R.drawable.widget_mark_brand_stopped,
)

private val dynamicLightColors = WidgetColors(
    background = R.color.widget_light_background,
    onSurface = R.color.widget_light_on_surface,
    onSurfaceVariant = R.color.widget_light_on_surface_variant,
    primary = R.color.widget_light_primary,
    onPrimary = R.color.widget_light_on_primary,
    secondaryContainer = R.color.widget_light_secondary_container,
    onSecondaryContainer = R.color.widget_light_on_secondary_container,
    outlineVariant = R.color.widget_light_outline_variant,
    error = R.color.widget_light_error,
    markSelector = R.drawable.widget_mark_dynamic_light,
    markToggle = R.drawable.widget_mark_dynamic_light_toggle,
    markFiltering = R.drawable.widget_mark_dynamic_light_filtering,
    markPaused = R.drawable.widget_mark_dynamic_light_paused,
    markStopped = R.drawable.widget_mark_dynamic_light_stopped,
)

private val dynamicDarkColors = WidgetColors(
    background = R.color.widget_dark_background,
    onSurface = R.color.widget_dark_on_surface,
    onSurfaceVariant = R.color.widget_dark_on_surface_variant,
    primary = R.color.widget_dark_primary,
    onPrimary = R.color.widget_dark_on_primary,
    secondaryContainer = R.color.widget_dark_secondary_container,
    onSecondaryContainer = R.color.widget_dark_on_secondary_container,
    outlineVariant = R.color.widget_dark_outline_variant,
    error = R.color.widget_dark_error,
    markSelector = R.drawable.widget_mark_dynamic_dark,
    markToggle = R.drawable.widget_mark_dynamic_dark_toggle,
    markFiltering = R.drawable.widget_mark_dynamic_dark_filtering,
    markPaused = R.drawable.widget_mark_dynamic_dark_paused,
    markStopped = R.drawable.widget_mark_dynamic_dark_stopped,
)

private val brandLightColors = WidgetColors(
    background = R.color.widget_brand_light_background,
    onSurface = R.color.widget_brand_light_on_surface,
    onSurfaceVariant = R.color.widget_brand_light_on_surface_variant,
    primary = R.color.widget_brand_light_primary,
    onPrimary = R.color.widget_brand_light_on_primary,
    secondaryContainer = R.color.widget_brand_light_secondary_container,
    onSecondaryContainer = R.color.widget_brand_light_on_secondary_container,
    outlineVariant = R.color.widget_brand_light_outline_variant,
    error = R.color.widget_brand_light_error,
    markSelector = R.drawable.widget_mark_brand_light,
    markToggle = R.drawable.widget_mark_brand_light_toggle,
    markFiltering = R.drawable.widget_mark_brand_light_filtering,
    markPaused = R.drawable.widget_mark_brand_light_paused,
    markStopped = R.drawable.widget_mark_brand_light_stopped,
)

private val brandDarkColors = WidgetColors(
    background = R.color.widget_brand_dark_background,
    onSurface = R.color.widget_brand_dark_on_surface,
    onSurfaceVariant = R.color.widget_brand_dark_on_surface_variant,
    primary = R.color.widget_brand_dark_primary,
    onPrimary = R.color.widget_brand_dark_on_primary,
    secondaryContainer = R.color.widget_brand_dark_secondary_container,
    onSecondaryContainer = R.color.widget_brand_dark_on_secondary_container,
    outlineVariant = R.color.widget_brand_dark_outline_variant,
    error = R.color.widget_brand_dark_error,
    markSelector = R.drawable.widget_mark_brand_dark,
    markToggle = R.drawable.widget_mark_brand_dark_toggle,
    markFiltering = R.drawable.widget_mark_brand_dark_filtering,
    markPaused = R.drawable.widget_mark_brand_dark_paused,
    markStopped = R.drawable.widget_mark_brand_dark_stopped,
)
