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

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.style.TextDecoration
import li.mercury.adblocker.core.ui.RuleColors
import org.junit.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class VisibleLinesTest {
    private val colors = RuleColors(comment = Color.Gray, anchor = Color.Green, option = Color.Blue, exception = Color.Cyan, cosmetic = Color.Magenta)

    @Test
    fun givenAWordBeingComposed_whenHighlighted_thenKeepsItsUnderline() {
        val underline = AnnotatedString.Range(SpanStyle(textDecoration = TextDecoration.Underline), 2, 5)
        val rule = AnnotatedString("||ads.example^\$all", listOf(underline))

        val highlighted = rule.highlighted(colors)

        assertEquals(rule.text, highlighted.text)
        assertTrue(underline in highlighted.spanStyles)
        assertTrue(highlighted.spanStyles.any { it.item.color == colors.option && it.start == rule.text.indexOf('$') })
    }
}
