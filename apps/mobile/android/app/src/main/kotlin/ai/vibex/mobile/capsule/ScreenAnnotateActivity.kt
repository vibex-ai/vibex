package ai.vibex.mobile.capsule

import ai.vibex.mobile.ShareIntakeHelper
import android.app.Activity
import android.app.AlertDialog
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PointF
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.text.InputType
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import java.io.File
import java.io.FileOutputStream
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin

/**
 * Full-screen native screenshot crop and annotation editor launched from the
 * global status capsule ("Ask this screen / Crop & annotate").
 *
 * Supports region cropping, rectangles, arrows, freehand markup, pixel mosaic
 * redaction, text callouts, undo, reset, and one-tap attachment into Vibex.
 */
class ScreenAnnotateActivity : Activity() {
    companion object {
        const val EXTRA_IMAGE_PATH = "image_path"
        private const val STAGING_DIR = "shared_intake"

        fun launch(context: Context, imagePath: String) {
            val intent = Intent(context.applicationContext, ScreenAnnotateActivity::class.java).apply {
                putExtra(EXTRA_IMAGE_PATH, imagePath)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            }
            context.applicationContext.startActivity(intent)
        }
    }

    private enum class Tool(val label: String) {
        CROP("裁切"),
        RECT("方框"),
        ARROW("箭头"),
        FREEHAND("涂鸦"),
        MOSAIC("马赛克"),
        TEXT("文字"),
    }

    private val palette = intArrayOf(
        0xFFEF4444.toInt(), // Red
        0xFFF59E0B.toInt(), // Amber
        0xFF3B82F6.toInt(), // Blue
        0xFF22C55E.toInt(), // Green
        0xFFFFFFFF.toInt(), // White
    )

