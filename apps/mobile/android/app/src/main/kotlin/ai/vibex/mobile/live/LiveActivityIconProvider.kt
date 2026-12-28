package ai.vibex.mobile.live

import ai.vibex.mobile.NativeHost
import ai.vibex.mobile.R
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.drawable.Icon
import androidx.core.content.ContextCompat
import java.util.concurrent.ConcurrentHashMap

/**
 * Caches monochrome status-bar icons and circular large-badge bitmaps for
 * Android Live Update cards using bundled Agent SVG marks rasterized by Rust,
 * with Vibex brand mark fallback.
 */
internal class LiveActivityIconProvider(private val context: Context) {

    private companion object {
        const val SMALL_ICON_PX = 64
        const val SMALL_GLYPH_PX = 48
        const val LARGE_ICON_PX = 128
        const val LARGE_GLYPH_PX = 76
        const val DARK_BADGE_BG = 0xFF1F232B.toInt()
        const val DARK_BADGE_RING = 0x33FFFFFF
        const val LIGHT_BADGE_BG = 0xFFF3F4F6.toInt()
        const val LIGHT_BADGE_RING = 0x1A000000
        const val BRAND_FALLBACK_BG = 0xFF14161A.toInt()
    }

    private val smallBitmapCache = ConcurrentHashMap<String, Bitmap>()
    private val smallMissCache = ConcurrentHashMap<String, Boolean>()
    private val largeBitmapCache = ConcurrentHashMap<String, Bitmap>()

    /**
     * Monochrome status-bar and capsule icon: uses the white alpha silhouette of
     * the active Agent mark when unambiguous, falling back to Vibex's vector mark.
     */
    fun smallIcon(agentId: String, agentName: String, useBrandFallback: Boolean): Icon {
        if (!useBrandFallback && (agentId.isNotBlank() || agentName.isNotBlank())) {
            val cacheKey = normalizeKey(agentId, agentName)
            val cached = smallBitmapCache[cacheKey]
            if (cached != null) {
                return Icon.createWithBitmap(cached)
            }
            if (!smallMissCache.containsKey(cacheKey)) {
                val rendered = renderSmallGlyph(agentId, agentName)
                if (rendered != null) {
                    smallBitmapCache.putIfAbsent(cacheKey, rendered)
                    return Icon.createWithBitmap(rendered)
                }
                smallMissCache[cacheKey] = true
            }
        }
        return Icon.createWithResource(context, R.drawable.ic_vibex_notification)
    }

    /**
     * Circular large icon for expanded Live Update, shade, and lock-screen cards.
     */
    fun largeIcon(
        agentId: String,
        agentName: String,
        useBrandFallback: Boolean,
        isDark: Boolean,
    ): Bitmap {
        val normKey = if (useBrandFallback || (agentId.isBlank() && agentName.isBlank())) {
            "__vibex__"
        } else {
            normalizeKey(agentId, agentName)
        }
        val cacheKey = "$normKey|$isDark"
        return largeBitmapCache.getOrPut(cacheKey) {
            if (normKey != "__vibex__") {
                val glyph = decodeAgentPng(agentId, agentName, LARGE_GLYPH_PX, monoWhite = false, isDark = isDark)
                if (glyph != null) {
                    return@getOrPut renderCircularBadge(
                        sizePx = LARGE_ICON_PX,
                        glyph = glyph,
                        glyphPx = LARGE_GLYPH_PX,
                        bgColor = if (isDark) DARK_BADGE_BG else LIGHT_BADGE_BG,
                        ringColor = if (isDark) DARK_BADGE_RING else LIGHT_BADGE_RING,
                        ringStrokePx = 2f,
                    )
                }
            }
            renderBrandCircle(LARGE_ICON_PX, isDark)
        }
    }

