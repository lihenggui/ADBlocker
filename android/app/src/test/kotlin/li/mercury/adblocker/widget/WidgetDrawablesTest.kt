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

import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * The widget's animated drawables are kept in `src/main/res` as
 * [WidgetDrawables] generates them. After a change to the mark, its colors
 * or the motion scheme, write them again with
 * `RECORD_WIDGET_DRAWABLES=true ./gradlew :app:testDebugUnitTest --tests '*WidgetDrawablesTest' --rerun`.
 */
class WidgetDrawablesTest {
    @Test
    fun givenMarkAndMotionScheme_whenDrawablesGenerated_thenMatchCommittedResources() {
        val res = File("src/main/res")
        val header = File("../spotless/copyright.xml").readText().replace("\$YEAR", "2026")
        val record = System.getenv("RECORD_WIDGET_DRAWABLES") == "true"
        val stale = WidgetDrawables.files(header).filter { (path, text) ->
            val file = File(res, path)
            val current = file.exists() && file.readText() == text
            if (!current && record) {
                file.parentFile?.mkdirs()
                file.writeText(text)
            }
            !current
        }
        assertTrue(
            "Out of date: ${stale.keys}. Write them with RECORD_WIDGET_DRAWABLES=true.",
            record || stale.isEmpty(),
        )
    }
}
