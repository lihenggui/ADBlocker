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

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import androidx.compose.material3.ColorScheme
import androidx.compose.ui.graphics.toArgb
import androidx.core.graphics.createBitmap
import androidx.core.graphics.withClip
import androidx.core.graphics.withSave
import androidx.graphics.shapes.toPath

private const val MAX_MARK_BITMAP_PX = 128
private const val MAX_CACHED_MARKS = 4

private data class MarkBitmapKey(
    val state: MarkState,
    val face: Int,
    val eye: Int,
    val arm: Int,
    val stripe: Int,
    val bolt: Int,
    val post: Int,
    val sizePx: Int,
)

private val markBitmapCache = object : LinkedHashMap<MarkBitmapKey, Bitmap>(MAX_CACHED_MARKS + 1, 0.75f, true) {
    override fun removeEldestEntry(eldest: MutableMap.MutableEntry<MarkBitmapKey, Bitmap>?): Boolean = size > MAX_CACHED_MARKS
}

/**
 * Renders [StatusMark] to an offscreen bitmap for surfaces without Compose
 * Canvas (such as the Glance home screen widget), using the exact same
 * signature shapes, barrier geometry, and color roles. Results are capped
 * and cached in a small bounded LRU so equal-size responsive variants share
 * one bitmap allocation.
 */
fun renderStatusMarkBitmap(
    state: MarkState,
    scheme: ColorScheme,
    sizePx: Int,
): Bitmap {
    val px = sizePx.coerceIn(1, MAX_MARK_BITMAP_PX)
    val colors = MarkDefaults.colors(state, scheme)
    val key = MarkBitmapKey(
        state = state,
        face = colors.face.toArgb(),
        eye = colors.eye.toArgb(),
        arm = colors.arm.toArgb(),
        stripe = colors.stripe.toArgb(),
        bolt = colors.bolt.toArgb(),
        post = colors.post.toArgb(),
        sizePx = px,
    )
    synchronized(markBitmapCache) {
        markBitmapCache[key]?.let { return it }
    }
    val bitmap = createBitmap(px, px)
    val canvas = Canvas(bitmap)
    val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }

    val shapePath = shapeOf(state).toPath()
    val matrix = Matrix().apply { setScale(px.toFloat(), px.toFloat()) }
    shapePath.transform(matrix)
    paint.color = colors.face.toArgb()
    canvas.drawPath(shapePath, paint)

    drawBarrierOnCanvas(
        canvas = canvas,
        paint = paint,
        sizePx = px.toFloat(),
        armAngle = if (state == MarkState.Filtering) STATUS_MARK_ARM_DOWN else STATUS_MARK_ARM_UP,
        colors = colors,
    )
    synchronized(markBitmapCache) {
        markBitmapCache[key] = bitmap
    }
    return bitmap
}

private fun drawBarrierOnCanvas(
    canvas: Canvas,
    paint: Paint,
    sizePx: Float,
    armAngle: Float,
    colors: MarkColors,
) {
    val k = sizePx * 0.76f / STATUS_MARK_GRID
    val inset = (sizePx - STATUS_MARK_GRID * k) / 2f
    val barPath = Path().apply {
        addRoundRect(RectF(25f, 59f, 95f, 72f), 6.5f, 6.5f, Path.Direction.CW)
    }
    canvas.withSave {
        translate(inset, inset)
        scale(k, k)
        paint.color = colors.eye.toArgb()
        drawCircle(40f, 40f, 6f, paint)
        drawCircle(68f, 40f, 6f, paint)

        paint.color = colors.post.toArgb()
        drawRoundRect(RectF(25.5f, 66f, 36.5f, 96f), 3f, 3f, paint)

        withSave {
            rotate(armAngle, STATUS_MARK_HUB.x, STATUS_MARK_HUB.y)
            paint.color = colors.arm.toArgb()
            drawPath(barPath, paint)
            withClip(barPath) {
                paint.color = colors.stripe.toArgb()
                for (index in 0..2) {
                    val x = 42f + index * 16f
                    val stripe = Path().apply {
                        moveTo(x, 59f)
                        lineTo(x + 7.5f, 59f)
                        lineTo(x + 11.8f, 72f)
                        lineTo(x + 4.3f, 72f)
                        close()
                    }
                    drawPath(stripe, paint)
                }
            }
        }

        paint.color = colors.arm.toArgb()
        drawCircle(STATUS_MARK_HUB.x, STATUS_MARK_HUB.y, 8.5f, paint)
        paint.color = colors.bolt.toArgb()
        drawCircle(STATUS_MARK_HUB.x, STATUS_MARK_HUB.y, 3f, paint)
    }
}
