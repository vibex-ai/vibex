package ai.vibex.mobile.capsule

import ai.vibex.mobile.NativeHost
import ai.vibex.mobile.ShareIntakeHelper
import ai.vibex.mobile.vscreen.a11y.VScreenAccessibilityService
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowManager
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
 * Global floating status capsule with edge-docking, fan/arc quick-action menu,
 * "Ask this screen / Crop & annotate" capture, voice shortcut, and floating
 * quick-ask composer.
 */
object CapsuleOverlayController {
    private const val TAG = "VibexCapsule"
    private const val IDLE_DOCK_DELAY_MS = 3_000L
    private const val COMPLETED_RESET_DELAY_MS = 6_000L
    private const val FULLSCREEN_POLL_MS = 600L
    private const val STAGING_DIR = "shared_intake"

    private val mainHandler = Handler(Looper.getMainLooper())

    private var appContext: Context? = null
    private var activeWindowManager: WindowManager? = null
    private var usingAccessibilityOverlay = false

    private var pillView: View? = null
    private var pillParams: WindowManager.LayoutParams? = null
    private var pillDot: View? = null
    private var pillLabel: TextView? = null

    private var arcMenuView: View? = null
    private var quickAskView: View? = null

    private var dockedHalfPill = false
    private var hiddenForFullscreen = false
    private var hiddenForCapture = false

    private val autoDockRunnable = Runnable {
        val ctx = appContext ?: return@Runnable
        if (!CapsulePrefs.isAutoDockEdge(ctx)) return@Runnable
        if (arcMenuView != null || quickAskView != null) return@Runnable
        if (CapsuleStatus.snapshot().state.isUrgent) return@Runnable
        setDockedHalfPill(true)
    }

    private val completedResetRunnable = Runnable {
        if (CapsuleStatus.snapshot().state == CapsuleStatus.State.COMPLETED) {
            CapsuleStatus.update("idle", "")
            refreshPillVisuals()
            scheduleAutoDock()
            appContext?.let { CapsuleTileService.requestTileUpdate(it) }
        }
    }

    private val fullscreenPollRunnable = object : Runnable {
        override fun run() {
            val ctx = appContext ?: return
            if (pillView == null || !CapsulePrefs.isHideInFullscreen(ctx)) return
            val fullscreen = isSystemInImmersiveFullscreen(ctx)
            if (fullscreen != hiddenForFullscreen) {
                hiddenForFullscreen = fullscreen
                applyPillVisibility()
            }
            mainHandler.postDelayed(this, FULLSCREEN_POLL_MS)
        }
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
            if (pillView != null && shouldUseA11y != usingAccessibilityOverlay) {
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
            if (pillView == null) {
                attachPill(app)
            } else {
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
    fun updateStatus(stateWire: String?, summary: String?) {
        val snap = CapsuleStatus.update(stateWire, summary)
        mainHandler.post {
            mainHandler.removeCallbacks(completedResetRunnable)
            if (snap.state == CapsuleStatus.State.COMPLETED) {
                mainHandler.postDelayed(completedResetRunnable, COMPLETED_RESET_DELAY_MS)
            }
            if (snap.state.isUrgent && dockedHalfPill) {
                setDockedHalfPill(false)
            }
            refreshPillVisuals()
            if (!snap.state.isUrgent) {
                scheduleAutoDock()
            }
            appContext?.let { CapsuleTileService.requestTileUpdate(it) }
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
                usingAccessibilityOverlay = true
                return wm to WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY
            }
        }
        if (Settings.canDrawOverlays(app)) {
            val wm = app.getSystemService(Context.WINDOW_SERVICE) as? WindowManager
            if (wm != null) {
                usingAccessibilityOverlay = false
                return wm to WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
            }
        }
        return null
    }

    private fun attachPill(app: Context) {
        val (wm, windowType) = resolveOverlayHost(app) ?: return
        activeWindowManager = wm

        val metrics = app.resources.displayMetrics
        val dockedRight = CapsulePrefs.isDockedRight(app)
        val yPx = (metrics.heightPixels * CapsulePrefs.getYFraction(app)).toInt()

        val layoutParams = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            windowType,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.START
            x = if (dockedRight) metrics.widthPixels - dp(app, 96) else dp(app, 8)
            y = yPx
        }

        val container = LinearLayout(app).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(app, 10), dp(app, 7), dp(app, 12), dp(app, 7))
            elevation = dp(app, 6).toFloat()
            background = GradientDrawable().apply {
                cornerRadius = dp(app, 22).toFloat()
                setColor(0xEE18181B.toInt())
                setStroke(dp(app, 1), 0x55FFFFFF)
            }
        }

