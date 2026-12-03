package ai.vibex.mobile.vscreen.ui

import ai.vibex.mobile.vscreen.a11y.VScreenAccessibilityService
import ai.vibex.mobile.vscreen.core.VScreenEngine
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.RectF
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.text.TextUtils
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Pure native Android View floating overlay for watching and supervising the
 * AI's virtual display in real time.
 *
 * Key UX guarantees:
 * - Adaptive window type: prefers `TYPE_ACCESSIBILITY_OVERLAY` (via
 *   [VScreenAccessibilityService]) when available, else falls back to
 *   `TYPE_APPLICATION_OVERLAY` (`Settings.canDrawOverlays`).
 * - Maintains a 1×1 transparent keep-alive window while active.
 * - Semantic border color:
 *   - Blue (`#3B82F6`): AI active
 *   - Amber (`#F59E0B`): AI thinking
 *   - Green (`#10B981`): User takeover (direct touch forwarded to virtual display)
 *   - Red (`#EF4444`): User stopped
 * - Live AI tap ripples and swipe trails painted on the preview canvas.
 * - 0.5s long-press on preview triggers haptic feedback + instant `USER_TAKEOVER`.
 * - Red 1-tap Stop AI button triggers instant `USER_STOPPED` hard lock.
 * - Dragging to left/right screen edge docks into a compact pill; tapping expands.
 * - Pinch-to-resize adjusts preview card width smoothly.
 */
object VScreenOverlay {
    private const val TAG = "VibexVScreenOverlay"
    private const val LONG_PRESS_TAKEOVER_MS = 500L

    private val mainHandler = Handler(Looper.getMainLooper())
    private var appContext: Context? = null
    private var windowManager: WindowManager? = null
    private var keepAliveView: View? = null
    private var rootContainer: FrameLayout? = null
    private var layoutParams: WindowManager.LayoutParams? = null
    private var previewCanvas: PreviewCanvasView? = null
    private var titleLabel: TextView? = null
    private var statusDot: View? = null
    private var stopButton: TextView? = null
    private var fullscreenButton: TextView? = null
    private var takeoverBar: LinearLayout? = null
    private var cardShell: LinearLayout? = null
    private var collapsedPill: TextView? = null
    private var isShown = false
    private var isDocked = false
    private var cardWidthPx = 0
    private var cardAspect = 16f / 9f

    private val engineListener = object : VScreenEngine.Listener {
        override fun onFrameUpdated(bitmap: Bitmap) {
            mainHandler.post {
                previewCanvas?.updateFrame(bitmap)
            }
        }

        override fun onStateChanged(
            state: VScreenEngine.ControlState,
            foregroundApp: String?,
            displayId: Int,
        ) {
            mainHandler.post {
                if (state == VScreenEngine.ControlState.IDLE || displayId <= 0) {
                    hide()
                } else {
                    appContext?.let { show(it) }
                    applyVisualState(state, foregroundApp)
                }
            }
        }

        override fun onAiIndicator(indicator: VScreenEngine.AiIndicator) {
            mainHandler.post {
                previewCanvas?.pushIndicator(indicator)
            }
        }

        override fun onDisplayClosed(reason: String) {
            mainHandler.post { hide() }
        }
    }

    fun attach(context: Context) {
        appContext = context.applicationContext
        VScreenEngine.addListener(engineListener)
    }

    fun detach() {
        VScreenEngine.removeListener(engineListener)
        mainHandler.post { hide() }
    }

