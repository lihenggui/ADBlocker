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
import androidx.datastore.preferences.core.Preferences
import androidx.glance.GlanceId
import androidx.glance.appwidget.GlanceAppWidget
import androidx.glance.appwidget.GlanceAppWidgetManager
import androidx.glance.appwidget.GlanceAppWidgetReceiver
import androidx.glance.appwidget.SizeMode
import androidx.glance.appwidget.provideContent
import androidx.glance.currentState
import androidx.glance.state.PreferencesGlanceStateDefinition
import dagger.hilt.android.EntryPointAccessors
import kotlinx.coroutines.Job
import li.mercury.adblocker.core.model.FilterMethod
import java.time.Instant
import java.time.ZoneId

/** Responsive home screen widget adapting across compact, medium, wide, and tall sizes. */
class ADBlockerWidget : GlanceAppWidget() {
    override val stateDefinition = PreferencesGlanceStateDefinition

    override val sizeMode: SizeMode = SizeMode.Responsive(
        setOf(COMPACT_WIDGET_SIZE, MEDIUM_WIDGET_SIZE, WIDE_WIDGET_SIZE, TALL_WIDGET_SIZE),
    )

    override suspend fun provideGlance(context: Context, id: GlanceId) {
        val appWidgetId = GlanceAppWidgetManager(context).getAppWidgetId(id)
        provideContent {
            val prefs = currentState<Preferences>()
            val now = Instant.now()
            val snapshot = prefs.toWidgetSnapshot().effectiveAt(now, ZoneId.systemDefault())
            WidgetContent(appWidgetId = appWidgetId, snapshot = snapshot, now = now)
        }
    }
}

class ADBlockerWidgetReceiver : GlanceAppWidgetReceiver() {
    override val glanceAppWidget: GlanceAppWidget = ADBlockerWidget()

    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.action
        if (action in CONFIG_RERENDER_ACTIONS) {
            holdBroadcast(context, widgetUpdater(context).scheduleRerender())
            return
        }
        if (action in WIDGET_ACTIONS) {
            val appWidgetId = intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
            val job = dispatchWidgetAction(context, action, appWidgetId)
            if (job != null) holdBroadcast(context, job)
            return
        }
        super.onReceive(context, intent)
    }

    override fun onEnabled(context: Context) {
        super.onEnabled(context)
        widgetUpdater(context).schedulePassiveRefresh()
    }

    override fun onDisabled(context: Context) {
        super.onDisabled(context)
        widgetUpdater(context).cancelScheduledExpiry()
    }

    override fun onUpdate(context: Context, appWidgetManager: AppWidgetManager, appWidgetIds: IntArray) {
        super.onUpdate(context, appWidgetManager, appWidgetIds)
        widgetUpdater(context).schedulePassiveRefresh()
    }

    private fun dispatchWidgetAction(context: Context, action: String?, appWidgetId: Int): Job? {
        val updater = widgetUpdater(context)
        return when (action) {
            ACTION_PAUSE_ROOT -> updater.schedulePrimaryAction(appWidgetId, FilterMethod.Root, WidgetPrimaryAction.Pause)
            ACTION_PAUSE_VPN -> updater.schedulePrimaryAction(appWidgetId, FilterMethod.Vpn, WidgetPrimaryAction.Pause)
            ACTION_RESUME_ROOT -> updater.schedulePrimaryAction(appWidgetId, FilterMethod.Root, WidgetPrimaryAction.Resume)
            ACTION_RESUME_VPN -> updater.schedulePrimaryAction(appWidgetId, FilterMethod.Vpn, WidgetPrimaryAction.Resume)
            ACTION_START_VPN -> updater.schedulePrimaryAction(appWidgetId, FilterMethod.Vpn, WidgetPrimaryAction.StartVpn)
            ACTION_UPDATE_ROOT -> updater.scheduleUpdateLists(appWidgetId, FilterMethod.Root)
            ACTION_UPDATE_VPN -> updater.scheduleUpdateLists(appWidgetId, FilterMethod.Vpn)
            else -> null
        }
    }

    // Safe to call goAsync() here because custom widget actions return before super.onReceive().
    private fun holdBroadcast(context: Context, work: Job) {
        val pendingResult = goAsync() ?: return
        widgetUpdater(context).holdPendingResult(work, pendingResult)
    }

    private fun widgetUpdater(context: Context): WidgetUpdater = EntryPointAccessors.fromApplication(context.applicationContext, WidgetEntryPoint::class.java)
        .widgetUpdater()

    private companion object {
        val CONFIG_RERENDER_ACTIONS = setOf(
            Intent.ACTION_LOCALE_CHANGED,
            Intent.ACTION_TIMEZONE_CHANGED,
            Intent.ACTION_DATE_CHANGED,
            Intent.ACTION_TIME_CHANGED,
        )
        val WIDGET_ACTIONS = setOf(
            ACTION_PAUSE_ROOT,
            ACTION_PAUSE_VPN,
            ACTION_RESUME_ROOT,
            ACTION_RESUME_VPN,
            ACTION_START_VPN,
            ACTION_UPDATE_ROOT,
            ACTION_UPDATE_VPN,
        )
    }
}
