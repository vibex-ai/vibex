package ai.vibex.mobile.capsule

import ai.vibex.mobile.NativeHost
import android.content.Context
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RadialGradient
import android.graphics.Shader
import android.os.PowerManager
import android.os.SystemClock
import android.provider.Settings
import android.view.Choreographer
import android.view.View
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.min

/**
 * Decoded platform-neutral 3D Bot avatar frame in `0..100` viewBox coordinates,
 * produced by Rust (`live_activity::project_bot_avatar_frame_bytes`).
 */
internal sealed interface DecodedBotFrame {
    data class Emoji(
        val bgArgb: Int,
        val borderArgb: Int,
        val emoji: String,
    ) : DecodedBotFrame

    data class Volumetric(
        val backRibbons: List<Ribbon>,
        val slices: List<Slice>,
        val eyes: List<Eye>,
        val frontRibbons: List<Ribbon>,
    ) : DecodedBotFrame

    data class Ribbon(
        val strokeWidth: Float,
        val startArgb: Int,
        val endArgb: Int,
        val coords: FloatArray,
    )

    data class SliceGradient(
        val centerX: Float,
        val centerY: Float,
        val radius: Float,
        val innerArgb: Int,
        val midArgb: Int,
        val outerArgb: Int,
    )

    data class Slice(
        val evenOdd: Boolean,
        val fillArgb: Int,
        val gradient: SliceGradient?,
        val loops: List<FloatArray>,
    )

    sealed interface Eye {
        data class Filled(
            val fillArgb: Int,
            val catchlightX: Float,
            val catchlightY: Float,
            val catchlightRadius: Float,
            val catchlightArgb: Int,
            val hasCatchlight: Boolean,
            val coords: FloatArray,
        ) : Eye

        data class Stroked(
            val strokeWidth: Float,
            val strokeArgb: Int,
            val coords: FloatArray,
        ) : Eye
    }
}

/**
 * Bounds-checked little-endian decoder for `VIBEX_BOT_FRAME_V1` binary packets.
 * Pure Kotlin/JVM with zero Android dependencies so unit tests validate the
 * wire contract directly.
 */
internal object CapsuleBotFrameDecoder {
    const val VERSION: Int = 1
    const val KIND_VOLUMETRIC: Int = 0
    const val KIND_EMOJI: Int = 1

    private const val MAX_ITEMS = 512
    private const val MAX_POINTS = 2048

    fun decode(bytes: ByteArray?): DecodedBotFrame? {
        if (bytes == null || bytes.size < 2) return null
        val buf = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        val version = buf.get().toInt() and 0xFF
        if (version != VERSION) return null
        val kind = buf.get().toInt() and 0xFF
        return when (kind) {
            KIND_EMOJI -> decodeEmoji(buf)
            KIND_VOLUMETRIC -> decodeVolumetric(buf)
            else -> null
        }
    }

    private fun decodeEmoji(buf: ByteBuffer): DecodedBotFrame.Emoji? {
        if (buf.remaining() < 10) return null
        val bgArgb = buf.int
        val borderArgb = buf.int
        val textLen = buf.short.toInt() and 0xFFFF
        if (textLen > buf.remaining()) return null
        val utf8 = ByteArray(textLen)
        buf.get(utf8)
        return DecodedBotFrame.Emoji(
            bgArgb = bgArgb,
            borderArgb = borderArgb,
            emoji = String(utf8, Charsets.UTF_8),
        )
    }

    private fun decodeVolumetric(buf: ByteBuffer): DecodedBotFrame.Volumetric? {
        val backRibbons = readRibbons(buf) ?: return null
        val slices = readSlices(buf) ?: return null
        val eyes = readEyes(buf) ?: return null
        val frontRibbons = readRibbons(buf) ?: return null
        return DecodedBotFrame.Volumetric(
            backRibbons = backRibbons,
            slices = slices,
            eyes = eyes,
            frontRibbons = frontRibbons,
        )
    }

