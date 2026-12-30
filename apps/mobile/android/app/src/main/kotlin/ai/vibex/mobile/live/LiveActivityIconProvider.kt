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
import android.graphics.PorterDuffColorFilter
import android.graphics.PorterDuffXfermode
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.Icon
import androidx.core.content.ContextCompat
import java.util.concurrent.ConcurrentHashMap
import kotlin.math.cos
import kotlin.math.sin

/**
 * Renders and caches monochrome status-bar/capsule icons (`smallIcon`) and
 * borderless full-color icon clusters (`largeIcon`) for Android Live Updates
 * and native Agent/Bot notifications.
 *
 * Visual policy:
 * - Single Agent: renders the Agent's crisp monochrome silhouette (`smallIcon`)
 *   and full-color brand mark (`largeIcon`) floating directly on the card
 *   surface without a circular disc or border ring.
 * - Single Bot: renders the Bot's state-driven static volumetric 3D avatar
 *   (full-color shaded 3D expression pose in `largeIcon`, white 3D eye-cutout
 *   silhouette in `smallIcon`) that switches cleanly across states
 *   (working / needs_you / waiting / celebration / paused).
 * - Multiple distinct Agents/Bots (2 or 3): composites up to 3 optical-size
 *   normalized logos / 3D Bot avatars in BOTH `smallIcon` and `largeIcon` with
 *   shape-hugging transparent contour knockouts instead of circular discs or
 *   round bite-mark cutouts. Falls back to the clean Vibex mark only when zero
 *   participant marks can be resolved.
 */
internal class LiveActivityIconProvider(private val context: Context) {

    private companion object {
        const val SMALL_ICON_PX = 72
        const val SMALL_SINGLE_GLYPH_PX = 58f
        const val SMALL_PAIR_BACK_PX = 40f
        const val SMALL_PAIR_LEAD_PX = 42f
        // Cap status-bar capsule smallIcon composites to at most 2 logos so
        // 16–20dp pill icons remain crisp (largeIcon still shows up to 3).
        const val MAX_SMALL_ICON_PARTICIPANTS = 2

        const val LARGE_ICON_PX = 192
        const val MAX_CACHE_ENTRIES = 160

        const val BADGE_BLUE = 0xFF2563EB.toInt()
        const val BADGE_AMBER = 0xFFD97706.toInt()
        const val BADGE_GREEN = 0xFF16A34A.toInt()
        const val BADGE_RED = 0xFFDC2626.toInt()

        const val FALLBACK_INK_DARK = 0xFFF4F4F5.toInt()
        const val FALLBACK_INK_LIGHT = 0xFF18181B.toInt()
        const val FALLBACK_HALO_DARK = 0x88000000.toInt()
        const val FALLBACK_HALO_LIGHT = 0xCCFFFFFF.toInt()

        // Slight optical lift for Bots whose translucent orbiting ribbons widen
        // their trimmed bounding box relative to solid Agent marks.
        const val BOT_LARGE_OPTICAL_SCALE = 1.07f
        const val TRIM_ALPHA_COLOR = 12
        const val TRIM_ALPHA_MONO = 18
        const val TRIM_PADDING_PX = 2
    }

    private val glyphCache = ConcurrentHashMap<String, Bitmap>()
    private val glyphMissCache = ConcurrentHashMap<String, Boolean>()
    private val smallClusterCache = ConcurrentHashMap<String, Bitmap>()
    private val largeBadgeCache = ConcurrentHashMap<String, Bitmap>()

