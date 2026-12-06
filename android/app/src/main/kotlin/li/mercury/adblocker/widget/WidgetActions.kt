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

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Build
import android.widget.RemoteViews
import androidx.core.net.toUri
import androidx.glance.action.Action
import androidx.glance.appwidget.action.actionSendBroadcast
import androidx.glance.appwidget.action.actionStartActivity
import kotlinx.coroutines.Job
import li.mercury.adblocker.MainActivity
import li.mercury.adblocker.core.model.FilterMethod

internal const val ACTION_PAUSE_ROOT = "li.mercury.adblocker.widget.PAUSE_ROOT"
internal const val ACTION_PAUSE_VPN = "li.mercury.adblocker.widget.PAUSE_VPN"
internal const val ACTION_RESUME_ROOT = "li.mercury.adblocker.widget.RESUME_ROOT"
internal const val ACTION_RESUME_VPN = "li.mercury.adblocker.widget.RESUME_VPN"
internal const val ACTION_START_VPN = "li.mercury.adblocker.widget.START_VPN"
internal const val ACTION_TOGGLE_ROOT = "li.mercury.adblocker.widget.TOGGLE_ROOT"
internal const val ACTION_TOGGLE_VPN = "li.mercury.adblocker.widget.TOGGLE_VPN"

/**
 * Non-exported receiver handling interactive widget button PendingIntents only.
 * Keeping it separate from the exported [ADBlockerWidgetReceiver] prevents
 * third-party apps from triggering widget mutations directly.
 */
class WidgetActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val appWidgetId = widgetIdOf(intent)
        val updater = widgetUpdater(context)
        val work = dispatch(updater, intent, appWidgetId) ?: return
        val pendingResult = goAsync() ?: return
        updater.holdPendingResult(work, pendingResult)
    }

    private fun dispatch(updater: WidgetUpdater, intent: Intent, appWidgetId: Int): Job? = when (intent.action) {
        ACTION_TOGGLE_ROOT -> updater.scheduleToggle(appWidgetId, FilterMethod.Root, toggled(intent))
        ACTION_TOGGLE_VPN -> updater.scheduleToggle(appWidgetId, FilterMethod.Vpn, toggled(intent))
        ACTION_PAUSE_ROOT -> updater.schedulePrimaryAction(appWidgetId, FilterMethod.Root, WidgetPrimaryAction.Pause)
        ACTION_PAUSE_VPN -> updater.schedulePrimaryAction(appWidgetId, FilterMethod.Vpn, WidgetPrimaryAction.Pause)
        ACTION_RESUME_ROOT -> updater.schedulePrimaryAction(appWidgetId, FilterMethod.Root, WidgetPrimaryAction.Resume)
        ACTION_RESUME_VPN -> updater.schedulePrimaryAction(appWidgetId, FilterMethod.Vpn, WidgetPrimaryAction.Resume)
        ACTION_START_VPN -> updater.schedulePrimaryAction(appWidgetId, FilterMethod.Vpn, WidgetPrimaryAction.StartVpn)
        else -> null
    }
}

/** The state the launcher turned the toggle to, which it says from Android 12, where the widget has a toggle. */
private fun toggled(intent: Intent): Boolean? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && intent.hasExtra(RemoteViews.EXTRA_CHECKED)) {
    intent.getBooleanExtra(RemoteViews.EXTRA_CHECKED, false)
} else {
    null
}

/**
 * The widget an intent is for, from its data: the toggle's intent is
 * mutable, so that the launcher can add [RemoteViews.EXTRA_CHECKED], and a
 * fill-in can change its extras but not data that is already set.
 */
private fun widgetIdOf(intent: Intent): Int = intent.data?.host?.toIntOrNull() ?: AppWidgetManager.INVALID_APPWIDGET_ID

/**
 * Builds a broadcast [Action] with a distinct Intent action and URI per
 * (widgetId, action), guaranteeing Android creates an independent PendingIntent
 * for each control and preventing FLAG_UPDATE_CURRENT collisions across renders.
 */
internal fun widgetBroadcastAction(context: Context, appWidgetId: Int, actionName: String): Action = actionSendBroadcast(widgetActionIntent(context, appWidgetId, actionName))

internal fun widgetActionIntent(context: Context, appWidgetId: Int, actionName: String): Intent = Intent(context, WidgetActionReceiver::class.java).apply {
    action = actionName
    data = "adblocker-widget://$appWidgetId/$actionName".toUri()
}

/** What the launcher sends when the toggle is turned, with the state it turned it to. */
internal fun togglePendingIntent(context: Context, appWidgetId: Int, method: FilterMethod): PendingIntent = PendingIntent.getBroadcast(
    context,
    0,
    widgetActionIntent(context, appWidgetId, if (method == FilterMethod.Root) ACTION_TOGGLE_ROOT else ACTION_TOGGLE_VPN),
    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
)

internal fun openAppAction(context: Context, destination: String = MainActivity.DESTINATION_OVERVIEW): Action = actionStartActivity(openAppIntent(context, destination))

internal fun openAppIntent(context: Context, destination: String = MainActivity.DESTINATION_OVERVIEW): Intent = Intent(context, MainActivity::class.java).apply {
    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
    putExtra(MainActivity.EXTRA_DESTINATION, destination)
}
