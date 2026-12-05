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
import androidx.annotation.DrawableRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.glance.ColorFilter
import androidx.glance.GlanceModifier
import androidx.glance.Image
import androidx.glance.ImageProvider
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
import androidx.glance.layout.size
import androidx.glance.layout.width
import androidx.glance.semantics.contentDescription
import androidx.glance.semantics.semantics
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextStyle
import li.mercury.adblocker.MainActivity
import li.mercury.adblocker.R
import li.mercury.adblocker.core.designsystem.component.renderStatusMarkBitmap
import li.mercury.adblocker.core.ui.formatCount
import java.time.Instant
import kotlin.math.roundToInt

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
        modifier = GlanceModifier.fillMaxSize().padding(start = 10.dp, end = if (showActionButton) 4.dp else 10.dp, top = 4.dp, bottom = 4.dp),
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
            Spacer(GlanceModifier.width(4.dp))
            PrimaryCircleButton(context, snapshot, palette, primaryClick, visualSize = 40.dp)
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
        modifier = GlanceModifier.fillMaxSize().padding(start = 10.dp, end = if (showActionButton) 4.dp else 10.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        WidgetMark(context, snapshot, palette, 36.dp)
        Spacer(GlanceModifier.width(8.dp))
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
            Spacer(GlanceModifier.width(4.dp))
            PrimaryCircleButton(context, snapshot, palette, primaryClick)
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
    Row(
        modifier = GlanceModifier.fillMaxSize().padding(start = 10.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        WidgetMark(context, snapshot, palette, 36.dp)
        Spacer(GlanceModifier.width(8.dp))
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
                    style = TextStyle(color = palette.secondaryText, fontSize = cappedWidgetSp(12f, 14f, fontScale)),
                )
            }
        }
        if (snapshot.status != WidgetStatus.Onboarding) {
            Spacer(GlanceModifier.width(4.dp))
            SecondaryIconButton(
                iconRes = R.drawable.ic_widget_refresh,
                description = context.getString(R.string.widget_action_update),
                palette = palette,
                dimmed = snapshot.listsUpdating,
                onClick = updateClick,
            )
            SecondaryIconButton(
                iconRes = R.drawable.ic_widget_activity,
                description = context.getString(R.string.nav_activity),
                palette = palette,
                onClick = openAppAction(context, MainActivity.DESTINATION_ACTIVITY),
            )
            if (!twoLineStatus) PrimaryCircleButton(context, snapshot, palette, primaryClick)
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
    Column(modifier = GlanceModifier.fillMaxSize().padding(12.dp)) {
        Row(modifier = GlanceModifier.fillMaxWidth().height(48.dp), verticalAlignment = Alignment.CenterVertically) {
            WidgetMark(context, snapshot, palette, 40.dp)
            Spacer(GlanceModifier.width(8.dp))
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
                Spacer(GlanceModifier.width(4.dp))
                if (wideHeader) {
                    PrimaryPillButton(context, snapshot, palette, primaryClick)
                } else {
                    PrimaryCircleButton(context, snapshot, palette, primaryClick)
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
                .padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = context.getString(R.string.widget_blocked_today_label),
                maxLines = 1,
                style = TextStyle(color = palette.innerCardSecondary, fontSize = 11.sp),
            )
            Spacer(GlanceModifier.height(2.dp))
            Text(
                text = countText,
                maxLines = 1,
                style = TextStyle(color = palette.onInnerCard, fontSize = 22.sp, fontWeight = FontWeight.Bold),
            )
        }
        Spacer(GlanceModifier.width(8.dp))
        Column(
            modifier = GlanceModifier
                .defaultWeight()
                .fillMaxHeight()
                .cornerRadius(R.dimen.widget_inner_radius)
                .background(palette.innerCard)
                .padding(4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                SecondaryIconButton(
                    iconRes = R.drawable.ic_widget_refresh,
                    description = context.getString(R.string.widget_action_update),
                    palette = palette,
                    dimmed = snapshot.listsUpdating,
                    onClick = updateClick,
                )
                SecondaryIconButton(
                    iconRes = R.drawable.ic_widget_activity,
                    description = context.getString(R.string.nav_activity),
                    palette = palette,
                    onClick = openAppAction(context, MainActivity.DESTINATION_ACTIVITY),
                )
            }
            val updatedCaption = listsUpdatedCaption(context, snapshot, now)
            if (updatedCaption != null) {
                Text(
                    text = updatedCaption,
                    maxLines = 1,
                    style = TextStyle(color = palette.innerCardSecondary, fontSize = 10.sp),
                )
            }
        }
    }
}