    fun show(context: Context) {
        appContext = context.applicationContext
        if (Looper.myLooper() != Looper.getMainLooper()) {
            mainHandler.post { show(context) }
            return
        }
        if (isShown) {
            applyVisualState(
                VScreenEngine.getControlState(),
                VScreenEngine.getForegroundLabel() ?: VScreenEngine.getForegroundPackage(),
            )
            return
        }

        val (hostCtx, windowType) = resolveWindowHost(context.applicationContext) ?: run {
            Log.w(TAG, "Overlay permission unavailable; skipping floating preview")
            return
        }
        val wm = hostCtx.getSystemService(Context.WINDOW_SERVICE) as? WindowManager ?: return
        windowManager = wm

        val metrics = hostCtx.resources.displayMetrics
        val (dw, dh) = VScreenEngine.getDisplaySize()
        cardAspect = if (dw > 0 && dh > 0) dh.toFloat() / dw.toFloat() else (16f / 9f)
        cardWidthPx = (metrics.widthPixels * 0.38f).roundToInt().coerceIn(dp(hostCtx, 132), dp(hostCtx, 220))

        // 1×1 transparent keep-alive window so process stays foreground-visible on OEMs
        val keepAlive = View(hostCtx)
        val kaParams = WindowManager.LayoutParams(
            1,
            1,
            windowType,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = 0
            y = 0
        }
        try {
            wm.addView(keepAlive, kaParams)
            keepAliveView = keepAlive
        } catch (t: Throwable) {
            Log.w(TAG, "Keep-alive overlay add failed", t)
        }

        val container = buildOverlayViews(hostCtx, wm)
        val lp = WindowManager.LayoutParams(
            cardWidthPx,
            WindowManager.LayoutParams.WRAP_CONTENT,
            windowType,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS or
                WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = metrics.widthPixels - cardWidthPx - dp(hostCtx, 12)
            y = dp(hostCtx, 96)
        }

        try {
            wm.addView(container, lp)
            rootContainer = container
            layoutParams = lp
            isShown = true
            isDocked = false
            VScreenEngine.getLatestFrame()?.let { previewCanvas?.updateFrame(it) }
            applyVisualState(
                VScreenEngine.getControlState(),
                VScreenEngine.getForegroundLabel() ?: VScreenEngine.getForegroundPackage(),
            )
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to attach floating overlay", t)
            hide()
        }
    }

    fun hide() {
        if (Looper.myLooper() != Looper.getMainLooper()) {
            mainHandler.post { hide() }
            return
        }
        val wm = windowManager
        if (wm != null) {
            rootContainer?.let {
                try {
                    wm.removeViewImmediate(it)
                } catch (_: Throwable) {
                }
            }
            keepAliveView?.let {
                try {
                    wm.removeViewImmediate(it)
                } catch (_: Throwable) {
                }
            }
        }
        rootContainer = null
        keepAliveView = null
        layoutParams = null
        previewCanvas = null
        titleLabel = null
        statusDot = null
        stopButton = null
        fullscreenButton = null
        takeoverBar = null
        cardShell = null
        collapsedPill = null
        isShown = false
        isDocked = false
    }

    fun openFullscreen(context: Context) {
        val intent = Intent(context.applicationContext, VScreenFullscreenActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        }
        try {
            context.applicationContext.startActivity(intent)
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to open VScreenFullscreenActivity", t)
        }
    }

    private fun resolveWindowHost(app: Context): Pair<Context, Int>? {
        val a11y = VScreenAccessibilityService.instance
        if (a11y != null) {
            return Pair(a11y, WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY)
        }
        if (Settings.canDrawOverlays(app)) {
            val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
            } else {
                @Suppress("DEPRECATION")
                WindowManager.LayoutParams.TYPE_PHONE
            }
            return Pair(app, type)
        }
        return null
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun buildOverlayViews(ctx: Context, wm: WindowManager): FrameLayout {
        val root = FrameLayout(ctx)

        // Expanded floating card
        val shell = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            elevation = dp(ctx, 8).toFloat()
            clipToOutline = true
        }

