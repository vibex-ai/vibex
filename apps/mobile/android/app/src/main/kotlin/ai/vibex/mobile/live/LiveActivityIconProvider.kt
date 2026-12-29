package ai.vibex.mobile.live

import ai.vibex.mobile.NativeHost
import ai.vibex.mobile.R
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import android.graphics.RadialGradient
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.Typeface
import android.graphics.drawable.Icon
import androidx.core.content.ContextCompat
import java.util.concurrent.ConcurrentHashMap

/**
 * Renders and caches monochrome status-bar/capsule icons (`smallIcon`) and
 * high-craft circular large-badge bitmaps (`largeIcon`) for Android Live
 * Updates and native Agent/Bot notifications.
 *
 * Visual policy:
 * - Single Agent: follows the Agent's monochrome logo (`smallIcon`) and
 *   semantic ambient-glow badge (`largeIcon`) with corner status/count pill.
 * - Single Bot: renders the Bot's state-driven static volumetric 3D avatar
 *   (full-color shaded 3D expression pose in `largeIcon`, white 3D eye-cutout
 *   silhouette in `smallIcon`) that switches cleanly across states
 *   (working / needs_you / waiting / celebration / paused).
 * - Multiple distinct Agents/Bots (2 or 3): composites up to 3 actual logos /
 *   3D Bot avatars in BOTH `smallIcon` (with clean knockout separation) and
 *   `largeIcon` (stacked cluster with transparent cutouts) instead of collapsing
 *   back to the generic Vibex `V`. Falls back to Vibex `V` only when zero
 *   participant marks can be resolved.
 */
internal class LiveActivityIconProvider(private val context: Context) {

    private companion object {
        const val SMALL_ICON_PX = 72
        const val SMALL_SINGLE_GLYPH_PX = 54
        const val SMALL_PAIR_GLYPH_PX = 38
        const val SMALL_TRIPLE_GLYPH_PX = 34

        const val LARGE_ICON_PX = 192
        const val MAX_CACHE_ENTRIES = 160

        // Dark semantic badge bases + ambient top-left glow tints
        const val DARK_BG_RUNNING_BASE = 0xFF151923.toInt()
        const val DARK_BG_RUNNING_GLOW = 0xFF284172.toInt()
        const val DARK_BG_WAITING_BASE = 0xFF1D1812.toInt()
        const val DARK_BG_WAITING_GLOW = 0xFF5A3B12.toInt()
        const val DARK_BG_COMPLETED_BASE = 0xFF131D17.toInt()
        const val DARK_BG_COMPLETED_GLOW = 0xFF1A4E31.toInt()
        const val DARK_BG_FAILED_BASE = 0xFF201417.toInt()
        const val DARK_BG_FAILED_GLOW = 0xFF5D2027.toInt()

        // Light semantic badge bases + subtle tints
        const val LIGHT_BG_RUNNING_BASE = 0xFFEEF2F8.toInt()
        const val LIGHT_BG_RUNNING_GLOW = 0xFFDCE8FF.toInt()
        const val LIGHT_BG_WAITING_BASE = 0xFFFAF3E6.toInt()
        const val LIGHT_BG_WAITING_GLOW = 0xFFFDE5B4.toInt()
        const val LIGHT_BG_COMPLETED_BASE = 0xFFECF8F0.toInt()
        const val LIGHT_BG_COMPLETED_GLOW = 0xFFCDEFD9.toInt()
        const val LIGHT_BG_FAILED_BASE = 0xFFFBEEEE.toInt()
        const val LIGHT_BG_FAILED_GLOW = 0xFFFBD1D4.toInt()

        const val RING_DARK_SUBTLE = 0x26FFFFFF
        const val RING_LIGHT_SUBTLE = 0x1A000000
        const val RING_WAITING = 0xFFF59E0B.toInt()
        const val RING_COMPLETED = 0x774ADE80
        const val RING_FAILED = 0x99F87171.toInt()

        const val BADGE_BLUE = 0xFF2563EB.toInt()
        const val BADGE_AMBER = 0xFFD97706.toInt()
        const val BADGE_GREEN = 0xFF16A34A.toInt()
        const val BADGE_RED = 0xFFDC2626.toInt()
        const val BRAND_FALLBACK_BG = 0xFF14161A.toInt()
    }

