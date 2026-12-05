package ai.vibex.mobile.vscreen.ui

import ai.vibex.mobile.vscreen.core.VScreenEngine
import android.annotation.SuppressLint
import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.drawable.GradientDrawable
import android.os.Bundle
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.roundToInt

/**
 * Fullscreen live viewer and direct-manipulation surface for the AI virtual display.
 */
class VScreenFullscreenActivity : Activity() {
    companion object {
        private val nextToken = AtomicLong(0L)
    }

    private val fullscreenToken = nextToken.incrementAndGet()
    private lateinit var canvasView: FullscreenCanvasView
    private lateinit var statusLabel: TextView
    private lateinit var takeoverBtn: TextView

    private val engineListener = object : VScreenEngine.Listener {
        override fun onFrameUpdated(bitmap: Bitmap) {
            runOnUiThread { canvasView.updateFrame(bitmap) }
        }

        override fun onStateChanged(
            state: VScreenEngine.ControlState,
            foregroundApp: String?,
            displayId: Int,
        ) {
            runOnUiThread {
                if (state == VScreenEngine.ControlState.IDLE ||
                    displayId <= 0 ||
                    VScreenEngine.isHandedOffToMain()
                ) {
                    finish()
                } else {
                    refreshControls(state, foregroundApp)
                }
            }
        }

        override fun onDisplayClosed(reason: String) {
            runOnUiThread { finish() }
        }
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val root = FrameLayout(this).apply {
            setBackgroundColor(Color.parseColor("#0B0F17"))
        }

        canvasView = FullscreenCanvasView(this)
        root.addView(
            canvasView,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
            ),
        )

        var downTime = 0L
        canvasView.setOnTouchListener { _, event ->
            val rect = canvasView.contentRect
            if (rect.width() <= 0f || rect.height() <= 0f) return@setOnTouchListener false
            // Automatically enter takeover when user touches the fullscreen virtual display
            if (event.actionMasked == MotionEvent.ACTION_DOWN &&
                VScreenEngine.getControlState() != VScreenEngine.ControlState.USER_TAKEOVER &&
                !VScreenEngine.isSelfTestActive()
            ) {
                VScreenEngine.userTakeover()
            }
            val nx = ((event.x - rect.left) / rect.width()).coerceIn(0f, 1f)
            val ny = ((event.y - rect.top) / rect.height()).coerceIn(0f, 1f)
            if (event.actionMasked == MotionEvent.ACTION_DOWN) {
                downTime = event.downTime
            }
            VScreenEngine.forwardUserTouch(event.action, nx, ny, downTime, event.eventTime)
            true
        }

