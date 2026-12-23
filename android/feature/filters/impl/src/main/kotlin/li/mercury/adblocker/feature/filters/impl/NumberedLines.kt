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

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.absolutePadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.vector.rememberVectorPainter
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import li.mercury.adblocker.core.designsystem.icon.AdbIcons

/** The width the numbers take, with the space between them and the text. */
private val LineNumberWidth = 44.dp
private val TextGap = 8.dp
private val WarningSize = 14.dp

private const val ISSUE_TINT_ALPHA = 0.12f

/**
 * [content], the text of [lines], with the number of each line on its left,
 * and a warning and a tint for the lines in [issues]. The numbers have no
 * layout of their own, as one that tall can exceed what constraints can hold.
 */
@Composable
internal fun NumberedLines(
    lines: VisibleLines,
    issues: Set<Int>,
    style: TextStyle,
    modifier: Modifier = Modifier,
    content: @Composable () -> Unit,
) {
    val measurer = rememberTextMeasurer(MEASURED_LINES)
    val warning = rememberVectorPainter(AdbIcons.Warning)
    val colors = MaterialTheme.colorScheme
    Box(
        modifier
            .drawBehind {
                lines.forEach { layout, line ->
                    val lineTop = layout.getLineTop(line)
                    val height = layout.getLineBottom(line) - lineTop
                    val number = measurer.measure("${line + 1}", style)
                    val left = (LineNumberWidth - TextGap).toPx() - number.size.width
                    drawText(number, colors.outline, Offset(left, layout.getLineBaseline(line) - number.firstBaseline))
                    if (line + 1 !in issues) return@forEach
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
            .absolutePadding(left = LineNumberWidth),
    ) { content() }
}