    private fun readRibbons(buf: ByteBuffer): List<DecodedBotFrame.Ribbon>? {
        if (buf.remaining() < 2) return null
        val count = buf.short.toInt() and 0xFFFF
        if (count > MAX_ITEMS) return null
        val list = ArrayList<DecodedBotFrame.Ribbon>(count)
        repeat(count) {
            if (buf.remaining() < 14) return null
            val strokeWidth = buf.float
            val startArgb = buf.int
            val endArgb = buf.int
            val coords = readCoords(buf) ?: return null
            if (coords.size >= 4) {
                list.add(DecodedBotFrame.Ribbon(strokeWidth, startArgb, endArgb, coords))
            }
        }
        return list
    }

    private fun readSlices(buf: ByteBuffer): List<DecodedBotFrame.Slice>? {
        if (buf.remaining() < 2) return null
        val count = buf.short.toInt() and 0xFFFF
        if (count > MAX_ITEMS) return null
        val list = ArrayList<DecodedBotFrame.Slice>(count)
        repeat(count) {
            if (buf.remaining() < 5) return null
            val flags = buf.get().toInt() and 0xFF
            val evenOdd = (flags and 1) != 0
            val hasGrad = (flags and 2) != 0
            val fillArgb = buf.int
            val grad = if (hasGrad) {
                if (buf.remaining() < 24) return null
                DecodedBotFrame.SliceGradient(
                    centerX = buf.float,
                    centerY = buf.float,
                    radius = buf.float.coerceAtLeast(1f),
                    innerArgb = buf.int,
                    midArgb = buf.int,
                    outerArgb = buf.int,
                )
            } else {
                null
            }
            if (buf.remaining() < 2) return null
            val loopCount = buf.short.toInt() and 0xFFFF
            if (loopCount > MAX_ITEMS) return null
            val loops = ArrayList<FloatArray>(loopCount)
            repeat(loopCount) {
                val coords = readCoords(buf) ?: return null
                if (coords.size >= 6) {
                    loops.add(coords)
                }
            }
            list.add(DecodedBotFrame.Slice(evenOdd, fillArgb, grad, loops))
        }
        return list
    }

    private fun readEyes(buf: ByteBuffer): List<DecodedBotFrame.Eye>? {
        if (buf.remaining() < 2) return null
        val count = buf.short.toInt() and 0xFFFF
        if (count > MAX_ITEMS) return null
        val list = ArrayList<DecodedBotFrame.Eye>(count)
        repeat(count) {
            if (buf.remaining() < 1) return null
            when (buf.get().toInt() and 0xFF) {
                0 -> {
                    if (buf.remaining() < 5) return null
                    val fillArgb = buf.int
                    val hasCatch = (buf.get().toInt() and 0xFF) != 0
                    var cx = 0f
                    var cy = 0f
                    var cr = 0f
                    var cArgb = 0
                    if (hasCatch) {
                        if (buf.remaining() < 16) return null
                        cx = buf.float
                        cy = buf.float
                        cr = buf.float
                        cArgb = buf.int
                    }
                    val coords = readCoords(buf) ?: return null
                    list.add(
                        DecodedBotFrame.Eye.Filled(
                            fillArgb = fillArgb,
                            catchlightX = cx,
                            catchlightY = cy,
                            catchlightRadius = cr,
                            catchlightArgb = cArgb,
                            hasCatchlight = hasCatch,
                            coords = coords,
                        ),
                    )
                }

                1 -> {
                    if (buf.remaining() < 8) return null
                    val strokeWidth = buf.float
                    val strokeArgb = buf.int
                    val coords = readCoords(buf) ?: return null
                    list.add(DecodedBotFrame.Eye.Stroked(strokeWidth, strokeArgb, coords))
                }

                else -> return null
            }
        }
        return list
    }

    private fun readCoords(buf: ByteBuffer): FloatArray? {
        if (buf.remaining() < 2) return null
        val ptCount = buf.short.toInt() and 0xFFFF
        if (ptCount > MAX_POINTS || buf.remaining() < ptCount * 8) return null
        val coords = FloatArray(ptCount * 2)
        for (i in coords.indices) {
            coords[i] = buf.float
        }
        return coords
    }
}

