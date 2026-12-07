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
import android.widget.RemoteViews
import androidx.annotation.RequiresApi
import li.mercury.adblocker.R

/*
 * The widget's controls that the launcher animates, as RemoteViews of their
 * own, which the widget embeds from Android 12: a CheckBox whose drawables
 * are animated selectors. The launcher keeps the views between renders of the
 * same layout, so setting another checked state animates the change.
 */

/** The status mark, filtering when [filtering] and paused when not. */
@RequiresApi(Build.VERSION_CODES.S)
internal fun markViews(context: Context, colors: WidgetColors, filtering: Boolean): RemoteViews = RemoteViews(context.packageName, R.layout.widget_mark).apply {
    // The same resource again leaves the drawable, and an animation it is playing, alone.
    setInt(R.id.widget_mark, "setBackgroundResource", colors.markSelector)
    setCompoundButtonChecked(R.id.widget_mark, filtering)
}

/** The toggle at 56 dp, or at 40 dp when [small]. */
@RequiresApi(Build.VERSION_CODES.S)
internal fun toggleViews(
    context: Context,
    appWidgetId: Int,
    snapshot: WidgetSnapshot,
    colors: WidgetColors,
    small: Boolean,
): RemoteViews = RemoteViews(context.packageName, if (small) R.layout.widget_toggle_small else R.layout.widget_toggle).apply {
    setColorStateList(R.id.widget_toggle, "setBackgroundTintList", colors.primary)
    setColorStateList(R.id.widget_toggle, "setForegroundTintList", colors.onPrimary)
    bindToggle(context, appWidgetId, snapshot, context.getString(R.string.widget_label))
}

/** The 1×1 widget's toggle: the status mark, centered and filling it. */
@RequiresApi(Build.VERSION_CODES.S)
internal fun markToggleViews(context: Context, appWidgetId: Int, snapshot: WidgetSnapshot, colors: WidgetColors): RemoteViews = RemoteViews(context.packageName, R.layout.widget_mark_toggle).apply {
    setInt(R.id.widget_toggle, "setBackgroundResource", colors.markToggle)
    bindToggle(context, appWidgetId, snapshot, markToggleDescription(context, snapshot))
}

@RequiresApi(Build.VERSION_CODES.S)
private fun RemoteViews.bindToggle(context: Context, appWidgetId: Int, snapshot: WidgetSnapshot, description: String) {
    setCompoundButtonChecked(R.id.widget_toggle, snapshot.toggleChecked)
    // While a tap is being carried out, another would only be refused.
    setBoolean(R.id.widget_toggle, "setEnabled", snapshot.note?.failed != false)
    setContentDescription(R.id.widget_toggle, description)
    setOnCheckedChangeResponse(
        R.id.widget_toggle,
        RemoteViews.RemoteResponse.fromPendingIntent(togglePendingIntent(context, appWidgetId, snapshot.method)),
    )
}
