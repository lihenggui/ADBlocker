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
import androidx.compose.runtime.Composable
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.glance.ButtonDefaults
import androidx.glance.GlanceModifier
import androidx.glance.Image
import androidx.glance.ImageProvider
import androidx.glance.LocalContext
import androidx.glance.action.Action
import androidx.glance.action.clickable
import androidx.glance.appwidget.AndroidRemoteViews
import androidx.glance.appwidget.CircularProgressIndicator
import androidx.glance.appwidget.components.CircleIconButton
import androidx.glance.appwidget.components.FilledButton
import androidx.glance.appwidget.components.SquareIconButton
import androidx.glance.layout.Alignment
import androidx.glance.layout.Box
import androidx.glance.layout.fillMaxSize
import androidx.glance.layout.height
import androidx.glance.layout.size
import li.mercury.adblocker.MainActivity
import li.mercury.adblocker.R
import li.mercury.adblocker.core.designsystem.component.MarkState
import li.mercury.adblocker.core.model.FilterMethod

private val SUPPORTS_TOGGLES = Build.VERSION.SDK_INT >= Build.VERSION_CODES.S

/** The status mark. From Android 12 the launcher animates it between filtering and paused. */
@Composable
internal fun WidgetMark(snapshot: WidgetSnapshot, colors: WidgetColors, size: Dp = 48.dp) {
    val state = snapshot.markState
    if (SUPPORTS_TOGGLES && state != MarkState.Stopped) {
        AndroidRemoteViews(markViews(LocalContext.current, colors, state == MarkState.Filtering), GlanceModifier.size(size))
    } else {
        Image(ImageProvider(colors.mark(state)), contentDescription = null, modifier = GlanceModifier.size(size))
    }
}

/**
 * The toggle: on while filtering. From Android 12 the launcher turns it as
 * soon as it is tapped; before, it is a button that carries out the action.
 */
@Composable
internal fun WidgetToggle(appWidgetId: Int, snapshot: WidgetSnapshot, colors: WidgetColors, small: Boolean = false) {
    val context = LocalContext.current
    if (SUPPORTS_TOGGLES) {
        val views = toggleViews(context, appWidgetId, snapshot, colors, small)
        AndroidRemoteViews(views, GlanceModifier.size(if (small) 48.dp else 56.dp))
        return
    }
    val checked = snapshot.toggleChecked
    val icon = ImageProvider(if (checked) R.drawable.widget_toggle_icon_pause else R.drawable.widget_toggle_icon_play)
    val label = context.getString(if (checked) R.string.widget_action_pause else R.string.widget_action_resume)
    val modifier = GlanceModifier.size(if (small) 48.dp else 56.dp)
    val enabled = snapshot.note?.failed != false
    val action = legacyToggleAction(context, appWidgetId, snapshot)
    if (checked) {
        SquareIconButton(icon, label, action, modifier, enabled, colors.color(colors.primary), colors.color(colors.onPrimary))
    } else {
        CircleIconButton(icon, label, action, modifier, enabled, colors.color(colors.primary), colors.color(colors.onPrimary))
    }
}

/** The 1×1 widget: the mark, which is the toggle when there is one. */
@Composable
internal fun WidgetMarkToggle(appWidgetId: Int, snapshot: WidgetSnapshot, colors: WidgetColors) {
    val context = LocalContext.current
    val toggles = isToggleAction(snapshot.primaryAction)
    if (SUPPORTS_TOGGLES && toggles) {
        AndroidRemoteViews(markToggleViews(context, appWidgetId, snapshot, colors), GlanceModifier.fillMaxSize())
        return
    }
    val state = when {
        !toggles -> snapshot.markState
        snapshot.toggleChecked -> MarkState.Filtering
        else -> MarkState.Paused
    }
    val modifier = if (toggles) GlanceModifier.clickable(legacyToggleAction(context, appWidgetId, snapshot)) else GlanceModifier
    Box(GlanceModifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        Image(
            provider = ImageProvider(colors.mark(state)),
            contentDescription = markToggleDescription(context, snapshot),
            modifier = modifier.size(56.dp),
        )
    }
}

/** What sits at the end of the status when there is no toggle. */
@Composable
internal fun WidgetTrailingAction(trailing: WidgetTrailing, colors: WidgetColors, small: Boolean = false) {
    when (trailing) {
        is WidgetTrailing.Button -> FilledButton(
            text = trailing.label,
            onClick = openAppAction(LocalContext.current, trailing.destination),
            modifier = GlanceModifier.height(40.dp),
            colors = if (trailing.filled) {
                ButtonDefaults.buttonColors(colors.color(colors.primary), colors.color(colors.onPrimary))
            } else {
                ButtonDefaults.buttonColors(colors.color(colors.secondaryContainer), colors.color(colors.onSecondaryContainer))
            },
            maxLines = 1,
        )

        WidgetTrailing.Progress -> Box(GlanceModifier.size(if (small) 48.dp else 56.dp), contentAlignment = Alignment.Center) {
            CircularProgressIndicator(GlanceModifier.size(40.dp), color = colors.color(colors.primary))
        }

        WidgetTrailing.Toggle, WidgetTrailing.Nothing -> Unit
    }
}

/** Opens Activity: a standard icon button. */
@Composable
internal fun WidgetActivityButton(colors: WidgetColors) {
    val context = LocalContext.current
    CircleIconButton(
        imageProvider = ImageProvider(R.drawable.ic_widget_activity),
        contentDescription = context.getString(R.string.nav_activity),
        onClick = openAppAction(context, MainActivity.DESTINATION_ACTIVITY),
        modifier = GlanceModifier.size(48.dp),
        backgroundColor = null,
        contentColor = colors.color(colors.onSurfaceVariant),
    )
}

private fun legacyToggleAction(context: Context, appWidgetId: Int, snapshot: WidgetSnapshot): Action {
    val root = snapshot.method == FilterMethod.Root
    val name = when (snapshot.primaryAction) {
        WidgetPrimaryAction.Pause -> if (root) ACTION_PAUSE_ROOT else ACTION_PAUSE_VPN
        WidgetPrimaryAction.Resume -> if (root) ACTION_RESUME_ROOT else ACTION_RESUME_VPN
        else -> ACTION_START_VPN
    }
    return widgetBroadcastAction(context, appWidgetId, name)
}
