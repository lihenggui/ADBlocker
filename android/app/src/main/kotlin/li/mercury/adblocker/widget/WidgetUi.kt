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

import androidx.compose.runtime.Composable
import androidx.compose.ui.unit.dp
import androidx.glance.GlanceModifier
import androidx.glance.LocalContext
import androidx.glance.LocalSize
import androidx.glance.Visibility
import androidx.glance.action.clickable
import androidx.glance.appwidget.CircularProgressIndicator
import androidx.glance.appwidget.appWidgetBackground
import androidx.glance.appwidget.cornerRadius
import androidx.glance.background
import androidx.glance.layout.Alignment
import androidx.glance.layout.Box
import androidx.glance.layout.Column
import androidx.glance.layout.Row
import androidx.glance.layout.Spacer
import androidx.glance.layout.fillMaxSize
import androidx.glance.layout.fillMaxWidth
import androidx.glance.layout.padding
import androidx.glance.layout.size
import androidx.glance.layout.width
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextStyle
import androidx.glance.visibility
import li.mercury.adblocker.R
import li.mercury.adblocker.core.ui.formatCount
import java.time.Instant

/*
 * The launcher animates the toggle and the mark only while it keeps their
 * views, which it does while each render has the same layout. So filtering,
 * paused, and a tap being carried out or failed render the same tree, and
 * differ only in text, colors and checked states: what one of them lacks is
 * there but gone.
 */

@Composable
internal fun WidgetContent(appWidgetId: Int, snapshot: WidgetSnapshot, now: Instant = Instant.now()) {
    val context = LocalContext.current
    val layout = WidgetLayout.forSize(LocalSize.current)
    val colors = widgetColors(widgetColorSet(snapshot.themeMode, snapshot.useDynamicColor))
    val root = GlanceModifier.fillMaxSize().appWidgetBackground()
    val open = openAppAction(context, cardDestination(snapshot))
    if (layout == WidgetLayout.Mark) {
        // The mark alone fills the 1×1 widget, on no card. When it is the toggle, it is all the widget does.
        val toggles = isToggleAction(snapshot.primaryAction)
        Box(if (toggles) root else root.clickable(open)) { WidgetMarkToggle(appWidgetId, snapshot, colors) }
        return
    }
    Box(root.clickable(open).cornerRadius(R.dimen.widget_corner_radius).background(colors.color(colors.background))) {
        when (layout) {
            WidgetLayout.CompactRow -> CompactRowLayout(appWidgetId, snapshot, colors, now)
            WidgetLayout.Row -> RowLayout(appWidgetId, snapshot, colors, now)
            WidgetLayout.Square -> SquareLayout(appWidgetId, snapshot, colors, now)
            WidgetLayout.Panel, WidgetLayout.Mark -> PanelLayout(appWidgetId, snapshot, colors, now)
        }
    }
}

@Composable
private fun CompactRowLayout(appWidgetId: Int, snapshot: WidgetSnapshot, colors: WidgetColors, now: Instant) {
    val context = LocalContext.current
    val trailing = trailing(context, snapshot)
    val endPadding = if (trailing == WidgetTrailing.Toggle || trailing == WidgetTrailing.Progress) 8.dp else 16.dp
    Row(
        modifier = GlanceModifier.fillMaxSize().padding(start = 16.dp, end = endPadding),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        StatusText(statusTitle(context, snapshot.status), statusLine(context, snapshot, now, WidgetLayout.CompactRow), colors, GlanceModifier.defaultWeight())
        // A button with a label does not fit; the card goes where it would.
        when (trailing) {
            WidgetTrailing.Toggle -> WidgetToggle(appWidgetId, snapshot, colors, small = true)
            WidgetTrailing.Progress -> WidgetTrailingAction(trailing, colors, small = true)
            is WidgetTrailing.Button, WidgetTrailing.Nothing -> Unit
        }
    }
}

