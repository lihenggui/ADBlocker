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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.glance.GlanceModifier
import androidx.glance.LocalContext
import androidx.glance.LocalSize
import androidx.glance.action.Action
import androidx.glance.action.clickable
import androidx.glance.appwidget.appWidgetBackground
import androidx.glance.appwidget.cornerRadius
import androidx.glance.background
import androidx.glance.layout.Alignment
import androidx.glance.layout.Box
import androidx.glance.layout.Column
import androidx.glance.layout.Row
import androidx.glance.layout.Spacer
import androidx.glance.layout.fillMaxHeight
import androidx.glance.layout.fillMaxSize
import androidx.glance.layout.fillMaxWidth
import androidx.glance.layout.height
import androidx.glance.layout.padding
import androidx.glance.layout.width
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextStyle
import li.mercury.adblocker.MainActivity
import li.mercury.adblocker.R
import li.mercury.adblocker.core.ui.formatCount
import java.time.Instant

@Composable
internal fun WidgetContent(appWidgetId: Int, snapshot: WidgetSnapshot, now: Instant = Instant.now()) {
    val context = LocalContext.current
    val size = LocalSize.current
    val palette = resolvePalette(context, snapshot)
    val openOverview = openAppAction(context, MainActivity.DESTINATION_OVERVIEW)
    val primaryClick = primaryClickAction(context, appWidgetId, snapshot)
    val updateClick = updateListsClickAction(context, appWidgetId, snapshot)

    Box(
        modifier = GlanceModifier
            .fillMaxSize()
            .appWidgetBackground()
            .cornerRadius(R.dimen.widget_corner_radius)
            .background(palette.cardBackground)
            .clickable(openOverview),
    ) {
        when {
            size.height >= TALL_WIDGET_SIZE.height && size.width >= TALL_WIDGET_SIZE.width -> {
                TallWidgetLayout(context, snapshot, palette, primaryClick, updateClick, openOverview, size.width >= WIDE_WIDGET_SIZE.width, now)
            }

            size.width >= WIDE_WIDGET_SIZE.width -> {
                WideWidgetLayout(context, snapshot, palette, primaryClick, updateClick, now)
            }

            size.width >= MEDIUM_WIDGET_SIZE.width -> {
                MediumWidgetLayout(context, snapshot, palette, primaryClick, now)
            }

            else -> {
                CompactWidgetLayout(context, snapshot, palette, primaryClick, now)
            }
        }
    }
}

@Composable
private fun CompactWidgetLayout(
    context: Context,
    snapshot: WidgetSnapshot,
    palette: WidgetPalette,
    primaryClick: Action?,
    now: Instant,
) {
    val locale = context.resources.configuration.locales[0]
    val fontScale = context.resources.configuration.fontScale
    val showHeroCount = snapshot.status == WidgetStatus.Filtering && snapshot.blockedToday != null
    val title = if (showHeroCount) formatCount(snapshot.blockedToday, locale) else statusTitle(context, snapshot.status)
    val showActionButton = snapshot.primaryAction == WidgetPrimaryAction.Pause ||
        snapshot.primaryAction == WidgetPrimaryAction.Resume ||
        snapshot.primaryAction == WidgetPrimaryAction.StartVpn
    val omitCompactSubtitle = isTwoLineRowStatus(snapshot.status)
    val subtitle = when {
        showHeroCount -> context.getString(R.string.widget_blocked_today_label)
        omitCompactSubtitle -> null
        else -> compactSubtitle(context, snapshot, now)
    }

    Row(
        modifier = GlanceModifier.fillMaxSize().padding(start = 16.dp, end = if (showActionButton) 8.dp else 16.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = GlanceModifier.defaultWeight()) {
            Text(
                text = title,
                maxLines = if (subtitle == null) 2 else 1,
                style = TextStyle(
                    color = palette.onCard,
                    fontSize = if (showHeroCount) cappedWidgetSp(17f, 22f, fontScale) else cappedWidgetSp(13f, 16f, fontScale),
                    fontWeight = FontWeight.Bold,
                ),
            )
            if (subtitle != null) {
                Text(
                    text = subtitle,
                    maxLines = 1,
                    style = TextStyle(color = palette.secondaryText, fontSize = cappedWidgetSp(11f, 14f, fontScale)),
                )
            }
        }
        if (showActionButton) {
            Spacer(GlanceModifier.width(6.dp))
            PrimaryActionButton(context, snapshot, palette, primaryClick)
        }
    }
}

