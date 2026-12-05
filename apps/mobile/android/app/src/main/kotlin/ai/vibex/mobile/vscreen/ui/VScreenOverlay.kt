package ai.vibex.mobile.vscreen.ui

import ai.vibex.mobile.vscreen.a11y.VScreenAccessibilityService
import ai.vibex.mobile.vscreen.core.VScreenEngine
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.DockSide
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.ResizeEdge
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.SavedPlacement
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.ScreenBounds
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.SizeSpec
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.WindowMode
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.WindowRect
import android.animation.Animator
import android.animation.AnimatorListenerAdapter
import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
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
import android.view.ViewConfiguration
import android.view.WindowManager
import android.view.animation.DecelerateInterpolator
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Pure native Android View floating overlay for watching and supervising the
 * AI's virtual display in real time.
 *
 * Window modes and interactions:
 * - Adaptive window type: prefers `TYPE_ACCESSIBILITY_OVERLAY` (via
 *   [VScreenAccessibilityService]) when available, else falls back to
 *   `TYPE_APPLICATION_OVERLAY` (`Settings.canDrawOverlays`).
 * - Maintains a 1×1 transparent keep-alive window while active.
 * - **Normal mode**: compact floating card with a slim top handle bar (`•••`).
 *   - Tap the top handle bar to open the popover action menu (Fullscreen,
 *     Takeover / Return to AI, Minimize to edge bubble, Stop AI, Close).
 *   - Drag the top handle bar to move the window; push into the left or right
 *     screen edge to collapse into an edge-docked floating bubble.
 *   - Drag any side/bottom edge or corner (or pinch with two fingers) to
 *     proportionally resize the preview.
 *   - Shrinking down to the minimum size automatically snaps the card to the
 *     nearest horizontal screen edge and enters **Mini mode**.
 * - **Mini mode**: compact edge-snapped preview with the top handle hidden.
 *   - Drag edges/corners to resize back up into Normal mode.
 *   - Drag the center to reposition (snapping to the nearest edge on release,
 *     or collapsing into a floating bubble when pushed into the screen edge).
 *   - Single-tap the center to expand back into Normal mode with the top
 *     handle restored.
 * - **Bubble mode**: translucent edge-docked pill clinging to the left or right
 *   screen edge. Tap to restore the preview window; drag vertically to slide
 *   along the edge.
 */
object VScreenOverlay {
    private const val TAG = "VibexVScreenOverlay"
    private const val LONG_PRESS_TAKEOVER_MS = 500L
    private const val SNAP_ANIM_DURATION_MS = 210L
    private const val BUBBLE_WIDTH_DP = 30
    private const val BUBBLE_HEIGHT_DP = 54

    private val mainHandler = Handler(Looper.getMainLooper())
    private var appContext: Context? = null
    private var hostContext: Context? = null
    private var windowManager: WindowManager? = null
    private var activeWindowType: Int = 0
    private var keepAliveView: View? = null
    private var rootContainer: FrameLayout? = null
    private var layoutParams: WindowManager.LayoutParams? = null
    private var cardContainer: OverlayCardContainer? = null
    private var cardShell: LinearLayout? = null
    private var topBar: FrameLayout? = null
    private var topStatusDot: View? = null
    private var previewCanvas: PreviewCanvasView? = null
    private var edgeBubble: EdgeBubbleView? = null
    private var menuBackdrop: FrameLayout? = null
    private var activeAnimator: ValueAnimator? = null

    private val fullscreenCoordinator = FullscreenOverlayCoordinator()
    private var isShown = false
    private var currentMode = WindowMode.NORMAL
    private var preBubbleMode = WindowMode.NORMAL
    private var dockSide = DockSide.RIGHT
    private var cardWidthPx = 0
    private var lastNormalWidthPx = 0
    private var currentControlState = VScreenEngine.ControlState.IDLE
    private var currentForegroundApp: String? = null
    private var sizeSpec: SizeSpec? = null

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
                if (state == VScreenEngine.ControlState.IDLE ||
                    displayId <= 0 ||
                    VScreenEngine.isHandedOffToMain()
                ) {
                    hide()
                } else {
                    appContext?.let { ensureShown(it, restoreIfBubbled = false) }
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
        mainHandler.post {
            fullscreenCoordinator.reset()
            detachOverlayViews()
        }
    }

    fun show(context: Context) {
        ensureShown(context, restoreIfBubbled = true)
    }

    private fun ensureShown(context: Context, restoreIfBubbled: Boolean) {
        appContext = context.applicationContext
        if (Looper.myLooper() != Looper.getMainLooper()) {
            mainHandler.post { ensureShown(context, restoreIfBubbled) }
            return
        }
        if (fullscreenCoordinator.isFullscreenActive) {
            fullscreenCoordinator.onOverlayShowSuppressed()
            applyVisualState(
                VScreenEngine.getControlState(),
                VScreenEngine.getForegroundLabel() ?: VScreenEngine.getForegroundPackage(),
            )
            return
        }
        if (isShown) {
            if (restoreIfBubbled && currentMode == WindowMode.BUBBLE) {
                val ctx = hostContext ?: context.applicationContext
                val wm = windowManager
                if (wm != null) {
                    restoreFromBubble(ctx, wm, forceNormal = true)
                }
            }
            applyVisualState(
                VScreenEngine.getControlState(),
                VScreenEngine.getForegroundLabel() ?: VScreenEngine.getForegroundPackage(),
            )
            return
        }

        val saved = fullscreenCoordinator.consumeSavedPlacement()
        val (hostCtx, windowType) = resolveWindowHost(context.applicationContext) ?: run {
            Log.w(TAG, "Overlay permission unavailable; skipping floating preview")
            return
        }
        val wm = hostCtx.getSystemService(Context.WINDOW_SERVICE) as? WindowManager ?: return
        hostContext = hostCtx
        windowManager = wm
        activeWindowType = windowType

        val screen = readScreenBounds(hostCtx)
        val (dw, dh) = VScreenEngine.getDisplaySize()
        val spec = VScreenOverlayGeometry.computeSizeSpec(screen, dw, dh)
        val initialRect = VScreenOverlayGeometry.resolveInitialNormalRect(saved, spec, screen)
        sizeSpec = spec
        cardWidthPx = initialRect.width
        lastNormalWidthPx = saved?.lastNormalWidthPx?.coerceIn(spec.minWidth, spec.maxWidth) ?: initialRect.width
        currentMode = WindowMode.NORMAL
        preBubbleMode = WindowMode.NORMAL
        dockSide = saved?.dockSide ?: DockSide.RIGHT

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

        val container = buildOverlayViews(hostCtx, wm, spec)
        val lp = WindowManager.LayoutParams(
            initialRect.width,
            initialRect.height,
            windowType,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS or
                WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = initialRect.x
            y = initialRect.y
        }

        try {
            wm.addView(container, lp)
            rootContainer = container
            layoutParams = lp
            isShown = true
            VScreenEngine.getLatestFrame()?.let { previewCanvas?.updateFrame(it) }
            applyVisualState(
                VScreenEngine.getControlState(),
                VScreenEngine.getForegroundLabel() ?: VScreenEngine.getForegroundPackage(),
            )
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to attach floating overlay", t)
            detachOverlayViews()
        }
    }