    private val glyphCache = ConcurrentHashMap<String, Bitmap>()
    private val glyphMissCache = ConcurrentHashMap<String, Boolean>()
    private val smallClusterCache = ConcurrentHashMap<String, Bitmap>()
    private val largeBadgeCache = ConcurrentHashMap<String, Bitmap>()

    /**
     * Monochrome status-bar / Dynamic Island capsule icon (`smallIcon`):
     * - 1 Agent / Bot -> that participant's crisp monochrome silhouette
     * - 2..3 Agents / Bots -> multi-logo composite (up to 3) with knockout gaps
     * - 0 resolvable -> Vibex monochrome vector mark
     */
    fun smallIcon(participants: List<LiveParticipant>, botFrameIndex: Int = 0): Icon {
        val capped = participants.take(LiveActivityPresentation.MAX_PARTICIPANTS)
        if (capped.isEmpty()) {
            return Icon.createWithResource(context, R.drawable.ic_vibex_notification)
        }

        val cacheKey = buildString {
            append("sm|")
            append(botFrameIndex)
            capped.forEach { p ->
                append('|')
                append(p.kind).append(':').append(normalizeKey(p.id, p.name))
                if (p.isBot) {
                    append('#').append(p.expression).append('#').append(p.avatarRevision)
                }
            }
        }
        smallClusterCache[cacheKey]?.let { return Icon.createWithBitmap(it) }

        val targetGlyphPx = when (capped.size) {
            1 -> SMALL_SINGLE_GLYPH_PX
            2 -> SMALL_PAIR_GLYPH_PX
            else -> SMALL_TRIPLE_GLYPH_PX
        }
        val glyphs = capped.mapNotNull { p ->
            decodeParticipantGlyph(
                participant = p,
                sizePx = targetGlyphPx,
                monoWhite = true,
                isDark = true,
                botFrameIndex = botFrameIndex,
            )
        }
        if (glyphs.isEmpty()) {
            return Icon.createWithResource(context, R.drawable.ic_vibex_notification)
        }

        val bitmap = when (glyphs.size) {
            1 -> renderSingleSmallBitmap(glyphs[0])
            2 -> renderPairSmallBitmap(glyphs[0], glyphs[1])
            else -> renderTripleSmallBitmap(glyphs[0], glyphs[1], glyphs[2])
        }
        putBounded(smallClusterCache, cacheKey, bitmap)
        return Icon.createWithBitmap(bitmap)
    }

    /**
     * Full-color circular `largeIcon` for expanded Fluid Cloud cards, lock-screen
     * status cards, and notification shade items.
     */
    fun largeIcon(
        participants: List<LiveParticipant>,
        phase: LiveActivityPhase,
        totalActiveCount: Int,
        isDark: Boolean,
        botFrameIndex: Int = 0,
    ): Bitmap {
        val capped = participants.take(LiveActivityPresentation.MAX_PARTICIPANTS)
        val badgeCount = if (phase == LiveActivityPhase.RUNNING && totalActiveCount >= 2) {
            totalActiveCount.coerceAtMost(99)
        } else {
            0
        }
        val cacheKey = buildString {
            append("lg|").append(phase.wireValue).append('|').append(badgeCount)
                .append('|').append(isDark).append('|').append(botFrameIndex)
            capped.forEach { p ->
                append('|')
                append(p.kind).append(':').append(normalizeKey(p.id, p.name))
                if (p.isBot) {
                    append('#').append(p.expression).append('#').append(p.avatarRevision)
                }
            }
        }
        largeBadgeCache[cacheKey]?.let { return it }

        val glyphPx = when (capped.size) {
            0, 1 -> 132
            2 -> 96
            else -> 82
        }
        val resolved = capped.mapNotNull { p ->
            val bmp = decodeParticipantGlyph(
                participant = p,
                sizePx = glyphPx,
                monoWhite = false,
                isDark = isDark,
                botFrameIndex = botFrameIndex,
            )
            bmp?.let { p to it }
        }

        val out = when (resolved.size) {
            0 -> renderBrandFallbackBadge(phase, badgeCount, isDark)
            1 -> renderSingleLargeBadge(resolved[0].first, resolved[0].second, phase, badgeCount, isDark)
            2 -> renderPairLargeBadge(resolved[0], resolved[1], phase, badgeCount, isDark)
            else -> renderTripleLargeBadge(resolved[0], resolved[1], resolved[2], phase, badgeCount, isDark)
        }
        putBounded(largeBadgeCache, cacheKey, out)
        return out
    }

