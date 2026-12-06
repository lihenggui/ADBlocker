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
import androidx.glance.ButtonDefaults
import androidx.glance.GlanceModifier
import androidx.glance.Image
import androidx.glance.ImageProvider
import androidx.glance.action.Action
import androidx.glance.appwidget.components.CircleIconButton
import androidx.glance.appwidget.components.FilledButton
import androidx.glance.appwidget.components.SquareIconButton
import androidx.glance.layout.height
import androidx.glance.layout.size
import androidx.glance.unit.ColorProvider
import li.mercury.adblocker.core.designsystem.component.renderStatusMarkBitmap
import kotlin.math.roundToInt

@Composable
internal fun WidgetMark(context: Context, snapshot: WidgetSnapshot, palette: WidgetPalette, size: Dp) {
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

/**
 * Primary Material 3 Expressive icon control: uses a squircle ([SquareIconButton])
 * while actively filtering (Pause) and morphs to a circle ([CircleIconButton])
 * for inactive states (Resume, Start, Open), with native shape-clipped ripples.
 */
@Composable
internal fun PrimaryActionButton(
    context: Context,
    snapshot: WidgetSnapshot,
    palette: WidgetPalette,
    onClick: Action?,
    size: Dp = 48.dp,
) {
    val label = primaryActionLabel(context, snapshot.primaryAction)
    val icon = ImageProvider(primaryActionIcon(snapshot.primaryAction))
    val action = onClick ?: openAppAction(context)
    val enabled = onClick != null
    if (snapshot.primaryAction == WidgetPrimaryAction.Pause) {
        SquareIconButton(
            imageProvider = icon,
            contentDescription = label,
            onClick = action,
            modifier = GlanceModifier.size(size),
            enabled = enabled,
            backgroundColor = palette.primaryButton,
            contentColor = palette.onPrimaryButton,
        )
    } else {
        CircleIconButton(
            imageProvider = icon,
            contentDescription = label,
            onClick = action,
            modifier = GlanceModifier.size(size),
            enabled = enabled,
            backgroundColor = palette.primaryButton,
            contentColor = palette.onPrimaryButton,
        )
    }
}

@Composable
internal fun PrimaryPillButton(
    context: Context,
    snapshot: WidgetSnapshot,
    palette: WidgetPalette,
    onClick: Action?,
) {
    FilledButton(
        text = primaryActionLabel(context, snapshot.primaryAction),
        onClick = onClick ?: openAppAction(context),
        modifier = GlanceModifier.height(48.dp),
        enabled = onClick != null,
        icon = ImageProvider(primaryActionIcon(snapshot.primaryAction)),
        colors = ButtonDefaults.buttonColors(
            backgroundColor = palette.primaryButton,
            contentColor = palette.onPrimaryButton,
        ),
        maxLines = 1,
    )
}

@Composable
internal fun SecondaryIconButton(
    context: Context,
    @DrawableRes iconRes: Int,
    description: String,
    palette: WidgetPalette,
    onClick: Action?,
    background: ColorProvider = palette.secondaryButton,
    dimmed: Boolean = false,
) {
    val enabled = onClick != null && !dimmed
    CircleIconButton(
        imageProvider = ImageProvider(iconRes),
        contentDescription = description,
        onClick = onClick ?: openAppAction(context),
        modifier = GlanceModifier.size(48.dp),
        enabled = enabled,
        backgroundColor = background,
        contentColor = if (dimmed) palette.disabledOnSecondaryButton else palette.onSecondaryButton,
    )
}