/**
 * Hardware-accelerated native Android `Canvas` view rendering a live 30fps
 * volumetric 3D Bot avatar directly from Rust vector projections.
 *
 * Strictly halts its `Choreographer` loop (`0fps`) whenever detached, hidden,
 * explicitly paused (docked edge handle / fullscreen / arc menu overlay),
 * screen-off, or when system reduced-motion is enabled.
 */
internal class CapsuleBotAvatarView(context: Context) : View(context) {

    private companion object {
        const val MIN_FRAME_INTERVAL_NS = 33_333_333L // ~30fps
        const val MAX_DT_SECS = 0.08f
        const val HAPPY_BOOST_SECS = 1.15f
        val GRADIENT_STOPS = floatArrayOf(0f, 0.56f, 1f)
    }

    private var botId: String = ""
    private var expression: String = "idle"
    private var avatarRevision: Long = 0L
    private var darkMode: Boolean = true
    private var animationActive: Boolean = false

    private var hasGaze: Boolean = false
    private var gazeX: Float = 0f
    private var gazeY: Float = 0f
    private var happyUntilSecs: Float = 0f

    private var animTimeSecs: Float = 0f
    private var lastFrameNanos: Long = 0L
    private var loopScheduled: Boolean = false
    private var currentFrame: DecodedBotFrame? = null