    private fun renderSmallGlyph(agentId: String, agentName: String): Bitmap? {
        val glyph = decodeAgentPng(agentId, agentName, SMALL_GLYPH_PX, monoWhite = true, isDark = true)
            ?: return null
        val out = Bitmap.createBitmap(SMALL_ICON_PX, SMALL_ICON_PX, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        val scale = minOf(
            SMALL_GLYPH_PX.toFloat() / glyph.width.coerceAtLeast(1),
            SMALL_GLYPH_PX.toFloat() / glyph.height.coerceAtLeast(1),
        )
        val drawW = glyph.width * scale
        val drawH = glyph.height * scale
        val left = (SMALL_ICON_PX - drawW) / 2f
        val top = (SMALL_ICON_PX - drawH) / 2f
        val dst = RectF(left, top, left + drawW, top + drawH)
        canvas.drawBitmap(glyph, null, dst, Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG))
        return out
    }

    private fun decodeAgentPng(
        agentId: String,
        agentName: String,
        sizePx: Int,
        monoWhite: Boolean,
        isDark: Boolean,
    ): Bitmap? {
        val bytes = runCatching {
            NativeHost.nativeRenderAgentIconPng(agentId, agentName, sizePx, monoWhite, isDark)
        }.getOrNull() ?: return null
        if (bytes.isEmpty()) return null
        return runCatching {
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
        }.getOrNull()
    }

    private fun renderCircularBadge(
        sizePx: Int,
        glyph: Bitmap,
        glyphPx: Int,
        bgColor: Int,
        ringColor: Int,
        ringStrokePx: Float,
    ): Bitmap {
        val out = Bitmap.createBitmap(sizePx, sizePx, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        val radius = sizePx / 2f

        val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.FILL
            color = bgColor
        }
        canvas.drawCircle(radius, radius, radius - ringStrokePx / 2f, bgPaint)

        val scale = minOf(
            glyphPx.toFloat() / glyph.width.coerceAtLeast(1),
            glyphPx.toFloat() / glyph.height.coerceAtLeast(1),
        )
        val drawW = glyph.width * scale
        val drawH = glyph.height * scale
        val left = (sizePx - drawW) / 2f
        val top = (sizePx - drawH) / 2f
        val dst = RectF(left, top, left + drawW, top + drawH)
        canvas.drawBitmap(glyph, null, dst, Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG))

        if (ringStrokePx > 0f) {
            val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                style = Paint.Style.STROKE
                strokeWidth = ringStrokePx
                color = ringColor
            }
            canvas.drawCircle(radius, radius, radius - ringStrokePx / 2f, ringPaint)
        }
        return out
    }

    private fun renderBrandCircle(sizePx: Int, isDark: Boolean): Bitmap {
        val out = Bitmap.createBitmap(sizePx, sizePx, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(out)
        val radius = sizePx / 2f
        val ringStrokePx = 2f
        val clipPath = Path().apply {
            addCircle(radius, radius, radius - ringStrokePx / 2f, Path.Direction.CW)
        }
        canvas.save()
        canvas.clipPath(clipPath)
        val drawable = ContextCompat.getDrawable(context, R.mipmap.ic_launcher)
        if (drawable != null) {
            drawable.bounds = Rect(0, 0, sizePx, sizePx)
            drawable.draw(canvas)
        } else {
            val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = BRAND_FALLBACK_BG }
            canvas.drawCircle(radius, radius, radius, fillPaint)
        }
        canvas.restore()

        val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            style = Paint.Style.STROKE
            strokeWidth = ringStrokePx
            color = if (isDark) DARK_BADGE_RING else LIGHT_BADGE_RING
        }
        canvas.drawCircle(radius, radius, radius - ringStrokePx / 2f, ringPaint)
        return out
    }

    private fun normalizeKey(agentId: String, agentName: String): String {
        val idPart = agentId.trim().substringBefore("~").lowercase()
        val namePart = agentName.trim().lowercase()
        return "$idPart|$namePart"
    }
}