        // Translucent top bar
        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(Color.parseColor("#CC0F172A"))
            setPadding(dp(12), dp(36), dp(12), dp(10))
        }

        val minimizeBtn = buildPillButton("收起浮窗", "#334155") {
            finish()
            VScreenOverlay.onFullscreenStopped(
                token = fullscreenToken,
                context = this@VScreenFullscreenActivity,
                forceRestoreOverlay = true,
            )
        }
        bar.addView(minimizeBtn)

        statusLabel = TextView(this).apply {
            layoutParams = LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply {
                marginStart = dp(10)
                marginEnd = dp(10)
            }
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 13f)
            maxLines = 1
        }
        bar.addView(statusLabel)

        takeoverBtn = buildPillButton("接管", "#10B981") {
            if (VScreenEngine.getControlState() == VScreenEngine.ControlState.USER_TAKEOVER) {
                VScreenEngine.requestReturnToAi(this@VScreenFullscreenActivity)
            } else {
                VScreenEngine.userTakeover()
            }
        }
        bar.addView(takeoverBtn)

        val stopBtn = buildPillButton("急停 AI", "#DC2626") {
            VScreenEngine.userStop("fullscreen_stop_button")
        }.apply {
            (layoutParams as? LinearLayout.LayoutParams)?.marginStart = dp(8)
        }
        bar.addView(stopBtn)

        root.addView(
            bar,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.TOP,
            ),
        )

        setContentView(root)
        VScreenEngine.getLatestFrame()?.let { canvasView.updateFrame(it) }
        refreshControls(
            VScreenEngine.getControlState(),
            VScreenEngine.getForegroundLabel() ?: VScreenEngine.getForegroundPackage(),
        )
    }

    override fun onStart() {
        super.onStart()
        if (VScreenEngine.getDisplayId() <= 0 ||
            VScreenEngine.getControlState() == VScreenEngine.ControlState.IDLE
        ) {
            finish()
            return
        }
        VScreenOverlay.onFullscreenStarted(fullscreenToken, this)
        VScreenEngine.addListener(engineListener)
        VScreenEngine.getLatestFrame()?.let { canvasView.updateFrame(it) }
        refreshControls(
            VScreenEngine.getControlState(),
            VScreenEngine.getForegroundLabel() ?: VScreenEngine.getForegroundPackage(),
        )
    }

    override fun onPause() {
        if (isFinishing) {
            VScreenOverlay.onFullscreenStopped(
                token = fullscreenToken,
                context = this,
                forceRestoreOverlay = false,
            )
        }
        super.onPause()
    }

    override fun onStop() {
        VScreenEngine.removeListener(engineListener)
        VScreenOverlay.onFullscreenStopped(
            token = fullscreenToken,
            context = this,
            forceRestoreOverlay = false,
        )
        super.onStop()
    }

    override fun onDestroy() {
        VScreenOverlay.onFullscreenStopped(
            token = fullscreenToken,
            context = this,
            forceRestoreOverlay = false,
        )
        super.onDestroy()
    }

    private fun refreshControls(state: VScreenEngine.ControlState, fg: String?) {
        val stateText = when (state) {
            VScreenEngine.ControlState.AI_ACTIVE -> "AI 控制中"
            VScreenEngine.ControlState.AI_THINKING -> "AI 思考中"
            VScreenEngine.ControlState.USER_TAKEOVER -> "手动接管中"
            VScreenEngine.ControlState.USER_STOPPED -> "已急停"
            VScreenEngine.ControlState.IDLE -> "空闲"
        }
        statusLabel.text = if (!fg.isNullOrBlank()) "$fg · $stateText" else stateText
        takeoverBtn.text = if (state == VScreenEngine.ControlState.USER_TAKEOVER) "交回 AI" else "接管"
    }

    private fun buildPillButton(label: String, colorHex: String, onClick: () -> Unit): TextView =
        TextView(this).apply {
            text = label
            setTextColor(Color.WHITE)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f)
            setPadding(dp(12), dp(6), dp(12), dp(6))
            layoutParams = LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.WRAP_CONTENT,
                LinearLayout.LayoutParams.WRAP_CONTENT,
            )
            background = GradientDrawable().apply {
                cornerRadius = dp(8).toFloat()
                setColor(Color.parseColor(colorHex))
            }
            setOnClickListener { onClick() }
        }

    private fun dp(value: Int): Int =
        TypedValue.applyDimension(
            TypedValue.COMPLEX_UNIT_DIP,
            value.toFloat(),
            resources.displayMetrics,
        ).roundToInt()

    private class FullscreenCanvasView(activity: Activity) : View(activity) {
        private var bitmap: Bitmap? = null
        val contentRect = RectF()
        private val paint = Paint(Paint.FILTER_BITMAP_FLAG)

        fun updateFrame(frame: Bitmap) {
            bitmap = frame
            invalidate()
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            canvas.drawColor(Color.parseColor("#0B0F17"))
            val bmp = bitmap ?: return
            if (bmp.isRecycled || bmp.width <= 0 || bmp.height <= 0) return

            val vw = width.toFloat()
            val vh = height.toFloat()
            val scale = minOf(vw / bmp.width.toFloat(), vh / bmp.height.toFloat())
            val dw = bmp.width * scale
            val dh = bmp.height * scale
            val left = (vw - dw) / 2f
            val top = (vh - dh) / 2f
            contentRect.set(left, top, left + dw, top + dh)
            canvas.drawBitmap(bmp, null, contentRect, paint)
        }
    }
}
