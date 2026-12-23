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
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.drawText
import androidx.compose.ui.unit.Dp
import li.mercury.adblocker.core.ui.RuleColors
import li.mercury.adblocker.core.ui.highlightRules

/** More than a screen has, so that scrolling measures only the lines that come in. */
internal const val MEASURED_LINES = 128

/**
 * The lines on the screen of a text that starts [top] pixels into [scroll].
 * The rules can have hundreds of thousands of lines, so only these are
 * numbered and colored.
 */
@Stable
internal class VisibleLines(private val scroll: ScrollState, private val top: Float) {
    /** The whole text, as the field last laid it out. */
    var layout by mutableStateOf<TextLayoutResult?>(null)

    /** Changes as a line comes in or goes out, not with every pixel scrolled. */
    private val range by derivedStateOf {
        val start = scroll.value - top
        layout?.run { getLineForVerticalPosition(start)..getLineForVerticalPosition(start + scroll.viewportSize) }
    }

    /** Draws each line on the screen with [draw]. */
    fun forEach(draw: (layout: TextLayoutResult, line: Int) -> Unit) {
        val layout = layout ?: return
        val range = range ?: return
        for (line in range) draw(layout, line)
    }
}

@Composable
internal fun rememberVisibleLines(scroll: ScrollState, top: Dp): VisibleLines {
    val offset = with(LocalDensity.current) { top.toPx() }
    return remember(scroll, offset) { VisibleLines(scroll, offset) }
}

/**
 * Draws the rules in [lines] in color over the field that lays them out,
 * whose own text is transparent. With the colors in the field's text, each
 * edit would lay all of it out in a time that grows with the square of its
 * length.
 */
internal fun Modifier.highlightedRules(lines: VisibleLines, measurer: TextMeasurer, style: TextStyle, colors: RuleColors): Modifier = this
    .drawWithContent {
        drawContent()
        lines.forEach { layout, line ->
            val rule = layout.layoutInput.text.subSequence(layout.getLineStart(line), layout.getLineEnd(line, visibleEnd = true))
            val text = measurer.measure(rule.highlighted(colors), style, softWrap = false)
            drawText(text, topLeft = Offset(0f, layout.getLineBaseline(line) - text.firstBaseline))
        }
    }
    // A layer of its own: scrolling draws the visible lines again, and not the whole field.
    .graphicsLayer()

/** Keeps the styles the text has, which mark what the keyboard is composing. */
internal fun AnnotatedString.highlighted(colors: RuleColors) = buildAnnotatedString {
    append(this@highlighted)
    for ((style, start, end) in highlightRules(text, colors).spanStyles) addStyle(style, start, end)
}