    private val reusablePath = Path()
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        textAlign = Paint.Align.CENTER
        textSize = 44f
    }

    private val frameCallback = object : Choreographer.FrameCallback {
        override fun doFrame(frameTimeNanos: Long) {
            loopScheduled = false
            if (!shouldRunLoop()) return

            val last = lastFrameNanos
            if (last > 0L) {
                val deltaNs = frameTimeNanos - last
                if (deltaNs < MIN_FRAME_INTERVAL_NS) {
                    scheduleNextFrame()
                    return
                }
                val dt = (deltaNs / 1_000_000_000f).coerceIn(0f, MAX_DT_SECS)
                animTimeSecs += dt
            }
            lastFrameNanos = frameTimeNanos
            projectCurrentFrame(reducedMotion = false)
            invalidate()
            if (shouldRunLoop()) {
                scheduleNextFrame()
            }
        }
    }

    fun setBot(botId: String, expression: String, avatarRevision: Long, darkMode: Boolean = true) {
        val idChanged = this.botId != botId
        val changed = idChanged ||
            this.expression != expression ||
            this.avatarRevision != avatarRevision ||
            this.darkMode != darkMode
        this.botId = botId
        this.expression = expression
        this.avatarRevision = avatarRevision
        this.darkMode = darkMode
        if (idChanged) {
            animTimeSecs = (SystemClock.uptimeMillis() % 60_000L) / 1_000f
            happyUntilSecs = 0f
            hasGaze = false
            gazeX = 0f
            gazeY = 0f
        }
        if (changed || currentFrame == null) {
            projectCurrentFrame(reducedMotion = isReducedMotion())
            invalidate()
        }
        syncLoop()
    }

    fun clearBot() {
        botId = ""
        currentFrame = null
        hasGaze = false
        stopLoop()
        invalidate()
    }

    fun setAnimationActive(active: Boolean) {
        if (animationActive == active) {
            if (active && currentFrame == null && botId.isNotBlank()) {
                projectCurrentFrame(reducedMotion = isReducedMotion())
                invalidate()
            }
            syncLoop()
            return
        }
        animationActive = active
        if (active && botId.isNotBlank()) {
            lastFrameNanos = 0L
            projectCurrentFrame(reducedMotion = isReducedMotion())
            invalidate()
        }
        syncLoop()
    }

    fun setGaze(x: Float, y: Float) {
        val cx = x.coerceIn(-1f, 1f)
        val cy = y.coerceIn(-1f, 1f)
        hasGaze = true
        gazeX = cx
        gazeY = cy
        if (!loopScheduled && botId.isNotBlank() && isAttachedToWindow && visibility == VISIBLE) {
            projectCurrentFrame(reducedMotion = isReducedMotion())
            invalidate()
        }
    }

    fun clearGaze() {
        if (!hasGaze) return
        hasGaze = false
        gazeX = 0f
        gazeY = 0f
        if (!loopScheduled && botId.isNotBlank() && isAttachedToWindow && visibility == VISIBLE) {
            projectCurrentFrame(reducedMotion = isReducedMotion())
            invalidate()
        }
    }

    fun triggerHappyBoost() {
        if (botId.isBlank() || isReducedMotion()) return
        happyUntilSecs = animTimeSecs + HAPPY_BOOST_SECS
        projectCurrentFrame(reducedMotion = false)
        invalidate()
        syncLoop()
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        if (botId.isNotBlank() && currentFrame == null) {
            projectCurrentFrame(reducedMotion = isReducedMotion())
        }
        syncLoop()
    }

    override fun onDetachedFromWindow() {
        stopLoop()
        super.onDetachedFromWindow()
    }

    override fun onVisibilityChanged(changedView: View, visibility: Int) {
        super.onVisibilityChanged(changedView, visibility)
        syncLoop()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val frame = currentFrame ?: return
        val w = width.toFloat()
        val h = height.toFloat()
        if (w <= 0f || h <= 0f) return

        val size = min(w, h)
        val scale = size / 100f
        val ox = (w - size) / 2f
        val oy = (h - size) / 2f

        canvas.save()
        canvas.translate(ox, oy)
        canvas.scale(scale, scale)
        when (frame) {
            is DecodedBotFrame.Emoji -> drawEmojiFrame(canvas, frame)
            is DecodedBotFrame.Volumetric -> drawVolumetricFrame(canvas, frame)
        }
        canvas.restore()
    }

    private fun drawEmojiFrame(canvas: Canvas, frame: DecodedBotFrame.Emoji) {
        fillPaint.shader = null
        fillPaint.color = frame.bgArgb
        canvas.drawCircle(50f, 50f, 48f, fillPaint)

        strokePaint.shader = null
        strokePaint.color = frame.borderArgb
        strokePaint.strokeWidth = 2.2f
        canvas.drawCircle(50f, 50f, 47f, strokePaint)

        val fm = textPaint.fontMetrics
        val baseline = 50f - (fm.ascent + fm.descent) / 2f
        canvas.drawText(frame.emoji, 50f, baseline, textPaint)
    }

    private fun drawVolumetricFrame(canvas: Canvas, frame: DecodedBotFrame.Volumetric) {
        for (ribbon in frame.backRibbons) {
            drawRibbon(canvas, ribbon)
        }
        for (slice in frame.slices) {
            drawSlice(canvas, slice)
        }
        for (eye in frame.eyes) {
            drawEye(canvas, eye)
        }
        for (ribbon in frame.frontRibbons) {
            drawRibbon(canvas, ribbon)
        }
    }

    private fun drawRibbon(canvas: Canvas, ribbon: DecodedBotFrame.Ribbon) {
        val coords = ribbon.coords
        if (coords.size < 4) return
        val path = reusablePath
        path.reset()
        path.moveTo(coords[0], coords[1])
        var i = 2
        while (i + 1 < coords.size) {
            path.lineTo(coords[i], coords[i + 1])
            i += 2
        }
        val lastIdx = coords.size - 2
        strokePaint.strokeWidth = ribbon.strokeWidth
        strokePaint.shader = LinearGradient(
            coords[0],
            coords[1],
            coords[lastIdx],
            coords[lastIdx + 1],
            ribbon.startArgb,
            ribbon.endArgb,
            Shader.TileMode.CLAMP,
        )
        canvas.drawPath(path, strokePaint)
        strokePaint.shader = null
    }

    private fun drawSlice(canvas: Canvas, slice: DecodedBotFrame.Slice) {
        if (slice.loops.isEmpty()) return
        val path = reusablePath
        path.reset()
        path.fillType = if (slice.evenOdd) Path.FillType.EVEN_ODD else Path.FillType.WINDING
        for (poly in slice.loops) {
            if (poly.size < 6) continue
            path.moveTo(poly[0], poly[1])
            var i = 2
            while (i + 1 < poly.size) {
                path.lineTo(poly[i], poly[i + 1])
                i += 2
            }
            path.close()
        }
        val grad = slice.gradient
        if (grad != null) {
            fillPaint.shader = RadialGradient(
                grad.centerX,
                grad.centerY,
                grad.radius,
                intArrayOf(grad.innerArgb, grad.midArgb, grad.outerArgb),
                GRADIENT_STOPS,
                Shader.TileMode.CLAMP,
            )
        } else {
            fillPaint.shader = null
            fillPaint.color = slice.fillArgb
        }
        canvas.drawPath(path, fillPaint)
        fillPaint.shader = null
    }

    private fun drawEye(canvas: Canvas, eye: DecodedBotFrame.Eye) {
        when (eye) {
            is DecodedBotFrame.Eye.Filled -> {
                val coords = eye.coords
                if (coords.size >= 6) {
                    val path = reusablePath
                    path.reset()
                    path.fillType = Path.FillType.WINDING
                    path.moveTo(coords[0], coords[1])
                    var i = 2
                    while (i + 1 < coords.size) {
                        path.lineTo(coords[i], coords[i + 1])
                        i += 2
                    }
                    path.close()
                    fillPaint.shader = null
                    fillPaint.color = eye.fillArgb
                    canvas.drawPath(path, fillPaint)
                }
                if (eye.hasCatchlight && eye.catchlightRadius > 0f) {
                    fillPaint.shader = null
                    fillPaint.color = eye.catchlightArgb
                    canvas.drawCircle(eye.catchlightX, eye.catchlightY, eye.catchlightRadius, fillPaint)
                }
            }

            is DecodedBotFrame.Eye.Stroked -> {
                val coords = eye.coords
                if (coords.size < 4) return
                val path = reusablePath
                path.reset()
                path.moveTo(coords[0], coords[1])
                var i = 2
                while (i + 1 < coords.size) {
                    path.lineTo(coords[i], coords[i + 1])
                    i += 2
                }
                strokePaint.shader = null
                strokePaint.color = eye.strokeArgb
                strokePaint.strokeWidth = eye.strokeWidth
                canvas.drawPath(path, strokePaint)
            }
        }
    }

    private fun projectCurrentFrame(reducedMotion: Boolean) {
        if (botId.isBlank()) {
            currentFrame = null
            return
        }
        val happyBoost = !reducedMotion && animTimeSecs < happyUntilSecs
        val bytes = runCatching {
            NativeHost.nativeProjectBotAvatarFrame(
                botId,
                expression,
                animTimeSecs,
                happyBoost,
                gazeX,
                gazeY,
                hasGaze,
                darkMode,
                reducedMotion,
            )
        }.getOrNull()
        val decoded = CapsuleBotFrameDecoder.decode(bytes)
        if (decoded != null) {
            currentFrame = decoded
        }
    }

    private fun shouldRunLoop(): Boolean {
        if (!animationActive || botId.isBlank()) return false
        if (!isAttachedToWindow || visibility != VISIBLE) return false
        if (isReducedMotion()) return false
        val pm = context.getSystemService(PowerManager::class.java)
        if (pm != null && !pm.isInteractive) return false
        return true
    }

    private fun syncLoop() {
        if (shouldRunLoop()) {
            scheduleNextFrame()
        } else {
            stopLoop()
        }
    }

    private fun scheduleNextFrame() {
        if (loopScheduled) return
        loopScheduled = true
        Choreographer.getInstance().postFrameCallback(frameCallback)
    }

    private fun stopLoop() {
        if (!loopScheduled) return
        loopScheduled = false
        lastFrameNanos = 0L
        Choreographer.getInstance().removeFrameCallback(frameCallback)
    }

    private fun isReducedMotion(): Boolean = runCatching {
        Settings.Global.getFloat(
            context.contentResolver,
            Settings.Global.ANIMATOR_DURATION_SCALE,
            1f,
        ) == 0f
    }.getOrDefault(false)
}
