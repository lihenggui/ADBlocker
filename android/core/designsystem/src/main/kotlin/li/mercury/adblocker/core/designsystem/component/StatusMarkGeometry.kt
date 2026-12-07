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

package li.mercury.adblocker.core.designsystem.component

import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.MaterialShapes
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.graphics.shapes.RoundedPolygon

/**
 * Where the parts of the status mark are. [StatusMark] draws it in the app,
 * and the home screen widget's vector drawables, which the launcher
 * animates, are generated from it by a test in the app module.
 *
 * The barrier is drawn on the launcher icon's 108-unit grid, scaled so that
 * the grid fills [BARRIER_SCALE] of the mark; the shape under it is in the
 * unit square.
 */
object StatusMarkGeometry {
    const val GRID = 108f
    const val BARRIER_SCALE = 0.76f

    /** The arm's angle while filtering, in degrees about [hub]. */
    const val ARM_DOWN = 0f

    /** The arm's angle while not filtering. */
    const val ARM_UP = -62f

    val hub = Offset(31f, 65.5f)
    const val HUB_RADIUS = 8.5f
    const val BOLT_RADIUS = 3f

    val eyes = listOf(Offset(40f, 40f), Offset(68f, 40f))
    const val EYE_RADIUS = 6f

    val post = Rect(25.5f, 66f, 36.5f, 96f)
    const val POST_CORNER = 3f

    val bar = Rect(25f, 59f, 95f, 72f)
    const val BAR_CORNER = 6.5f

    /** The arm's three stripes, each four corners on the arm's edges. */
    val stripes: List<List<Offset>> = List(3) { index ->
        val x = 42f + index * 16f
        listOf(Offset(x, bar.top), Offset(x + 7.5f, bar.top), Offset(x + 11.8f, bar.bottom), Offset(x + 4.3f, bar.bottom))
    }

    /** Sunny while filtering, a circle while paused, a square while stopped. */
    @OptIn(ExperimentalMaterial3ExpressiveApi::class)
    fun shape(state: MarkState): RoundedPolygon = when (state) {
        MarkState.Filtering -> MaterialShapes.Sunny
        MarkState.Paused -> MaterialShapes.Circle
        MarkState.Stopped -> MaterialShapes.Square
    }

    fun armAngle(state: MarkState): Float = if (state == MarkState.Filtering) ARM_DOWN else ARM_UP
}