@Composable
private fun WidgetMark(context: Context, snapshot: WidgetSnapshot, palette: WidgetPalette, size: Dp) {
    val markRes = palette.markDrawable
    val provider = if (markRes != null) {
        ImageProvider(markRes)
    } else {
        val scheme = requireNotNull(palette.fixedScheme)
        val px = (size.value * context.resources.displayMetrics.density).roundToInt().coerceAtLeast(1)
        ImageProvider(renderStatusMarkBitmap(snapshot.markState, scheme, px))
    }
    Image(
        provider = provider,
        contentDescription = null,
        modifier = GlanceModifier.size(size),
    )
}

@Composable
private fun PrimaryCircleButton(
    context: Context,
    snapshot: WidgetSnapshot,
    palette: WidgetPalette,
    onClick: Action?,
    visualSize: Dp = 42.dp,
) {
    val touchTarget = GlanceModifier
        .size(48.dp)
        .semantics { contentDescription = primaryActionLabel(context, snapshot.primaryAction) }
    Box(
        modifier = if (onClick == null) touchTarget else touchTarget.clickable(onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = GlanceModifier.size(visualSize).cornerRadius(visualSize / 2).background(palette.primaryButton),
            contentAlignment = Alignment.Center,
        ) {
            Image(
                provider = ImageProvider(primaryActionIcon(snapshot.primaryAction)),
                contentDescription = null,
                colorFilter = ColorFilter.tint(palette.onPrimaryButton),
                modifier = GlanceModifier.size(20.dp),
            )
        }
    }
}

@Composable
private fun PrimaryPillButton(
    context: Context,
    snapshot: WidgetSnapshot,
    palette: WidgetPalette,
    onClick: Action?,
) {
    val label = primaryActionLabel(context, snapshot.primaryAction)
    val touchTarget = GlanceModifier
        .height(48.dp)
        .semantics { contentDescription = label }
    Box(
        modifier = if (onClick == null) touchTarget else touchTarget.clickable(onClick),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            modifier = GlanceModifier.height(40.dp).cornerRadius(20.dp).background(palette.primaryButton).padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Image(
                provider = ImageProvider(primaryActionIcon(snapshot.primaryAction)),
                contentDescription = null,
                colorFilter = ColorFilter.tint(palette.onPrimaryButton),
                modifier = GlanceModifier.size(16.dp),
            )
            Spacer(GlanceModifier.width(5.dp))
            Text(
                text = label,
                maxLines = 1,
                style = TextStyle(color = palette.onPrimaryButton, fontSize = 13.sp, fontWeight = FontWeight.Medium),
            )
        }
    }
}

@Composable
private fun SecondaryIconButton(
    @DrawableRes iconRes: Int,
    description: String,
    palette: WidgetPalette,
    onClick: Action?,
    dimmed: Boolean = false,
) {
    val fg = if (dimmed) palette.disabledOnSecondaryButton else palette.onSecondaryButton
    val touchTarget = GlanceModifier
        .size(48.dp)
        .semantics { contentDescription = description }
    Box(
        modifier = if (onClick == null) touchTarget else touchTarget.clickable(onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = GlanceModifier.size(36.dp).cornerRadius(18.dp).background(palette.secondaryButton),
            contentAlignment = Alignment.Center,
        ) {
            Image(
                provider = ImageProvider(iconRes),
                contentDescription = null,
                colorFilter = ColorFilter.tint(fg),
                modifier = GlanceModifier.size(18.dp),
            )
        }
    }
}
