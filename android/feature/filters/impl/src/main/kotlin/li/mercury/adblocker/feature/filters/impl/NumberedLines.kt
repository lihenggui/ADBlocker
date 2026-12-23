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

package li.mercury.adblocker.feature.filters.impl

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.absolutePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.rememberVectorPainter
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons

/** The width the numbers take, with the space between them and the text. */
private val LineNumberWidth = 44.dp
private val TextGap = 8.dp
private val WarningSize = 14.dp
private val VerticalPadding = 12.dp

private const val ISSUE_TINT_ALPHA = 0.12f

/** More than a screen has, so that scrolling measures only the numbers that come in. */
private const val MEASURED_NUMBERS = 128

/**
 * [content], whose text is laid out as [text], with the number of each line
 * on its left, and a warning and a tint for the lines in [issues]. The rules
 * can have hundreds of thousands of lines, so only the numbers that [scroll]
 * shows are drawn. They have no layout of their own, as one that tall can
 * exceed what constraints can hold.
 */
@Composable
internal fun NumberedLines(
    text: () -> TextLayoutResult?,
    scroll: ScrollState,
    issues: Set<Int>,
    style: TextStyle,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val measurer = rememberTextMeasurer(MEASURED_NUMBERS)
    val warning = rememberVectorPainter(AdbIcons.Warning)
    val colors = MaterialTheme.colorScheme
    val top = with(LocalDensity.current) { VerticalPadding.toPx() }
    val currentText by rememberUpdatedState(text)
    val visible by remember(scroll, top) {
        derivedStateOf {
            val start = scroll.value - top
            currentText()?.run { getLineForVerticalPosition(start)..getLineForVerticalPosition(start + scroll.viewportSize) }
        }
    }
    Box(
        modifier
            .padding(vertical = VerticalPadding)
            .drawBehind {
                val lines = visible ?: return@drawBehind
                val layout = text() ?: return@drawBehind
                for (line in lines) {
                    val lineTop = layout.getLineTop(line)
                    val height = layout.getLineBottom(line) - lineTop
                    val number = measurer.measure("${line + 1}", style)
                    val left = (LineNumberWidth - TextGap).toPx() - number.size.width
                    drawText(number, colors.outline, Offset(left, layout.getLineBaseline(line) - number.firstBaseline))
                    if (line + 1 !in issues) continue
                    drawRoundRect(
                        colors.tertiary.copy(alpha = ISSUE_TINT_ALPHA),
                        topLeft = Offset(LineNumberWidth.toPx(), lineTop),
                        size = Size(size.width - LineNumberWidth.toPx(), height),
                        cornerRadius = CornerRadius(4.dp.toPx()),
                    )
                    val icon = WarningSize.toPx()
                    translate(left - icon, lineTop + (height - icon) / 2) {
                        with(warning) { draw(Size(icon, icon), colorFilter = ColorFilter.tint(colors.tertiary)) }
                    }
                }
            }
            // On the left in every language, as the rules are read from there.
            .absolutePadding(left = LineNumberWidth)
            // A layer of its own: scrolling draws the numbers again, and not the text.
            .graphicsLayer(),
    ) { content() }
}
