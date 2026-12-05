package ai.vibex.mobile.capsule

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.util.TypedValue
import android.view.View

/**
 * Lightweight monochrome vector icons drawn with anti-aliased strokes for the
 * floating capsule fan menu (no bitmap scaling artifacts or extra drawables).
 */
internal enum class CapsuleIconKind {
    PROGRESS,
    ASK_SCREEN,
    ANNOTATE,
    VOICE,
    TYPE,
    HIDE,
    CLOSE,
}

internal class CapsuleIconView(
    context: Context,
    private val kind: CapsuleIconKind,
    tintColor: Int = 0xFFF4F4F5.toInt(),
    strokeDp: Float = 1.85f,
) : View(context) {

    private val strokePx = TypedValue.applyDimension(
        TypedValue.COMPLEX_UNIT_DIP,
        strokeDp,
        resources.displayMetrics,
    )

    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
        strokeWidth = strokePx
        color = tintColor
    }

    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = tintColor
    }

    private val path = Path()
    private val rect = RectF()

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        if (w <= 0f || h <= 0f) return

        // Map a normalized 24x24 Lucide-style viewport into the padded center.
        val pad = strokePx * 1.15f
        val size = (minOf(w, h) - pad * 2f).coerceAtLeast(1f)
        val ox = (w - size) / 2f
        val oy = (h - size) / 2f
        val s = size / 24f

        fun x(v: Float) = ox + v * s
        fun y(v: Float) = oy + v * s

        path.reset()
        when (kind) {
            CapsuleIconKind.PROGRESS -> {
                // Activity pulse line
                path.moveTo(x(2.5f), y(12f))
                path.lineTo(x(6.5f), y(12f))
                path.lineTo(x(9.5f), y(4.5f))
                path.lineTo(x(14.5f), y(19.5f))
                path.lineTo(x(17.5f), y(12f))
                path.lineTo(x(21.5f), y(12f))
                canvas.drawPath(path, paint)
            }

            CapsuleIconKind.ASK_SCREEN -> {
                // Scan viewfinder corners + inner focus line
                // Top-left
                path.moveTo(x(3.5f), y(8f))
                path.lineTo(x(3.5f), y(5.5f))
                path.quadTo(x(3.5f), y(3.5f), x(5.5f), y(3.5f))
                path.lineTo(x(8f), y(3.5f))
                // Top-right
                path.moveTo(x(16f), y(3.5f))
                path.lineTo(x(18.5f), y(3.5f))
                path.quadTo(x(20.5f), y(3.5f), x(20.5f), y(5.5f))
                path.lineTo(x(20.5f), y(8f))
                // Bottom-right
                path.moveTo(x(20.5f), y(16f))
                path.lineTo(x(20.5f), y(18.5f))
                path.quadTo(x(20.5f), y(20.5f), x(18.5f), y(20.5f))
                path.lineTo(x(16f), y(20.5f))
                // Bottom-left
                path.moveTo(x(8f), y(20.5f))
                path.lineTo(x(5.5f), y(20.5f))
                path.quadTo(x(3.5f), y(20.5f), x(3.5f), y(18.5f))
                path.lineTo(x(3.5f), y(16f))
                // Center horizontal scan bar
                path.moveTo(x(7f), y(12f))
                path.lineTo(x(17f), y(12f))
                canvas.drawPath(path, paint)
            }

            CapsuleIconKind.ANNOTATE -> {
                // Crop frame + diagonal mark
                path.moveTo(x(6.5f), y(3f))
                path.lineTo(x(6.5f), y(15.5f))
                path.quadTo(x(6.5f), y(17.5f), x(8.5f), y(17.5f))
                path.lineTo(x(21f), y(17.5f))
                path.moveTo(x(3f), y(6.5f))
                path.lineTo(x(15.5f), y(6.5f))
                path.quadTo(x(17.5f), y(6.5f), x(17.5f), y(8.5f))
                path.lineTo(x(17.5f), y(21f))
                canvas.drawPath(path, paint)
            }

            CapsuleIconKind.VOICE -> {
                // Microphone capsule
                rect.set(x(9f), y(3f), x(15f), y(13.5f))
                canvas.drawRoundRect(rect, 3f * s, 3f * s, paint)
                // Pickup arc
                rect.set(x(5.5f), y(6.5f), x(18.5f), y(17f))
                canvas.drawArc(rect, 0f, 180f, false, paint)
                // Stand + base
                path.moveTo(x(12f), y(17f))
                path.lineTo(x(12f), y(21f))
                path.moveTo(x(8.5f), y(21f))
                path.lineTo(x(15.5f), y(21f))
                canvas.drawPath(path, paint)
            }

            CapsuleIconKind.TYPE -> {
                // Minimal message bubble with two text lines
                path.moveTo(x(4f), y(6f))
                path.quadTo(x(4f), y(4f), x(6f), y(4f))
                path.lineTo(x(18f), y(4f))
                path.quadTo(x(20f), y(4f), x(20f), y(6f))
                path.lineTo(x(20f), y(15f))
                path.quadTo(x(20f), y(17f), x(18f), y(17f))
                path.lineTo(x(9f), y(17f))
                path.lineTo(x(5f), y(20.5f))
                path.lineTo(x(5f), y(17f))
                path.quadTo(x(4f), y(17f), x(4f), y(15.5f))
                path.close()
                canvas.drawPath(path, paint)
                canvas.drawLine(x(8.2f), y(9.2f), x(15.8f), y(9.2f), paint)
                canvas.drawLine(x(8.2f), y(12.6f), x(13.2f), y(12.6f), paint)
            }

            CapsuleIconKind.HIDE -> {
                // Eye-off icon
                path.moveTo(x(3f), y(12f))
                path.quadTo(x(7.5f), y(6.5f), x(12f), y(6.5f))
                path.quadTo(x(16.5f), y(6.5f), x(21f), y(12f))
                path.quadTo(x(16.5f), y(17.5f), x(12f), y(17.5f))
                path.quadTo(x(7.5f), y(17.5f), x(3f), y(12f))
                canvas.drawPath(path, paint)
                canvas.drawCircle(x(12f), y(12f), 2.1f * s, fillPaint)
                canvas.drawLine(x(4.2f), y(4.2f), x(19.8f), y(19.8f), paint)
            }

            CapsuleIconKind.CLOSE -> {
                canvas.drawLine(x(6.5f), y(6.5f), x(17.5f), y(17.5f), paint)
                canvas.drawLine(x(17.5f), y(6.5f), x(6.5f), y(17.5f), paint)
            }
        }
    }
}