@Composable
private fun MediumWidgetLayout(
    context: Context,
    snapshot: WidgetSnapshot,
    palette: WidgetPalette,
    primaryClick: Action?,
    now: Instant,
) {
    val locale = context.resources.configuration.locales[0]
    val fontScale = context.resources.configuration.fontScale
    val showHeroCount = snapshot.status == WidgetStatus.Filtering && snapshot.blockedToday != null
    val title = if (showHeroCount) formatCount(snapshot.blockedToday, locale) else statusTitle(context, snapshot.status)
    val twoLineStatus = isTwoLineRowStatus(snapshot.status)
    val showActionButton = !twoLineStatus && snapshot.status != WidgetStatus.Onboarding
    val subtitle = when {
        showHeroCount -> context.getString(R.string.widget_blocked_today_label)
        twoLineStatus -> null
        else -> compactSubtitle(context, snapshot, now)
    }

    Row(
        modifier = GlanceModifier.fillMaxSize().padding(start = 12.dp, end = if (showActionButton) 8.dp else 12.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        WidgetMark(context, snapshot, palette, 40.dp)
        Spacer(GlanceModifier.width(10.dp))
        Column(modifier = GlanceModifier.defaultWeight()) {
            Text(
                text = title,
                maxLines = if (subtitle == null) 2 else 1,
                style = TextStyle(
                    color = palette.onCard,
                    fontSize = when {
                        showHeroCount -> cappedWidgetSp(17f, 22f, fontScale)
                        twoLineStatus -> cappedWidgetSp(13f, 16f, fontScale)
                        else -> cappedWidgetSp(14f, 18f, fontScale)
                    },
                    fontWeight = FontWeight.Bold,
                ),
            )
            if (subtitle != null) {
                Text(
                    text = subtitle,
                    maxLines = 1,
                    style = TextStyle(color = palette.secondaryText, fontSize = cappedWidgetSp(11f, 14f, fontScale)),
                )
            }
        }
        if (showActionButton) {
            Spacer(GlanceModifier.width(6.dp))
            PrimaryActionButton(context, snapshot, palette, primaryClick)
        }
    }
}

@Composable
private fun WideWidgetLayout(
    context: Context,
    snapshot: WidgetSnapshot,
    palette: WidgetPalette,
    primaryClick: Action?,
    updateClick: Action?,
    now: Instant,
) {
    val fontScale = context.resources.configuration.fontScale
    val twoLineStatus = isTwoLineRowStatus(snapshot.status)
    val subtitle = if (twoLineStatus) null else wideSubtitle(context, snapshot, now)
    val showControls = snapshot.status != WidgetStatus.Onboarding
    val showPrimary = showControls && !twoLineStatus
    Row(
        modifier = GlanceModifier.fillMaxSize().padding(start = 12.dp, end = if (showControls) 8.dp else 12.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        WidgetMark(context, snapshot, palette, 38.dp)
        Spacer(GlanceModifier.width(10.dp))
        Column(modifier = GlanceModifier.defaultWeight()) {
            Text(
                text = statusTitle(context, snapshot.status),
                maxLines = if (twoLineStatus) 2 else 1,
                style = TextStyle(
                    color = palette.onCard,
                    fontSize = if (twoLineStatus) cappedWidgetSp(13f, 16f, fontScale) else cappedWidgetSp(15f, 19f, fontScale),
                    fontWeight = FontWeight.Bold,
                ),
            )
            if (subtitle != null) {
                Text(
                    text = subtitle,
                    maxLines = 1,
                    style = TextStyle(color = palette.secondaryText, fontSize = cappedWidgetSp(11f, 14f, fontScale)),
                )
            }
        }
        if (showControls) {
            Spacer(GlanceModifier.width(4.dp))
            SecondaryIconButton(
                context = context,
                iconRes = R.drawable.ic_widget_refresh,
                description = context.getString(R.string.widget_action_update),
                palette = palette,
                dimmed = snapshot.listsUpdating,
                onClick = updateClick,
            )
            Spacer(GlanceModifier.width(4.dp))
            SecondaryIconButton(
                context = context,
                iconRes = R.drawable.ic_widget_activity,
                description = context.getString(R.string.nav_activity),
                palette = palette,
                onClick = openAppAction(context, MainActivity.DESTINATION_ACTIVITY),
            )
            if (showPrimary) {
                Spacer(GlanceModifier.width(6.dp))
                PrimaryActionButton(context, snapshot, palette, primaryClick)
            }
        }
    }
}

@Composable
private fun TallWidgetLayout(
    context: Context,
    snapshot: WidgetSnapshot,
    palette: WidgetPalette,
    primaryClick: Action?,
    updateClick: Action?,
    openOverview: Action,
    wideHeader: Boolean,
    now: Instant,
) {
    // 8 dp side/bottom padding pairs concentrically with system_app_widget_inner_radius.
    Column(modifier = GlanceModifier.fillMaxSize().padding(start = 8.dp, end = 8.dp, top = 10.dp, bottom = 8.dp)) {
        Row(
            modifier = GlanceModifier.fillMaxWidth().height(48.dp).padding(start = 6.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            WidgetMark(context, snapshot, palette, 40.dp)
            Spacer(GlanceModifier.width(12.dp))
            Column(modifier = GlanceModifier.defaultWeight()) {
                Text(
                    text = statusTitle(context, snapshot.status),
                    maxLines = 1,
                    style = TextStyle(color = palette.onCard, fontSize = 16.sp, fontWeight = FontWeight.Bold),
                )
                val headerSub = tallHeaderSubtitle(context, snapshot, now)
                if (headerSub != null) {
                    Text(
                        text = headerSub,
                        maxLines = 1,
                        style = TextStyle(color = palette.secondaryText, fontSize = 12.sp),
                    )
                }
            }
            if (snapshot.status != WidgetStatus.Onboarding) {
                Spacer(GlanceModifier.width(6.dp))
                if (wideHeader) {
                    PrimaryPillButton(context, snapshot, palette, primaryClick)
                } else {
                    PrimaryActionButton(context, snapshot, palette, primaryClick)
                }
            }
        }
        if (snapshot.status != WidgetStatus.Onboarding) {
            Spacer(GlanceModifier.height(8.dp))
            TallBottomCards(
                context = context,
                snapshot = snapshot,
                palette = palette,
                updateClick = updateClick,
                openOverview = openOverview,
                now = now,
                modifier = GlanceModifier.fillMaxWidth().defaultWeight(),
            )
        }
    }
}

@Composable
private fun TallBottomCards(
    context: Context,
    snapshot: WidgetSnapshot,
    palette: WidgetPalette,
    updateClick: Action?,
    openOverview: Action,
    now: Instant,
    modifier: GlanceModifier = GlanceModifier,
) {
    val locale = context.resources.configuration.locales[0]
    val countText = snapshot.blockedToday?.let { formatCount(it, locale) } ?: "—"
    Row(modifier = modifier) {
        Column(
            modifier = GlanceModifier
                .defaultWeight()
                .fillMaxHeight()
                .cornerRadius(R.dimen.widget_inner_radius)
                .background(palette.innerCard)
                .clickable(openOverview)
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = context.getString(R.string.widget_blocked_today_label),
                maxLines = 1,
                style = TextStyle(color = palette.innerCardSecondary, fontSize = 12.sp),
            )
            Spacer(GlanceModifier.height(2.dp))
            Text(
                text = countText,
                maxLines = 1,
                style = TextStyle(color = palette.onInnerCard, fontSize = 28.sp, fontWeight = FontWeight.Bold),
            )
        }
        Spacer(GlanceModifier.width(8.dp))
        Column(
            modifier = GlanceModifier
                .defaultWeight()
                .fillMaxHeight()
                .cornerRadius(R.dimen.widget_inner_radius)
                .background(palette.innerCard)
                .padding(horizontal = 8.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                SecondaryIconButton(
                    context = context,
                    iconRes = R.drawable.ic_widget_refresh,
                    description = context.getString(R.string.widget_action_update),
                    palette = palette,
                    background = palette.innerCardButton,
                    dimmed = snapshot.listsUpdating,
                    onClick = updateClick,
                )
                Spacer(GlanceModifier.width(8.dp))
                SecondaryIconButton(
                    context = context,
                    iconRes = R.drawable.ic_widget_activity,
                    description = context.getString(R.string.nav_activity),
                    palette = palette,
                    background = palette.innerCardButton,
                    onClick = openAppAction(context, MainActivity.DESTINATION_ACTIVITY),
                )
            }
            val updatedCaption = listsUpdatedCaption(context, snapshot, now)
            if (updatedCaption != null) {
                Spacer(GlanceModifier.height(4.dp))
                Text(
                    text = updatedCaption,
                    maxLines = 1,
                    style = TextStyle(color = palette.innerCardSecondary, fontSize = 11.sp),
                )
            }
        }
    }
}