    private var sourceBitmap: Bitmap? = null
    private var sourcePath: String? = null
    private lateinit var canvasView: AnnotateCanvasView
    private var activeTool: Tool = Tool.CROP
    private var colorIndex = 0
    private val toolButtons = mutableMapOf<Tool, TextView>()
    private var colorChip: View? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val path = intent.getStringExtra(EXTRA_IMAGE_PATH)
        sourcePath = path
        val decoded = path?.let { BitmapFactory.decodeFile(it) }
        if (decoded == null) {
            Toast.makeText(this, "无法读取截图", Toast.LENGTH_SHORT).show()
            finish()
            return
        }
        sourceBitmap = decoded

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(0xFF09090B.toInt())
            fitsSystemWindows = true
        }

        root.addView(buildTopBar())

        canvasView = AnnotateCanvasView(this, decoded) { x, y ->
            promptForText(x, y)
        }
        val canvasContainer = FrameLayout(this).apply {
            addView(
                canvasView,
                FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT,
                ),
            )
        }
        root.addView(
            canvasContainer,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                0,
                1f,
            ),
        )

        root.addView(buildBottomToolbar())
        setContentView(root)
        refreshToolSelection()
    }

    override fun onDestroy() {
        sourcePath?.let { p ->
            try {
                File(p).delete()
            } catch (_: Throwable) {
            }
        }
        sourceBitmap?.recycle()
        sourceBitmap = null
        super.onDestroy()
    }

    private fun buildTopBar(): View {
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(12), dp(10), dp(12), dp(10))
            setBackgroundColor(0xFF111114.toInt())
        }

        val cancelBtn = pillButton("取消", bg = 0xFF27272A.toInt(), fg = 0xFFE4E4E7.toInt()) {
            finish()
        }
        val title = TextView(this).apply {
            text = "框选与标注"
            setTextColor(0xFFF4F4F5.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            gravity = Gravity.CENTER
        }
        val sendBtn = pillButton("添加到 Vibex", bg = 0xFF3B82F6.toInt(), fg = Color.WHITE) {
            exportAndAttach()
        }

        bar.addView(cancelBtn)
        bar.addView(
            title,
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f),
        )
        bar.addView(sendBtn)
        return bar
    }

    private fun buildBottomToolbar(): View {
        val container = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(0xFF111114.toInt())
            setPadding(dp(10), dp(8), dp(10), dp(12))
        }

        val scroll = HorizontalScrollView(this).apply {
            isHorizontalScrollBarEnabled = false
        }
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }

        for (tool in Tool.values()) {
            val btn = pillButton(tool.label, bg = 0xFF27272A.toInt(), fg = 0xFFE4E4E7.toInt()) {
                activeTool = tool
                canvasView.tool = tool
                refreshToolSelection()
            }
            toolButtons[tool] = btn
            row.addView(btn, marginEndParams(dp(6)))
        }

        val swatch = View(this).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(palette[colorIndex])
                setStroke(dp(2), Color.WHITE)
            }
            setOnClickListener {
                colorIndex = (colorIndex + 1) % palette.size
                canvasView.strokeColor = palette[colorIndex]
                (background as? GradientDrawable)?.setColor(palette[colorIndex])
            }
        }
        colorChip = swatch
        row.addView(swatch, LinearLayout.LayoutParams(dp(28), dp(28)).apply {
            marginStart = dp(4)
            marginEnd = dp(8)
        })

        val undoBtn = pillButton("撤销", bg = 0xFF27272A.toInt(), fg = 0xFFA1A1AA.toInt()) {
            canvasView.undo()
        }
        val resetBtn = pillButton("原图", bg = 0xFF27272A.toInt(), fg = 0xFFA1A1AA.toInt()) {
            canvasView.resetAll()
        }
        row.addView(undoBtn, marginEndParams(dp(6)))
        row.addView(resetBtn)

        scroll.addView(row)
        container.addView(scroll)
        return container
    }

    private fun refreshToolSelection() {
        for ((tool, view) in toolButtons) {
            val active = tool == activeTool
            (view.background as? GradientDrawable)?.setColor(
                if (active) 0xFF3B82F6.toInt() else 0xFF27272A.toInt()
            )
            view.setTextColor(if (active) Color.WHITE else 0xFFD4D4D8.toInt())
        }
    }

    private fun promptForText(normX: Float, normY: Float) {
        val input = EditText(this).apply {
            hint = "输入标注文字"
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
            setSingleLine(true)
        }
        AlertDialog.Builder(this)
            .setTitle("添加文字标注")
            .setView(input)
            .setPositiveButton("确定") { _, _ ->
                val label = input.text?.toString()?.trim().orEmpty()
                if (label.isNotEmpty()) {
                    canvasView.addTextLabel(normX, normY, label)
                }
            }
            .setNegativeButton("取消", null)
            .show()
    }

    private fun exportAndAttach() {
        val rendered = canvasView.renderFinalBitmap()
        if (rendered == null) {
            Toast.makeText(this, "导出截图失败", Toast.LENGTH_SHORT).show()
            return
        }
        try {
            val dir = File(cacheDir, STAGING_DIR)
            if (!dir.exists()) dir.mkdirs()
            val filename = "annotated-${System.currentTimeMillis()}.jpg"
            val outFile = File(dir, filename)
            FileOutputStream(outFile).use { stream ->
                rendered.compress(Bitmap.CompressFormat.JPEG, 90, stream)
                stream.flush()
            }
            rendered.recycle()

            ShareIntakeHelper.deliverStagedFiles(
                listOf(
                    ShareIntakeHelper.StagedFile(
                        path = outFile.absolutePath,
                        label = filename,
                        mimeType = "image/jpeg",
                    )
                )
            )
            CapsuleOverlayController.bringVibexToFront(this)
            finish()
        } catch (err: Exception) {
            rendered.recycle()
            Toast.makeText(this, "保存失败: ${err.message}", Toast.LENGTH_SHORT).show()
        }
    }

    private fun pillButton(label: String, bg: Int, fg: Int, onClick: () -> Unit): TextView {
        return TextView(this).apply {
            text = label
            setTextColor(fg)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(dp(12), dp(7), dp(12), dp(7))
            background = GradientDrawable().apply {
                cornerRadius = dp(18).toFloat()
                setColor(bg)
            }
            setOnClickListener { onClick() }
        }
    }

    private fun marginEndParams(endPx: Int): LinearLayout.LayoutParams =
        LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT,
            ViewGroup.LayoutParams.WRAP_CONTENT,
        ).apply { marginEnd = endPx }

    private fun dp(value: Int): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            resources.displayMetrics,
        ).toInt()

    // -------------------------------------------------------------------------
    // Interactive crop + annotation canvas
    // -------------------------------------------------------------------------

    private sealed class Annotation {
        data class RectMark(val rect: RectF, val color: Int) : Annotation()
        data class ArrowMark(val start: PointF, val end: PointF, val color: Int) : Annotation()
        data class FreehandMark(val points: List<PointF>, val color: Int) : Annotation()
        data class MosaicMark(val rect: RectF) : Annotation()
        data class TextMark(val pos: PointF, val label: String, val color: Int) : Annotation()
    }

    private inner class AnnotateCanvasView(
        context: Context,
        private val bitmap: Bitmap,
        private val onRequestText: (Float, Float) -> Unit,
    ) : View(context) {

        var tool: Tool = Tool.CROP
        var strokeColor: Int = palette[0]

        // Image display bounds inside this view
        private val imageRect = RectF()

        // Crop rectangle in normalized [0..1] bitmap coordinates
        private val cropNorm = RectF(0f, 0f, 1f, 1f)

        private val annotations = ArrayList<Annotation>()
        private var draftAnnotation: Annotation? = null
        private var freehandPoints = ArrayList<PointF>()
        private var startPoint: PointF? = null

        // Crop drag handle state: 0=none, 1=TL, 2=TR, 3=BL, 4=BR, 5=move
        private var cropDragMode = 0
        private var lastTouchX = 0f
        private var lastTouchY = 0f

        private val maskPaint = Paint().apply {
            color = 0xAA000000.toInt()
            style = Paint.Style.FILL
        }
        private val cropBorderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.WHITE
            style = Paint.Style.STROKE
            strokeWidth = dp(2).toFloat()
        }
        private val handlePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = 0xFF3B82F6.toInt()
            style = Paint.Style.FILL
        }
        private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
        }
        private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.WHITE
            textAlign = Paint.Align.LEFT
        }
        private val mosaicPreviewPaint = Paint().apply {
            color = 0xCC18181B.toInt()
            style = Paint.Style.FILL
        }

        fun addTextLabel(normX: Float, normY: Float, label: String) {
            annotations.add(Annotation.TextMark(PointF(normX, normY), label, strokeColor))
            invalidate()
        }

        fun undo() {
            if (annotations.isNotEmpty()) {
                annotations.removeAt(annotations.lastIndex)
                invalidate()
            }
        }

        fun resetAll() {
            annotations.clear()
            draftAnnotation = null
            cropNorm.set(0f, 0f, 1f, 1f)
            invalidate()
        }

        override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
            super.onSizeChanged(w, h, oldw, oldh)
            computeImageRect(w.toFloat(), h.toFloat())
        }

        private fun computeImageRect(vw: Float, vh: Float) {
            val pad = dp(12).toFloat()
            val availW = max(1f, vw - pad * 2f)
            val availH = max(1f, vh - pad * 2f)
            val scale = min(availW / bitmap.width.toFloat(), availH / bitmap.height.toFloat())
            val dw = bitmap.width * scale
            val dh = bitmap.height * scale
            val left = (vw - dw) / 2f
            val top = (vh - dh) / 2f
            imageRect.set(left, top, left + dw, top + dh)
        }

        private fun toNorm(vx: Float, vy: Float): PointF {
            val nx = ((vx - imageRect.left) / max(1f, imageRect.width())).coerceIn(0f, 1f)
            val ny = ((vy - imageRect.top) / max(1f, imageRect.height())).coerceIn(0f, 1f)
            return PointF(nx, ny)
        }

        private fun fromNormX(nx: Float): Float = imageRect.left + nx * imageRect.width()
        private fun fromNormY(ny: Float): Float = imageRect.top + ny * imageRect.height()

        private fun cropViewRect(): RectF = RectF(
            fromNormX(cropNorm.left),
            fromNormY(cropNorm.top),
            fromNormX(cropNorm.right),
            fromNormY(cropNorm.bottom),
        )

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            if (imageRect.isEmpty) {
                computeImageRect(width.toFloat(), height.toFloat())
            }
            canvas.drawBitmap(bitmap, null, imageRect, null)

            for (mark in annotations) {
                drawAnnotation(canvas, mark, imageRect, forExport = false)
            }
            draftAnnotation?.let {
                drawAnnotation(canvas, it, imageRect, forExport = false)
            }

            // Draw dimmed mask outside crop rect
            val cr = cropViewRect()
            canvas.drawRect(imageRect.left, imageRect.top, imageRect.right, cr.top, maskPaint)
            canvas.drawRect(imageRect.left, cr.bottom, imageRect.right, imageRect.bottom, maskPaint)
            canvas.drawRect(imageRect.left, cr.top, cr.left, cr.bottom, maskPaint)
            canvas.drawRect(cr.right, cr.top, imageRect.right, cr.bottom, maskPaint)

            canvas.drawRect(cr, cropBorderPaint)
            if (tool == Tool.CROP) {
                val r = dp(8).toFloat()
                canvas.drawCircle(cr.left, cr.top, r, handlePaint)
                canvas.drawCircle(cr.right, cr.top, r, handlePaint)
                canvas.drawCircle(cr.left, cr.bottom, r, handlePaint)
                canvas.drawCircle(cr.right, cr.bottom, r, handlePaint)
            }
        }

        override fun onTouchEvent(event: MotionEvent): Boolean {
            val x = event.x
            val y = event.y
            when (tool) {
                Tool.CROP -> return handleCropTouch(event, x, y)
                Tool.TEXT -> {
                    if (event.action == MotionEvent.ACTION_UP && imageRect.contains(x, y)) {
                        val p = toNorm(x, y)
                        onRequestText(p.x, p.y)
                    }
                    return true
                }
                else -> return handleDrawTouch(event, x, y)
            }
        }

        private fun handleCropTouch(event: MotionEvent, x: Float, y: Float): Boolean {
            val cr = cropViewRect()
            val slop = dp(28).toFloat()
            when (event.action) {
                MotionEvent.ACTION_DOWN -> {
                    cropDragMode = when {
                        hypot(x - cr.left, y - cr.top) <= slop -> 1
                        hypot(x - cr.right, y - cr.top) <= slop -> 2
                        hypot(x - cr.left, y - cr.bottom) <= slop -> 3
                        hypot(x - cr.right, y - cr.bottom) <= slop -> 4
                        cr.contains(x, y) -> 5
                        else -> 0
                    }
                    lastTouchX = x
                    lastTouchY = y
                    return true
                }
                MotionEvent.ACTION_MOVE -> {
                    if (cropDragMode == 0) return true
                    val dx = (x - lastTouchX) / max(1f, imageRect.width())
                    val dy = (y - lastTouchY) / max(1f, imageRect.height())
                    lastTouchX = x
                    lastTouchY = y
                    val minSize = 0.08f
                    when (cropDragMode) {
                        1 -> {
                            cropNorm.left = (cropNorm.left + dx).coerceIn(0f, cropNorm.right - minSize)
                            cropNorm.top = (cropNorm.top + dy).coerceIn(0f, cropNorm.bottom - minSize)
                        }
                        2 -> {
                            cropNorm.right = (cropNorm.right + dx).coerceIn(cropNorm.left + minSize, 1f)
                            cropNorm.top = (cropNorm.top + dy).coerceIn(0f, cropNorm.bottom - minSize)
                        }
                        3 -> {
                            cropNorm.left = (cropNorm.left + dx).coerceIn(0f, cropNorm.right - minSize)
                            cropNorm.bottom = (cropNorm.bottom + dy).coerceIn(cropNorm.top + minSize, 1f)
                        }
                        4 -> {
                            cropNorm.right = (cropNorm.right + dx).coerceIn(cropNorm.left + minSize, 1f)
                            cropNorm.bottom = (cropNorm.bottom + dy).coerceIn(cropNorm.top + minSize, 1f)
                        }
                        5 -> {
                            val w = cropNorm.width()
                            val h = cropNorm.height()
                            val nl = (cropNorm.left + dx).coerceIn(0f, 1f - w)
                            val nt = (cropNorm.top + dy).coerceIn(0f, 1f - h)
                            cropNorm.set(nl, nt, nl + w, nt + h)
                        }
                    }
                    invalidate()
                    return true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    cropDragMode = 0
                    return true
                }
            }
            return super.onTouchEvent(event)
        }

        private fun handleDrawTouch(event: MotionEvent, x: Float, y: Float): Boolean {
            val pt = toNorm(x, y)
            when (event.action) {
                MotionEvent.ACTION_DOWN -> {
                    startPoint = pt
                    if (tool == Tool.FREEHAND) {
                        freehandPoints = ArrayList<PointF>().apply { add(pt) }
                        draftAnnotation = Annotation.FreehandMark(freehandPoints.toList(), strokeColor)
                    }
                    return true
                }
                MotionEvent.ACTION_MOVE -> {
                    val start = startPoint ?: return true
                    draftAnnotation = when (tool) {
                        Tool.RECT -> Annotation.RectMark(orderedRect(start, pt), strokeColor)
                        Tool.ARROW -> Annotation.ArrowMark(start, pt, strokeColor)
                        Tool.MOSAIC -> Annotation.MosaicMark(orderedRect(start, pt))
                        Tool.FREEHAND -> {
                            freehandPoints.add(pt)
                            Annotation.FreehandMark(freehandPoints.toList(), strokeColor)
                        }
                        else -> null
                    }
                    invalidate()
                    return true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    draftAnnotation?.let { annotations.add(it) }
                    draftAnnotation = null
                    startPoint = null
                    freehandPoints.clear()
                    invalidate()
                    return true
                }
            }
            return super.onTouchEvent(event)
        }

        private fun orderedRect(a: PointF, b: PointF): RectF =
            RectF(min(a.x, b.x), min(a.y, b.y), max(a.x, b.x), max(a.y, b.y))

        private fun drawAnnotation(
            canvas: Canvas,
            mark: Annotation,
            bounds: RectF,
            forExport: Boolean,
        ) {
            val strokeW = (bounds.width() * 0.008f).coerceAtLeast(3f)
            when (mark) {
                is Annotation.RectMark -> {
                    strokePaint.color = mark.color
                    strokePaint.strokeWidth = strokeW
                    val r = RectF(
                        bounds.left + mark.rect.left * bounds.width(),
                        bounds.top + mark.rect.top * bounds.height(),
                        bounds.left + mark.rect.right * bounds.width(),
                        bounds.top + mark.rect.bottom * bounds.height(),
                    )
                    canvas.drawRoundRect(r, strokeW, strokeW, strokePaint)
                }
                is Annotation.ArrowMark -> {
                    strokePaint.color = mark.color
                    strokePaint.strokeWidth = strokeW
                    val sx = bounds.left + mark.start.x * bounds.width()
                    val sy = bounds.top + mark.start.y * bounds.height()
                    val ex = bounds.left + mark.end.x * bounds.width()
                    val ey = bounds.top + mark.end.y * bounds.height()
                    canvas.drawLine(sx, sy, ex, ey, strokePaint)
                    val angle = atan2((ey - sy).toDouble(), (ex - sx).toDouble())
                    val headLen = strokeW * 4.5f
                    val spread = Math.toRadians(28.0)
                    val x1 = (ex - headLen * cos(angle - spread)).toFloat()
                    val y1 = (ey - headLen * sin(angle - spread)).toFloat()
                    val x2 = (ex - headLen * cos(angle + spread)).toFloat()
                    val y2 = (ey - headLen * sin(angle + spread)).toFloat()
                    canvas.drawLine(ex, ey, x1, y1, strokePaint)
                    canvas.drawLine(ex, ey, x2, y2, strokePaint)
                }
                is Annotation.FreehandMark -> {
                    if (mark.points.size < 2) return
                    strokePaint.color = mark.color
                    strokePaint.strokeWidth = strokeW
                    val path = Path()
                    val first = mark.points.first()
                    path.moveTo(
                        bounds.left + first.x * bounds.width(),
                        bounds.top + first.y * bounds.height(),
                    )
                    for (i in 1 until mark.points.size) {
                        val p = mark.points[i]
                        path.lineTo(
                            bounds.left + p.x * bounds.width(),
                            bounds.top + p.y * bounds.height(),
                        )
                    }
                    canvas.drawPath(path, strokePaint)
                }
                is Annotation.MosaicMark -> {
                    val r = RectF(
                        bounds.left + mark.rect.left * bounds.width(),
                        bounds.top + mark.rect.top * bounds.height(),
                        bounds.left + mark.rect.right * bounds.width(),
                        bounds.top + mark.rect.bottom * bounds.height(),
                    )
                    if (!forExport) {
                        canvas.drawRect(r, mosaicPreviewPaint)
                    } else {
                        drawPixelatedRegion(canvas, bitmap, mark.rect, bounds)
                    }
                }
                is Annotation.TextMark -> {
                    val tx = bounds.left + mark.pos.x * bounds.width()
                    val ty = bounds.top + mark.pos.y * bounds.height()
                    textPaint.textSize = (bounds.width() * 0.042f).coerceIn(22f, 54f)
                    val textW = textPaint.measureText(mark.label)
                    val fm = textPaint.fontMetrics
                    val padH = textPaint.textSize * 0.35f
                    val padV = textPaint.textSize * 0.22f
                    val bgRect = RectF(
                        tx - padH,
                        ty + fm.top - padV,
                        tx + textW + padH,
                        ty + fm.bottom + padV,
                    )
                    fillPaint.color = mark.color
                    canvas.drawRoundRect(bgRect, padH, padH, fillPaint)
                    textPaint.color = if (mark.color == Color.WHITE) Color.BLACK else Color.WHITE
                    canvas.drawText(mark.label, tx, ty, textPaint)
                }
            }
        }

        private fun drawPixelatedRegion(
            canvas: Canvas,
            src: Bitmap,
            normRect: RectF,
            bounds: RectF,
        ) {
            val left = (normRect.left * src.width).toInt().coerceIn(0, src.width - 1)
            val top = (normRect.top * src.height).toInt().coerceIn(0, src.height - 1)
            val right = (normRect.right * src.width).toInt().coerceIn(left + 1, src.width)
            val bottom = (normRect.bottom * src.height).toInt().coerceIn(top + 1, src.height)
            val blockSize = max(12, min(src.width, src.height) / 36)
            val cellPaint = Paint().apply { style = Paint.Style.FILL }
            var y = top
            while (y < bottom) {
                var x = left
                while (x < right) {
                    val sampleX = min(x + blockSize / 2, src.width - 1)
                    val sampleY = min(y + blockSize / 2, src.height - 1)
                    cellPaint.color = src.getPixel(sampleX, sampleY)
                    val dst = RectF(
                        bounds.left + (x.toFloat() / src.width) * bounds.width(),
                        bounds.top + (y.toFloat() / src.height) * bounds.height(),
                        bounds.left + (min(x + blockSize, right).toFloat() / src.width) * bounds.width(),
                        bounds.top + (min(y + blockSize, bottom).toFloat() / src.height) * bounds.height(),
                    )
                    canvas.drawRect(dst, cellPaint)
                    x += blockSize
                }
                y += blockSize
            }
        }

        fun renderFinalBitmap(): Bitmap? {
            return try {
                val annotated = bitmap.copy(Bitmap.Config.ARGB_8888, true)
                val fullCanvas = Canvas(annotated)
                val fullBounds = RectF(0f, 0f, annotated.width.toFloat(), annotated.height.toFloat())
                for (mark in annotations) {
                    drawAnnotation(fullCanvas, mark, fullBounds, forExport = true)
                }

                val cx = (cropNorm.left * annotated.width).toInt().coerceIn(0, annotated.width - 1)
                val cy = (cropNorm.top * annotated.height).toInt().coerceIn(0, annotated.height - 1)
                val cw = ((cropNorm.width() * annotated.width).toInt())
                    .coerceIn(1, annotated.width - cx)
                val ch = ((cropNorm.height() * annotated.height).toInt())
                    .coerceIn(1, annotated.height - cy)

                if (cx == 0 && cy == 0 && cw == annotated.width && ch == annotated.height) {
                    annotated
                } else {
                    val cropped = Bitmap.createBitmap(annotated, cx, cy, cw, ch)
                    annotated.recycle()
                    cropped
                }
            } catch (_: Throwable) {
                null
            }
        }
    }
}
