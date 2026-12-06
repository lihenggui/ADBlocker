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
import androidx.compose.runtime.Composable
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.glance.GlanceModifier
import androidx.glance.LocalContext
import androidx.glance.appwidget.cornerRadius
import androidx.glance.background
import androidx.glance.layout.Alignment
import androidx.glance.layout.Box
import androidx.glance.layout.Column
import androidx.glance.layout.Row
import androidx.glance.layout.Spacer
import androidx.glance.layout.height
import androidx.glance.layout.padding
import androidx.glance.layout.width
import androidx.glance.semantics.contentDescription
import androidx.glance.semantics.semantics
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextStyle
import java.time.LocalDate
import java.util.Locale
import java.time.format.TextStyle as DayNameStyle
import li.mercury.adblocker.feature.overview.impl.R as OverviewR

private val BAR_WIDTH = 12.dp
private val BAR_GAP = 6.dp
private val BAR_MIN = 4.dp
private val BAR_MAX = 36.dp

/** The last seven days' counts as bars, today's in the primary color, each over its day's initial. */
@Composable
internal fun WeekBars(week: List<Long>, snapshot: WidgetSnapshot, colors: WidgetColors) {
    val today = snapshot.snapshotDate?.let { runCatching { LocalDate.parse(it) }.getOrNull() } ?: return
    val context = LocalContext.current
    val locale = locale(context)
    val most = week.maxOrNull()?.coerceAtLeast(1L) ?: return
    val description = weekDescription(context, week, today)
    // Glance renders at most ten children of a row: the gaps are padding, not spacers.
    Row(GlanceModifier.semantics { contentDescription = description }, verticalAlignment = Alignment.Bottom) {
        week.forEachIndexed { index, count ->
            val isToday = index == week.lastIndex
            Column(
                modifier = GlanceModifier.padding(start = if (index > 0) BAR_GAP else 0.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Box(
                    modifier = GlanceModifier
                        .width(BAR_WIDTH)
                        .height(barHeight(count, most))
                        .cornerRadius(BAR_WIDTH / 2)
                        .background(colors.color(if (isToday) colors.primary else colors.outlineVariant)),
                ) {}
                Spacer(GlanceModifier.height(4.dp))
                Text(
                    text = dayInitial(today.minusDays((week.lastIndex - index).toLong()), locale),
                    maxLines = 1,
                    style = TextStyle(
                        color = colors.color(colors.onSurfaceVariant),
                        fontSize = 11.sp,
                        fontWeight = if (isToday) FontWeight.Bold else FontWeight.Normal,
                    ),
                )
            }
        }
    }
}

internal fun barHeight(count: Long, most: Long): Dp = BAR_MIN + (BAR_MAX - BAR_MIN) * (count.coerceIn(0L, most).toFloat() / most)

/** The week as Overview's chart says it to TalkBack: each day's name and count, today last. */
internal fun weekDescription(context: Context, week: List<Long>, today: LocalDate): String {
    val locale = locale(context)
    val days = week.mapIndexed { index, count ->
        "${today.minusDays((week.lastIndex - index).toLong()).dayOfWeek.getDisplayName(DayNameStyle.FULL, locale)} $count"
    }
    return context.getString(OverviewR.string.feature_overview_week_description, days.joinToString())
}

internal fun dayInitial(day: LocalDate, locale: Locale): String = day.dayOfWeek.getDisplayName(DayNameStyle.NARROW, locale)
