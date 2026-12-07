package ai.vibex.mobile.capsule

/**
 * Combines live [android.view.View.OnApplyWindowInsetsListener] signals from the
 * attached overlay window with fallback [android.view.WindowManager.getCurrentWindowMetrics]
 * samples so a stale WindowMetrics cache in the background can never keep the
 * capsule stuck hidden after exiting fullscreen.
 */
internal class CapsuleFullscreenTracker {
    var isFullscreen: Boolean = false
        private set

    private var lastRoot: Boolean? = null
    private var lastMetrics: Boolean? = null

    fun reset() {
        isFullscreen = false
        lastRoot = null
        lastMetrics = null
    }

    /**
     * Push update from the overlay root view's live window insets callback.
     * Returns true when [isFullscreen] changes.
     */
    fun onRootInsets(rootFullscreen: Boolean): Boolean {
        val prev = isFullscreen
        val prevRoot = lastRoot
        lastRoot = rootFullscreen
        if (prevRoot == null || rootFullscreen != prevRoot) {
            isFullscreen = rootFullscreen
        }
        return isFullscreen != prev
    }

    /**
     * Periodic or display-change sample combining both available sources.
     * Returns true when [isFullscreen] changes.
     */
    fun onSample(rootFullscreen: Boolean?, metricsFullscreen: Boolean?): Boolean {
        val prev = isFullscreen
        val prevRoot = lastRoot
        val prevMetrics = lastMetrics
        val hadAnyBaseline = prevRoot != null || prevMetrics != null

        val rootChanged = rootFullscreen != null && prevRoot != null && rootFullscreen != prevRoot
        val metricsChanged = metricsFullscreen != null && prevMetrics != null && metricsFullscreen != prevMetrics

        if (rootFullscreen != null) lastRoot = rootFullscreen
        if (metricsFullscreen != null) lastMetrics = metricsFullscreen

        when {
            !hadAnyBaseline -> {
                isFullscreen = (rootFullscreen == true) || (metricsFullscreen == true)
            }

            rootChanged -> {
                isFullscreen = rootFullscreen!!
            }

            metricsChanged -> {
                isFullscreen = metricsFullscreen!!
            }

            isFullscreen &&
                rootFullscreen != true &&
                metricsFullscreen != true &&
                (rootFullscreen == false || metricsFullscreen == false) -> {
                isFullscreen = false
            }

            !isFullscreen && prevRoot == null && rootFullscreen == true -> {
                isFullscreen = true
            }

            !isFullscreen && prevMetrics == null && metricsFullscreen == true && rootFullscreen != false -> {
                isFullscreen = true
            }
        }
        return isFullscreen != prev
    }
}

internal fun computeCapsuleEdgeX(
    screenW: Int,
    pillW: Int,
    dockedRight: Boolean,
    dockedHalfPill: Boolean,
    edgeMarginPx: Int,
): Int {
    val maxX = (screenW - pillW).coerceAtLeast(0)
    val raw = if (dockedRight) {
        if (dockedHalfPill) screenW - pillW else screenW - pillW - edgeMarginPx
    } else {
        if (dockedHalfPill) 0 else edgeMarginPx
    }
    return raw.coerceIn(0, maxX)
}

internal fun computeCapsuleY(
    screenH: Int,
    yFraction: Float,
    minTopPx: Int,
    bottomMarginPx: Int,
): Int {
    val maxY = (screenH - bottomMarginPx).coerceAtLeast(minTopPx)
    return (screenH * yFraction).toInt().coerceIn(minTopPx, maxY)
}