        // Top control header
        val header = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(ctx, 8), dp(ctx, 6), dp(ctx, 6), dp(ctx, 6))
            setBackgroundColor(Color.parseColor("#E614181F"))
        }

        val dot = View(ctx).apply {
            layoutParams = LinearLayout.LayoutParams(dp(ctx, 8), dp(ctx, 8)).apply {
                marginEnd = dp(ctx, 6)
            }
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(Color.parseColor("#3B82F6"))
            }
        }
        statusDot = dot
        header.addView(dot)

        val title = TextView(ctx).apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            text = "Vibex AI"
        }
        titleLabel = title
        header.addView(title)

        val fsBtn = TextView(ctx).apply {
            text = "⤢"
            setTextColor(Color.parseColor("#CBD5E1"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(dp(ctx, 6), dp(ctx, 2), dp(ctx, 6), dp(ctx, 2))
            setOnClickListener { openFullscreen(ctx) }
        }
        fullscreenButton = fsBtn
        header.addView(fsBtn)

        val stopBtn = TextView(ctx).apply {
            text = "■"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(dp(ctx, 7), dp(ctx, 2), dp(ctx, 7), dp(ctx, 2))
            background = GradientDrawable().apply {
                cornerRadius = dp(ctx, 6).toFloat()
                setColor(Color.parseColor("#DC2626"))
            }
            setOnClickListener {
                performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                VScreenEngine.userStop("overlay_stop_button")
            }
        }
        stopButton = stopBtn
        header.addView(stopBtn)

        // Dragging on header moves card or docks to edge
        attachDragHandler(ctx, wm, header, root)
        shell.addView(header)

        // Live preview canvas
        val previewHeight = (cardWidthPx * cardAspect).roundToInt().coerceIn(dp(ctx, 180), dp(ctx, 360))
        val canvas = PreviewCanvasView(ctx).apply {
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                previewHeight,
            )
        }
        previewCanvas = canvas
        attachPreviewInteractions(ctx, wm, canvas, root)
        shell.addView(canvas)

        // Bottom takeover bar (visible in USER_TAKEOVER or USER_STOPPED)
        val bottomBar = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            setPadding(dp(ctx, 6), dp(ctx, 5), dp(ctx, 6), dp(ctx, 5))
            setBackgroundColor(Color.parseColor("#E614181F"))
            visibility = View.GONE
        }
        val returnBtn = TextView(ctx).apply {
            text = "交回 AI"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(dp(ctx, 10), dp(ctx, 4), dp(ctx, 10), dp(ctx, 4))
            background = GradientDrawable().apply {
                cornerRadius = dp(ctx, 6).toFloat()
                setColor(Color.parseColor("#10B981"))
            }
            setOnClickListener {
                VScreenEngine.requestReturnToAi(ctx)
            }
        }
        val closeBtn = TextView(ctx).apply {
            text = "关闭"
            setTextColor(Color.parseColor("#CBD5E1"))
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
            setPadding(dp(ctx, 10), dp(ctx, 4), dp(ctx, 10), dp(ctx, 4))
            setOnClickListener {
                VScreenEngine.destroySession("overlay_closed")
            }
        }
        bottomBar.addView(returnBtn)
        bottomBar.addView(closeBtn)
        takeoverBar = bottomBar
        shell.addView(bottomBar)

        cardShell = shell
        root.addView(
            shell,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
            ),
        )

        // Edge-docked collapsed pill
        val pill = TextView(ctx).apply {
            text = "AI"
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            gravity = Gravity.CENTER
            setPadding(dp(ctx, 10), dp(ctx, 10), dp(ctx, 10), dp(ctx, 10))
            background = GradientDrawable().apply {
                cornerRadius = dp(ctx, 18).toFloat()
                setColor(Color.parseColor("#E61E293B"))
                setStroke(dp(ctx, 2), Color.parseColor("#3B82F6"))
            }
            visibility = View.GONE
            setOnClickListener { setDocked(ctx, wm, false) }
        }
        collapsedPill = pill
        root.addView(
            pill,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
            ),
        )

        return root
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun attachDragHandler(ctx: Context, wm: WindowManager, handle: View, root: View) {
        var startX = 0
        var startY = 0
        var touchX = 0f
        var touchY = 0f
        var dragging = false

        handle.setOnTouchListener { _, event ->
            val lp = layoutParams ?: return@setOnTouchListener false
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    startX = lp.x
                    startY = lp.y
                    touchX = event.rawX
                    touchY = event.rawY
                    dragging = false
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = (event.rawX - touchX).roundToInt()
                    val dy = (event.rawY - touchY).roundToInt()
                    if (abs(dx) > 8 || abs(dy) > 8) dragging = true
                    if (dragging) {
                        lp.x = startX + dx
                        lp.y = max(dp(ctx, 24), startY + dy)
                        safeUpdateViewLayout(wm, root, lp)
                    }
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    if (dragging) {
                        val screenW = ctx.resources.displayMetrics.widthPixels
                        val marginDock = dp(ctx, 28)
                        if (lp.x < -marginDock || lp.x + cardWidthPx > screenW + marginDock) {
                            setDocked(ctx, wm, true)
                        } else {
                            lp.x = lp.x.coerceIn(dp(ctx, 6), max(dp(ctx, 6), screenW - cardWidthPx - dp(ctx, 6)))
                            safeUpdateViewLayout(wm, root, lp)
                        }
                    }
                    true
                }
                else -> false
            }
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun attachPreviewInteractions(
        ctx: Context,
        wm: WindowManager,
        canvas: PreviewCanvasView,
        root: View,
    ) {
        val scaleDetector = ScaleGestureDetector(
            ctx,
            object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
                override fun onScale(detector: ScaleGestureDetector): Boolean {
                    val lp = layoutParams ?: return false
                    val screenW = ctx.resources.displayMetrics.widthPixels
                    val minW = dp(ctx, 116)
                    val maxW = (screenW * 0.72f).roundToInt()
                    val nextW = (cardWidthPx * detector.scaleFactor).roundToInt().coerceIn(minW, maxW)
                    if (nextW != cardWidthPx) {
                        cardWidthPx = nextW
                        lp.width = nextW
                        canvas.layoutParams = (canvas.layoutParams as LinearLayout.LayoutParams).apply {
                            height = (nextW * cardAspect).roundToInt().coerceIn(dp(ctx, 160), dp(ctx, 520))
                        }
                        safeUpdateViewLayout(wm, root, lp)
                    }
                    return true
                }
            },
        )

        var downTime = 0L
        var longPressTriggered = false
        val longPressRunnable = Runnable {
            longPressTriggered = true
            canvas.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
            VScreenEngine.userTakeover()
        }

        canvas.setOnTouchListener { v, event ->
            scaleDetector.onTouchEvent(event)
            if (scaleDetector.isInProgress) {
                mainHandler.removeCallbacks(longPressRunnable)
                return@setOnTouchListener true
            }

            val state = VScreenEngine.getControlState()
            if (state == VScreenEngine.ControlState.USER_TAKEOVER || VScreenEngine.isSelfTestActive()) {
                val nx = if (v.width > 0) event.x / v.width.toFloat() else 0f
                val ny = if (v.height > 0) event.y / v.height.toFloat() else 0f
                if (event.actionMasked == MotionEvent.ACTION_DOWN) {
                    downTime = event.downTime
                }
                VScreenEngine.forwardUserTouch(event.action, nx, ny, downTime, event.eventTime)
                return@setOnTouchListener true
            }

            // In AI_ACTIVE / AI_THINKING, 0.5s long press triggers USER_TAKEOVER
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    longPressTriggered = false
                    mainHandler.removeCallbacks(longPressRunnable)
                    mainHandler.postDelayed(longPressRunnable, LONG_PRESS_TAKEOVER_MS)
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    mainHandler.removeCallbacks(longPressRunnable)
                    longPressTriggered
                }
                else -> true
            }
        }
    }

    private fun setDocked(ctx: Context, wm: WindowManager, docked: Boolean) {
        val lp = layoutParams ?: return
        val root = rootContainer ?: return
        isDocked = docked
        val screenW = ctx.resources.displayMetrics.widthPixels
        if (docked) {
            cardShell?.visibility = View.GONE
            collapsedPill?.visibility = View.VISIBLE
            lp.width = WindowManager.LayoutParams.WRAP_CONTENT
            lp.x = if (lp.x + cardWidthPx / 2 < screenW / 2) dp(ctx, 4) else screenW - dp(ctx, 48)
        } else {
            collapsedPill?.visibility = View.GONE
            cardShell?.visibility = View.VISIBLE
            lp.width = cardWidthPx
            lp.x = lp.x.coerceIn(dp(ctx, 8), max(dp(ctx, 8), screenW - cardWidthPx - dp(ctx, 8)))
        }
        safeUpdateViewLayout(wm, root, lp)
    }

    private fun applyVisualState(state: VScreenEngine.ControlState, foregroundApp: String?) {
        val ctx = appContext ?: return
        val borderColor = when (state) {
            VScreenEngine.ControlState.AI_ACTIVE -> Color.parseColor("#3B82F6")
            VScreenEngine.ControlState.AI_THINKING -> Color.parseColor("#F59E0B")
            VScreenEngine.ControlState.USER_TAKEOVER -> Color.parseColor("#10B981")
            VScreenEngine.ControlState.USER_STOPPED -> Color.parseColor("#EF4444")
            VScreenEngine.ControlState.IDLE -> Color.parseColor("#64748B")
        }
        val stateBadge = when (state) {
            VScreenEngine.ControlState.AI_ACTIVE -> "AI 控制中"
            VScreenEngine.ControlState.AI_THINKING -> "AI 思考中"
            VScreenEngine.ControlState.USER_TAKEOVER -> "已接管"
            VScreenEngine.ControlState.USER_STOPPED -> "已急停"
            VScreenEngine.ControlState.IDLE -> "空闲"
        }
        val label = if (!foregroundApp.isNullOrBlank()) "$foregroundApp · $stateBadge" else stateBadge
        titleLabel?.text = label

        statusDot?.background = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(borderColor)
        }
        cardShell?.background = GradientDrawable().apply {
            cornerRadius = dp(ctx, 12).toFloat()
            setColor(Color.parseColor("#0F172A"))
            setStroke(dp(ctx, 2), borderColor)
        }
        collapsedPill?.background = GradientDrawable().apply {
            cornerRadius = dp(ctx, 18).toFloat()
            setColor(Color.parseColor("#E61E293B"))
            setStroke(dp(ctx, 2), borderColor)
        }
        takeoverBar?.visibility = when (state) {
            VScreenEngine.ControlState.USER_TAKEOVER,
            VScreenEngine.ControlState.USER_STOPPED -> View.VISIBLE
            else -> View.GONE
        }
    }

    private fun safeUpdateViewLayout(wm: WindowManager, view: View, lp: WindowManager.LayoutParams) {
        try {
            wm.updateViewLayout(view, lp)
        } catch (_: Throwable) {
        }
    }

    private fun dp(ctx: Context, value: Int): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            ctx.resources.displayMetrics,
        ).roundToInt()

    /**
     * Renders the virtual display bitmap plus animated AI tap ripples and swipe trails.
     */
    private class PreviewCanvasView(context: Context) : View(context) {
        private var bitmap: Bitmap? = null
        private var latestIndicator: VScreenEngine.AiIndicator? = null
        private val dstRect = RectF()
        private val framePaint = Paint(Paint.FILTER_BITMAP_FLAG)
        private val ripplePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.parseColor("#CC3B82F6")
            style = Paint.Style.STROKE
            strokeWidth = 6f
        }
        private val dotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.parseColor("#993B82F6")
            style = Paint.Style.FILL
        }

        fun updateFrame(frame: Bitmap) {
            bitmap = frame
            invalidate()
        }

        fun pushIndicator(indicator: VScreenEngine.AiIndicator) {
            latestIndicator = indicator
            invalidate()
            postDelayed({ invalidate() }, 700L)
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            canvas.drawColor(Color.parseColor("#0B0F17"))
            val bmp = bitmap
            if (bmp != null && !bmp.isRecycled) {
                dstRect.set(0f, 0f, width.toFloat(), height.toFloat())
                canvas.drawBitmap(bmp, null, dstRect, framePaint)
            }
            val ind = latestIndicator ?: return
            val age = System.currentTimeMillis() - ind.timestampMs
            if (age > 650L) {
                latestIndicator = null
                return
            }
            val (dw, dh) = VScreenEngine.getDisplaySize()
            if (dw <= 0 || dh <= 0) return
            val sx = width.toFloat() / dw.toFloat()
            val sy = height.toFloat() / dh.toFloat()
            val alpha = ((1f - age / 650f) * 220f).roundToInt().coerceIn(0, 220)
            ripplePaint.alpha = alpha
            dotPaint.alpha = min(alpha, 160)

            val x1 = ind.x1 * sx
            val y1 = ind.y1 * sy
            if (ind.kind == "swipe") {
                val x2 = ind.x2 * sx
                val y2 = ind.y2 * sy
                canvas.drawLine(x1, y1, x2, y2, ripplePaint)
                canvas.drawCircle(x2, y2, 10f, dotPaint)
            } else {
                val radius = 10f + (age / 650f) * 28f
                canvas.drawCircle(x1, y1, radius, ripplePaint)
                canvas.drawCircle(x1, y1, 7f, dotPaint)
            }
            postInvalidateOnAnimation()
        }
    }
}