@Composable
private fun RowLayout(appWidgetId: Int, snapshot: WidgetSnapshot, colors: WidgetColors, now: Instant) {
    val context = LocalContext.current
    val short = LocalSize.current.height < ROOMY_ROW_HEIGHT
    Row(
        modifier = GlanceModifier.fillMaxSize().padding(start = 16.dp, end = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        WidgetMark(snapshot, colors, size = if (short) 40.dp else 48.dp)
        Spacer(GlanceModifier.width(12.dp))
        StatusText(statusTitle(context, snapshot.status), statusLine(context, snapshot, now, WidgetLayout.Row), colors, GlanceModifier.defaultWeight())
        Trailing(appWidgetId, snapshot, colors, small = short)
    }
}

@Composable
private fun SquareLayout(appWidgetId: Int, snapshot: WidgetSnapshot, colors: WidgetColors, now: Instant) {
    val context = LocalContext.current
    val fontScale = context.resources.configuration.fontScale
    val trailing = trailing(context, snapshot)
    val counted = showsCount(snapshot)
    Column(modifier = GlanceModifier.fillMaxSize().padding(start = 16.dp, top = 12.dp, end = 12.dp, bottom = 16.dp)) {
        Row(modifier = GlanceModifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            WidgetMark(snapshot, colors)
            Spacer(GlanceModifier.defaultWeight())
            when (trailing) {
                WidgetTrailing.Toggle -> WidgetToggle(appWidgetId, snapshot, colors, small = true)
                WidgetTrailing.Progress -> WidgetTrailingAction(trailing, colors, small = true)
                is WidgetTrailing.Button, WidgetTrailing.Nothing -> Unit
            }
        }
        Spacer(GlanceModifier.defaultWeight())
        Text(
            text = statusTitle(context, snapshot.status),
            maxLines = 1,
            style = TextStyle(color = colors.color(colors.onSurface), fontSize = cappedWidgetSp(14f, 18f, fontScale), fontWeight = FontWeight.Medium),
        )
        BigCount(snapshot, colors, sizeSp = 36f, modifier = GlanceModifier.visibility(if (counted) Visibility.Visible else Visibility.Gone))
        LineText(squareLine(context, snapshot, now), colors, sizeSp = 13f, maxLines = if (counted) 1 else 2)
    }
}

@Composable
private fun PanelLayout(appWidgetId: Int, snapshot: WidgetSnapshot, colors: WidgetColors, now: Instant) {
    val context = LocalContext.current
    val counted = showsCount(snapshot)
    Column(modifier = GlanceModifier.fillMaxSize().padding(start = 16.dp, top = 8.dp, end = 12.dp, bottom = 16.dp)) {
        Row(modifier = GlanceModifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            WidgetMark(snapshot, colors)
            Spacer(GlanceModifier.width(12.dp))
            StatusText(
                title = statusTitle(context, snapshot.status),
                line = statusLine(context, snapshot, now, WidgetLayout.Panel),
                colors = colors,
                modifier = GlanceModifier.defaultWeight(),
            )
            Trailing(appWidgetId, snapshot, colors, small = false)
        }
        Spacer(GlanceModifier.defaultWeight())
        Row(
            modifier = GlanceModifier.fillMaxWidth().visibility(if (counted) Visibility.Visible else Visibility.Gone),
            verticalAlignment = Alignment.Bottom,
        ) {
            Column(modifier = GlanceModifier.defaultWeight()) {
                BigCount(snapshot, colors, sizeSp = 40f)
                LineText(WidgetLine(context.getString(R.string.widget_blocked_today_label)), colors, sizeSp = 13f)
            }
            snapshot.week?.let { WeekBars(it, snapshot, colors) }
        }
    }
}

/** The side button and the toggle, or what to do instead of the toggle. */
@Composable
private fun Trailing(appWidgetId: Int, snapshot: WidgetSnapshot, colors: WidgetColors, small: Boolean) {
    when (val trailing = trailing(LocalContext.current, snapshot)) {
        WidgetTrailing.Toggle -> {
            WidgetActivityButton(colors)
            Spacer(GlanceModifier.width(4.dp))
            WidgetToggle(appWidgetId, snapshot, colors, small)
        }

        is WidgetTrailing.Button, WidgetTrailing.Progress -> {
            Spacer(GlanceModifier.width(8.dp))
            WidgetTrailingAction(trailing, colors, small)
        }

        WidgetTrailing.Nothing -> Unit
    }
}

@Composable
private fun StatusText(title: String, line: WidgetLine?, colors: WidgetColors, modifier: GlanceModifier = GlanceModifier) {
    val fontScale = LocalContext.current.resources.configuration.fontScale
    Column(modifier = modifier) {
        Text(
            text = title,
            maxLines = 1,
            style = TextStyle(color = colors.color(colors.onSurface), fontSize = cappedWidgetSp(16f, 20f, fontScale), fontWeight = FontWeight.Medium),
        )
        LineText(line, colors, sizeSp = 14f)
    }
}

/** The line under the status, with a spinner while it is in progress; gone when there is none. */
@Composable
private fun LineText(line: WidgetLine?, colors: WidgetColors, sizeSp: Float, maxLines: Int = 1) {
    val fontScale = LocalContext.current.resources.configuration.fontScale
    val spinner = if (line?.inProgress == true) Visibility.Visible else Visibility.Gone
    Row(
        modifier = GlanceModifier.visibility(if (line != null) Visibility.Visible else Visibility.Gone),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        CircularProgressIndicator(GlanceModifier.size(14.dp).visibility(spinner), color = colors.color(colors.primary))
        Spacer(GlanceModifier.width(6.dp).visibility(spinner))
        Text(
            text = line?.text.orEmpty(),
            maxLines = maxLines,
            style = TextStyle(
                color = colors.color(if (line?.isError == true) colors.error else colors.onSurfaceVariant),
                fontSize = cappedWidgetSp(sizeSp, sizeSp + 3f, fontScale),
            ),
        )
    }
}

@Composable
private fun BigCount(snapshot: WidgetSnapshot, colors: WidgetColors, sizeSp: Float, modifier: GlanceModifier = GlanceModifier) {
    val context = LocalContext.current
    val text = snapshot.blockedToday?.let { formatCount(it, locale(context)) }.orEmpty()
    val fitted = bigCountSp(text, sizeSp)
    Text(
        text = text,
        maxLines = 1,
        modifier = modifier,
        style = TextStyle(
            color = colors.color(colors.onSurface),
            fontSize = cappedWidgetSp(fitted, fitted + 8f, context.resources.configuration.fontScale),
            fontWeight = FontWeight.Bold,
        ),
    )
}