    fun hide() {
        if (Looper.myLooper() != Looper.getMainLooper()) {
            mainHandler.post { hide() }
            return
        }
        fullscreenCoordinator.onOverlayHidden()
        detachOverlayViews()
    }

    private fun detachOverlayViews() {
        cancelAnimator()
        dismissMenu()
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
        cardContainer = null
        cardShell = null
        topBar = null
        topStatusDot = null
        previewCanvas = null
        edgeBubble = null
        hostContext = null
        sizeSpec = null
        isShown = false
        currentMode = WindowMode.NORMAL
        preBubbleMode = WindowMode.NORMAL
    }

    /**
     * Detaches the floating overlay if it was hosted on a dying
     * [VScreenAccessibilityService] window token, and falls back to
     * `TYPE_APPLICATION_OVERLAY` when the virtual display is still active.
     */
    fun onAccessibilityServiceDisconnected(service: Context) {
        if (Looper.myLooper() != Looper.getMainLooper()) {
            mainHandler.post { onAccessibilityServiceDisconnected(service) }
            return
        }
        if (!isShown || hostContext !== service) return
        Log.i(TAG, "Accessibility overlay host disconnected; detaching overlay")
        detachOverlayViews()
        val app = appContext ?: return
        if (VScreenEngine.getDisplayId() > 0 &&
            VScreenEngine.getControlState() != VScreenEngine.ControlState.IDLE &&
            Settings.canDrawOverlays(app)
        ) {
            ensureShown(app, restoreIfBubbled = false)
        }
    }

    /**
     * Called by [VScreenFullscreenActivity] when the fullscreen viewer becomes
     * visible, hiding the floating overlay so it does not obstruct fullscreen.
     */
    internal fun onFullscreenStarted(token: Long, context: Context) {
        appContext = context.applicationContext
        if (Looper.myLooper() != Looper.getMainLooper()) {
            mainHandler.post { onFullscreenStarted(token, context) }
            return
        }
        val placement = if (isShown && currentMode == WindowMode.NORMAL) {
            layoutParams?.let { lp ->
                SavedPlacement(
                    x = lp.x,
                    y = lp.y,
                    widthPx = cardWidthPx,
                    lastNormalWidthPx = lastNormalWidthPx,
                    dockSide = dockSide,
                )
            }
        } else {
            null
        }
        val shouldDetach = fullscreenCoordinator.onFullscreenStarted(
            token = token,
            overlayCurrentlyShown = isShown,
            placement = placement,
        )
        if (shouldDetach) {
            detachOverlayViews()
        }
    }

    /**
     * Called by [VScreenFullscreenActivity] when collapsing back to the floating
     * window or exiting fullscreen. Restores the floating overlay while the
     * virtual display remains active.
     */
    internal fun onFullscreenStopped(
        token: Long,
        context: Context,
        forceRestoreOverlay: Boolean = false,
    ) {
        appContext = context.applicationContext
        if (Looper.myLooper() != Looper.getMainLooper()) {
            mainHandler.post { onFullscreenStopped(token, context, forceRestoreOverlay) }
            return
        }
        val displayActive = VScreenEngine.getDisplayId() > 0 &&
            VScreenEngine.getControlState() != VScreenEngine.ControlState.IDLE
        val shouldRestore = fullscreenCoordinator.onFullscreenStopped(
            token = token,
            displayActive = displayActive,
            forceRestoreOverlay = forceRestoreOverlay,
        )
        if (shouldRestore) {
            ensureShown(context.applicationContext, restoreIfBubbled = true)
        }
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

    private fun readScreenBounds(ctx: Context): ScreenBounds {
        val metrics = ctx.resources.displayMetrics
        val statusBarH = querySystemDimen(ctx, "status_bar_height", dp(ctx, 28))
        val navBarH = querySystemDimen(ctx, "navigation_bar_height", dp(ctx, 24))
        return ScreenBounds(
            width = metrics.widthPixels,
            height = metrics.heightPixels,
            density = metrics.density,
            topInset = statusBarH,
            bottomInset = navBarH,
        )
    }

    private fun querySystemDimen(ctx: Context, name: String, fallbackPx: Int): Int {
        return try {
            val resId = ctx.resources.getIdentifier(name, "dimen", "android")
            if (resId > 0) ctx.resources.getDimensionPixelSize(resId) else fallbackPx
        } catch (_: Throwable) {
            fallbackPx
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun buildOverlayViews(ctx: Context, wm: WindowManager, spec: SizeSpec): FrameLayout {
        val root = FrameLayout(ctx).apply {
            clipChildren = false
            clipToPadding = false
        }

        // Card container intercepts edge resizes in NORMAL mode and owns all gestures in MINI mode.
        val cardHost = OverlayCardContainer(ctx, wm).apply {
            layoutParams = FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            )
        }
        cardContainer = cardHost

        val shell = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            elevation = dp(ctx, 10).toFloat()
            clipToOutline = true
            layoutParams = FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            )
        }

        // Slim dark top bar with centered `•••` button + quiet left status dot.
        val header = FrameLayout(ctx).apply {
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                spec.headerHeight,
            )
            setBackgroundColor(Color.parseColor("#F214171F"))
        }

