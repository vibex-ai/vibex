package ai.vibex.mobile.capsule

import ai.vibex.mobile.NativeHost
import ai.vibex.mobile.ShareIntakeHelper
import ai.vibex.mobile.vscreen.a11y.VScreenAccessibilityService
import ai.vibex.mobile.vscreen.priv.PrivilegeBridge
import android.accessibilityservice.AccessibilityService
import android.animation.Animator
import android.animation.AnimatorListenerAdapter
import android.animation.ObjectAnimator
import android.animation.ValueAnimator
import android.content.BroadcastReceiver
import android.content.ComponentCallbacks
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.drawable.GradientDrawable
import android.hardware.display.DisplayManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.provider.Settings
import android.text.TextUtils
import android.util.Log
import android.util.TypedValue
import android.view.Display
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowManager
import android.view.animation.AccelerateInterpolator
import android.view.animation.DecelerateInterpolator
import android.view.animation.OvershootInterpolator
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import com.longbridge.nsh.MainActivity
import java.io.File
import java.io.FileOutputStream
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.sin

/**
 * Global floating status capsule with animated edge-docking, monochrome
 * vector-icon fan menu, full edge-to-edge dim scrim, "Ask this screen /
 * Crop & annotate" capture (AccessibilityService + privileged fallback),
 * voice shortcut, and floating quick-ask composer.
 */
object CapsuleOverlayController {
    private const val TAG = "VibexCapsule"
    private const val IDLE_DOCK_DELAY_MS = 3_000L
    private const val COMPLETED_RESET_DELAY_MS = 6_000L
    private const val FULLSCREEN_POLL_MS = 600L
    private const val FULLSCREEN_RECHECK_SHORT_MS = 250L
    private const val FULLSCREEN_RECHECK_LONG_MS = 700L
    private const val STAGING_DIR = "shared_intake"

    private val mainHandler = Handler(Looper.getMainLooper())

    private var appContext: Context? = null
    private var overlayWindowContext: Context? = null
    private var activeWindowManager: WindowManager? = null
    private var usingAccessibilityOverlay = false

    private var pillRoot: FrameLayout? = null
    private var pillContent: FrameLayout? = null
    private var pillParams: WindowManager.LayoutParams? = null
    private var expandedPillView: LinearLayout? = null
    private var pillDot: View? = null
    private var pillBotAvatar: CapsuleBotAvatarView? = null
    private var pillLabel: TextView? = null
    private var dockedHandleView: FrameLayout? = null
    private var dockedBar: View? = null

    private var dotPulseAnimator: ObjectAnimator? = null
    private var snapAnimator: ValueAnimator? = null

    private data class ArcItemAnim(
        val view: View,
        val fromDx: Float,
        val fromDy: Float,
    )

    private var arcMenuView: View? = null
    private var arcHubView: View? = null
    private var arcHubBotAvatar: CapsuleBotAvatarView? = null
    private var arcItemAnims: List<ArcItemAnim> = emptyList()
    private var arcClosing = false
    private var quickAskView: View? = null

    private var dockedHalfPill = false
    private var hiddenForFullscreen = false
    private var hiddenForCapture = false
    private var pillHiddenApplied = false
    private var pillAttachedConfirmed = false
    private var screenInteractive = true
    private var screenReceiver: BroadcastReceiver? = null

    private var lastScreenW = 0
    private var lastScreenH = 0
    private var displayListenerRegistered = false
    private var componentCallbacksRegistered = false
    private val fullscreenTracker = CapsuleFullscreenTracker()

    private val autoDockRunnable = Runnable {
        val ctx = appContext ?: return@Runnable
        if (isPillHidden()) return@Runnable
        if (!CapsulePrefs.isAutoDockEdge(ctx)) return@Runnable
        if (arcMenuView != null || quickAskView != null) return@Runnable
        if (CapsuleStatus.snapshot().state.isUrgent) return@Runnable
        setDockedHalfPill(true, animated = true)
    }

    private val completedResetRunnable = Runnable {
        val snap = CapsuleStatus.snapshot()
        if (snap.state == CapsuleStatus.State.COMPLETED) {
            CapsuleStatus.update("idle", snap.summary, snap.sessionId)
            refreshPillVisuals()
            scheduleAutoDock()
            appContext?.let { CapsuleTileService.requestTileUpdate(it) }
        }
    }

    private val fullscreenRecheckShortRunnable = Runnable {
        val ctx = appContext ?: return@Runnable
        if (pillRoot == null) return@Runnable
        handleDisplayMetricsChanged(ctx)
        pillRoot?.requestApplyInsets()
        evaluateFullscreenState(ctx)
    }

    private val fullscreenRecheckLongRunnable = Runnable {
        val ctx = appContext ?: return@Runnable
        if (pillRoot == null) return@Runnable
        handleDisplayMetricsChanged(ctx)
        pillRoot?.requestApplyInsets()
        evaluateFullscreenState(ctx)
    }

    private val fullscreenPollRunnable = object : Runnable {
        override fun run() {
            val ctx = appContext ?: return
            if (pillRoot == null) return
            var keepPolling = false
            try {
                if (pillAttachedConfirmed && pillRoot?.isAttachedToWindow == false) {
                    Log.w(TAG, "capsule pill detached unexpectedly; re-attaching")
                    detachAllWindows()
                    if (CapsulePrefs.isEnabled(ctx) && canRenderOverlay(ctx)) {
                        attachPill(ctx)
                    }
                    return
                }
                handleDisplayMetricsChanged(ctx)
                if (!CapsulePrefs.isHideInFullscreen(ctx)) return
                evaluateFullscreenState(ctx)
                keepPolling = true
            } catch (err: Throwable) {
                Log.w(TAG, "fullscreen watcher poll failed: ${err.message}")
                keepPolling = pillRoot != null && CapsulePrefs.isHideInFullscreen(ctx)
            } finally {
                if (keepPolling && pillRoot != null) {
                    mainHandler.postDelayed(this, FULLSCREEN_POLL_MS)
                }
            }
        }
    }

    private val displayListener = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(displayId: Int) = Unit

        override fun onDisplayRemoved(displayId: Int) = Unit