    // -------------------------------------------------------------------------
    // Monochrome smallIcon compositing (1, 2, or 3 logos)
    // -------------------------------------------------------------------------

    private fun renderSingleSmallBitmap(glyph: Bitmap): Bitmap {
        val out = Bitmap.createBitmap(SMALL_ICON_PX, SMALL_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        drawFittedBitmap(canvas, glyph, SMALL_ICON_PX / 2f, SMALL_ICON_PX / 2f, SMALL_SINGLE_GLYPH_PX.toFloat())
        return out
    }

    private fun renderPairSmallBitmap(frontLead: Bitmap, backSecond: Bitmap): Bitmap {
        val out = Bitmap.createBitmap(SMALL_ICON_PX, SMALL_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        val clearPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR)
        }

        // Back-left logo
        drawFittedBitmap(canvas, backSecond, 21f, 21f, SMALL_PAIR_GLYPH_PX.toFloat())
        // Clean knockout halo behind front-right lead logo so both silhouettes stay sharp
        canvas.drawCircle(49f, 49f, 21.5f, clearPaint)
        // Front-right lead logo
        drawFittedBitmap(canvas, frontLead, 49f, 49f, SMALL_PAIR_GLYPH_PX.toFloat())
        return out
    }

    private fun renderTripleSmallBitmap(lead: Bitmap, second: Bitmap, third: Bitmap): Bitmap {
        val out = Bitmap.createBitmap(SMALL_ICON_PX, SMALL_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        val clearPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR)
        }