        val dot = View(ctx).apply {
            layoutParams = FrameLayout.LayoutParams(dp(ctx, 6), dp(ctx, 6)).apply {
                gravity = Gravity.CENTER_VERTICAL or Gravity.START
                marginStart = dp(ctx, 10)
            }
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(Color.parseColor("#3B82F6"))
            }
        }
        topStatusDot = dot
        header.addView(dot)

        val moreDots = MoreDotsView(ctx).apply {
            layoutParams = FrameLayout.LayoutParams(dp(ctx, 40), spec.headerHeight).apply {
                gravity = Gravity.CENTER
            }
        }
        header.addView(moreDots)

        attachTopBarInteractions(ctx, wm, header, root)
        topBar = header
        shell.addView(header)

        // Live preview canvas fills the remaining height of the card atomically.
        val canvas = PreviewCanvasView(ctx).apply {
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                0,
                1f,
            )
        }
        previewCanvas = canvas
        attachCanvasInteractions(ctx, wm, canvas, root)
        shell.addView(canvas)

        cardShell = shell
        cardHost.addView(shell)
        root.addView(cardHost)

        // Edge-docked floating bubble (hidden until docked).
        val bubble = EdgeBubbleView(ctx).apply {
            visibility = View.GONE
            elevation = dp(ctx, 8).toFloat()
        }
        attachBubbleInteractions(ctx, wm, bubble, root)
        edgeBubble = bubble
        root.addView(
            bubble,
            FrameLayout.LayoutParams(
                dp(ctx, BUBBLE_WIDTH_DP),
                dp(ctx, BUBBLE_HEIGHT_DP),
            ),
        )

        return root
    }

    /**
     * Top bar handles two gestures in [WindowMode.NORMAL]:
     * - Short tap: opens or closes the action menu popover.
     * - Drag: moves the floating window, collapsing to an edge bubble if pushed
     *   past the left or right screen edge.
     */
    @SuppressLint("ClickableViewAccessibility")
    private fun attachTopBarInteractions(
        ctx: Context,
        wm: WindowManager,
        header: View,
        root: View,
    ) {
        val touchSlop = ViewConfiguration.get(ctx).scaledTouchSlop.toFloat()
        var startX = 0
        var startY = 0
        var touchDownX = 0f
        var touchDownY = 0f
        var lastRawX = 0f
        var dragging = false

        header.setOnTouchListener { _, event ->
            val lp = layoutParams ?: return@setOnTouchListener false
            if (currentMode != WindowMode.NORMAL) return@setOnTouchListener false
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    cancelAnimator()
                    startX = lp.x
                    startY = lp.y
                    touchDownX = event.rawX
                    touchDownY = event.rawY
                    lastRawX = event.rawX
                    dragging = false
                    header.alpha = 0.88f
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - touchDownX
                    val dy = event.rawY - touchDownY
                    lastRawX = event.rawX
                    if (!dragging && hypot(dx.toDouble(), dy.toDouble()) > touchSlop) {
                        dragging = true
                        dismissMenu()
                    }
                    if (dragging) {
                        val screen = readScreenBounds(ctx)
                        lp.x = startX + dx.roundToInt()
                        lp.y = VScreenOverlayGeometry.clampY(startY + dy.roundToInt(), lp.height, screen)
                        safeUpdateViewLayout(wm, root, lp)
                    }
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    header.alpha = 1f
                    if (event.actionMasked == MotionEvent.ACTION_UP && !dragging) {
                        toggleActionMenu(ctx, wm)
                    } else if (dragging) {
                        val screen = readScreenBounds(ctx)
                        val bubbleSide = VScreenOverlayGeometry.detectBubbleDockSide(
                            windowX = lp.x,
                            windowWidth = lp.width,
                            lastRawX = lastRawX,
                            screen = screen,
                        )
                        if (bubbleSide != null) {
                            enterBubbleMode(ctx, wm, bubbleSide, fromMode = WindowMode.NORMAL)
                        } else {
                            val clamped = VScreenOverlayGeometry.clampWindowPosition(
                                WindowRect(lp.x, lp.y, lp.width, lp.height),
                                screen = screen,
                                marginX = dp(ctx, 8),
                            )
                            animateWindowTo(wm, root, lp, clamped)
                        }
                    }
                    true
                }
                else -> false
            }
        }
    }

    /**
     * Canvas interactions in [WindowMode.NORMAL] (center region, outside edge resize strips):
     * - Two-finger pinch scales the preview smoothly (snapping to MINI if shrunk to minimum).
     * - In `USER_TAKEOVER` / self-test, touches forward directly to the virtual display.
     * - In `AI_ACTIVE` / `AI_THINKING`, a 0.5s long-press triggers `USER_TAKEOVER`.
     */
    @SuppressLint("ClickableViewAccessibility")
    private fun attachCanvasInteractions(
        ctx: Context,
        wm: WindowManager,
        canvas: PreviewCanvasView,
        root: View,
    ) {
        var scaling = false
        val scaleDetector = ScaleGestureDetector(
            ctx,
            object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
                override fun onScaleBegin(detector: ScaleGestureDetector): Boolean {
                    cancelAnimator()
                    dismissMenu()
                    scaling = true
                    return true
                }

                override fun onScale(detector: ScaleGestureDetector): Boolean {
                    val lp = layoutParams ?: return false
                    val spec = sizeSpec ?: return false
                    val screen = readScreenBounds(ctx)
                    val nextW = (cardWidthPx * detector.scaleFactor).roundToInt()
                        .coerceIn(spec.minWidth, spec.maxWidth)
                    if (nextW != cardWidthPx) {
                        val nextH = spec.totalHeightFor(nextW, WindowMode.NORMAL)
                        val centerX = lp.x + lp.width / 2
                        val clamped = VScreenOverlayGeometry.clampWindowPosition(
                            WindowRect(centerX - nextW / 2, lp.y, nextW, nextH),
                            screen = screen,
                            marginX = dp(ctx, 6),
                        )
                        cardWidthPx = clamped.width
                        applyRectImmediate(wm, root, lp, clamped)
                    }
                    return true
                }

                override fun onScaleEnd(detector: ScaleGestureDetector) {
                    scaling = false
                    finishResizeGesture(ctx, wm, root)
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
            if (currentMode != WindowMode.NORMAL) return@setOnTouchListener false
            scaleDetector.onTouchEvent(event)
            if (scaleDetector.isInProgress || scaling) {
                mainHandler.removeCallbacks(longPressRunnable)
                return@setOnTouchListener true
            }

            val state = VScreenEngine.getControlState()
            if (state == VScreenEngine.ControlState.USER_TAKEOVER || VScreenEngine.isSelfTestActive()) {
                val rect = canvas.contentRect
                val nx = if (rect.width() > 0f) {
                    ((event.x - rect.left) / rect.width()).coerceIn(0f, 1f)
                } else if (v.width > 0) {
                    (event.x / v.width.toFloat()).coerceIn(0f, 1f)
                } else {
                    0f
                }
                val ny = if (rect.height() > 0f) {
                    ((event.y - rect.top) / rect.height()).coerceIn(0f, 1f)
                } else if (v.height > 0) {
                    (event.y / v.height.toFloat()).coerceIn(0f, 1f)
                } else {
                    0f
                }
                if (event.actionMasked == MotionEvent.ACTION_DOWN) {
                    downTime = event.downTime
                }
                VScreenEngine.forwardUserTouch(event.action, nx, ny, downTime, event.eventTime)
                return@setOnTouchListener true
            }

            // In AI_ACTIVE / AI_THINKING, 0.5s long-press triggers USER_TAKEOVER.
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

    /**
     * Floating edge bubble interactions:
     * - Tap restores the virtual-screen overlay window.
     * - Drag slides the bubble vertically along the edge (and flips to the
     *   opposite edge if dragged across the horizontal midline).
     */
    @SuppressLint("ClickableViewAccessibility")
    private fun attachBubbleInteractions(
        ctx: Context,
        wm: WindowManager,
        bubble: EdgeBubbleView,
        root: View,
    ) {
        val touchSlop = ViewConfiguration.get(ctx).scaledTouchSlop.toFloat()
        var startY = 0
        var touchDownX = 0f
        var touchDownY = 0f
        var dragging = false

        bubble.setOnTouchListener { _, event ->
            val lp = layoutParams ?: return@setOnTouchListener false
            if (currentMode != WindowMode.BUBBLE) return@setOnTouchListener false
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    cancelAnimator()
                    startY = lp.y
                    touchDownX = event.rawX
                    touchDownY = event.rawY
                    dragging = false
                    bubble.alpha = 0.84f
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - touchDownX
                    val dy = event.rawY - touchDownY
                    if (!dragging && hypot(dx.toDouble(), dy.toDouble()) > touchSlop) {
                        dragging = true
                    }
                    if (dragging) {
                        val screen = readScreenBounds(ctx)
                        val bubbleW = dp(ctx, BUBBLE_WIDTH_DP)
                        val bubbleH = dp(ctx, BUBBLE_HEIGHT_DP)
                        val nextSide = if (event.rawX < screen.width / 2f) DockSide.LEFT else DockSide.RIGHT
                        if (nextSide != dockSide) {
                            dockSide = nextSide
                            bubble.setDockSide(dockSide)
                        }
                        val (bx, by) = VScreenOverlayGeometry.bubblePosition(
                            side = dockSide,
                            currentY = startY + dy.roundToInt(),
                            bubbleWidth = bubbleW,
                            bubbleHeight = bubbleH,
                            screen = screen,
                        )
                        lp.x = bx
                        lp.y = by
                        safeUpdateViewLayout(wm, root, lp)
                    }
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    bubble.alpha = 1f
                    if (event.actionMasked == MotionEvent.ACTION_UP && !dragging) {
                        restoreFromBubble(ctx, wm, forceNormal = false)
                    }
                    true
                }
                else -> false
            }
        }
    }

    /**
     * Completes an edge-drag or pinch-resize gesture:
     * - If shrunk to minimum size, transitions into [WindowMode.MINI], hides the
     *   top handle bar, and snaps smoothly to the nearest screen edge.
     * - Otherwise stays in [WindowMode.NORMAL] and records the preferred width.
     */
    private fun finishResizeGesture(ctx: Context, wm: WindowManager, root: View) {
        val lp = layoutParams ?: return
        val spec = sizeSpec ?: return
        val screen = readScreenBounds(ctx)

        if (cardWidthPx <= spec.miniSnapWidth) {
            enterMiniMode(ctx, wm, root, animate = true)
        } else {
            currentMode = WindowMode.NORMAL
            lastNormalWidthPx = cardWidthPx
            topBar?.visibility = View.VISIBLE
            previewCanvas?.setShowResizeCues(true)
            updateCardChrome(ctx)
            val targetH = spec.totalHeightFor(cardWidthPx, WindowMode.NORMAL)
            val clamped = VScreenOverlayGeometry.clampWindowPosition(
                WindowRect(lp.x, lp.y, cardWidthPx, targetH),
                screen = screen,
                marginX = dp(ctx, 8),
            )
            animateWindowTo(wm, root, lp, clamped)
        }
    }

    private fun enterMiniMode(ctx: Context, wm: WindowManager, root: View, animate: Boolean) {
        val lp = layoutParams ?: return
        val spec = sizeSpec ?: return
        val screen = readScreenBounds(ctx)
        dismissMenu()

        currentMode = WindowMode.MINI
        cardWidthPx = spec.minWidth
        topBar?.visibility = View.GONE
        edgeBubble?.visibility = View.GONE
        cardContainer?.visibility = View.VISIBLE
        previewCanvas?.setShowResizeCues(false)
        updateCardChrome(ctx)

        val miniH = spec.totalHeightFor(spec.minWidth, WindowMode.MINI)
        val (snappedRect, side) = VScreenOverlayGeometry.snapToNearestEdge(
            x = lp.x,
            y = lp.y,
            width = spec.minWidth,
            height = miniH,
            screen = screen,
        )
        dockSide = side
        if (animate) {
            animateWindowTo(wm, root, lp, snappedRect)
        } else {
            applyRectImmediate(wm, root, lp, snappedRect)
        }
    }

    private fun expandFromMini(ctx: Context, wm: WindowManager, root: View) {
        val lp = layoutParams ?: return
        val spec = sizeSpec ?: return
        val screen = readScreenBounds(ctx)
        dismissMenu()

        val miniRect = WindowRect(lp.x, lp.y, lp.width, lp.height)
        val side = VScreenOverlayGeometry.nearestSide(lp.x, lp.width, screen.width)
        dockSide = side

        val expanded = VScreenOverlayGeometry.expandFromMini(miniRect, side, spec, screen)
        currentMode = WindowMode.NORMAL
        cardWidthPx = expanded.width
        lastNormalWidthPx = expanded.width
        topBar?.visibility = View.VISIBLE
        previewCanvas?.setShowResizeCues(true)
        updateCardChrome(ctx)

        animateWindowTo(wm, root, lp, expanded)
    }

    private fun enterBubbleMode(
        ctx: Context,
        wm: WindowManager,
        side: DockSide,
        fromMode: WindowMode,
    ) {
        val lp = layoutParams ?: return
        val root = rootContainer ?: return
        cancelAnimator()
        dismissMenu()

        preBubbleMode = if (fromMode == WindowMode.BUBBLE) WindowMode.NORMAL else fromMode
        currentMode = WindowMode.BUBBLE
        dockSide = side

        val screen = readScreenBounds(ctx)
        val bubbleW = dp(ctx, BUBBLE_WIDTH_DP)
        val bubbleH = dp(ctx, BUBBLE_HEIGHT_DP)
        val centerY = lp.y + lp.height / 2 - bubbleH / 2
        val (bx, by) = VScreenOverlayGeometry.bubblePosition(side, centerY, bubbleW, bubbleH, screen)

        cardContainer?.visibility = View.GONE
        edgeBubble?.apply {
            setDockSide(side)
            setStatusColor(statusColorFor(currentControlState))
            visibility = View.VISIBLE
        }
        lp.width = bubbleW
        lp.height = bubbleH
        lp.x = bx
        lp.y = by
        safeUpdateViewLayout(wm, root, lp)
    }

    private fun restoreFromBubble(ctx: Context, wm: WindowManager, forceNormal: Boolean) {
        val lp = layoutParams ?: return
        val root = rootContainer ?: return
        val spec = sizeSpec ?: return
        cancelAnimator()

        val screen = readScreenBounds(ctx)
        val targetMode = if (forceNormal) WindowMode.NORMAL else preBubbleMode
        val preferredW = if (lastNormalWidthPx > spec.miniSnapWidth) {
            lastNormalWidthPx
        } else {
            spec.defaultNormalWidth
        }
        val restored = VScreenOverlayGeometry.restoreFromBubble(
            side = dockSide,
            bubbleY = lp.y,
            bubbleHeight = lp.height,
            targetMode = targetMode,
            targetWidth = preferredW,
            spec = spec,
            screen = screen,
        )

        currentMode = targetMode
        cardWidthPx = restored.width
        if (targetMode == WindowMode.NORMAL) {
            lastNormalWidthPx = restored.width
        }
        edgeBubble?.visibility = View.GONE
        cardContainer?.visibility = View.VISIBLE
        topBar?.visibility = if (targetMode == WindowMode.NORMAL) View.VISIBLE else View.GONE
        previewCanvas?.setShowResizeCues(targetMode == WindowMode.NORMAL)
        updateCardChrome(ctx)

        applyRectImmediate(wm, root, lp, restored)
    }

    // -------------------------------------------------------------------------
    // Action menu popover (`•••` in top handle bar)
    // -------------------------------------------------------------------------

    private fun toggleActionMenu(ctx: Context, wm: WindowManager) {
        if (menuBackdrop != null) {
            dismissMenu()
        } else {
            showActionMenu(ctx, wm)
        }
    }

    private fun showActionMenu(ctx: Context, wm: WindowManager) {
        dismissMenu()
        val lp = layoutParams ?: return
        val spec = sizeSpec ?: return
        val screen = readScreenBounds(ctx)

        val backdrop = FrameLayout(ctx).apply {
            setBackgroundColor(Color.TRANSPARENT)
            setOnClickListener { dismissMenu() }
        }

        val menuWidth = dp(ctx, 168)
        val menuCard = LinearLayout(ctx).apply {
            orientation = LinearLayout.VERTICAL
            elevation = dp(ctx, 14).toFloat()
            background = GradientDrawable().apply {
                cornerRadius = dp(ctx, 16).toFloat()
                setColor(Color.parseColor("#F523262E"))
                setStroke(dp(ctx, 1), Color.parseColor("#22FFFFFF"))
            }
            setPadding(0, dp(ctx, 4), 0, dp(ctx, 6))
            // Consume clicks on the card background so they don't bubble to backdrop.
            isClickable = true
        }

        // Quiet status header inside the menu so the window bar stays clean.
        val statusColor = statusColorFor(currentControlState)
        val stateBadge = stateLabelFor(currentControlState)
        val fg = currentForegroundApp
        val statusText = if (!fg.isNullOrBlank()) "$fg · $stateBadge" else stateBadge
        val statusRow = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(ctx, 14), dp(ctx, 8), dp(ctx, 14), dp(ctx, 8))
        }
        statusRow.addView(
            View(ctx).apply {
                layoutParams = LinearLayout.LayoutParams(dp(ctx, 7), dp(ctx, 7)).apply {
                    marginEnd = dp(ctx, 8)
                }
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(statusColor)
                }
            },
        )
        statusRow.addView(
            TextView(ctx).apply {
                layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f)
                text = statusText
                setTextColor(Color.parseColor("#94A3B8"))
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f)
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
            },
        )
        menuCard.addView(statusRow)

        menuCard.addView(
            View(ctx).apply {
                layoutParams = LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.MATCH_PARENT,
                    max(1, dp(ctx, 1)),
                ).apply {
                    bottomMargin = dp(ctx, 2)
                }
                setBackgroundColor(Color.parseColor("#18FFFFFF"))
            },
        )

        var rowCount = 0

        // 1. Fullscreen
        menuCard.addView(
            buildMenuRow(ctx, MenuIconKind.FULLSCREEN, "全屏", Color.parseColor("#F8FAFC")) {
                dismissMenu()
                openFullscreen(ctx)
            },
        )
        rowCount++

        // 2. Context-sensitive Takeover / Return to AI
        when (currentControlState) {
            VScreenEngine.ControlState.USER_TAKEOVER -> {
                menuCard.addView(
                    buildMenuRow(ctx, MenuIconKind.RETURN_AI, "交回 AI", Color.parseColor("#34D399")) {
                        dismissMenu()
                        VScreenEngine.requestReturnToAi(ctx)
                    },
                )
                rowCount++
            }
            VScreenEngine.ControlState.USER_STOPPED -> {
                menuCard.addView(
                    buildMenuRow(ctx, MenuIconKind.RETURN_AI, "恢复 AI", Color.parseColor("#34D399")) {
                        dismissMenu()
                        VScreenEngine.requestReturnToAi(ctx)
                    },
                )
                rowCount++
            }
            else -> {
                menuCard.addView(
                    buildMenuRow(ctx, MenuIconKind.TAKEOVER, "手动接管", Color.parseColor("#F8FAFC")) {
                        dismissMenu()
                        VScreenEngine.userTakeover()
                    },
                )
                rowCount++
            }
        }

        // 3. Minimize to edge-docked bubble
        menuCard.addView(
            buildMenuRow(ctx, MenuIconKind.MINIMIZE, "最小化", Color.parseColor("#F8FAFC")) {
                dismissMenu()
                val side = VScreenOverlayGeometry.nearestSide(lp.x, lp.width, screen.width)
                enterBubbleMode(ctx, wm, side, fromMode = WindowMode.NORMAL)
            },
        )
        rowCount++

        // 4. Emergency Stop AI (visible unless already stopped)
        if (currentControlState != VScreenEngine.ControlState.USER_STOPPED) {
            menuCard.addView(
                buildMenuRow(ctx, MenuIconKind.STOP, "急停 AI", Color.parseColor("#F87171")) {
                    dismissMenu()
                    cardShell?.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                    VScreenEngine.userStop("overlay_stop_button")
                },
            )
            rowCount++
        }

        // 5. Close virtual display session
        menuCard.addView(
            buildMenuRow(ctx, MenuIconKind.CLOSE, "关闭", Color.parseColor("#E2E8F0")) {
                dismissMenu()
                VScreenEngine.destroySession("overlay_closed")
            },
        )
        rowCount++

        val estimatedMenuHeight = dp(ctx, 42) + rowCount * dp(ctx, 44)
        val (menuX, menuY) = VScreenOverlayGeometry.computeMenuPosition(
            windowX = lp.x,
            windowY = lp.y,
            windowWidth = lp.width,
            headerHeight = spec.headerHeight,
            menuWidth = menuWidth,
            menuHeight = estimatedMenuHeight,
            screen = screen,
        )

        backdrop.addView(
            menuCard,
            FrameLayout.LayoutParams(menuWidth, FrameLayout.LayoutParams.WRAP_CONTENT).apply {
                gravity = Gravity.TOP or Gravity.START
                leftMargin = menuX
                topMargin = menuY
            },
        )

        val menuLp = WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.MATCH_PARENT,
            activeWindowType,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
                WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
        }

        try {
            wm.addView(backdrop, menuLp)
            menuBackdrop = backdrop
        } catch (t: Throwable) {
            Log.w(TAG, "Failed to show overlay action menu", t)
        }
    }

    private fun dismissMenu() {
        val backdrop = menuBackdrop ?: return
        menuBackdrop = null
        val wm = windowManager ?: return
        try {
            wm.removeViewImmediate(backdrop)
        } catch (_: Throwable) {
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    private fun buildMenuRow(
        ctx: Context,
        iconKind: MenuIconKind,
        label: String,
        tintColor: Int,
        onClick: () -> Unit,
    ): LinearLayout {
        val row = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT,
                dp(ctx, 44),
            )
            setPadding(dp(ctx, 14), 0, dp(ctx, 14), 0)
            isClickable = true
        }
        row.addView(
            MenuIconView(ctx, iconKind, tintColor).apply {
                layoutParams = LinearLayout.LayoutParams(dp(ctx, 19), dp(ctx, 19)).apply {
                    marginEnd = dp(ctx, 12)
                }
            },
        )
        row.addView(
            TextView(ctx).apply {
                text = label
                setTextColor(tintColor)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
                maxLines = 1
            },
        )
        row.setOnTouchListener { v, event ->
            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> v.setBackgroundColor(Color.parseColor("#18FFFFFF"))
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> v.setBackgroundColor(Color.TRANSPARENT)
            }
            false
        }
        row.setOnClickListener { onClick() }
        return row
    }

    // -------------------------------------------------------------------------
    // Visual state & animations
    // -------------------------------------------------------------------------

    private fun applyVisualState(state: VScreenEngine.ControlState, foregroundApp: String?) {
        currentControlState = state
        currentForegroundApp = foregroundApp
        val ctx = hostContext ?: appContext ?: return

        val color = statusColorFor(state)
        topStatusDot?.background = GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(color)
        }
        edgeBubble?.setStatusColor(color)
        updateCardChrome(ctx)
    }

    private fun updateCardChrome(ctx: Context) {
        val isMini = currentMode == WindowMode.MINI
        val radius = dp(ctx, if (isMini) 14 else 16).toFloat()
        val borderColor = when (currentControlState) {
            VScreenEngine.ControlState.USER_TAKEOVER -> Color.parseColor("#A610B981")
            VScreenEngine.ControlState.USER_STOPPED -> Color.parseColor("#BFEF4444")
            VScreenEngine.ControlState.AI_THINKING -> Color.parseColor("#80F59E0B")
            VScreenEngine.ControlState.AI_ACTIVE ->
                if (isMini) Color.parseColor("#4DFFFFFF") else Color.parseColor("#663B82F6")
            VScreenEngine.ControlState.IDLE -> Color.parseColor("#40FFFFFF")
        }
        val strokePx = max(1, (1.5f * ctx.resources.displayMetrics.density).roundToInt())
        cardShell?.background = GradientDrawable().apply {
            cornerRadius = radius
            setColor(Color.parseColor("#11141B"))
            setStroke(strokePx, borderColor)
        }
    }

    private fun statusColorFor(state: VScreenEngine.ControlState): Int = when (state) {
        VScreenEngine.ControlState.AI_ACTIVE -> Color.parseColor("#3B82F6")
        VScreenEngine.ControlState.AI_THINKING -> Color.parseColor("#F59E0B")
        VScreenEngine.ControlState.USER_TAKEOVER -> Color.parseColor("#10B981")
        VScreenEngine.ControlState.USER_STOPPED -> Color.parseColor("#EF4444")
        VScreenEngine.ControlState.IDLE -> Color.parseColor("#64748B")
    }

    private fun stateLabelFor(state: VScreenEngine.ControlState): String = when (state) {
        VScreenEngine.ControlState.AI_ACTIVE -> "AI 控制中"
        VScreenEngine.ControlState.AI_THINKING -> "AI 思考中"
        VScreenEngine.ControlState.USER_TAKEOVER -> "已接管"
        VScreenEngine.ControlState.USER_STOPPED -> "已急停"
        VScreenEngine.ControlState.IDLE -> "空闲"
    }

    private fun applyRectImmediate(
        wm: WindowManager,
        root: View,
        lp: WindowManager.LayoutParams,
        rect: WindowRect,
    ) {
        lp.x = rect.x
        lp.y = rect.y
        lp.width = rect.width
        lp.height = rect.height
        safeUpdateViewLayout(wm, root, lp)
    }

    private fun animateWindowTo(
        wm: WindowManager,
        root: View,
        lp: WindowManager.LayoutParams,
        target: WindowRect,
    ) {
        cancelAnimator()
        val fromX = lp.x
        val fromY = lp.y
        val fromW = lp.width
        val fromH = lp.height
        if (fromX == target.x && fromY == target.y && fromW == target.width && fromH == target.height) {
            return
        }
        val anim = ValueAnimator.ofFloat(0f, 1f).apply {
            duration = SNAP_ANIM_DURATION_MS
            interpolator = DecelerateInterpolator(2f)
            addUpdateListener { va ->
                val t = va.animatedValue as Float
                lp.x = fromX + ((target.x - fromX) * t).roundToInt()
                lp.y = fromY + ((target.y - fromY) * t).roundToInt()
                lp.width = fromW + ((target.width - fromW) * t).roundToInt()
                lp.height = fromH + ((target.height - fromH) * t).roundToInt()
                safeUpdateViewLayout(wm, root, lp)
            }
            addListener(
                object : AnimatorListenerAdapter() {
                    override fun onAnimationEnd(animation: Animator) {
                        if (activeAnimator === animation) {
                            activeAnimator = null
                        }
                    }
                },
            )
        }
        activeAnimator = anim
        anim.start()
    }

    private fun cancelAnimator() {
        activeAnimator?.cancel()
        activeAnimator = null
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

    // -------------------------------------------------------------------------
    // Custom touch-routing card container (edge resize + mini-mode drag/tap)
    // -------------------------------------------------------------------------

    private enum class CardGesture {
        NONE,
        RESIZE,
        MINI_PENDING,
        MINI_DRAG,
    }

    private class OverlayCardContainer(
        private val hostCtx: Context,
        private val wm: WindowManager,
    ) : FrameLayout(hostCtx) {
        private val touchSlop = ViewConfiguration.get(hostCtx).scaledTouchSlop.toFloat()
        private var gesture = CardGesture.NONE
        private var activeEdge = ResizeEdge.NONE
        private var startRect = WindowRect(0, 0, 0, 0)
        private var downRawX = 0f
        private var downRawY = 0f
        private var lastRawX = 0f

        override fun onInterceptTouchEvent(ev: MotionEvent): Boolean {
            if (currentMode == WindowMode.BUBBLE) return false
            if (ev.actionMasked != MotionEvent.ACTION_DOWN) {
                return gesture != CardGesture.NONE
            }
            val lp = VScreenOverlay.layoutParams ?: return false
            val spec = sizeSpec ?: return false

            downRawX = ev.rawX
            downRawY = ev.rawY
            lastRawX = ev.rawX
            startRect = WindowRect(lp.x, lp.y, lp.width, lp.height)

            val hitEdge = VScreenOverlayGeometry.hitTestResizeEdge(
                localX = ev.x,
                localY = ev.y,
                viewWidth = width,
                viewHeight = height,
                mode = currentMode,
                headerHeight = spec.headerHeight,
                density = hostCtx.resources.displayMetrics.density,
            )

            return when (currentMode) {
                WindowMode.MINI -> {
                    cancelAnimator()
                    activeEdge = hitEdge
                    gesture = CardGesture.MINI_PENDING
                    true
                }
                WindowMode.NORMAL -> {
                    if (hitEdge != ResizeEdge.NONE) {
                        cancelAnimator()
                        dismissMenu()
                        activeEdge = hitEdge
                        gesture = CardGesture.RESIZE
                        true
                    } else {
                        activeEdge = ResizeEdge.NONE
                        gesture = CardGesture.NONE
                        false
                    }
                }
                WindowMode.BUBBLE -> false
            }
        }

        @SuppressLint("ClickableViewAccessibility")
        override fun onTouchEvent(event: MotionEvent): Boolean {
            val lp = VScreenOverlay.layoutParams ?: return false
            val root = rootContainer ?: return false
            val spec = sizeSpec ?: return false

            when (event.actionMasked) {
                MotionEvent.ACTION_DOWN -> return gesture != CardGesture.NONE
                MotionEvent.ACTION_MOVE -> {
                    val dx = event.rawX - downRawX
                    val dy = event.rawY - downRawY
                    lastRawX = event.rawX

                    if (gesture == CardGesture.MINI_PENDING) {
                        if (hypot(dx.toDouble(), dy.toDouble()) > touchSlop) {
                            gesture = if (activeEdge != ResizeEdge.NONE) {
                                CardGesture.RESIZE
                            } else {
                                CardGesture.MINI_DRAG
                            }
                        } else {
                            return true
                        }
                    }

                    val screen = readScreenBounds(hostCtx)
                    when (gesture) {
                        CardGesture.RESIZE -> {
                            val showHeader = currentMode == WindowMode.NORMAL
                            val resized = VScreenOverlayGeometry.applyEdgeResize(
                                edge = activeEdge,
                                startRect = startRect,
                                dx = dx.roundToInt(),
                                dy = dy.roundToInt(),
                                spec = spec,
                                screen = screen,
                                showHeader = showHeader,
                            )
                            cardWidthPx = resized.width
                            // Exiting mini mode live as soon as the user stretches beyond snap width.
                            if (currentMode == WindowMode.MINI && resized.width > spec.miniSnapWidth) {
                                currentMode = WindowMode.NORMAL
                                topBar?.visibility = View.VISIBLE
                                previewCanvas?.setShowResizeCues(true)
                                updateCardChrome(hostCtx)
                                val withHeader = VScreenOverlayGeometry.applyEdgeResize(
                                    edge = activeEdge,
                                    startRect = startRect,
                                    dx = dx.roundToInt(),
                                    dy = dy.roundToInt(),
                                    spec = spec,
                                    screen = screen,
                                    showHeader = true,
                                )
                                cardWidthPx = withHeader.width
                                applyRectImmediate(wm, root, lp, withHeader)
                            } else {
                                applyRectImmediate(wm, root, lp, resized)
                            }
                        }
                        CardGesture.MINI_DRAG -> {
                            lp.x = startRect.x + dx.roundToInt()
                            lp.y = VScreenOverlayGeometry.clampY(
                                startRect.y + dy.roundToInt(),
                                lp.height,
                                screen,
                            )
                            safeUpdateViewLayout(wm, root, lp)
                        }
                        else -> Unit
                    }
                    return true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    val finished = gesture
                    gesture = CardGesture.NONE
                    activeEdge = ResizeEdge.NONE

                    when (finished) {
                        CardGesture.MINI_PENDING -> {
                            if (event.actionMasked == MotionEvent.ACTION_UP) {
                                expandFromMini(hostCtx, wm, root)
                            }
                        }
                        CardGesture.MINI_DRAG -> {
                            val screen = readScreenBounds(hostCtx)
                            val bubbleSide = VScreenOverlayGeometry.detectBubbleDockSide(
                                windowX = lp.x,
                                windowWidth = lp.width,
                                lastRawX = lastRawX,
                                screen = screen,
                            )
                            if (bubbleSide != null) {
                                enterBubbleMode(hostCtx, wm, bubbleSide, fromMode = WindowMode.MINI)
                            } else {
                                val (snapped, side) = VScreenOverlayGeometry.snapToNearestEdge(
                                    x = lp.x,
                                    y = lp.y,
                                    width = lp.width,
                                    height = lp.height,
                                    screen = screen,
                                )
                                dockSide = side
                                animateWindowTo(wm, root, lp, snapped)
                            }
                        }
                        CardGesture.RESIZE -> {
                            finishResizeGesture(hostCtx, wm, root)
                        }
                        CardGesture.NONE -> Unit
                    }
                    return true
                }
            }
            return super.onTouchEvent(event)
        }
    }

    // -------------------------------------------------------------------------
    // Custom vector-drawn chrome views (crisp at every DPI)
    // -------------------------------------------------------------------------

    private class MoreDotsView(context: Context) : View(context) {
        private val dotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.parseColor("#F1F5F9")
            style = Paint.Style.FILL
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val d = resources.displayMetrics.density
            val r = 1.85f * d
            val gap = 6.2f * d
            val cx = width / 2f
            val cy = height / 2f
            canvas.drawCircle(cx - gap, cy, r, dotPaint)
            canvas.drawCircle(cx, cy, r, dotPaint)
            canvas.drawCircle(cx + gap, cy, r, dotPaint)
        }
    }

    private class EdgeBubbleView(context: Context) : View(context) {
        private var side: DockSide = DockSide.RIGHT
        private var statusColor: Int = Color.parseColor("#3B82F6")
        private val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.parseColor("#E022262F")
            style = Paint.Style.FILL
        }
        private val borderPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.parseColor("#38FFFFFF")
            style = Paint.Style.STROKE
        }
        private val dotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
        }
        private val chevronPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.parseColor("#E2E8F0")
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        private val bgPath = Path()
        private val chevronPath = Path()
        private val rect = RectF()

        fun setDockSide(dockSide: DockSide) {
            side = dockSide
            invalidate()
        }

        fun setStatusColor(color: Int) {
            statusColor = color
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val d = resources.displayMetrics.density
            val w = width.toFloat()
            val h = height.toFloat()
            val stroke = 1f * d
            borderPaint.strokeWidth = stroke
            val r = 14f * d

            val radii = if (side == DockSide.RIGHT) {
                floatArrayOf(r, r, 0f, 0f, 0f, 0f, r, r)
            } else {
                floatArrayOf(0f, 0f, r, r, r, r, 0f, 0f)
            }
            rect.set(
                if (side == DockSide.LEFT) -stroke else stroke * 0.5f,
                stroke * 0.5f,
                if (side == DockSide.RIGHT) w + stroke else w - stroke * 0.5f,
                h - stroke * 0.5f,
            )
            bgPath.reset()
            bgPath.addRoundRect(rect, radii, Path.Direction.CW)
            canvas.drawPath(bgPath, bgPaint)
            canvas.drawPath(bgPath, borderPaint)

            // Semantic status dot near top + inward chevron below.
            val cx = if (side == DockSide.RIGHT) w * 0.54f else w * 0.46f
            dotPaint.color = statusColor
            canvas.drawCircle(cx, h * 0.34f, 3.3f * d, dotPaint)

            chevronPaint.strokeWidth = 1.9f * d
            val chevY = h * 0.64f
            val chevHalfH = 4.5f * d
            val chevHalfW = 2.6f * d
            chevronPath.reset()
            if (side == DockSide.RIGHT) {
                chevronPath.moveTo(cx + chevHalfW, chevY - chevHalfH)
                chevronPath.lineTo(cx - chevHalfW, chevY)
                chevronPath.lineTo(cx + chevHalfW, chevY + chevHalfH)
            } else {
                chevronPath.moveTo(cx - chevHalfW, chevY - chevHalfH)
                chevronPath.lineTo(cx + chevHalfW, chevY)
                chevronPath.lineTo(cx - chevHalfW, chevY + chevHalfH)
            }
            canvas.drawPath(chevronPath, chevronPaint)
        }
    }

    private enum class MenuIconKind {
        FULLSCREEN,
        TAKEOVER,
        RETURN_AI,
        MINIMIZE,
        STOP,
        CLOSE,
    }

    private class MenuIconView(
        context: Context,
        private val kind: MenuIconKind,
        tintColor: Int,
    ) : View(context) {
        private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = tintColor
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = tintColor
            style = Paint.Style.FILL
        }
        private val path = Path()
        private val box = RectF()

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val d = resources.displayMetrics.density
            val w = width.toFloat()
            val h = height.toFloat()
            val pad = 2.2f * d
            val sw = 1.6f * d
            strokePaint.strokeWidth = sw

            when (kind) {
                MenuIconKind.FULLSCREEN -> {
                    val leg = 4.6f * d
                    // Top-left
                    canvas.drawLine(pad, pad + leg, pad, pad, strokePaint)
                    canvas.drawLine(pad, pad, pad + leg, pad, strokePaint)
                    // Top-right
                    canvas.drawLine(w - pad - leg, pad, w - pad, pad, strokePaint)
                    canvas.drawLine(w - pad, pad, w - pad, pad + leg, strokePaint)
                    // Bottom-left
                    canvas.drawLine(pad, h - pad - leg, pad, h - pad, strokePaint)
                    canvas.drawLine(pad, h - pad, pad + leg, h - pad, strokePaint)
                    // Bottom-right
                    canvas.drawLine(w - pad - leg, h - pad, w - pad, h - pad, strokePaint)
                    canvas.drawLine(w - pad, h - pad - leg, w - pad, h - pad, strokePaint)
                }
                MenuIconKind.TAKEOVER -> {
                    // Touch target: outer ring + solid center dot.
                    val cx = w / 2f
                    val cy = h / 2f
                    canvas.drawCircle(cx, cy, min(w, h) * 0.38f, strokePaint)
                    canvas.drawCircle(cx, cy, 2.3f * d, fillPaint)
                }
                MenuIconKind.RETURN_AI -> {
                    // Circle with play triangle pointing right.
                    val cx = w / 2f
                    val cy = h / 2f
                    val r = min(w, h) * 0.40f
                    canvas.drawCircle(cx, cy, r, strokePaint)
                    path.reset()
                    path.moveTo(cx - 2.0f * d, cy - 3.3f * d)
                    path.lineTo(cx + 3.4f * d, cy)
                    path.lineTo(cx - 2.0f * d, cy + 3.3f * d)
                    path.close()
                    canvas.drawPath(path, fillPaint)
                }
                MenuIconKind.MINIMIZE -> {
                    box.set(pad, pad, w - pad, h - pad)
                    canvas.drawRoundRect(box, 3.2f * d, 3.2f * d, strokePaint)
                    canvas.drawLine(w * 0.30f, h / 2f, w * 0.70f, h / 2f, strokePaint)
                }
                MenuIconKind.STOP -> {
                    val cx = w / 2f
                    val cy = h / 2f
                    val r = min(w, h) * 0.40f
                    canvas.drawCircle(cx, cy, r, strokePaint)
                    val half = 2.7f * d
                    box.set(cx - half, cy - half, cx + half, cy + half)
                    canvas.drawRoundRect(box, 1.0f * d, 1.0f * d, fillPaint)
                }
                MenuIconKind.CLOSE -> {
                    val cx = w / 2f
                    val cy = h / 2f
                    val r = min(w, h) * 0.40f
                    canvas.drawCircle(cx, cy, r, strokePaint)
                    val half = 3.0f * d
                    canvas.drawLine(cx - half, cy - half, cx + half, cy + half, strokePaint)
                    canvas.drawLine(cx + half, cy - half, cx - half, cy + half, strokePaint)
                }
            }
        }
    }

    /**
     * Renders the virtual display bitmap plus animated AI tap ripples, swipe trails,
     * and subtle corner resize cues in Normal mode.
     */
    private class PreviewCanvasView(context: Context) : View(context) {
        private var bitmap: Bitmap? = null
        private var latestIndicator: VScreenEngine.AiIndicator? = null
        private var showResizeCues: Boolean = true
        val contentRect = RectF()
        private val arcRect = RectF()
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
        private val cuePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.parseColor("#80CBD5E1")
            style = Paint.Style.STROKE
            strokeCap = Paint.Cap.ROUND
        }

        fun setShowResizeCues(show: Boolean) {
            if (showResizeCues != show) {
                showResizeCues = show
                invalidate()
            }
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
            val vw = width.toFloat()
            val vh = height.toFloat()
            val bmp = bitmap
            if (bmp != null && !bmp.isRecycled && bmp.width > 0 && bmp.height > 0 && vw > 0f && vh > 0f) {
                val scale = min(vw / bmp.width.toFloat(), vh / bmp.height.toFloat())
                val drawW = bmp.width * scale
                val drawH = bmp.height * scale
                val left = (vw - drawW) / 2f
                val top = (vh - drawH) / 2f
                contentRect.set(left, top, left + drawW, top + drawH)
                canvas.drawBitmap(bmp, null, contentRect, framePaint)
            } else {
                contentRect.set(0f, 0f, vw, vh)
            }

            if (showResizeCues && width > 0 && height > 0) {
                val d = resources.displayMetrics.density
                val inset = 4.5f * d
                val arcSize = 14f * d
                cuePaint.strokeWidth = 1.6f * d
                // Subtle bottom-left resize arc
                arcRect.set(inset, height - inset - arcSize, inset + arcSize, height - inset)
                canvas.drawArc(arcRect, 102f, 66f, false, cuePaint)
                // Subtle bottom-right resize arc
                arcRect.set(
                    width - inset - arcSize,
                    height - inset - arcSize,
                    width - inset,
                    height - inset,
                )
                canvas.drawArc(arcRect, 12f, 66f, false, cuePaint)
            }

            val ind = latestIndicator ?: return
            val age = System.currentTimeMillis() - ind.timestampMs
            if (age > 650L) {
                latestIndicator = null
                return
            }
            val (dw, dh) = VScreenEngine.getDisplaySize()
            if (dw <= 0 || dh <= 0 || contentRect.width() <= 0f || contentRect.height() <= 0f) return
            val sx = contentRect.width() / dw.toFloat()
            val sy = contentRect.height() / dh.toFloat()
            val alpha = ((1f - age / 650f) * 220f).roundToInt().coerceIn(0, 220)
            ripplePaint.alpha = alpha
            dotPaint.alpha = min(alpha, 160)

            val x1 = contentRect.left + ind.x1 * sx
            val y1 = contentRect.top + ind.y1 * sy
            if (ind.kind == "swipe") {
                val x2 = contentRect.left + ind.x2 * sx
                val y2 = contentRect.top + ind.y2 * sy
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