        override fun onDisplayChanged(displayId: Int) {
            if (displayId != Display.DEFAULT_DISPLAY) return
            val ctx = appContext ?: return
            mainHandler.post {
                if (pillRoot != null) {
                    onDefaultDisplayChanged(ctx)
                }
            }
        }
    }

    private val componentCallbacks = object : ComponentCallbacks {
        override fun onConfigurationChanged(newConfig: Configuration) {
            val ctx = appContext ?: return
            mainHandler.post {
                if (pillRoot != null) {
                    onDefaultDisplayChanged(ctx)
                }
            }
        }

        override fun onLowMemory() = Unit
    }

    @JvmStatic
    fun init(context: Context) {
        appContext = context.applicationContext
        mainHandler.post {
            syncVisibility(context.applicationContext)
        }
    }

    @JvmStatic
    fun canRenderOverlay(context: Context): Boolean {
        if (VScreenAccessibilityService.isConnected()) return true
        return Settings.canDrawOverlays(context.applicationContext)
    }

    @JvmStatic
    fun overlayPermissionIntent(context: Context): Intent {
        return Intent(
            Settings.ACTION_MANAGE_OVERLAY_PERMISSION,
            Uri.parse("package:${context.applicationContext.packageName}"),
        ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }

    @JvmStatic
    fun onAccessibilityChanged(context: Context) {
        appContext = context.applicationContext
        mainHandler.post {
            val shouldUseA11y = VScreenAccessibilityService.isConnected()
            if (pillRoot != null && shouldUseA11y != usingAccessibilityOverlay) {
                detachAllWindows()
            }
            syncVisibility(context.applicationContext)
            CapsuleTileService.requestTileUpdate(context.applicationContext)
        }
    }

    @JvmStatic
    fun syncVisibility(context: Context) {
        val app = context.applicationContext
        appContext = app
        mainHandler.post {
            if (!CapsulePrefs.isEnabled(app) || !canRenderOverlay(app)) {
                detachAllWindows()
                CapsuleTileService.requestTileUpdate(app)
                return@post
            }
            if (pillRoot == null || (pillAttachedConfirmed && pillRoot?.isAttachedToWindow == false)) {
                if (pillRoot != null) {
                    detachAllWindows()
                }
                attachPill(app)
            } else {
                handleDisplayMetricsChanged(app)
                refreshPillVisuals()
                restartFullscreenWatcherIfNeeded(app)
                scheduleAutoDock()
            }
            CapsuleTileService.requestTileUpdate(app)
        }
    }

    @JvmStatic
    fun hide(context: Context) {
        appContext = context.applicationContext
        mainHandler.post {
            detachAllWindows()
            CapsuleTileService.requestTileUpdate(context.applicationContext)
        }
    }

    @JvmStatic
    @JvmOverloads
    fun updateStatus(stateWire: String?, summary: String?, sessionId: String? = null) {
        val snap = CapsuleStatus.update(stateWire, summary, sessionId)
        mainHandler.post {
            mainHandler.removeCallbacks(completedResetRunnable)
            if (snap.state == CapsuleStatus.State.COMPLETED) {
                mainHandler.postDelayed(completedResetRunnable, COMPLETED_RESET_DELAY_MS)
            }
            if (snap.state.isUrgent && dockedHalfPill) {
                setDockedHalfPill(false, animated = true)
            }
            refreshPillVisuals()
            if (!snap.state.isUrgent) {
                scheduleAutoDock()
            }
            appContext?.let { CapsuleTileService.requestTileUpdate(it) }
        }
    }

    @JvmStatic
    fun updateBotIdentity(
        botId: String?,
        botName: String?,
        expression: String?,
        avatarRevision: Long,
    ) {
        CapsuleStatus.updateBot(botId, botName, expression, avatarRevision)
        mainHandler.post {
            refreshPillVisuals()
        }
    }

    @JvmStatic
    fun triggerAskScreen(context: Context, annotate: Boolean) {
        val app = context.applicationContext
        appContext = app
        mainHandler.post {
            captureCurrentScreen(app, annotate)
        }
    }

    @JvmStatic
    fun bringVibexToFront(context: Context) {
        try {
            val intent = Intent(context.applicationContext, MainActivity::class.java).apply {
                addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK or
                        Intent.FLAG_ACTIVITY_SINGLE_TOP or
                        Intent.FLAG_ACTIVITY_REORDER_TO_FRONT,
                )
            }
            context.applicationContext.startActivity(intent)
        } catch (err: Throwable) {
            Log.w(TAG, "failed to launch MainActivity: ${err.message}")
        }
    }

    // -------------------------------------------------------------------------
    // Window attachment & pill rendering
    // -------------------------------------------------------------------------

    private fun resolveOverlayHost(app: Context): Pair<WindowManager, Int>? {
        val a11y = VScreenAccessibilityService.instance
        if (a11y != null) {
            val wm = a11y.getSystemService(Context.WINDOW_SERVICE) as? WindowManager
            if (wm != null) {
                overlayWindowContext = null
                usingAccessibilityOverlay = true
                return wm to WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY
            }
        }
        if (Settings.canDrawOverlays(app)) {
            val hostCtx = createOverlayWindowContext(app)
            val wm = (hostCtx.getSystemService(Context.WINDOW_SERVICE) as? WindowManager)
                ?: (app.getSystemService(Context.WINDOW_SERVICE) as? WindowManager)
            if (wm != null) {
                overlayWindowContext = if (hostCtx !== app) hostCtx else null
                usingAccessibilityOverlay = false
                return wm to WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
            }
        }
        return null
    }

    private fun createOverlayWindowContext(app: Context): Context {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                val dm = app.getSystemService(DisplayManager::class.java)
                val display = dm?.getDisplay(Display.DEFAULT_DISPLAY)
                if (display != null) {
                    val displayCtx = app.createDisplayContext(display)
                    return displayCtx.createWindowContext(
                        WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
                        null,
                    )
                }
            } catch (err: Throwable) {
                Log.w(TAG, "failed to create overlay WindowContext: ${err.message}")
            }
        }
        return app
    }

    private fun screenSize(app: Context): Pair<Int, Int> {
        val wm = activeWindowManager ?: (app.getSystemService(Context.WINDOW_SERVICE) as? WindowManager)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R && wm != null) {
            try {
                val bounds = wm.maximumWindowMetrics.bounds
                if (bounds.width() > 0 && bounds.height() > 0) {
                    return bounds.width() to bounds.height()
                }
            } catch (_: Throwable) {
            }
        }
        val m = app.resources.displayMetrics
        return m.widthPixels to m.heightPixels
    }

    private fun targetYForCurrentScreen(app: Context): Int {
        val (_, screenH) = screenSize(app)
        return computeCapsuleY(
            screenH = screenH,
            yFraction = CapsulePrefs.getYFraction(app),
            minTopPx = dp(app, 64),
            bottomMarginPx = dp(app, 96),
        )
    }

    private fun buildFullscreenOverlayParams(
        windowType: Int,
        focusable: Boolean,
    ): WindowManager.LayoutParams {
        val flags = (if (focusable) 0 else WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE) or
            WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
            WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS or
            WindowManager.LayoutParams.FLAG_DRAWS_SYSTEM_BAR_BACKGROUNDS
        return WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.MATCH_PARENT,
            windowType,
            flags,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                fitInsetsTypes = 0
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
    }

    private fun attachPill(app: Context) {
        val (wm, windowType) = resolveOverlayHost(app) ?: return
        activeWindowManager = wm

        val (screenW, screenH) = screenSize(app)
        lastScreenW = screenW
        lastScreenH = screenH
        val dockedRight = CapsulePrefs.isDockedRight(app)
        val yPx = targetYForCurrentScreen(app)

        val layoutParams = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            windowType,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = computeCapsuleEdgeX(
                screenW = screenW,
                pillW = dp(app, 82),
                dockedRight = dockedRight,
                dockedHalfPill = false,
                edgeMarginPx = dp(app, 6),
            )
            y = yPx
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                fitInsetsTypes = 0
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                layoutInDisplayCutoutMode =
                    WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }

        // Keep root always View.VISIBLE so WindowManager continues dispatching live
        // WindowInsets / display changes and never drops overlay priority while hidden.
        val root = FrameLayout(app).apply {
            clipChildren = false
            clipToPadding = false
        }
        val content = FrameLayout(app).apply {
            clipChildren = false
            clipToPadding = false
        }

        // 1. Expanded monochrome dark glass pill
        val expanded = LinearLayout(app).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(app, 10), dp(app, 7), dp(app, 12), dp(app, 7))
            elevation = dp(app, 8).toFloat()
            background = GradientDrawable().apply {
                cornerRadius = dp(app, 18).toFloat()
                setColor(0xEB16161A.toInt())
                setStroke(1.coerceAtLeast(dp(app, 1)), 0x2EFFFFFF)
            }
        }

        val dot = View(app).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(0xFFA1A1AA.toInt())
            }
        }
        val botAvatar = CapsuleBotAvatarView(app).apply {
            visibility = View.GONE
        }
        val label = TextView(app).apply {
            text = "Vibex"
            setTextColor(0xFFF4F4F5.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            maxWidth = dp(app, 136)
        }
        expanded.addView(botAvatar, LinearLayout.LayoutParams(dp(app, 24), dp(app, 24)).apply {
            marginEnd = dp(app, 6)
        })
        expanded.addView(dot, LinearLayout.LayoutParams(dp(app, 7), dp(app, 7)).apply {
            marginEnd = dp(app, 6)
        })
        expanded.addView(label)

        // 2. Slim flush-to-edge docked handle tab inside a generous touch target
        val handleHitBox = FrameLayout(app).apply {
            visibility = View.GONE
        }
        val handleVisual = FrameLayout(app).apply {
            elevation = dp(app, 4).toFloat()
            background = buildDockedHandleBackground(app, dockedRight, 0xCC16161A.toInt(), 0x29FFFFFF)
        }
        val bar = View(app).apply {
            background = GradientDrawable().apply {
                cornerRadius = dp(app, 2).toFloat()
                setColor(0xCCA1A1AA.toInt())
            }
        }
        handleVisual.addView(
            bar,
            FrameLayout.LayoutParams(dp(app, 3), dp(app, 18), Gravity.CENTER),
        )
        handleHitBox.addView(
            handleVisual,
            FrameLayout.LayoutParams(
                dp(app, 10),
                dp(app, 46),
                Gravity.CENTER_VERTICAL or (if (dockedRight) Gravity.END else Gravity.START),
            ),
        )

        content.addView(
            expanded,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                dp(app, 32),
            ),
        )
        content.addView(
            handleHitBox,
            FrameLayout.LayoutParams(dp(app, 22), dp(app, 52)),
        )
        root.addView(
            content,
            FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ),
        )

        root.setOnApplyWindowInsetsListener { v, insets ->
            if (pillRoot === v && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val ctx = appContext ?: app
                if (CapsulePrefs.isHideInFullscreen(ctx)) {
                    val rootFs = isInsetsImmersiveFullscreen(insets)
                    if (fullscreenTracker.onRootInsets(rootFs) ||
                        hiddenForFullscreen != fullscreenTracker.isFullscreen
                    ) {
                        hiddenForFullscreen = fullscreenTracker.isFullscreen
                        applyPillVisibility()
                    }
                }
            }
            insets
        }

        root.addOnAttachStateChangeListener(object : View.OnAttachStateChangeListener {
            override fun onViewAttachedToWindow(v: View) {
                if (pillRoot === v) {
                    pillAttachedConfirmed = true
                    v.requestApplyInsets()
                }
            }

            override fun onViewDetachedFromWindow(v: View) {
                if (pillRoot === v) {
                    pillAttachedConfirmed = false
                    val ctx = appContext ?: app
                    mainHandler.post {
                        if (pillRoot === v && !v.isAttachedToWindow) {
                            Log.w(TAG, "capsule pill detached by system; re-attaching")
                            detachAllWindows()
                            if (CapsulePrefs.isEnabled(ctx) && canRenderOverlay(ctx)) {
                                attachPill(ctx)
                            }
                        }
                    }
                }
            }
        })

        attachPillTouchHandlers(app, root, layoutParams)

        try {
            wm.addView(root, layoutParams)
            pillRoot = root
            pillContent = content
            pillParams = layoutParams
            expandedPillView = expanded
            pillDot = dot
            pillBotAvatar = botAvatar
            pillLabel = label
            dockedHandleView = handleHitBox
            dockedBar = bar
            dockedHalfPill = false
            hiddenForFullscreen = false
            hiddenForCapture = false
            pillHiddenApplied = false
            pillAttachedConfirmed = false
            screenInteractive = app.getSystemService(PowerManager::class.java)?.isInteractive ?: true
            fullscreenTracker.reset()
            registerDisplayObservers(app)
            registerScreenReceiver(app)
            refreshPillVisuals()
            root.alpha = 0f
            root.scaleX = 0.85f
            root.scaleY = 0.85f
            root.post {
                if (pillRoot !== root || isPillHidden()) return@post
                snapPillToEdge(app, CapsulePrefs.isDockedRight(app), animated = false)
                root.animate()
                    .alpha(if (dockedHalfPill) 0.9f else 1f)
                    .scaleX(1f)
                    .scaleY(1f)
                    .setDuration(200L)
                    .setInterpolator(DecelerateInterpolator())
                    .start()
            }
            restartFullscreenWatcherIfNeeded(app)
            scheduleAutoDock()
        } catch (err: Throwable) {
            Log.w(TAG, "failed to attach capsule pill: ${err.message}")
            pillRoot = null
            pillContent = null
            pillParams = null
            overlayWindowContext = null
        }
    }

    private fun buildDockedHandleBackground(
        app: Context,
        dockedRight: Boolean,
        fillColor: Int,
        strokeColor: Int,
    ): GradientDrawable {
        val r = dp(app, 9).toFloat()
        return GradientDrawable().apply {
            cornerRadii = if (dockedRight) {
                floatArrayOf(r, r, 0f, 0f, 0f, 0f, r, r)
            } else {
                floatArrayOf(0f, 0f, r, r, r, r, 0f, 0f)
            }
            setColor(fillColor)
            setStroke(1, strokeColor)
        }
    }

    private fun attachPillTouchHandlers(
        app: Context,
        pill: View,
        params: WindowManager.LayoutParams,
    ) {
        val touchSlop = ViewConfiguration.get(app).scaledTouchSlop
        val longPressMs = ViewConfiguration.getLongPressTimeout().toLong().coerceIn(400L, 650L)

        var downRawX = 0f
        var downRawY = 0f
        var prevRawX = 0f
        var prevRawY = 0f
        var startX = 0
        var startY = 0
        var dragging = false
        var longPressed = false

        val longPressRunnable = Runnable {
            if (!dragging && !isPillHidden()) {
                longPressed = true
                pill.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                pill.animate().scaleX(1f).scaleY(1f).setDuration(100L).start()
                dismissArcMenu(animated = false)
                openSessionFromCapsule(app)
            }
        }

        pill.setOnTouchListener { _, event ->
            if (isPillHidden()) return@setOnTouchListener false
            when (event.action) {
                MotionEvent.ACTION_DOWN -> {
                    snapAnimator?.cancel()
                    mainHandler.removeCallbacks(autoDockRunnable)
                    downRawX = event.rawX
                    downRawY = event.rawY
                    prevRawX = event.rawX
                    prevRawY = event.rawY
                    startX = params.x
                    startY = params.y
                    dragging = false
                    longPressed = false
                    pill.animate().scaleX(0.94f).scaleY(0.94f).setDuration(80L).start()
                    mainHandler.postDelayed(longPressRunnable, longPressMs)
                    true
                }

                MotionEvent.ACTION_MOVE -> {
                    val dx = (event.rawX - downRawX).toInt()
                    val dy = (event.rawY - downRawY).toInt()
                    if (!dragging && (abs(dx) > touchSlop || abs(dy) > touchSlop)) {
                        dragging = true
                        mainHandler.removeCallbacks(longPressRunnable)
                        if (dockedHalfPill) setDockedHalfPill(false, animated = false)
                        dismissArcMenu(animated = false)
                    }
                    if (dragging) {
                        val (screenW, screenH) = screenSize(app)
                        params.x = (startX + dx).coerceIn(0, (screenW - pill.width).coerceAtLeast(0))
                        params.y = (startY + dy).coerceIn(dp(app, 48), (screenH - dp(app, 88)).coerceAtLeast(dp(app, 48)))
                        updateViewLayoutSafe(pill, params)
                        val stepDx = event.rawX - prevRawX
                        val stepDy = event.rawY - prevRawY
                        prevRawX = event.rawX
                        prevRawY = event.rawY
                        val normPx = dp(app, 18).coerceAtLeast(1).toFloat()
                        pillBotAvatar?.setGaze(
                            (stepDx / normPx).coerceIn(-1f, 1f),
                            (stepDy / normPx).coerceIn(-1f, 1f),
                        )
                    }
                    true
                }

                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    mainHandler.removeCallbacks(longPressRunnable)
                    pillBotAvatar?.clearGaze()
                    pill.animate().scaleX(1f).scaleY(1f).setDuration(100L).start()
                    if (dragging) {
                        val (screenW, screenH) = screenSize(app)
                        val centerX = params.x + pill.width / 2
                        val right = centerX >= screenW / 2
                        CapsulePrefs.setDockedRight(app, right)
                        CapsulePrefs.setYFraction(app, params.y.toFloat() / screenH.coerceAtLeast(1))
                        snapPillToEdge(app, right, animated = true)
                        scheduleAutoDock()
                    } else if (!longPressed && event.action == MotionEvent.ACTION_UP) {
                        handlePillTap(app)
                    }
                    true
                }

                else -> false
            }
        }
    }

    private fun handlePillTap(app: Context) {
        if (dockedHalfPill) {
            setDockedHalfPill(false, animated = true)
            pillBotAvatar?.triggerHappyBoost()
            scheduleAutoDock()
            return
        }
        if (CapsuleStatus.snapshot().state.isUrgent) {
            dismissArcMenu(animated = false)
            openSessionFromCapsule(app)
            return
        }
        if (arcMenuView != null) {
            dismissArcMenu(animated = true) {
                scheduleAutoDock()
            }
        } else {
            showArcMenu(app)
        }
    }

    private fun targetEdgeX(app: Context, right: Boolean, widthOverride: Int? = null): Int {
        val (screenW, _) = screenSize(app)
        val w = widthOverride
            ?: pillRoot?.width?.takeIf { it > 1 }
            ?: dp(app, if (dockedHalfPill) 22 else 82)
        return computeCapsuleEdgeX(
            screenW = screenW,
            pillW = w,
            dockedRight = right,
            dockedHalfPill = dockedHalfPill,
            edgeMarginPx = dp(app, 6),
        )
    }

    private fun snapPillToEdge(app: Context, right: Boolean, animated: Boolean) {
        if (isPillHidden()) return
        val pill = pillRoot ?: return
        val params = pillParams ?: return
        val (_, screenH) = screenSize(app)
        val clampedY = params.y.coerceIn(dp(app, 48), (screenH - dp(app, 88)).coerceAtLeast(dp(app, 48)))
        val targetX = targetEdgeX(app, right)
        snapAnimator?.cancel()

        if (!animated || abs(params.x - targetX) <= 2) {
            params.x = targetX
            params.y = clampedY
            updateViewLayoutSafe(pill, params)
            return
        }

        params.y = clampedY
        snapAnimator = ValueAnimator.ofInt(params.x, targetX).apply {
            duration = 210L
            interpolator = DecelerateInterpolator(1.6f)
            addUpdateListener { anim ->
                if (isPillHidden()) {
                    anim.cancel()
                    return@addUpdateListener
                }
                val curPill = pillRoot ?: return@addUpdateListener
                val curParams = pillParams ?: return@addUpdateListener
                curParams.x = anim.animatedValue as Int
                updateViewLayoutSafe(curPill, curParams)
            }
            start()
        }
    }

    private fun setDockedHalfPill(docked: Boolean, animated: Boolean) {
        val app = appContext ?: return
        if (dockedHalfPill == docked) return
        val root = pillRoot ?: return
        val expanded = expandedPillView ?: return
        val handle = dockedHandleView ?: return
        val dockedRight = CapsulePrefs.isDockedRight(app)

        dockedHalfPill = docked
        syncBotAvatarAnimationState()
        root.animate().cancel()

        if (isPillHidden()) {
            if (docked) {
                expanded.visibility = View.GONE
                val visual = handle.getChildAt(0)
                visual?.background = buildDockedHandleBackground(
                    app,
                    dockedRight,
                    0xCC16161A.toInt(),
                    0x29FFFFFF,
                )
                (visual?.layoutParams as? FrameLayout.LayoutParams)?.gravity =
                    Gravity.CENTER_VERTICAL or (if (dockedRight) Gravity.END else Gravity.START)
                handle.visibility = View.VISIBLE
            } else {
                handle.visibility = View.GONE
                expanded.visibility = View.VISIBLE
            }
            root.requestLayout()
            return
        }

        if (docked) {
            val swapToHandle = {
                if (dockedHalfPill && pillRoot === root) {
                    expanded.visibility = View.GONE
                    val visual = handle.getChildAt(0)
                    visual?.background = buildDockedHandleBackground(
                        app,
                        dockedRight,
                        0xCC16161A.toInt(),
                        0x29FFFFFF,
                    )
                    (visual?.layoutParams as? FrameLayout.LayoutParams)?.gravity =
                        Gravity.CENTER_VERTICAL or (if (dockedRight) Gravity.END else Gravity.START)
                    handle.visibility = View.VISIBLE
                    root.requestLayout()
                    root.post {
                        if (pillRoot !== root || isPillHidden()) return@post
                        snapPillToEdge(app, dockedRight, animated = false)
                        if (animated) {
                            val slideFrom = (if (dockedRight) 1 else -1) * dp(app, 10).toFloat()
                            root.translationX = slideFrom
                            root.scaleX = 1f
                            root.alpha = 0.35f
                            root.animate()
                                .translationX(0f)
                                .alpha(0.9f)
                                .setDuration(180L)
                                .setInterpolator(DecelerateInterpolator())
                                .start()
                        } else {
                            root.translationX = 0f
                            root.scaleX = 1f
                            root.alpha = 0.9f
                        }
                    }
                }
            }
            if (animated) {
                val shift = (if (dockedRight) 1 else -1) * dp(app, 20).toFloat()
                root.animate()
                    .translationX(shift)
                    .scaleX(0.72f)
                    .alpha(0.25f)
                    .setDuration(140L)
                    .setInterpolator(AccelerateInterpolator())
                    .withEndAction { swapToHandle() }
                    .start()
            } else {
                swapToHandle()
            }
        } else {
            handle.visibility = View.GONE
            expanded.visibility = View.VISIBLE
            root.requestLayout()
            root.post {
                if (pillRoot !== root || isPillHidden()) return@post
                snapPillToEdge(app, dockedRight, animated = false)
                if (animated) {
                    val slideFrom = (if (dockedRight) 1 else -1) * dp(app, 18).toFloat()
                    root.translationX = slideFrom
                    root.scaleX = 0.8f
                    root.alpha = 0.55f
                    root.animate()
                        .translationX(0f)
                        .scaleX(1f)
                        .alpha(1f)
                        .setDuration(220L)
                        .setInterpolator(OvershootInterpolator(0.85f))
                        .start()
                } else {
                    root.translationX = 0f
                    root.scaleX = 1f
                    root.alpha = 1f
                }
            }
        }
    }

    private fun refreshPillVisuals() {
        val app = appContext ?: return
        val expanded = expandedPillView ?: return
        val dot = pillDot ?: return
        val botAvatar = pillBotAvatar
        val label = pillLabel ?: return
        val bar = dockedBar
        val snap = CapsuleStatus.snapshot()
        val bot = snap.bot

        val title = snap.summary.trim()
        val idleLabel = title.ifEmpty { bot?.botName?.takeIf { it.isNotBlank() } ?: "Vibex" }
        val (dotColor, bgColor, strokeColor, text, shouldPulse) = when (snap.state) {
            CapsuleStatus.State.RUNNING -> PillStyle(
                dot = 0xFF38BDF8.toInt(),
                bg = 0xEB16161A.toInt(),
                stroke = 0x4D38BDF8,
                label = title.ifEmpty { "运行中" },
                pulse = true,
            )

            CapsuleStatus.State.APPROVAL_NEEDED -> PillStyle(
                dot = 0xFFF59E0B.toInt(),
                bg = 0xF02B1C06.toInt(),
                stroke = 0x99F59E0B.toInt(),
                label = title.ifEmpty { "待审批" },
                pulse = true,
            )

            CapsuleStatus.State.QUESTION_NEEDED -> PillStyle(
                dot = 0xFFF59E0B.toInt(),
                bg = 0xF02B1C06.toInt(),
                stroke = 0x99F59E0B.toInt(),
                label = title.ifEmpty { "待回答" },
                pulse = true,
            )

            CapsuleStatus.State.COMPLETED -> PillStyle(
                dot = 0xFF22C55E.toInt(),
                bg = 0xEB16161A.toInt(),
                stroke = 0x5522C55E,
                label = title.ifEmpty { "已完成" },
                pulse = false,
            )

            CapsuleStatus.State.FAILED -> PillStyle(
                dot = 0xFFF43F5E.toInt(),
                bg = 0xF02B0B10.toInt(),
                stroke = 0x99F43F5E.toInt(),
                label = title.ifEmpty { "异常" },
                pulse = true,
            )

            CapsuleStatus.State.IDLE -> PillStyle(
                dot = 0xFFA1A1AA.toInt(),
                bg = 0xEB16161A.toInt(),
                stroke = 0x2EFFFFFF,
                label = idleLabel,
                pulse = false,
            )
        }

        (dot.background as? GradientDrawable)?.setColor(dotColor)
        (bar?.background as? GradientDrawable)?.setColor(
            if (snap.state == CapsuleStatus.State.IDLE) 0xCCA1A1AA.toInt() else dotColor,
        )
        (expanded.background as? GradientDrawable)?.apply {
            cornerRadius = dp(app, if (bot != null) 20 else 18).toFloat()
            setColor(bgColor)
            setStroke(1, strokeColor)
        }
        label.text = text

        if (bot != null && botAvatar != null) {
            val expr = CapsuleStatus.effectiveBotExpression(snap.state, bot)
            dot.visibility = View.GONE
            updateDotPulse(dot, false)
            botAvatar.visibility = View.VISIBLE
            botAvatar.setBot(bot.botId, expr, bot.avatarRevision, darkMode = true)
            expanded.setPadding(dp(app, 7), dp(app, 5), dp(app, 12), dp(app, 5))
            val targetH = dp(app, 36)
            if (expanded.layoutParams?.height != targetH) {
                expanded.layoutParams = (expanded.layoutParams as? FrameLayout.LayoutParams
                    ?: FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, targetH))
                    .apply { height = targetH }
            }
            arcHubBotAvatar?.setBot(bot.botId, expr, bot.avatarRevision, darkMode = true)
        } else {
            botAvatar?.clearBot()
            botAvatar?.visibility = View.GONE
            dot.visibility = View.VISIBLE
            updateDotPulse(dot, shouldPulse)
            expanded.setPadding(dp(app, 10), dp(app, 7), dp(app, 12), dp(app, 7))
            val targetH = dp(app, 32)
            if (expanded.layoutParams?.height != targetH) {
                expanded.layoutParams = (expanded.layoutParams as? FrameLayout.LayoutParams
                    ?: FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, targetH))
                    .apply { height = targetH }
            }
        }

        syncBotAvatarAnimationState()
        applyPillVisibility()
        pillRoot?.post {
            if (!isPillHidden()) {
                snapPillToEdge(app, CapsulePrefs.isDockedRight(app), animated = false)
            }
        }
    }

    private fun updateDotPulse(dot: View, pulse: Boolean) {
        if (pulse) {
            if (dotPulseAnimator?.isRunning != true) {
                dotPulseAnimator?.cancel()
                dotPulseAnimator = ObjectAnimator.ofFloat(dot, View.ALPHA, 1f, 0.35f).apply {
                    duration = 850L
                    repeatMode = ValueAnimator.REVERSE
                    repeatCount = ValueAnimator.INFINITE
                    start()
                }
            }
        } else {
            dotPulseAnimator?.cancel()
            dotPulseAnimator = null
            dot.alpha = 1f
        }
    }

    private fun isPillHidden(): Boolean = hiddenForFullscreen || hiddenForCapture

    private fun applyPillVisibility(force: Boolean = false) {
        val pill = pillRoot ?: return
        val content = pillContent ?: return
        val params = pillParams ?: return
        val app = appContext ?: return
        val shouldHide = isPillHidden()

        // Always keep the WindowManager root view View.VISIBLE so Surface & InsetsState
        // dispatch remain active and Android does not freeze the background process.
        if (pill.visibility != View.VISIBLE) {
            pill.visibility = View.VISIBLE
        }
        if (!force && shouldHide == pillHiddenApplied) {
            syncBotAvatarAnimationState()
            return
        }
        pillHiddenApplied = shouldHide
        syncBotAvatarAnimationState()

        if (shouldHide) {
            pill.animate().cancel()
            snapAnimator?.cancel()
            mainHandler.removeCallbacks(autoDockRunnable)
            if (hiddenForFullscreen) {
                dismissArcMenu(animated = false)
            }
            content.visibility = View.GONE
            params.flags = params.flags or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE
            params.alpha = 0f
            params.width = 1
            params.height = 1
            params.x = 0
            params.y = 0
            updateViewLayoutSafe(pill, params)
        } else {
            pill.animate().cancel()
            content.visibility = View.VISIBLE
            pill.translationX = 0f
            pill.scaleX = 1f
            pill.scaleY = 1f
            pill.alpha = if (arcMenuView != null) 0f else if (dockedHalfPill) 0.9f else 1f

            params.flags = params.flags and WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE.inv()
            params.alpha = 1f
            params.width = WindowManager.LayoutParams.WRAP_CONTENT
            params.height = WindowManager.LayoutParams.WRAP_CONTENT

            val (screenW, screenH) = screenSize(app)
            lastScreenW = screenW
            lastScreenH = screenH
            val dockedRight = CapsulePrefs.isDockedRight(app)
            val unspecified = View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED)
            pill.measure(unspecified, unspecified)
            val measuredW = pill.measuredWidth.takeIf { it > 1 }
            params.x = targetEdgeX(app, dockedRight, widthOverride = measuredW)
            params.y = targetYForCurrentScreen(app)

            updateViewLayoutSafe(pill, params)
            pill.requestLayout()
            pill.invalidate()
            pill.post {
                if (pillRoot === pill && !isPillHidden()) {
                    snapPillToEdge(app, CapsulePrefs.isDockedRight(app), animated = false)
                }
            }
            scheduleAutoDock()
        }
    }

    private fun scheduleAutoDock() {
        mainHandler.removeCallbacks(autoDockRunnable)
        val app = appContext ?: return
        if (isPillHidden()) return
        if (CapsulePrefs.isAutoDockEdge(app) && !CapsuleStatus.snapshot().state.isUrgent) {
            mainHandler.postDelayed(autoDockRunnable, IDLE_DOCK_DELAY_MS)
        }
    }

    private fun restartFullscreenWatcherIfNeeded(app: Context) {
        mainHandler.removeCallbacks(fullscreenPollRunnable)
        mainHandler.removeCallbacks(fullscreenRecheckShortRunnable)
        mainHandler.removeCallbacks(fullscreenRecheckLongRunnable)
        fullscreenTracker.reset()
        if (!CapsulePrefs.isHideInFullscreen(app) || pillRoot == null) {
            hiddenForFullscreen = false
            applyPillVisibility()
            return
        }
        pillRoot?.requestApplyInsets()
        evaluateFullscreenState(app)
        mainHandler.postDelayed(fullscreenPollRunnable, FULLSCREEN_POLL_MS)
    }

    private fun evaluateFullscreenState(app: Context) {
        if (pillRoot == null || !CapsulePrefs.isHideInFullscreen(app)) return
        val rootFs = queryRootWindowInsetsFullscreen()
        val metricsFs = queryWindowMetricsFullscreen(app)
        fullscreenTracker.onSample(rootFs, metricsFs)
        if (hiddenForFullscreen != fullscreenTracker.isFullscreen) {
            hiddenForFullscreen = fullscreenTracker.isFullscreen
            applyPillVisibility()
        }
    }

    private fun isInsetsImmersiveFullscreen(insets: WindowInsets): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return false
        val statusVisible = insets.isVisible(WindowInsets.Type.statusBars())
        val navVisible = insets.isVisible(WindowInsets.Type.navigationBars())
        return !statusVisible && !navVisible
    }

    private fun queryRootWindowInsetsFullscreen(): Boolean? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return null
        val insets = pillRoot?.rootWindowInsets ?: return null
        return try {
            isInsetsImmersiveFullscreen(insets)
        } catch (_: Throwable) {
            null
        }
    }

    private fun queryWindowMetricsFullscreen(app: Context): Boolean? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return null
        val wm = activeWindowManager ?: (app.getSystemService(Context.WINDOW_SERVICE) as? WindowManager)
            ?: return null
        return try {
            isInsetsImmersiveFullscreen(wm.currentWindowMetrics.windowInsets)
        } catch (_: Throwable) {
            null
        }
    }

    private fun registerDisplayObservers(app: Context) {
        if (!displayListenerRegistered) {
            try {
                val dm = app.getSystemService(DisplayManager::class.java)
                dm?.registerDisplayListener(displayListener, mainHandler)
                displayListenerRegistered = dm != null
            } catch (err: Throwable) {
                Log.w(TAG, "failed to register DisplayListener: ${err.message}")
            }
        }
        if (!componentCallbacksRegistered) {
            try {
                app.registerComponentCallbacks(componentCallbacks)
                componentCallbacksRegistered = true
            } catch (err: Throwable) {
                Log.w(TAG, "failed to register ComponentCallbacks: ${err.message}")
            }
        }
    }

    private fun unregisterDisplayObservers() {
        val ctx = appContext
        if (displayListenerRegistered && ctx != null) {
            try {
                val dm = ctx.getSystemService(DisplayManager::class.java)
                dm?.unregisterDisplayListener(displayListener)
            } catch (_: Throwable) {
            }
        }
        displayListenerRegistered = false

        if (componentCallbacksRegistered && ctx != null) {
            try {
                ctx.unregisterComponentCallbacks(componentCallbacks)
            } catch (_: Throwable) {
            }
        }
        componentCallbacksRegistered = false
    }

    private fun registerScreenReceiver(app: Context) {
        if (screenReceiver != null) return
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                screenInteractive = intent.action != Intent.ACTION_SCREEN_OFF
                mainHandler.post {
                    syncBotAvatarAnimationState()
                }
            }
        }
        val filter = IntentFilter().apply {
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_SCREEN_OFF)
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                app.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
            } else {
                app.registerReceiver(receiver, filter)
            }
            screenReceiver = receiver
        } catch (_: Throwable) {
            screenReceiver = null
        }
    }

    private fun unregisterScreenReceiver() {
        val ctx = appContext
        val receiver = screenReceiver
        screenReceiver = null
        if (ctx != null && receiver != null) {
            try {
                ctx.unregisterReceiver(receiver)
            } catch (_: Throwable) {
            }
        }
    }

    /**
     * Enforces strict 0fps battery pause whenever the 3D Bot avatar is not
     * actually visible on an interactive screen, and guarantees at most one
     * live 3D avatar (pill OR arc-menu hub) animates at a time.
     */
    private fun syncBotAvatarAnimationState() {
        val hasBot = CapsuleStatus.snapshot().bot != null
        val pillVisible = hasBot &&
            screenInteractive &&
            !dockedHalfPill &&
            !isPillHidden() &&
            arcMenuView == null
        val hubVisible = hasBot &&
            screenInteractive &&
            !isPillHidden() &&
            arcMenuView != null &&
            !arcClosing
        pillBotAvatar?.setAnimationActive(pillVisible)
        arcHubBotAvatar?.setAnimationActive(hubVisible)
    }

    private fun onDefaultDisplayChanged(app: Context) {
        handleDisplayMetricsChanged(app)
        pillRoot?.requestApplyInsets()
        if (CapsulePrefs.isHideInFullscreen(app)) {
            evaluateFullscreenState(app)
            mainHandler.removeCallbacks(fullscreenRecheckShortRunnable)
            mainHandler.removeCallbacks(fullscreenRecheckLongRunnable)
            mainHandler.postDelayed(fullscreenRecheckShortRunnable, FULLSCREEN_RECHECK_SHORT_MS)
            mainHandler.postDelayed(fullscreenRecheckLongRunnable, FULLSCREEN_RECHECK_LONG_MS)
        }
    }

    private fun handleDisplayMetricsChanged(app: Context) {
        val pill = pillRoot ?: return
        val params = pillParams ?: return
        val (w, h) = screenSize(app)
        if (w <= 0 || h <= 0) return
        if (w == lastScreenW && h == lastScreenH) return
        lastScreenW = w
        lastScreenH = h

        if (arcMenuView != null) {
            dismissArcMenu(animated = false)
        }
        if (!isPillHidden()) {
            params.y = targetYForCurrentScreen(app)
            snapPillToEdge(app, CapsulePrefs.isDockedRight(app), animated = false)
            pill.post {
                if (pillRoot === pill && !isPillHidden()) {
                    snapPillToEdge(app, CapsulePrefs.isDockedRight(app), animated = false)
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Monochrome Vector-Icon Fan / Arc Menu with Spring Animations
    // -------------------------------------------------------------------------

    private data class ArcAction(
        val icon: CapsuleIconKind,
        val label: String,
        val accentTint: Int = 0xFFF4F4F5.toInt(),
        val onClick: () -> Unit,
        val onLongClick: (() -> Unit)? = null,
    )

    private fun showArcMenu(app: Context) {
        dismissArcMenu(animated = false)
        val wm = activeWindowManager ?: return
        val pParams = pillParams ?: return
        val pill = pillRoot ?: return
        val windowType = if (usingAccessibilityOverlay) {
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY
        } else {
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
        }

        val (screenW, screenH) = screenSize(app)
        val dockedRight = CapsulePrefs.isDockedRight(app)
        val edgePad = dp(app, 30)
        val anchorX = if (dockedRight) screenW - edgePad else edgePad
        val anchorY = (pParams.y + (pill.height.takeIf { it > 0 } ?: dp(app, 34)) / 2)
            .coerceIn(dp(app, 148), (screenH - dp(app, 156)).coerceAtLeast(dp(app, 148)))

        val actions = ArrayList<ArcAction>()
        val status = CapsuleStatus.snapshot().state
        if (status == CapsuleStatus.State.RUNNING ||
            status == CapsuleStatus.State.COMPLETED ||
            status == CapsuleStatus.State.FAILED
        ) {
            val label = if (status == CapsuleStatus.State.RUNNING) "进度" else "结果"
            actions.add(
                ArcAction(
                    icon = CapsuleIconKind.PROGRESS,
                    label = label,
                    onClick = {
                        dismissArcMenu(animated = true) {
                            openSessionFromCapsule(app)
                        }
                    },
                ),
            )
        }
        actions.add(
            ArcAction(
                icon = CapsuleIconKind.ASK_SCREEN,
                label = "问这屏",
                onClick = {
                    captureCurrentScreen(app, annotate = false)
                },
                onLongClick = {
                    captureCurrentScreen(app, annotate = true)
                },
            ),
        )
        actions.add(
            ArcAction(
                icon = CapsuleIconKind.ANNOTATE,
                label = "框选标注",
                onClick = {
                    captureCurrentScreen(app, annotate = true)
                },
            ),
        )
        actions.add(
            ArcAction(
                icon = CapsuleIconKind.VOICE,
                label = "说话",
                onClick = {
                    dismissArcMenu(animated = false)
                    triggerVoiceFromCapsule(app)
                },
            ),
        )
        actions.add(
            ArcAction(
                icon = CapsuleIconKind.TYPE,
                label = "打字",
                onClick = {
                    dismissArcMenu(animated = false)
                    showQuickAskOverlay(app)
                },
            ),
        )
        actions.add(
            ArcAction(
                icon = CapsuleIconKind.HIDE,
                label = "隐藏",
                accentTint = 0xFFA1A1AA.toInt(),
                onClick = {
                    dismissArcMenu(animated = false)
                    CapsulePrefs.setEnabled(app, false)
                    detachAllWindows()
                    CapsuleTileService.requestTileUpdate(app)
                    Toast.makeText(app, "悬浮胶囊已隐藏，可在设置或快捷磁贴中重新开启", Toast.LENGTH_SHORT).show()
                },
            ),
        )

        val backdrop = FrameLayout(app).apply {
            setBackgroundColor(0x88000000.toInt())
            alpha = 0f
            setOnClickListener {
                dismissArcMenu(animated = true) {
                    scheduleAutoDock()
                }
            }
        }

        // Center hub anchored where the capsule was: features the live 3D Bot
        // when bound to a Bot session, or the crisp close glyph otherwise.
        val snapForHub = CapsuleStatus.snapshot()
        val hubBot = snapForHub.bot
        val hubSize = dp(app, if (hubBot != null) 50 else 42)
        val hubStrokeColor = when {
            hubBot == null -> 0x3DFFFFFF
            snapForHub.state == CapsuleStatus.State.RUNNING -> 0x7738BDF8
            snapForHub.state.isUrgent -> 0xCCF59E0B.toInt()
            snapForHub.state == CapsuleStatus.State.COMPLETED -> 0x8822C55E.toInt()
            snapForHub.state == CapsuleStatus.State.FAILED -> 0xCCF43F5E.toInt()
            else -> 0x4DFFFFFF
        }
        var createdHubBotAvatar: CapsuleBotAvatarView? = null
        val hubBtn = FrameLayout(app).apply {
            elevation = dp(app, 10).toFloat()
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(0xF518181B.toInt())
                setStroke(1.coerceAtLeast(dp(app, 1)), hubStrokeColor)
            }
            if (hubBot != null) {
                val hubAvatar = CapsuleBotAvatarView(app).apply {
                    setBot(
                        hubBot.botId,
                        CapsuleStatus.effectiveBotExpression(snapForHub.state, hubBot),
                        hubBot.avatarRevision,
                        darkMode = true,
                    )
                    triggerHappyBoost()
                }
                createdHubBotAvatar = hubAvatar
                addView(
                    hubAvatar,
                    FrameLayout.LayoutParams(dp(app, 38), dp(app, 38), Gravity.CENTER),
                )
            } else {
                addView(
                    CapsuleIconView(app, CapsuleIconKind.CLOSE, tintColor = 0xFFE4E4E7.toInt(), strokeDp = 1.9f),
                    FrameLayout.LayoutParams(dp(app, 18), dp(app, 18), Gravity.CENTER),
                )
            }
            setOnClickListener {
                dismissArcMenu(animated = true) {
                    scheduleAutoDock()
                }
            }
            scaleX = 0.65f
            scaleY = 0.65f
            rotation = if (hubBot != null) 0f else -45f
            alpha = 0f
        }
        backdrop.addView(
            hubBtn,
            FrameLayout.LayoutParams(hubSize, hubSize).apply {
                leftMargin = (anchorX - hubSize / 2).coerceIn(dp(app, 8), screenW - hubSize - dp(app, 8))
                topMargin = (anchorY - hubSize / 2).coerceIn(dp(app, 48), screenH - hubSize - dp(app, 48))
            },
        )

        val circleSize = dp(app, 44)
        val itemWidth = dp(app, 58)
        val itemHeight = dp(app, 62)
        val radius = dp(app, if (actions.size >= 6) 118 else 108).toFloat()
        val count = actions.size
        // Wide angular spread guarantees >= 60dp center spacing — zero overlap.
        val halfSpreadDeg = if (count >= 6) 76.0 else 68.0
        val startAngleDeg = if (dockedRight) 180.0 - halfSpreadDeg else -halfSpreadDeg
        val endAngleDeg = if (dockedRight) 180.0 + halfSpreadDeg else halfSpreadDeg

        val animItems = ArrayList<ArcItemAnim>(count)

        for ((idx, act) in actions.withIndex()) {
            val fraction = if (count <= 1) 0.5 else idx.toDouble() / (count - 1).toDouble()
            val angleRad = Math.toRadians(startAngleDeg + (endAngleDeg - startAngleDeg) * fraction)
            val cx = (anchorX + cos(angleRad) * radius).toInt()
            val cy = (anchorY + sin(angleRad) * radius).toInt()
            val left = (cx - itemWidth / 2).coerceIn(dp(app, 8), screenW - itemWidth - dp(app, 8))
            val top = (cy - circleSize / 2).coerceIn(dp(app, 48), screenH - itemHeight - dp(app, 36))

            val itemCol = LinearLayout(app).apply {
                orientation = LinearLayout.VERTICAL
                gravity = Gravity.CENTER_HORIZONTAL
                clipChildren = false
                clipToPadding = false
            }

            val iconCircle = FrameLayout(app).apply {
                elevation = dp(app, 8).toFloat()
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(0xF21C1C21.toInt())
                    setStroke(1, 0x33FFFFFF)
                }
                addView(
                    CapsuleIconView(app, act.icon, tintColor = act.accentTint, strokeDp = 1.8f),
                    FrameLayout.LayoutParams(dp(app, 20), dp(app, 20), Gravity.CENTER),
                )
            }

            val microLabel = TextView(app).apply {
                text = act.label
                gravity = Gravity.CENTER
                setTextColor(0xFFE4E4E7.toInt())
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 10f)
                setShadowLayer(4f, 0f, 1.5f, 0xCC000000.toInt())
                maxLines = 1
            }

            itemCol.addView(iconCircle, LinearLayout.LayoutParams(circleSize, circleSize))
            itemCol.addView(
                microLabel,
                LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                    ViewGroup.LayoutParams.WRAP_CONTENT,
                ).apply { topMargin = dp(app, 4) },
            )

            // Tactile scale-down feedback on touch
            itemCol.setOnTouchListener { v, ev ->
                when (ev.action) {
                    MotionEvent.ACTION_DOWN ->
                        v.animate().scaleX(0.90f).scaleY(0.90f).setDuration(70L).start()
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL ->
                        v.animate().scaleX(1f).scaleY(1f).setDuration(90L).start()
                }
                false
            }
            itemCol.setOnClickListener { act.onClick() }
            if (act.onLongClick != null) {
                itemCol.setOnLongClickListener {
                    act.onLongClick.invoke()
                    true
                }
            }

            val finalCenterX = left + itemWidth / 2f
            val finalCenterY = top + circleSize / 2f
            val fromDx = anchorX - finalCenterX
            val fromDy = anchorY - finalCenterY

            itemCol.translationX = fromDx
            itemCol.translationY = fromDy
            itemCol.scaleX = 0.35f
            itemCol.scaleY = 0.35f
            itemCol.alpha = 0f

            backdrop.addView(
                itemCol,
                FrameLayout.LayoutParams(itemWidth, itemHeight).apply {
                    leftMargin = left
                    topMargin = top
                },
            )
            animItems.add(ArcItemAnim(itemCol, fromDx, fromDy))
        }

        val menuParams = buildFullscreenOverlayParams(windowType, focusable = false)

        try {
            wm.addView(backdrop, menuParams)
            arcMenuView = backdrop
            arcHubView = hubBtn
            arcHubBotAvatar = createdHubBotAvatar
            arcItemAnims = animItems
            arcClosing = false
            syncBotAvatarAnimationState()

            // Smoothly hide the wide pill while the circular hub is active
            pill.animate().alpha(0f).setDuration(120L).start()

            // Fade in full edge-to-edge dim scrim
            backdrop.animate()
                .alpha(1f)
                .setDuration(180L)
                .setInterpolator(DecelerateInterpolator())
                .start()

            // Spring open the center close hub
            hubBtn.animate()
                .alpha(1f)
                .scaleX(1f)
                .scaleY(1f)
                .rotation(0f)
                .setDuration(200L)
                .setInterpolator(OvershootInterpolator(1.05f))
                .start()

            // Spring open fan items with subtle radial stagger
            for ((idx, item) in animItems.withIndex()) {
                item.view.animate()
                    .translationX(0f)
                    .translationY(0f)
                    .scaleX(1f)
                    .scaleY(1f)
                    .alpha(1f)
                    .setStartDelay((idx * 20).toLong())
                    .setDuration(240L)
                    .setInterpolator(OvershootInterpolator(1.05f))
                    .start()
            }
        } catch (err: Throwable) {
            Log.w(TAG, "failed to show arc menu: ${err.message}")
            pill.alpha = 1f
        }
    }

    private fun dismissArcMenu(animated: Boolean, onClosed: (() -> Unit)? = null) {
        val view = arcMenuView ?: run {
            onClosed?.invoke()
            return
        }
        if (arcClosing) {
            if (!animated) {
                arcClosing = false
                arcHubBotAvatar?.setAnimationActive(false)
                arcHubBotAvatar = null
                arcMenuView = null
                arcHubView = null
                arcItemAnims = emptyList()
                removeViewSafe(view)
                restorePillAlphaAfterMenu()
                onClosed?.invoke()
            }
            return
        }

        if (!animated) {
            arcClosing = false
            arcHubBotAvatar?.setAnimationActive(false)
            arcHubBotAvatar = null
            arcMenuView = null
            arcHubView = null
            arcItemAnims = emptyList()
            removeViewSafe(view)
            restorePillAlphaAfterMenu()
            onClosed?.invoke()
            return
        }

        arcClosing = true
        val hadBotHub = arcHubBotAvatar != null
        syncBotAvatarAnimationState()
        val hub = arcHubView
        val items = arcItemAnims

        hub?.animate()
            ?.alpha(0f)
            ?.scaleX(0.65f)
            ?.scaleY(0.65f)
            ?.rotation(if (hadBotHub) 0f else 45f)
            ?.setDuration(130L)
            ?.setInterpolator(AccelerateInterpolator())
            ?.start()

        for (item in items) {
            item.view.animate()
                .translationX(item.fromDx * 0.55f)
                .translationY(item.fromDy * 0.55f)
                .scaleX(0.45f)
                .scaleY(0.45f)
                .alpha(0f)
                .setStartDelay(0L)
                .setDuration(140L)
                .setInterpolator(AccelerateInterpolator())
                .start()
        }

        view.animate()
            .alpha(0f)
            .setDuration(155L)
            .setInterpolator(AccelerateInterpolator())
            .setListener(object : AnimatorListenerAdapter() {
                override fun onAnimationEnd(animation: Animator) {
                    if (arcMenuView === view) {
                        arcHubBotAvatar?.setAnimationActive(false)
                        arcHubBotAvatar = null
                        arcMenuView = null
                        arcHubView = null
                        arcItemAnims = emptyList()
                        arcClosing = false
                        removeViewSafe(view)
                    }
                    restorePillAlphaAfterMenu()
                    onClosed?.invoke()
                }
            })
            .start()
    }

    private fun restorePillAlphaAfterMenu() {
        syncBotAvatarAnimationState()
        val pill = pillRoot ?: return
        if (!hiddenForCapture && !hiddenForFullscreen) {
            val targetAlpha = if (dockedHalfPill) 0.9f else 1f
            pill.animate().alpha(targetAlpha).setDuration(140L).start()
        }
    }

    // -------------------------------------------------------------------------
    // Floating Quick Ask overlay
    // -------------------------------------------------------------------------

    private fun showQuickAskOverlay(app: Context) {
        dismissQuickAskOverlay()
        val wm = activeWindowManager ?: return
        val windowType = if (usingAccessibilityOverlay) {
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY
        } else {
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
        }

        var newSession = false

        val root = FrameLayout(app).apply {
            setBackgroundColor(0x88000000.toInt())
            alpha = 0f
            setOnClickListener {
                dismissQuickAskOverlay()
                scheduleAutoDock()
            }
        }

        val card = LinearLayout(app).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(app, 16), dp(app, 14), dp(app, 16), dp(app, 14))
            background = GradientDrawable().apply {
                cornerRadius = dp(app, 20).toFloat()
                setColor(0xFA18181B.toInt())
                setStroke(1, 0x33FFFFFF)
            }
            isClickable = true
            scaleX = 0.94f
            scaleY = 0.94f
        }

        val titleRow = LinearLayout(app).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val title = TextView(app).apply {
            text = "快速发送给 Vibex"
            setTextColor(0xFFF4F4F5.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
        }
        val modeChip = TextView(app).apply {
            text = "当前会话"
            setTextColor(0xFFD4D4D8.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(app, 10), dp(app, 4), dp(app, 10), dp(app, 4))
            background = GradientDrawable().apply {
                cornerRadius = dp(app, 12).toFloat()
                setColor(0xFF27272A.toInt())
            }
            setOnClickListener {
                newSession = !newSession
                text = if (newSession) "新建会话" else "当前会话"
                (background as? GradientDrawable)?.setColor(
                    if (newSession) 0xFFF4F4F5.toInt() else 0xFF27272A.toInt(),
                )
                setTextColor(if (newSession) 0xFF18181B.toInt() else 0xFFD4D4D8.toInt())
            }
        }
        titleRow.addView(title, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        titleRow.addView(modeChip)

        val input = EditText(app).apply {
            hint = "输入指令或问题…"
            setHintTextColor(0xFF71717A.toInt())
            setTextColor(0xFFF4F4F5.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
            minLines = 2
            maxLines = 5
            background = GradientDrawable().apply {
                cornerRadius = dp(app, 12).toFloat()
                setColor(0xFF27272A.toInt())
            }
            setPadding(dp(app, 12), dp(app, 10), dp(app, 12), dp(app, 10))
        }

        val actionRow = LinearLayout(app).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.END
        }
        val cancelBtn = TextView(app).apply {
            text = "取消"
            setTextColor(0xFFA1A1AA.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(dp(app, 14), dp(app, 8), dp(app, 14), dp(app, 8))
            setOnClickListener {
                dismissQuickAskOverlay()
                scheduleAutoDock()
            }
        }
        val sendBtn = TextView(app).apply {
            text = "发送"
            setTextColor(0xFF18181B.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(dp(app, 18), dp(app, 8), dp(app, 18), dp(app, 8))
            background = GradientDrawable().apply {
                cornerRadius = dp(app, 16).toFloat()
                setColor(0xFFF4F4F5.toInt())
            }
            setOnClickListener {
                val prompt = input.text?.toString()?.trim().orEmpty()
                if (prompt.isNotEmpty()) {
                    NativeHost.nativeCapsuleQuickAsk(prompt, newSession)
                    Toast.makeText(app, "已发送给 Vibex", Toast.LENGTH_SHORT).show()
                }
                dismissQuickAskOverlay()
                scheduleAutoDock()
            }
        }
        actionRow.addView(cancelBtn)
        actionRow.addView(
            sendBtn,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { marginStart = dp(app, 8) },
        )

        card.addView(titleRow)
        card.addView(
            input,
            LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply {
                topMargin = dp(app, 10)
                bottomMargin = dp(app, 12)
            },
        )
        card.addView(actionRow)

        val cardLp = FrameLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.WRAP_CONTENT,
            Gravity.CENTER,
        ).apply {
            leftMargin = dp(app, 20)
            rightMargin = dp(app, 20)
        }
        root.addView(card, cardLp)

        val lp = buildFullscreenOverlayParams(windowType, focusable = true).apply {
            softInputMode = WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE or
                WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE
        }

        try {
            wm.addView(root, lp)
            quickAskView = root
            root.animate().alpha(1f).setDuration(160L).start()
            card.animate()
                .scaleX(1f)
                .scaleY(1f)
                .setDuration(180L)
                .setInterpolator(DecelerateInterpolator())
                .start()
            input.requestFocus()
        } catch (err: Throwable) {
            Log.w(TAG, "failed to show quick ask overlay: ${err.message}")
        }
    }

    private fun dismissQuickAskOverlay() {
        val view = quickAskView ?: return
        quickAskView = null
        removeViewSafe(view)
    }

    // -------------------------------------------------------------------------
    // Ask this screen / Crop & annotate / Voice triggers
    // -------------------------------------------------------------------------

    private fun openSessionFromCapsule(app: Context) {
        val sessionId = CapsuleStatus.snapshot().sessionId
        try {
            NativeHost.nativeCapsuleOpenSession(sessionId)
        } catch (err: Throwable) {
            Log.w(TAG, "nativeCapsuleOpenSession failed: ${err.message}")
        }
        bringVibexToFront(app)
    }

    private fun triggerVoiceFromCapsule(app: Context) {
        NativeHost.nativeCapsuleRequestVoice()
        bringVibexToFront(app)
    }

    private fun captureCurrentScreen(app: Context, annotate: Boolean) {
        val a11y = VScreenAccessibilityService.instance
        val hasPrivFallback = PrivilegeBridge.currentService() != null
        val canUseA11y = a11y != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R

        if (!canUseA11y && !hasPrivFallback) {
            Toast.makeText(
                app,
                "「问这一屏」需要开启 Vibex 无障碍服务（Android 11+）",
                Toast.LENGTH_LONG,
            ).show()
            try {
                app.startActivity(
                    Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                )
            } catch (_: Throwable) {
            }
            return
        }

        dismissArcMenu(animated = false)
        dismissQuickAskOverlay()
        hiddenForCapture = true
        applyPillVisibility()

        // Allow one compositor cycle for the capsule and arc menu to vanish cleanly.
        mainHandler.postDelayed({
            if (canUseA11y && a11y != null) {
                a11y.captureMainScreenBitmap { bitmap, errCode ->
                    if (bitmap != null) {
                        mainHandler.post {
                            finishCaptureWithBitmap(app, bitmap, annotate)
                        }
                    } else if (PrivilegeBridge.currentService() != null) {
                        Log.i(TAG, "a11y takeScreenshot failed (code=$errCode); trying privileged screencap fallback")
                        captureViaPrivilegedFallback(app, annotate, errCode)
                    } else {
                        mainHandler.post {
                            restoreAfterCapture()
                            showCaptureFailureToast(app, errCode)
                        }
                    }
                }
            } else {
                captureViaPrivilegedFallback(app, annotate, -1)
            }
        }, 180L)
    }

    private fun captureViaPrivilegedFallback(app: Context, annotate: Boolean, a11yErrCode: Int) {
        Thread {
            val bitmap = try {
                val svc = PrivilegeBridge.currentService()
                if (svc == null) {
                    null
                } else {
                    val dir = File(app.cacheDir, STAGING_DIR)
                    if (!dir.exists()) dir.mkdirs()
                    val tmpPng = File(dir, "screencap-tmp-${System.currentTimeMillis()}.png")
                    try {
                        val pfd = ParcelFileDescriptor.open(
                            tmpPng,
                            ParcelFileDescriptor.MODE_WRITE_ONLY or
                                ParcelFileDescriptor.MODE_CREATE or
                                ParcelFileDescriptor.MODE_TRUNCATE,
                        )
                        val ok = pfd.use { svc.captureMainDisplayToFd(it) }
                        if (ok && tmpPng.exists() && tmpPng.length() > 64L) {
                            BitmapFactory.decodeFile(tmpPng.absolutePath)
                        } else {
                            null
                        }
                    } finally {
                        try {
                            tmpPng.delete()
                        } catch (_: Throwable) {
                        }
                    }
                }
            } catch (err: Throwable) {
                Log.w(TAG, "privileged screencap fallback failed: ${err.message}")
                null
            }

            mainHandler.post {
                if (bitmap != null) {
                    finishCaptureWithBitmap(app, bitmap, annotate)
                } else {
                    restoreAfterCapture()
                    showCaptureFailureToast(app, a11yErrCode)
                }
            }
        }.start()
    }

    private fun finishCaptureWithBitmap(app: Context, bitmap: Bitmap, annotate: Boolean) {
        restoreAfterCapture()
        val staged = saveScreenshotToStaging(app, bitmap)
        bitmap.recycle()
        if (staged == null) {
            Toast.makeText(app, "保存截屏失败", Toast.LENGTH_SHORT).show()
            return
        }
        if (annotate) {
            ScreenAnnotateActivity.launch(app, staged.path)
        } else {
            ShareIntakeHelper.deliverStagedFiles(listOf(staged))
            bringVibexToFront(app)
        }
    }

    private fun restoreAfterCapture() {
        hiddenForCapture = false
        applyPillVisibility()
        restorePillAlphaAfterMenu()
        scheduleAutoDock()
    }

    private fun showCaptureFailureToast(app: Context, errCode: Int) {
        val msg = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
            errCode == AccessibilityService.ERROR_TAKE_SCREENSHOT_NO_ACCESSIBILITY_ACCESS
        ) {
            "无障碍截屏权限未刷新，请在系统无障碍中关闭再重新开启 Vibex"
        } else if (errCode > 0) {
            "截屏失败（代码 $errCode），请稍后重试"
        } else {
            "截屏失败，请确认已开启无障碍服务后重试"
        }
        Toast.makeText(app, msg, Toast.LENGTH_LONG).show()
    }

    private fun saveScreenshotToStaging(app: Context, bitmap: Bitmap): ShareIntakeHelper.StagedFile? {
        return try {
            val dir = File(app.cacheDir, STAGING_DIR)
            if (!dir.exists()) dir.mkdirs()
            val filename = "screen-${System.currentTimeMillis()}.jpg"
            val out = File(dir, filename)
            FileOutputStream(out).use { stream ->
                bitmap.compress(Bitmap.CompressFormat.JPEG, 88, stream)
                stream.flush()
            }
            ShareIntakeHelper.StagedFile(
                path = out.absolutePath,
                label = filename,
                mimeType = "image/jpeg",
            )
        } catch (err: Throwable) {
            Log.w(TAG, "failed to save screen capture: ${err.message}")
            null
        }
    }

    // -------------------------------------------------------------------------
    // Window helpers
    // -------------------------------------------------------------------------

    private fun detachAllWindows() {
        mainHandler.removeCallbacks(autoDockRunnable)
        mainHandler.removeCallbacks(fullscreenPollRunnable)
        mainHandler.removeCallbacks(fullscreenRecheckShortRunnable)
        mainHandler.removeCallbacks(fullscreenRecheckLongRunnable)
        unregisterDisplayObservers()
        unregisterScreenReceiver()
        dotPulseAnimator?.cancel()
        dotPulseAnimator = null
        snapAnimator?.cancel()
        snapAnimator = null
        dismissArcMenu(animated = false)
        dismissQuickAskOverlay()
        pillBotAvatar?.clearBot()
        arcHubBotAvatar?.clearBot()
        val pill = pillRoot
        pillRoot = null
        pillContent = null
        pillParams = null
        expandedPillView = null
        pillDot = null
        pillBotAvatar = null
        arcHubBotAvatar = null
        pillLabel = null
        dockedHandleView = null
        dockedBar = null
        hiddenForFullscreen = false
        hiddenForCapture = false
        pillHiddenApplied = false
        pillAttachedConfirmed = false
        lastScreenW = 0
        lastScreenH = 0
        fullscreenTracker.reset()
        if (pill != null) {
            removeViewSafe(pill)
        }
        activeWindowManager = null
        overlayWindowContext = null
    }

    private fun updateViewLayoutSafe(view: View, params: WindowManager.LayoutParams) {
        try {
            activeWindowManager?.updateViewLayout(view, params)
        } catch (_: Throwable) {
        }
    }

    private fun removeViewSafe(view: View) {
        try {
            activeWindowManager?.removeViewImmediate(view)
        } catch (_: Throwable) {
        }
    }

    private fun dp(context: Context, value: Int): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            context.resources.displayMetrics,
        ).toInt()

    private data class PillStyle(
        val dot: Int,
        val bg: Int,
        val stroke: Int,
        val label: String,
        val pulse: Boolean,
    )
}