        // Bottom-left (third)
        drawFittedBitmap(canvas, third, 20f, 50f, SMALL_TRIPLE_GLYPH_PX.toFloat())
        // Bottom-right (second) with knockout halo
        canvas.drawCircle(52f, 50f, 19f, clearPaint)
        drawFittedBitmap(canvas, second, 52f, 50f, SMALL_TRIPLE_GLYPH_PX.toFloat())
        // Top-center (lead) with knockout halo
        canvas.drawCircle(36f, 21f, 19.5f, clearPaint)
        drawFittedBitmap(canvas, lead, 36f, 21f, SMALL_TRIPLE_GLYPH_PX.toFloat())
        return out
    }

    // -------------------------------------------------------------------------
    // Full-color largeIcon compositing (1, 2, or 3 tokens + status/count badge)
    // -------------------------------------------------------------------------

    private fun renderSingleLargeBadge(
        participant: LiveParticipant,
        glyph: Bitmap,
        phase: LiveActivityPhase,
        badgeCount: Int,
        isDark: Boolean,
    ): Bitmap {
        val out = Bitmap.createBitmap(LARGE_ICON_PX, LARGE_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        drawSemanticToken(
            canvas = canvas,
            cx = LARGE_ICON_PX / 2f,
            cy = LARGE_ICON_PX / 2f,
            radius = 89f,
            glyph = glyph,
            isBot = participant.isBot,
            phase = phase,
            isDark = isDark,
            punchCutout = false,
            emphasizeRing = true,
        )
        drawCornerOverlay(canvas, phase, badgeCount)
        return out
    }

    private fun renderPairLargeBadge(
        lead: Pair<LiveParticipant, Bitmap>,
        second: Pair<LiveParticipant, Bitmap>,
        phase: LiveActivityPhase,
        badgeCount: Int,
        isDark: Boolean,
    ): Bitmap {
        val out = Bitmap.createBitmap(LARGE_ICON_PX, LARGE_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        // Back top-left token
        drawSemanticToken(
            canvas = canvas,
            cx = 64f,
            cy = 64f,
            radius = 58f,
            glyph = second.second,
            isBot = second.first.isBot,
            phase = LiveActivityPhase.RUNNING,
            isDark = isDark,
            punchCutout = false,
            emphasizeRing = false,
        )
        // Front bottom-right lead token with transparent cutout gap
        drawSemanticToken(
            canvas = canvas,
            cx = 122f,
            cy = 122f,
            radius = 62f,
            glyph = lead.second,
            isBot = lead.first.isBot,
            phase = phase,
            isDark = isDark,
            punchCutout = true,
            emphasizeRing = true,
        )
        drawCornerOverlay(canvas, phase, badgeCount)
        return out
    }

    private fun renderTripleLargeBadge(
        lead: Pair<LiveParticipant, Bitmap>,
        second: Pair<LiveParticipant, Bitmap>,
        third: Pair<LiveParticipant, Bitmap>,
        phase: LiveActivityPhase,
        badgeCount: Int,
        isDark: Boolean,
    ): Bitmap {
        val out = Bitmap.createBitmap(LARGE_ICON_PX, LARGE_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        // Bottom-left
        drawSemanticToken(
            canvas = canvas,
            cx = 56f,
            cy = 126f,
            radius = 52f,
            glyph = third.second,
            isBot = third.first.isBot,
            phase = LiveActivityPhase.RUNNING,
            isDark = isDark,
            punchCutout = false,
            emphasizeRing = false,
        )
        // Bottom-right
        drawSemanticToken(
            canvas = canvas,
            cx = 136f,
            cy = 126f,
            radius = 52f,
            glyph = second.second,
            isBot = second.first.isBot,
            phase = LiveActivityPhase.RUNNING,
            isDark = isDark,
            punchCutout = true,
            emphasizeRing = false,
        )
        // Top-center (lead)
        drawSemanticToken(
            canvas = canvas,
            cx = 96f,
            cy = 60f,
            radius = 54f,
            glyph = lead.second,
            isBot = lead.first.isBot,
            phase = phase,
            isDark = isDark,
            punchCutout = true,
            emphasizeRing = true,
        )
        drawCornerOverlay(canvas, phase, badgeCount)
        return out
    }

    private fun drawSemanticToken(
        canvas: Canvas,
        cx: Float,
        cy: Float,
        radius: Float,
        glyph: Bitmap,
        isBot: Boolean,
        phase: LiveActivityPhase,
        isDark: Boolean,
        punchCutout: Boolean,
        emphasizeRing: Boolean,
    ) {
        if (punchCutout) {
            val clearPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR)
            }
            canvas.drawCircle(cx, cy, radius + 6f, clearPaint)
        }

        val (glowColor, baseColor) = when (phase) {
            LiveActivityPhase.WAITING -> if (isDark) DARK_BG_WAITING_GLOW to DARK_BG_WAITING_BASE else LIGHT_BG_WAITING_GLOW to LIGHT_BG_WAITING_BASE
            LiveActivityPhase.COMPLETED -> if (isDark) DARK_BG_COMPLETED_GLOW to DARK_BG_COMPLETED_BASE else LIGHT_BG_COMPLETED_GLOW to LIGHT_BG_COMPLETED_BASE
            LiveActivityPhase.FAILED -> if (isDark) DARK_BG_FAILED_GLOW to DARK_BG_FAILED_BASE else LIGHT_BG_FAILED_GLOW to LIGHT_BG_FAILED_BASE
            LiveActivityPhase.RUNNING, LiveActivityPhase.IDLE -> if (isDark) DARK_BG_RUNNING_GLOW to DARK_BG_RUNNING_BASE else LIGHT_BG_RUNNING_GLOW to LIGHT_BG_RUNNING_BASE
        }

        val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            shader = RadialGradient(
                cx - radius * 0.32f,
                cy - radius * 0.34f,
                radius * 1.55f,
                glowColor,
                baseColor,
                Shader.TileMode.CLAMP,
            )
        }
        canvas.drawCircle(cx, cy, radius, bgPaint)

        // Bots get generous scale so their 3D silhouette + orbiting ribbons shine clearly.
        val glyphBox = if (isBot) radius * 1.66f else radius * 1.18f
        canvas.save()
        val clipPath = Path().apply { addCircle(cx, cy, radius - 1.5f, Path.Direction.CW) }
        canvas.clipPath(clipPath)
        drawFittedBitmap(canvas, glyph, cx, cy, glyphBox)
        canvas.restore()

        val (ringColor, ringWidth) = when {
            emphasizeRing && phase == LiveActivityPhase.WAITING -> RING_WAITING to 5f
            emphasizeRing && phase == LiveActivityPhase.FAILED -> RING_FAILED to 3.5f
            emphasizeRing && phase == LiveActivityPhase.COMPLETED -> RING_COMPLETED to 3f
            else -> (if (isDark) RING_DARK_SUBTLE else RING_LIGHT_SUBTLE) to 2.2f
        }
        val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = ringWidth
            color = ringColor
        }
        canvas.drawCircle(cx, cy, radius - ringWidth / 2f, ringPaint)
    }

    private fun drawCornerOverlay(
        canvas: Canvas,
        phase: LiveActivityPhase,
        badgeCount: Int,
    ) {
        val clearPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR)
        }

        when {
            phase == LiveActivityPhase.WAITING -> {
                drawCornerCircleBadge(canvas, clearPaint, BADGE_AMBER, "!")
            }
            phase == LiveActivityPhase.FAILED -> {
                drawCornerCircleBadge(canvas, clearPaint, BADGE_RED, "!")
            }
            phase == LiveActivityPhase.COMPLETED -> {
                drawCornerCheckBadge(canvas, clearPaint, BADGE_GREEN)
            }
            badgeCount >= 2 -> {
                val label = if (badgeCount > 9) "9+" else badgeCount.toString()
                drawCornerCircleBadge(canvas, clearPaint, BADGE_BLUE, label)
            }
            phase == LiveActivityPhase.RUNNING -> {
                // Subtle crisp active indicator dot for single running session
                val cx = 160f
                val cy = 160f
                val r = 16f
                canvas.drawCircle(cx, cy, r + 6f, clearPaint)
                val dotPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                    style = Paint.Style.FILL
                    color = BADGE_BLUE
                }
                canvas.drawCircle(cx, cy, r, dotPaint)
            }
        }
    }

    private fun drawCornerCircleBadge(
        canvas: Canvas,
        clearPaint: Paint,
        bgColor: Int,
        label: String,
    ) {
        val cx = 158f
        val cy = 158f
        val r = 24f
        canvas.drawCircle(cx, cy, r + 6f, clearPaint)

        val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = bgColor
        }
        canvas.drawCircle(cx, cy, r, fillPaint)

        val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = 0xFFFFFFFF.toInt()
            textAlign = Paint.Align.CENTER
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            textSize = if (label.length > 1) 24f else 28f
        }
        val fm = textPaint.fontMetrics
        val baseline = cy - (fm.ascent + fm.descent) / 2f
        canvas.drawText(label, cx, baseline, textPaint)
    }

    private fun drawCornerCheckBadge(
        canvas: Canvas,
        clearPaint: Paint,
        bgColor: Int,
    ) {
        val cx = 158f
        val cy = 158f
        val r = 24f
        canvas.drawCircle(cx, cy, r + 6f, clearPaint)

        val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = bgColor
        }
        canvas.drawCircle(cx, cy, r, fillPaint)

        val checkPath = Path().apply {
            moveTo(cx - 10f, cy + 1f)
            lineTo(cx - 3f, cy + 8.5f)
            lineTo(cx + 11f, cy - 7.5f)
        }
        val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            color = 0xFFFFFFFF.toInt()
            strokeWidth = 5.2f
            strokeCap = Paint.Cap.ROUND
            strokeJoin = Paint.Join.ROUND
        }
        canvas.drawPath(checkPath, strokePaint)
    }

    private fun renderBrandFallbackBadge(
        phase: LiveActivityPhase,
        badgeCount: Int,
        isDark: Boolean,
    ): Bitmap {
        val out = Bitmap.createBitmap(LARGE_ICON_PX, LARGE_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        val radius = 89f
        val cx = LARGE_ICON_PX / 2f
        val cy = LARGE_ICON_PX / 2f
        val clipPath = Path().apply {
            addCircle(cx, cy, radius, Path.Direction.CW)
        }
        canvas.save()
        canvas.clipPath(clipPath)
        val drawable = ContextCompat.getDrawable(context, R.mipmap.ic_launcher)
        if (drawable != null) {
            drawable.bounds = Rect(0, 0, LARGE_ICON_PX, LARGE_ICON_PX)
            drawable.draw(canvas)
        } else {
            val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = BRAND_FALLBACK_BG }
            canvas.drawCircle(cx, cy, radius, fillPaint)
        }
        canvas.restore()

        val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = 2.5f
            color = if (isDark) RING_DARK_SUBTLE else RING_LIGHT_SUBTLE
        }
        canvas.drawCircle(cx, cy, radius - 1.25f, ringPaint)
        drawCornerOverlay(canvas, phase, badgeCount)
        return out
    }

    // -------------------------------------------------------------------------
    // JNI raster decoding & bounded caches
    // -------------------------------------------------------------------------

    private fun decodeParticipantGlyph(
        participant: LiveParticipant,
        sizePx: Int,
        monoWhite: Boolean,
        isDark: Boolean,
        botFrameIndex: Int,
    ): Bitmap? {
        val key = if (participant.isBot) {
            "bot|${participant.id}|${participant.avatarRevision}|${participant.expression}|$botFrameIndex|$sizePx|$monoWhite|$isDark"
        } else {
            "agent|${normalizeKey(participant.id, participant.name)}|$sizePx|$monoWhite|$isDark"
        }
        glyphCache[key]?.let { return it }
        if (!participant.isBot && glyphMissCache.containsKey(key)) return null

        val bytes = runCatching {
            if (participant.isBot) {
                NativeHost.nativeRenderBotAvatarPng(
                    participant.id,
                    participant.expression,
                    botFrameIndex,
                    sizePx,
                    monoWhite,
                    isDark,
                )
            } else {
                NativeHost.nativeRenderAgentIconPng(
                    participant.id,
                    participant.name,
                    sizePx,
                    monoWhite,
                    isDark,
                )
            }
        }.getOrNull()

        val decoded = if (bytes != null && bytes.isNotEmpty()) {
            runCatching { BitmapFactory.decodeByteArray(bytes, 0, bytes.size) }.getOrNull()
        } else {
            null
        }

        if (decoded != null) {
            putBounded(glyphCache, key, decoded)
            return decoded
        }
        if (!participant.isBot) {
            glyphMissCache[key] = true
        }
        return null
    }

    private fun drawFittedBitmap(
        canvas: Canvas,
        bitmap: Bitmap,
        cx: Float,
        cy: Float,
        boxPx: Float,
    ) {
        val scale = minOf(
            boxPx / bitmap.width.coerceAtLeast(1),
            boxPx / bitmap.height.coerceAtLeast(1),
        )
        val drawW = bitmap.width * scale
        val drawH = bitmap.height * scale
        val dst = RectF(
            cx - drawW / 2f,
            cy - drawH / 2f,
            cx + drawW / 2f,
            cy + drawH / 2f,
        )
        canvas.drawBitmap(
            bitmap,
            null,
            dst,
            Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG),
        )
    }

    private fun <V> putBounded(cache: ConcurrentHashMap<String, V>, key: String, value: V) {
        if (cache.size >= MAX_CACHE_ENTRIES) {
            cache.clear()
        }
        cache[key] = value
    }

    private fun normalizeKey(id: String, name: String): String {
        val idPart = id.trim().substringBefore("~").lowercase()
        val namePart = name.trim().lowercase()
        return "$idPart|$namePart"
    }
}
