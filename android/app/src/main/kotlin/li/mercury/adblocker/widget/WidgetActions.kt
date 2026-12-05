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

import android.appwidget.AppWidgetManager
import android.content.Context
import android.content.Intent
import androidx.core.net.toUri
import androidx.glance.action.Action
import androidx.glance.appwidget.action.actionSendBroadcast
import androidx.glance.appwidget.action.actionStartActivity
import li.mercury.adblocker.MainActivity

internal const val ACTION_PAUSE_ROOT = "li.mercury.adblocker.widget.PAUSE_ROOT"
internal const val ACTION_PAUSE_VPN = "li.mercury.adblocker.widget.PAUSE_VPN"
internal const val ACTION_RESUME_ROOT = "li.mercury.adblocker.widget.RESUME_ROOT"
internal const val ACTION_RESUME_VPN = "li.mercury.adblocker.widget.RESUME_VPN"
internal const val ACTION_START_VPN = "li.mercury.adblocker.widget.START_VPN"
internal const val ACTION_UPDATE_ROOT = "li.mercury.adblocker.widget.UPDATE_ROOT"
internal const val ACTION_UPDATE_VPN = "li.mercury.adblocker.widget.UPDATE_VPN"

/**
 * Builds a broadcast [Action] with a distinct Intent action and URI per
 * (widgetId, action), guaranteeing Android creates an independent PendingIntent
 * for each control and preventing FLAG_UPDATE_CURRENT collisions across renders.
 */
internal fun widgetBroadcastAction(context: Context, appWidgetId: Int, actionName: String): Action = actionSendBroadcast(widgetActionIntent(context, appWidgetId, actionName))

internal fun widgetActionIntent(context: Context, appWidgetId: Int, actionName: String): Intent = Intent(context, ADBlockerWidgetReceiver::class.java).apply {
    action = actionName
    data = "adblocker-widget://$appWidgetId/$actionName".toUri()
    putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, appWidgetId)
}

internal fun openAppAction(context: Context, destination: String = MainActivity.DESTINATION_OVERVIEW): Action = actionStartActivity(openAppIntent(context, destination))

internal fun openAppIntent(context: Context, destination: String = MainActivity.DESTINATION_OVERVIEW): Intent = Intent(context, MainActivity::class.java).apply {
    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
    putExtra(MainActivity.EXTRA_DESTINATION, destination)
}
