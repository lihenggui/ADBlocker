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
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import li.mercury.adblocker.MainActivity
import li.mercury.adblocker.R
import li.mercury.adblocker.core.model.FilteringScope
import li.mercury.adblocker.core.ui.formatClockTime
import li.mercury.adblocker.core.ui.formatCount
import java.time.Instant
import java.util.Locale

/** The widget's layouts, from the smallest size each needs. */
internal enum class WidgetLayout(val minSize: DpSize) {
    /** The mark alone, which is the toggle. */
    Mark(DpSize(48.dp, 48.dp)),

    /** The status and the small toggle. */
    CompactRow(DpSize(120.dp, 48.dp)),

    /** The mark, the status and today's count, Activity and the toggle: as placed. */
    Row(DpSize(250.dp, 48.dp)),

    /** The mark and the toggle above today's count, which need 160 dp in height to fit at the usual font size. */
    Square(DpSize(120.dp, 160.dp)),

    /** [Row] above today's count and the last seven days. */
    Panel(DpSize(250.dp, 160.dp)),
    ;

    companion object {
        /**
         * The sizes the widget is laid out for: each layout's least, and
         * [Row] again with the height its larger controls need.
         */
        val sizes: Set<DpSize> = entries.map { it.minSize }.toSet() + DpSize(Row.minSize.width, ROOMY_ROW_HEIGHT)

        fun forSize(size: DpSize): WidgetLayout {
            val tall = size.height >= Square.minSize.height
            val wide = size.width >= Row.minSize.width
            return when {
                tall && wide -> Panel
                tall && size.width >= Square.minSize.width -> Square
                wide -> Row
                size.width >= CompactRow.minSize.width -> CompactRow
                else -> Mark
            }
        }
    }
}

/** A row lower than this, as a phone's home screen in landscape gives, has the small toggle and mark. */
internal val ROOMY_ROW_HEIGHT = 72.dp

/** The size of today's count where it is large: smaller for a count too long to fit at [sizeSp]. */
internal fun bigCountSp(text: String, sizeSp: Float): Float = if (text.length <= BIG_COUNT_CHARS) sizeSp else sizeSp * BIG_COUNT_CHARS / text.length

private const val BIG_COUNT_CHARS = 5

/** A line of text under the status, and how to show it. */
internal data class WidgetLine(val text: String, val isError: Boolean = false, val inProgress: Boolean = false)

/** What sits at the end of the status: the toggle, or what to do instead. */
internal sealed interface WidgetTrailing {
    data object Toggle : WidgetTrailing

    data object Progress : WidgetTrailing

    data class Button(val label: String, val destination: String, val filled: Boolean) : WidgetTrailing