    /**
     * Monochrome status-bar / capsule icon (`smallIcon`):
     * - 1 Agent / Bot -> that participant's crisp monochrome silhouette
     * - 2+ Agents / Bots -> lead + second logo pair with contour gap (capped at
     *   2 so tiny 16–20dp status-bar pills stay legible; `largeIcon` shows up to 3)
     * - 0 resolvable -> Vibex monochrome vector mark
     */
    fun smallIcon(participants: List<LiveParticipant>, botFrameIndex: Int = 0): Icon {
        val capped = participants.take(MAX_SMALL_ICON_PARTICIPANTS)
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

        // Request slightly higher source resolution so trimming transparent
        // margins always downsamples cleanly without soft upscaling.
        val sourceGlyphPx = when (capped.size) {
            1 -> 68
            else -> 58
        }
        val glyphs = capped.mapNotNull { p ->
            decodeParticipantGlyph(
                participant = p,
                sizePx = sourceGlyphPx,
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
            else -> renderPairSmallBitmap(glyphs[0], glyphs[1])
        }
        putBounded(smallClusterCache, cacheKey, bitmap)
        return Icon.createWithBitmap(bitmap)
    }

    /**
     * Borderless full-color `largeIcon` for expanded Fluid Cloud cards,
     * lock-screen status cards, and notification shade items.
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
            0, 1 -> 176
            2 -> 144
            else -> 120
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
            1 -> renderSingleLargeBadge(resolved[0].first, resolved[0].second, phase, badgeCount)
            2 -> renderPairLargeBadge(resolved[0], resolved[1], phase, badgeCount)
            else -> renderTripleLargeBadge(resolved[0], resolved[1], resolved[2], phase, badgeCount)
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
        drawFittedBitmap(canvas, glyph, SMALL_ICON_PX / 2f, SMALL_ICON_PX / 2f, SMALL_SINGLE_GLYPH_PX)
        return out
    }

    private fun renderPairSmallBitmap(frontLead: Bitmap, backSecond: Bitmap): Bitmap {
        val out = Bitmap.createBitmap(SMALL_ICON_PX, SMALL_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)

        // Back-left logo
        drawFittedBitmap(canvas, backSecond, 23f, 23f, SMALL_PAIR_BACK_PX)
        // Shape-hugging contour knockout behind front-right lead logo
        drawSilhouetteKnockout(canvas, frontLead, 48f, 48f, SMALL_PAIR_LEAD_PX, knockoutPx = 3.2f)
        // Front-right lead logo
        drawFittedBitmap(canvas, frontLead, 48f, 48f, SMALL_PAIR_LEAD_PX)
        return out
    }

    // -------------------------------------------------------------------------
    // Borderless full-color largeIcon compositing (1, 2, or 3 marks + corner pill)
    // -------------------------------------------------------------------------

    private fun hasCornerOverlay(phase: LiveActivityPhase, badgeCount: Int): Boolean =
        phase == LiveActivityPhase.WAITING ||
            phase == LiveActivityPhase.FAILED ||
            phase == LiveActivityPhase.COMPLETED ||
            badgeCount >= 2

    private fun largeBoxFor(baseBox: Float, isBot: Boolean): Float =
        if (isBot) baseBox * BOT_LARGE_OPTICAL_SCALE else baseBox

    private fun renderSingleLargeBadge(
        participant: LiveParticipant,
        glyph: Bitmap,
        phase: LiveActivityPhase,
        badgeCount: Int,
    ): Bitmap {
        val out = Bitmap.createBitmap(LARGE_ICON_PX, LARGE_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        val withOverlay = hasCornerOverlay(phase, badgeCount)
        val center = if (withOverlay) 92f else LARGE_ICON_PX / 2f
        val box = largeBoxFor(if (withOverlay) 142f else 148f, participant.isBot)
        drawFittedBitmap(canvas, glyph, center, center, box)
        drawCornerOverlay(canvas, phase, badgeCount)
        return out
    }

    private fun renderPairLargeBadge(
        lead: Pair<LiveParticipant, Bitmap>,
        second: Pair<LiveParticipant, Bitmap>,
        phase: LiveActivityPhase,
        badgeCount: Int,
    ): Bitmap {
        val out = Bitmap.createBitmap(LARGE_ICON_PX, LARGE_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        val backBox = largeBoxFor(98f, second.first.isBot)
        val leadBox = largeBoxFor(108f, lead.first.isBot)

        // Back top-left participant
        drawFittedBitmap(canvas, second.second, 62f, 62f, backBox)
        // Shape-hugging transparent contour gap behind front lead participant
        drawSilhouetteKnockout(canvas, lead.second, 124f, 118f, leadBox, knockoutPx = 6f)
        // Front bottom-right lead participant (offset slightly up from corner pill)
        drawFittedBitmap(canvas, lead.second, 124f, 118f, leadBox)
        drawCornerOverlay(canvas, phase, badgeCount)
        return out
    }

    private fun renderTripleLargeBadge(
        lead: Pair<LiveParticipant, Bitmap>,
        second: Pair<LiveParticipant, Bitmap>,
        third: Pair<LiveParticipant, Bitmap>,
        phase: LiveActivityPhase,
        badgeCount: Int,
    ): Bitmap {
        val out = Bitmap.createBitmap(LARGE_ICON_PX, LARGE_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        val thirdBox = largeBoxFor(84f, third.first.isBot)
        val secondBox = largeBoxFor(84f, second.first.isBot)
        val leadBox = largeBoxFor(92f, lead.first.isBot)

        // Bottom-left
        drawFittedBitmap(canvas, third.second, 54f, 130f, thirdBox)
        // Bottom-right
        drawSilhouetteKnockout(canvas, second.second, 136f, 128f, secondBox, knockoutPx = 5f)
        drawFittedBitmap(canvas, second.second, 136f, 128f, secondBox)
        // Top-center (lead)
        drawSilhouetteKnockout(canvas, lead.second, 96f, 58f, leadBox, knockoutPx = 5.5f)
        drawFittedBitmap(canvas, lead.second, 96f, 58f, leadBox)
        drawCornerOverlay(canvas, phase, badgeCount, cx = 162f, cy = 162f, radius = 20f)
        return out
    }

    private fun drawCornerOverlay(
        canvas: Canvas,
        phase: LiveActivityPhase,
        badgeCount: Int,
        cx: Float = 160f,
        cy: Float = 160f,
        radius: Float = 22f,
    ) {
        val clearPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            xfermode = PorterDuffXfermode(PorterDuff.Mode.CLEAR)
        }

        when {
            phase == LiveActivityPhase.WAITING -> {
                drawCornerCircleBadge(canvas, clearPaint, BADGE_AMBER, "!", cx, cy, radius)
            }
            phase == LiveActivityPhase.FAILED -> {
                drawCornerCircleBadge(canvas, clearPaint, BADGE_RED, "!", cx, cy, radius)
            }
            phase == LiveActivityPhase.COMPLETED -> {
                drawCornerCheckBadge(canvas, clearPaint, BADGE_GREEN, cx, cy, radius)
            }
            badgeCount >= 2 -> {
                val label = if (badgeCount > 9) "9+" else badgeCount.toString()
                drawCornerCircleBadge(canvas, clearPaint, BADGE_BLUE, label, cx, cy, radius)
            }
        }
    }

    private fun drawCornerCircleBadge(
        canvas: Canvas,
        clearPaint: Paint,
        bgColor: Int,
        label: String,
        cx: Float,
        cy: Float,
        r: Float,
    ) {
        canvas.drawCircle(cx, cy, r + 5f, clearPaint)

        val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = bgColor
        }
        canvas.drawCircle(cx, cy, r, fillPaint)

        val textPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = 0xFFFFFFFF.toInt()
            textAlign = Paint.Align.CENTER
            typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            textSize = if (label.length > 1) r * 1.0f else r * 1.18f
        }
        val fm = textPaint.fontMetrics
        val baseline = cy - (fm.ascent + fm.descent) / 2f
        canvas.drawText(label, cx, baseline, textPaint)
    }

    private fun drawCornerCheckBadge(
        canvas: Canvas,
        clearPaint: Paint,
        bgColor: Int,
        cx: Float,
        cy: Float,
        r: Float,
    ) {
        canvas.drawCircle(cx, cy, r + 5f, clearPaint)

        val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = bgColor
        }
        canvas.drawCircle(cx, cy, r, fillPaint)

        val scale = r / 24f
        val checkPath = Path().apply {
            moveTo(cx - 10f * scale, cy + 1f * scale)
            lineTo(cx - 3f * scale, cy + 8.5f * scale)
            lineTo(cx + 11f * scale, cy - 7.5f * scale)
        }
        val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            color = 0xFFFFFFFF.toInt()
            strokeWidth = 5.2f * scale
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
        val drawable = ContextCompat.getDrawable(context, R.drawable.ic_vibex_notification)?.mutate()
        if (drawable != null) {
            val pad = 26
            val haloColor = if (isDark) FALLBACK_HALO_DARK else FALLBACK_HALO_LIGHT
            drawable.colorFilter = PorterDuffColorFilter(haloColor, PorterDuff.Mode.SRC_IN)
            val haloRadius = 4f
            for (i in 0 until 8) {
                val angle = (2.0 * Math.PI * i) / 8.0
                val dx = (cos(angle) * haloRadius).toInt()
                val dy = (sin(angle) * haloRadius).toInt()
                drawable.setBounds(
                    pad + dx,
                    pad + dy,
                    LARGE_ICON_PX - pad + dx,
                    LARGE_ICON_PX - pad + dy,
                )
                drawable.draw(canvas)
            }
            val ink = if (isDark) FALLBACK_INK_DARK else FALLBACK_INK_LIGHT
            drawable.colorFilter = PorterDuffColorFilter(ink, PorterDuff.Mode.SRC_IN)
            drawable.setBounds(pad, pad, LARGE_ICON_PX - pad, LARGE_ICON_PX - pad)
            drawable.draw(canvas)
        }
        drawCornerOverlay(canvas, phase, badgeCount)
        return out
    }

    // -------------------------------------------------------------------------
    // JNI raster decoding, transparent-margin trimming & bounded caches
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
            val alphaThreshold = if (monoWhite) TRIM_ALPHA_MONO else TRIM_ALPHA_COLOR
            val trimmed = trimTransparentPadding(decoded, alphaThreshold)
            putBounded(glyphCache, key, trimmed)
            return trimmed
        }
        if (!participant.isBot) {
            glyphMissCache[key] = true
        }
        return null
    }

    /**
     * Crops excess transparent margins from a rasterized glyph while preserving
     * a 2px transparent border for clean bilinear filtering. Keeps visual size
     * consistent across Agent SVGs and 3D Bot avatars.
     */
    private fun trimTransparentPadding(source: Bitmap, alphaThreshold: Int): Bitmap {
        val w = source.width
        val h = source.height
        if (w <= 4 || h <= 4) return source

        val pixels = IntArray(w * h)
        source.getPixels(pixels, 0, w, 0, 0, w, h)

        var minX = w
        var minY = h
        var maxX = -1
        var maxY = -1
        for (y in 0 until h) {
            val rowOffset = y * w
            for (x in 0 until w) {
                val alpha = (pixels[rowOffset + x] ushr 24) and 0xFF
                if (alpha >= alphaThreshold) {
                    if (x < minX) minX = x
                    if (x > maxX) maxX = x
                    if (y < minY) minY = y
                    if (y > maxY) maxY = y
                }
            }
        }
        if (maxX < minX || maxY < minY) return source

        val cropW = maxX - minX + 1
        val cropH = maxY - minY + 1
        // Skip copying when the glyph already fills virtually the whole bitmap.
        if (cropW >= w - TRIM_PADDING_PX * 2 && cropH >= h - TRIM_PADDING_PX * 2) {
            return source
        }

        val outW = cropW + TRIM_PADDING_PX * 2
        val outH = cropH + TRIM_PADDING_PX * 2
        val trimmed = Bitmap.createBitmap(outW, outH, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(trimmed)
        canvas.drawBitmap(
            source,
            Rect(minX, minY, maxX + 1, maxY + 1),
            Rect(TRIM_PADDING_PX, TRIM_PADDING_PX, TRIM_PADDING_PX + cropW, TRIM_PADDING_PX + cropH),
            null,
        )
        return trimmed
    }

    private fun fittedRect(bitmap: Bitmap, cx: Float, cy: Float, boxPx: Float): RectF {
        val scale = minOf(
            boxPx / bitmap.width.coerceAtLeast(1),
            boxPx / bitmap.height.coerceAtLeast(1),
        )
        val drawW = bitmap.width * scale
        val drawH = bitmap.height * scale
        return RectF(
            cx - drawW / 2f,
            cy - drawH / 2f,
            cx + drawW / 2f,
            cy + drawH / 2f,
        )
    }

    private fun drawSilhouetteKnockout(
        canvas: Canvas,
        bitmap: Bitmap,
        cx: Float,
        cy: Float,
        boxPx: Float,
        knockoutPx: Float,
    ) {
        if (knockoutPx <= 0f) return
        val dst = fittedRect(bitmap, cx, cy, boxPx)
        val clearPaint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG).apply {
            xfermode = PorterDuffXfermode(PorterDuff.Mode.DST_OUT)
        }
        val shifted = RectF()
        val rings = if (knockoutPx >= 4.5f) {
            arrayOf(knockoutPx * 0.5f to 8, knockoutPx to 12)
        } else {
            arrayOf(knockoutPx to 8)
        }
        for ((radius, steps) in rings) {
            for (i in 0 until steps) {
                val angle = (2.0 * Math.PI * i) / steps
                val dx = (cos(angle) * radius).toFloat()
                val dy = (sin(angle) * radius).toFloat()
                shifted.set(dst)
                shifted.offset(dx, dy)
                canvas.drawBitmap(bitmap, null, shifted, clearPaint)
            }
        }
        canvas.drawBitmap(bitmap, null, dst, clearPaint)
    }

    private fun drawFittedBitmap(
        canvas: Canvas,
        bitmap: Bitmap,
        cx: Float,
        cy: Float,
        boxPx: Float,
    ) {
        val dst = fittedRect(bitmap, cx, cy, boxPx)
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