        val dot = View(app).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(0xFF94A3B8.toInt())
            }
        }
        val label = TextView(app).apply {
            text = "Vibex"
            setTextColor(0xFFF4F4F5.toInt())
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            maxLines = 1
        }
        container.addView(dot, LinearLayout.LayoutParams(dp(app, 9), dp(app, 9)).apply {
            marginEnd = dp(app, 6)
        })
        container.addView(label)

        attachPillTouchHandlers(app, container, layoutParams)

        try {
            wm.addView(container, layoutParams)
            pillView = container
            pillParams = layoutParams
            pillDot = dot
            pillLabel = label
            dockedHalfPill = false
            hiddenForFullscreen = false
            hiddenForCapture = false
            refreshPillVisuals()
            container.post { snapPillToEdge(app, dockedRight) }
            restartFullscreenWatcherIfNeeded(app)
            scheduleAutoDock()
        } catch (err: Throwable) {
            Log.w(TAG, "failed to attach capsule pill: ${err.message}")
            pillView = null
            pillParams = null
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
        var startX = 0
        var startY = 0
        var dragging = false
        var longPressed = false

        val longPressRunnable = Runnable {
            if (!dragging && CapsulePrefs.isLongPressVoice(app)) {
                longPressed = true
                dismissArcMenu()
                triggerVoiceFromCapsule(app)
            }
        }

        pill.setOnTouchListener { _, event ->
            when (event.action) {
                MotionEvent.ACTION_DOWN -> {
                    mainHandler.removeCallbacks(autoDockRunnable)
                    downRawX = event.rawX
                    downRawY = event.rawY
                    startX = params.x
                    startY = params.y
                    dragging = false
                    longPressed = false
                    mainHandler.postDelayed(longPressRunnable, longPressMs)
                    true
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = (event.rawX - downRawX).toInt()
                    val dy = (event.rawY - downRawY).toInt()
                    if (!dragging && (abs(dx) > touchSlop || abs(dy) > touchSlop)) {
                        dragging = true
                        mainHandler.removeCallbacks(longPressRunnable)
                        if (dockedHalfPill) setDockedHalfPill(false)
                        dismissArcMenu()
                    }
                    if (dragging) {
                        val metrics = app.resources.displayMetrics
                        params.x = (startX + dx).coerceIn(0, (metrics.widthPixels - pill.width).coerceAtLeast(0))
                        params.y = (startY + dy).coerceIn(dp(app, 28), metrics.heightPixels - dp(app, 72))
                        updateViewLayoutSafe(pill, params)
                    }
                    true
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                    mainHandler.removeCallbacks(longPressRunnable)
                    if (dragging) {
                        val metrics = app.resources.displayMetrics
                        val centerX = params.x + pill.width / 2
                        val right = centerX >= metrics.widthPixels / 2
                        CapsulePrefs.setDockedRight(app, right)
                        CapsulePrefs.setYFraction(app, params.y.toFloat() / metrics.heightPixels.coerceAtLeast(1))
                        snapPillToEdge(app, right)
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
            setDockedHalfPill(false)
            scheduleAutoDock()
            return
        }
        if (CapsuleStatus.snapshot().state.isUrgent) {
            dismissArcMenu()
            bringVibexToFront(app)
            return
        }
        if (arcMenuView != null) {
            dismissArcMenu()
            scheduleAutoDock()
        } else {
            showArcMenu(app)
        }
    }

    private fun snapPillToEdge(app: Context, right: Boolean) {
        val pill = pillView ?: return
        val params = pillParams ?: return
        val metrics = app.resources.displayMetrics
        val w = pill.width.takeIf { it > 0 } ?: dp(app, if (dockedHalfPill) 16 else 88)
        params.x = if (right) {
            if (dockedHalfPill) metrics.widthPixels - w else metrics.widthPixels - w - dp(app, 8)
        } else {
            if (dockedHalfPill) 0 else dp(app, 8)
        }
        updateViewLayoutSafe(pill, params)
    }

    private fun setDockedHalfPill(docked: Boolean) {
        val app = appContext ?: return
        if (dockedHalfPill == docked) return
        dockedHalfPill = docked
        val pill = pillView ?: return
        val label = pillLabel ?: return
        val dot = pillDot ?: return

        if (docked) {
            label.visibility = View.GONE
            pill.alpha = 0.58f
            pill.setPadding(dp(app, 4), dp(app, 18), dp(app, 4), dp(app, 18))
            (dot.layoutParams as? LinearLayout.LayoutParams)?.marginEnd = 0
        } else {
            label.visibility = View.VISIBLE
            pill.alpha = 1.0f
            pill.setPadding(dp(app, 10), dp(app, 7), dp(app, 12), dp(app, 7))
            (dot.layoutParams as? LinearLayout.LayoutParams)?.marginEnd = dp(app, 6)
        }
        pill.requestLayout()
        pill.post { snapPillToEdge(app, CapsulePrefs.isDockedRight(app)) }
    }

    private fun refreshPillVisuals() {
        val app = appContext ?: return
        val pill = pillView ?: return
        val dot = pillDot ?: return
        val label = pillLabel ?: return
        val snap = CapsuleStatus.snapshot()

        val (dotColor, bgColor, strokeColor, text) = when (snap.state) {
            CapsuleStatus.State.RUNNING -> Quad(
                0xFF3B82F6.toInt(),
                0xEE18181B.toInt(),
                0x883B82F6.toInt(),
                snap.summary.ifEmpty { "运行中" },
            )
            CapsuleStatus.State.APPROVAL_NEEDED -> Quad(
                0xFFF59E0B.toInt(),
                0xF2451A03.toInt(),
                0xCCF59E0B.toInt(),
                "待审批",
            )
            CapsuleStatus.State.QUESTION_NEEDED -> Quad(
                0xFFF59E0B.toInt(),
                0xF2451A03.toInt(),
                0xCCF59E0B.toInt(),
                "待回答",
            )
            CapsuleStatus.State.COMPLETED -> Quad(
                0xFF22C55E.toInt(),
                0xEE18181B.toInt(),
                0x8822C55E.toInt(),
                "已完成",
            )
            CapsuleStatus.State.FAILED -> Quad(
                0xFFEF4444.toInt(),
                0xF2450A0A.toInt(),
                0xCCEF4444.toInt(),
                "失败",
            )
            CapsuleStatus.State.IDLE -> Quad(
                0xFF94A3B8.toInt(),
                0xEE18181B.toInt(),
                0x55FFFFFF,
                "Vibex",
            )
        }

        (dot.background as? GradientDrawable)?.setColor(dotColor)
        (pill.background as? GradientDrawable)?.apply {
            setColor(bgColor)
            setStroke(dp(app, 1), strokeColor)
        }
        label.text = text
        applyPillVisibility()
        pill.post { snapPillToEdge(app, CapsulePrefs.isDockedRight(app)) }
    }

    private fun applyPillVisibility() {
        val pill = pillView ?: return
        pill.visibility = if (hiddenForFullscreen || hiddenForCapture) View.INVISIBLE else View.VISIBLE
    }

    private fun scheduleAutoDock() {
        mainHandler.removeCallbacks(autoDockRunnable)
        val app = appContext ?: return
        if (CapsulePrefs.isAutoDockEdge(app) && !CapsuleStatus.snapshot().state.isUrgent) {
            mainHandler.postDelayed(autoDockRunnable, IDLE_DOCK_DELAY_MS)
        }
    }

    private fun restartFullscreenWatcherIfNeeded(app: Context) {
        mainHandler.removeCallbacks(fullscreenPollRunnable)
        hiddenForFullscreen = false
        applyPillVisibility()
        if (CapsulePrefs.isHideInFullscreen(app) && pillView != null) {
            mainHandler.postDelayed(fullscreenPollRunnable, FULLSCREEN_POLL_MS)
        }
    }

    private fun isSystemInImmersiveFullscreen(app: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return false
        val wm = activeWindowManager ?: (app.getSystemService(Context.WINDOW_SERVICE) as? WindowManager)
            ?: return false
        return try {
            val insets = wm.currentWindowMetrics.windowInsets
            val statusVisible = insets.isVisible(WindowInsets.Type.statusBars())
            val navVisible = insets.isVisible(WindowInsets.Type.navigationBars())
            !statusVisible && !navVisible
        } catch (_: Throwable) {
            false
        }
    }

    // -------------------------------------------------------------------------
    // Fan / Arc Menu
    // -------------------------------------------------------------------------

    private data class ArcAction(
        val label: String,
        val badgeColor: Int,
        val onClick: () -> Unit,
        val onLongClick: (() -> Unit)? = null,
    )

    private fun showArcMenu(app: Context) {
        dismissArcMenu()
        val wm = activeWindowManager ?: return
        val pParams = pillParams ?: return
        val pill = pillView ?: return
        val windowType = if (usingAccessibilityOverlay) {
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY
        } else {
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
        }

        val metrics = app.resources.displayMetrics
        val dockedRight = CapsulePrefs.isDockedRight(app)
        val anchorX = if (dockedRight) metrics.widthPixels - dp(app, 28) else dp(app, 28)
        val anchorY = (pParams.y + (pill.height.takeIf { it > 0 } ?: dp(app, 36)) / 2)
            .coerceIn(dp(app, 120), metrics.heightPixels - dp(app, 140))

        val actions = ArrayList<ArcAction>()
        val status = CapsuleStatus.snapshot().state
        if (status == CapsuleStatus.State.RUNNING ||
            status == CapsuleStatus.State.COMPLETED ||
            status == CapsuleStatus.State.FAILED
        ) {
            val label = if (status == CapsuleStatus.State.RUNNING) "看进度" else "看结果"
            actions.add(
                ArcAction(label, 0xFF3B82F6.toInt(), onClick = {
                    dismissArcMenu()
                    bringVibexToFront(app)
                }),
            )
        }
        actions.add(
            ArcAction(
                label = "问这屏",
                badgeColor = 0xFF0EA5E9.toInt(),
                onClick = {
                    dismissArcMenu()
                    captureCurrentScreen(app, annotate = false)
                },
                onLongClick = {
                    dismissArcMenu()
                    captureCurrentScreen(app, annotate = true)
                },
            ),
        )
        actions.add(
            ArcAction(
                label = "框选标注",
                badgeColor = 0xFF8B5CF6.toInt(),
                onClick = {
                    dismissArcMenu()
                    captureCurrentScreen(app, annotate = true)
                },
            ),
        )
        actions.add(
            ArcAction(
                label = "说话",
                badgeColor = 0xFF10B981.toInt(),
                onClick = {
                    dismissArcMenu()
                    triggerVoiceFromCapsule(app)
                },
            ),
        )
        actions.add(
            ArcAction(
                label = "打字",
                badgeColor = 0xFF6366F1.toInt(),
                onClick = {
                    dismissArcMenu()
                    showQuickAskOverlay(app)
                },
            ),
        )
        actions.add(
            ArcAction(
                label = "隐藏",
                badgeColor = 0xFF52525B.toInt(),
                onClick = {
                    dismissArcMenu()
                    CapsulePrefs.setEnabled(app, false)
                    detachAllWindows()
                    CapsuleTileService.requestTileUpdate(app)
                    Toast.makeText(app, "悬浮胶囊已隐藏，可在设置或快捷磁贴中重新开启", Toast.LENGTH_SHORT).show()
                },
            ),
        )

        val backdrop = FrameLayout(app).apply {
            setBackgroundColor(0x55000000)
            setOnClickListener {
                dismissArcMenu()
                scheduleAutoDock()
            }
        }

        val itemSize = dp(app, 58)
        val radius = dp(app, 108).toFloat()
        val count = actions.size
        val startAngleDeg = if (dockedRight) 118.0 else -62.0
        val endAngleDeg = if (dockedRight) 242.0 else 62.0

        for ((idx, act) in actions.withIndex()) {
            val fraction = if (count <= 1) 0.5 else idx.toDouble() / (count - 1).toDouble()
            val angleRad = Math.toRadians(startAngleDeg + (endAngleDeg - startAngleDeg) * fraction)
            val cx = (anchorX + cos(angleRad) * radius).toInt()
            val cy = (anchorY + sin(angleRad) * radius).toInt()
            val left = (cx - itemSize / 2).coerceIn(dp(app, 12), metrics.widthPixels - itemSize - dp(app, 12))
            val top = (cy - itemSize / 2).coerceIn(dp(app, 40), metrics.heightPixels - itemSize - dp(app, 40))

            val btn = TextView(app).apply {
                text = act.label
                gravity = Gravity.CENTER
                setTextColor(Color.WHITE)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 11f)
                elevation = dp(app, 6).toFloat()
                background = GradientDrawable().apply {
                    shape = GradientDrawable.OVAL
                    setColor(act.badgeColor)
                    setStroke(dp(app, 1), 0x88FFFFFF.toInt())
                }
                setOnClickListener { act.onClick() }
                if (act.onLongClick != null) {
                    setOnLongClickListener {
                        act.onLongClick.invoke()
                        true
                    }
                }
            }
            val lp = FrameLayout.LayoutParams(itemSize, itemSize).apply {
                leftMargin = left
                topMargin = top
            }
            backdrop.addView(btn, lp)
        }

        val menuParams = WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.MATCH_PARENT,
            windowType,
            WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        )

        try {
            wm.addView(backdrop, menuParams)
            arcMenuView = backdrop
        } catch (err: Throwable) {
            Log.w(TAG, "failed to show arc menu: ${err.message}")
        }
    }

    private fun dismissArcMenu() {
        val view = arcMenuView ?: return
        arcMenuView = null
        removeViewSafe(view)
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
            setBackgroundColor(0x66000000)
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
                setColor(0xFF18181B.toInt())
                setStroke(dp(app, 1), 0x44FFFFFF)
            }
            isClickable = true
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
                    if (newSession) 0xFF3B82F6.toInt() else 0xFF27272A.toInt()
                )
                setTextColor(if (newSession) Color.WHITE else 0xFFD4D4D8.toInt())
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
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            setPadding(dp(app, 18), dp(app, 8), dp(app, 18), dp(app, 8))
            background = GradientDrawable().apply {
                cornerRadius = dp(app, 16).toFloat()
                setColor(0xFF3B82F6.toInt())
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
        actionRow.addView(sendBtn, LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT,
            ViewGroup.LayoutParams.WRAP_CONTENT,
        ).apply { marginStart = dp(app, 8) })

        card.addView(titleRow)
        card.addView(input, LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.MATCH_PARENT,
            ViewGroup.LayoutParams.WRAP_CONTENT,
        ).apply {
            topMargin = dp(app, 10)
            bottomMargin = dp(app, 12)
        })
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

        val lp = WindowManager.LayoutParams(
            WindowManager.LayoutParams.MATCH_PARENT,
            WindowManager.LayoutParams.MATCH_PARENT,
            windowType,
            WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            softInputMode = WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE or
                WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE
        }

        try {
            wm.addView(root, lp)
            quickAskView = root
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

    private fun triggerVoiceFromCapsule(app: Context) {
        NativeHost.nativeCapsuleRequestVoice()
        bringVibexToFront(app)
    }

    private fun captureCurrentScreen(app: Context, annotate: Boolean) {
        val a11y = VScreenAccessibilityService.instance
        if (a11y == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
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

        dismissArcMenu()
        dismissQuickAskOverlay()
        hiddenForCapture = true
        applyPillVisibility()

        // Allow one compositor cycle for the capsule and arc menu to vanish cleanly.
        mainHandler.postDelayed({
            a11y.captureMainScreenBitmap { bitmap ->
                mainHandler.post {
                    hiddenForCapture = false
                    applyPillVisibility()
                    scheduleAutoDock()

                    if (bitmap == null) {
                        Toast.makeText(app, "截屏失败，请稍后重试", Toast.LENGTH_SHORT).show()
                        return@post
                    }

                    val staged = saveScreenshotToStaging(app, bitmap)
                    bitmap.recycle()
                    if (staged == null) {
                        Toast.makeText(app, "保存截屏失败", Toast.LENGTH_SHORT).show()
                        return@post
                    }

                    if (annotate) {
                        ScreenAnnotateActivity.launch(app, staged.path)
                    } else {
                        ShareIntakeHelper.deliverStagedFiles(listOf(staged))
                        bringVibexToFront(app)
                    }
                }
            }
        }, 140L)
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
        dismissArcMenu()
        dismissQuickAskOverlay()
        val pill = pillView
        pillView = null
        pillParams = null
        pillDot = null
        pillLabel = null
        if (pill != null) {
            removeViewSafe(pill)
        }
        activeWindowManager = null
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

    private data class Quad(val a: Int, val b: Int, val c: Int, val d: String)
}