    data object Nothing : WidgetTrailing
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

/**
 * The line under the status in [layout]: what a tap on the toggle is doing
 * or failed to do, then what the lists are doing, then the state's own
 * detail. Where today's count is shown in large, the line names what is
 * filtered instead; where a button opens the app, it does not say so too.
 */
internal fun statusLine(context: Context, snapshot: WidgetSnapshot, now: Instant, layout: WidgetLayout): WidgetLine? {
    snapshot.note?.let { return noteLine(context, it) }
    val active = snapshot.status == WidgetStatus.Filtering || snapshot.status == WidgetStatus.Paused
    if (active && snapshot.listsUpdating) return WidgetLine(context.getString(R.string.widget_updating), inProgress = true)
    val countShown = (layout == WidgetLayout.Square || layout == WidgetLayout.Panel) && showsCount(snapshot)
    val opensApp = if (layout == WidgetLayout.Row || layout == WidgetLayout.Panel) null else context.getString(R.string.widget_open_app)
    val text = when (snapshot.status) {
        WidgetStatus.Filtering -> if (countShown) scopeText(context, snapshot) else blockedToday(context, snapshot)

        WidgetStatus.Paused -> snapshot.activeResumeAt(now)?.let {
            context.getString(R.string.widget_paused_until, formatClockTime(context, it))
        } ?: if (countShown) null else blockedToday(context, snapshot)

        WidgetStatus.NoApps -> context.getString(R.string.widget_choose_apps)

        WidgetStatus.Starting -> null

        WidgetStatus.Stopped -> if (snapshot.primaryAction == WidgetPrimaryAction.StartVpn) context.getString(R.string.widget_vpn_off) else opensApp

        WidgetStatus.Failed -> opensApp

        WidgetStatus.Onboarding -> context.getString(R.string.widget_finish_setup)

        WidgetStatus.Unavailable -> context.getString(R.string.widget_unavailable)
    }
    return text?.let { WidgetLine(it) }
}

/**
 * The 2×2 widget's line under today's count: news of a tap or of the lists
 * if there is any, or else the count's label. Without the count, the status line.
 */
internal fun squareLine(context: Context, snapshot: WidgetSnapshot, now: Instant): WidgetLine? {
    val line = statusLine(context, snapshot, now, WidgetLayout.Square)
    if (!showsCount(snapshot)) return line
    val news = snapshot.note != null || line?.isError == true || line?.inProgress == true
    return if (news) line else WidgetLine(context.getString(R.string.widget_blocked_today_label))
}

/** What the 1×1 widget's toggle is to TalkBack, with no text beside it: a tap's progress or failure, or the status. */
internal fun markToggleDescription(context: Context, snapshot: WidgetSnapshot): String = snapshot.note?.let { noteLine(context, it).text } ?: statusTitle(context, snapshot.status)

private fun noteLine(context: Context, note: WidgetActionNote): WidgetLine = when {
    note.failed -> WidgetLine(
        context.getString(if (note.action == WidgetPrimaryAction.Pause) R.string.widget_pause_failed else R.string.widget_resume_failed),
        isError = true,
    )

    else -> WidgetLine(
        context.getString(
            when (note.action) {
                WidgetPrimaryAction.Pause -> R.string.widget_pausing
                WidgetPrimaryAction.Resume -> R.string.widget_resuming
                else -> R.string.widget_status_starting
            },
        ),
    )
}

private fun blockedToday(context: Context, snapshot: WidgetSnapshot): String? = snapshot.blockedToday?.let {
    context.getString(R.string.widget_blocked_today_inline, formatCount(it, locale(context)))
}

private fun scopeText(context: Context, snapshot: WidgetSnapshot): String? = when (snapshot.filteringScope) {
    FilteringScope.All -> context.getString(R.string.widget_scope_all)

    FilteringScope.User -> context.getString(R.string.widget_scope_user)

    FilteringScope.Chosen -> snapshot.filteredApps?.takeIf { it > 0 }?.let { count ->
        context.resources.getQuantityString(R.plurals.widget_filtered_apps, count, count)
    }
}

internal fun trailing(context: Context, snapshot: WidgetSnapshot): WidgetTrailing = when {
    isToggleAction(snapshot.primaryAction) -> WidgetTrailing.Toggle

    snapshot.status == WidgetStatus.Starting -> WidgetTrailing.Progress

    snapshot.status == WidgetStatus.NoApps -> WidgetTrailing.Button(
        label = context.getString(R.string.widget_action_choose),
        destination = MainActivity.DESTINATION_APPS,
        filled = false,
    )

    snapshot.status == WidgetStatus.Onboarding -> WidgetTrailing.Button(
        label = context.getString(R.string.widget_action_start),
        destination = MainActivity.DESTINATION_OVERVIEW,
        filled = true,
    )

    snapshot.primaryAction == WidgetPrimaryAction.OpenApp -> WidgetTrailing.Button(
        label = context.getString(R.string.widget_action_open),
        destination = MainActivity.DESTINATION_OVERVIEW,
        filled = false,
    )

    else -> WidgetTrailing.Nothing
}

/** Where a tap on the widget outside its buttons goes. */
internal fun cardDestination(snapshot: WidgetSnapshot): String = if (snapshot.status == WidgetStatus.NoApps) {
    MainActivity.DESTINATION_APPS
} else {
    MainActivity.DESTINATION_OVERVIEW
}

/** Whether today's count, and with room the last seven days, is shown large. */
internal fun showsCount(snapshot: WidgetSnapshot): Boolean = snapshot.blockedToday != null &&
    (snapshot.status == WidgetStatus.Filtering || snapshot.status == WidgetStatus.Paused)

internal fun locale(context: Context): Locale = context.resources.configuration.locales[0]

/**
 * Caps text size so that large font scales (up to 200%) keep the text in the
 * 48 dp rows the launcher may give the widget, rather than clipping it.
 */
internal fun cappedWidgetSp(baseSp: Float, maxDp: Float, fontScale: Float): TextUnit {
    val scale = fontScale.coerceAtLeast(1f)
    return minOf(baseSp, maxDp / scale).sp
}
