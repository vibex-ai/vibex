package ai.vibex.mobile.vscreen.ui

import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Pure geometry and state-transition calculations for [VScreenOverlay].
 *
 * Kept free of Android framework dependencies so every layout invariant
 * (compact default proportions, edge-resize clamping, mini-mode snap,
 * tap-to-expand anchoring, and edge-bubble docking) can be verified by JVM unit tests.
 */
internal object VScreenOverlayGeometry {

    enum class WindowMode {
        NORMAL,
        MINI,
        BUBBLE,
    }

    enum class DockSide {
        LEFT,
        RIGHT,
    }

    enum class ResizeEdge {
        NONE,
        LEFT,
        RIGHT,
        BOTTOM,
        BOTTOM_LEFT,
        BOTTOM_RIGHT,
        TOP_LEFT,
        TOP_RIGHT,
    }

    data class ScreenBounds(
        val width: Int,
        val height: Int,
        val density: Float,
        val topInset: Int,
        val bottomInset: Int,
    ) {
        fun dp(value: Int): Int = (value * density).roundToInt()
    }

    data class SizeSpec(
        val minWidth: Int,
        val miniSnapWidth: Int,
        val defaultNormalWidth: Int,
        val maxWidth: Int,
        val headerHeight: Int,
        val aspect: Float,
    ) {
        fun canvasHeightFor(width: Int): Int = max(1, (width * aspect).roundToInt())

        fun totalHeightFor(width: Int, mode: WindowMode): Int =
            when (mode) {
                WindowMode.NORMAL -> headerHeight + canvasHeightFor(width)
                WindowMode.MINI -> canvasHeightFor(width)
                WindowMode.BUBBLE -> 0
            }
    }

    data class WindowRect(
        val x: Int,
        val y: Int,
        val width: Int,
        val height: Int,
    )

    data class SavedPlacement(
        val x: Int,
        val y: Int,
        val widthPx: Int,
        val lastNormalWidthPx: Int,
        val dockSide: DockSide,
    )

    /**
     * Resolves the initial [WindowMode.NORMAL] window rect when attaching the overlay,
     * restoring [saved] placement (clamped to current screen bounds) when available, or
     * falling back to the compact top-right default placement.
     */
    fun resolveInitialNormalRect(
        saved: SavedPlacement?,
        spec: SizeSpec,
        screen: ScreenBounds,
    ): WindowRect {
        if (saved == null) {
            val width = spec.defaultNormalWidth
            val height = spec.totalHeightFor(width, WindowMode.NORMAL)
            val marginX = screen.dp(12)
            val x = max(marginX, screen.width - width - marginX)
            val y = clampY(screen.topInset + screen.dp(64), height, screen)
            return WindowRect(x, y, width, height)
        }
        val minNormalWidth = min(spec.maxWidth, spec.miniSnapWidth + 1)
        val width = saved.widthPx.coerceIn(minNormalWidth, spec.maxWidth)
        val height = spec.totalHeightFor(width, WindowMode.NORMAL)
        return clampWindowPosition(
            WindowRect(saved.x, saved.y, width, height),
            screen = screen,
            marginX = screen.dp(8),
        )
    }

    /**
     * Computes compact, balanced window sizing bounds for the given physical screen
     * and virtual-display aspect ratio (`displayHeight / displayWidth`).
     */
    fun computeSizeSpec(screen: ScreenBounds, displayWidth: Int, displayHeight: Int): SizeSpec {
        val aspect = if (displayWidth > 0 && displayHeight > 0) {
            (displayHeight.toFloat() / displayWidth.toFloat()).coerceIn(1.25f, 2.35f)
        } else {
            16f / 9f
        }
        val headerHeight = screen.dp(22)

        // Compact mini size (~22% of screen width, ~20-22% of screen height).
        val minByWidth = (screen.width * 0.22f).roundToInt().coerceIn(screen.dp(78), screen.dp(94))
        val minByHeight = ((screen.height * 0.21f) / aspect).roundToInt().coerceAtLeast(screen.dp(74))
        val minWidth = min(minByWidth, max(screen.dp(76), minByHeight))
            .coerceIn(screen.dp(74), screen.dp(94))

        // Compact default normal height (~30% of screen height total, avoiding an overly tall strip).
        val targetDefaultTotalH = (screen.height * 0.30f).roundToInt()
            .coerceIn(screen.dp(224), screen.dp(276))
        val targetDefaultCanvasH = max(screen.dp(176), targetDefaultTotalH - headerHeight)
        val defaultWidthFloor = max(minWidth + screen.dp(30), screen.dp(114))
        val defaultWidthCeil = min((screen.width * 0.42f).roundToInt(), screen.dp(160))
        val defaultNormalWidth = (targetDefaultCanvasH / aspect).roundToInt()
            .coerceIn(defaultWidthFloor, max(defaultWidthFloor, defaultWidthCeil))

        // Upper resize bound respects both screen width and usable screen height.
        val maxByWidth = (screen.width * 0.78f).roundToInt()
        val usableHeight = max(screen.dp(300), screen.height - screen.topInset - screen.bottomInset)
        val maxCanvasHeight = max(screen.dp(240), (usableHeight * 0.72f).roundToInt() - headerHeight)
        val maxByHeight = (maxCanvasHeight / aspect).roundToInt()
        val maxWidth = max(defaultNormalWidth + screen.dp(36), min(maxByWidth, maxByHeight))

        val miniSnapWidth = minWidth + screen.dp(10)

        return SizeSpec(
            minWidth = minWidth,
            miniSnapWidth = miniSnapWidth,
            defaultNormalWidth = defaultNormalWidth,
            maxWidth = maxWidth,
            headerHeight = headerHeight,
            aspect = aspect,
        )
    }

    /**
     * Determines which resize edge (if any) a local touch coordinate hits.
     *
     * In [WindowMode.NORMAL], the top handle bar is reserved for moving and menu
     * access, so only the side edges, bottom edge, and bottom corners resize.
     * In [WindowMode.MINI], the top handle bar is hidden and top corners can also resize.
     */
    fun hitTestResizeEdge(
        localX: Float,
        localY: Float,
        viewWidth: Int,
        viewHeight: Int,
        mode: WindowMode,
        headerHeight: Int,
        density: Float,
    ): ResizeEdge {
        if (viewWidth <= 0 || viewHeight <= 0 || mode == WindowMode.BUBBLE) {
            return ResizeEdge.NONE
        }
        val edgeStrip = (if (mode == WindowMode.MINI) 14f else 16f) * density
        val cornerSize = (if (mode == WindowMode.MINI) 22f else 26f) * density

        if (mode == WindowMode.NORMAL && localY < headerHeight.toFloat()) {
            return ResizeEdge.NONE
        }

        val nearLeftCorner = localX <= cornerSize
        val nearRightCorner = localX >= viewWidth - cornerSize
        val nearBottomCorner = localY >= viewHeight - cornerSize
        val nearTopCorner = mode == WindowMode.MINI && localY <= cornerSize

        if (nearBottomCorner && nearLeftCorner) return ResizeEdge.BOTTOM_LEFT
        if (nearBottomCorner && nearRightCorner) return ResizeEdge.BOTTOM_RIGHT
        if (nearTopCorner && nearLeftCorner) return ResizeEdge.TOP_LEFT
        if (nearTopCorner && nearRightCorner) return ResizeEdge.TOP_RIGHT

        val onLeft = localX <= edgeStrip
        val onRight = localX >= viewWidth - edgeStrip
        val onBottom = localY >= viewHeight - edgeStrip

        return when {
            onBottom -> ResizeEdge.BOTTOM
            onLeft -> ResizeEdge.LEFT
            onRight -> ResizeEdge.RIGHT
            else -> ResizeEdge.NONE
        }
    }

    /**
     * Applies an edge-drag resize delta `(dx, dy)` while preserving aspect ratio
     * and anchoring the opposite edge cleanly.
     */
    fun applyEdgeResize(
        edge: ResizeEdge,
        startRect: WindowRect,
        dx: Int,
        dy: Int,
        spec: SizeSpec,
        screen: ScreenBounds,
        showHeader: Boolean,
    ): WindowRect {
        if (edge == ResizeEdge.NONE) return startRect

        val rawDeltaW = when (edge) {
            ResizeEdge.LEFT -> -dx.toFloat()
            ResizeEdge.RIGHT -> dx.toFloat()
            ResizeEdge.BOTTOM -> dy.toFloat() / spec.aspect
            ResizeEdge.BOTTOM_LEFT -> dominantSignedDelta(-dx.toFloat(), dy.toFloat() / spec.aspect)
            ResizeEdge.BOTTOM_RIGHT -> dominantSignedDelta(dx.toFloat(), dy.toFloat() / spec.aspect)
            ResizeEdge.TOP_LEFT -> dominantSignedDelta(-dx.toFloat(), -dy.toFloat() / spec.aspect)
            ResizeEdge.TOP_RIGHT -> dominantSignedDelta(dx.toFloat(), -dy.toFloat() / spec.aspect)
            ResizeEdge.NONE -> 0f
        }

        val nextW = (startRect.width + rawDeltaW.roundToInt()).coerceIn(spec.minWidth, spec.maxWidth)
        val header = if (showHeader) spec.headerHeight else 0
        val nextH = header + spec.canvasHeightFor(nextW)

        val rawX = when (edge) {
            ResizeEdge.LEFT, ResizeEdge.BOTTOM_LEFT, ResizeEdge.TOP_LEFT ->
                (startRect.x + startRect.width) - nextW
            ResizeEdge.RIGHT, ResizeEdge.BOTTOM_RIGHT, ResizeEdge.TOP_RIGHT ->
                startRect.x
            ResizeEdge.BOTTOM ->
                startRect.x + (startRect.width - nextW) / 2
            ResizeEdge.NONE -> startRect.x
        }
        val rawY = when (edge) {
            ResizeEdge.TOP_LEFT, ResizeEdge.TOP_RIGHT ->
                (startRect.y + startRect.height) - nextH
            else -> startRect.y
        }

        return clampWindowPosition(
            WindowRect(rawX, rawY, nextW, nextH),
            screen = screen,
            marginX = screen.dp(6),
        )
    }

    /**
     * Picks the nearest horizontal screen edge for snapping a mini window or docking a bubble.
     */
    fun nearestSide(x: Int, width: Int, screenWidth: Int): DockSide {
        val center = x + width / 2f
        return if (center < screenWidth / 2f) DockSide.LEFT else DockSide.RIGHT
    }

    /**
     * Computes the snapped `(x, y)` for a mini window resting against the nearest screen edge.
     */
    fun snapToNearestEdge(
        x: Int,
        y: Int,
        width: Int,
        height: Int,
        screen: ScreenBounds,
    ): Pair<WindowRect, DockSide> {
        val side = nearestSide(x, width, screen.width)
        val marginX = screen.dp(10)
        val snappedX = if (side == DockSide.LEFT) {
            marginX
        } else {
            max(marginX, screen.width - width - marginX)
        }
        val clampedY = clampY(y, height, screen)
        return WindowRect(snappedX, clampedY, width, height) to side
    }

    /**
     * Computes the expanded normal rect when tapping the center of a [WindowMode.MINI] window.
     *
     * Expands inward from the side the mini window was snapped to so the window
     * grows smoothly without jumping across the screen or clipping off-edge.
     */
    fun expandFromMini(
        miniRect: WindowRect,
        side: DockSide,
        spec: SizeSpec,
        screen: ScreenBounds,
    ): WindowRect {
        val nextW = max(spec.defaultNormalWidth, spec.minWidth + screen.dp(34))
            .coerceAtMost(spec.maxWidth)
        val nextH = spec.totalHeightFor(nextW, WindowMode.NORMAL)
        val marginX = screen.dp(10)
        val rawX = if (side == DockSide.LEFT) {
            marginX
        } else {
            screen.width - nextW - marginX
        }
        val rawY = miniRect.y - (nextH - miniRect.height) / 3
        return clampWindowPosition(WindowRect(rawX, rawY, nextW, nextH), screen, marginX)
    }

    /**
     * Returns the dock side if a dragged window has been pushed far enough into
     * the left or right screen edge to collapse into a floating bubble, or `null`.
     */
    fun detectBubbleDockSide(
        windowX: Int,
        windowWidth: Int,
        lastRawX: Float,
        screen: ScreenBounds,
    ): DockSide? {
        val overflowTrigger = min(screen.dp(26), max(screen.dp(16), (windowWidth * 0.24f).roundToInt()))
        val fingerEdgeTrigger = screen.dp(14).toFloat()
        return when {
            windowX <= -overflowTrigger || lastRawX <= fingerEdgeTrigger -> DockSide.LEFT
            windowX + windowWidth >= screen.width + overflowTrigger ||
                lastRawX >= screen.width - fingerEdgeTrigger -> DockSide.RIGHT
            else -> null
        }
    }

    /**
     * Computes the docked position for the edge-hugging floating bubble.
     */
    fun bubblePosition(
        side: DockSide,
        currentY: Int,
        bubbleWidth: Int,
        bubbleHeight: Int,
        screen: ScreenBounds,
    ): Pair<Int, Int> {
        val x = if (side == DockSide.LEFT) 0 else max(0, screen.width - bubbleWidth)
        val y = clampY(currentY, bubbleHeight, screen)
        return x to y
    }

    /**
     * Computes the restored window rect when tapping the edge-docked bubble.
     */
    fun restoreFromBubble(
        side: DockSide,
        bubbleY: Int,
        bubbleHeight: Int,
        targetMode: WindowMode,
        targetWidth: Int,
        spec: SizeSpec,
        screen: ScreenBounds,
    ): WindowRect {
        val mode = if (targetMode == WindowMode.BUBBLE) WindowMode.NORMAL else targetMode
        val width = if (mode == WindowMode.MINI) {
            spec.minWidth
        } else {
            targetWidth.coerceIn(spec.miniSnapWidth + screen.dp(8), spec.maxWidth)
        }
        val height = spec.totalHeightFor(width, mode)
        val marginX = screen.dp(10)
        val rawX = if (side == DockSide.LEFT) {
            marginX
        } else {
            screen.width - width - marginX
        }
        val rawY = bubbleY + bubbleHeight / 2 - height / 2
        return clampWindowPosition(WindowRect(rawX, rawY, width, height), screen, marginX)
    }

    /**
     * Computes a clamped top-left position for the action popover menu anchored
     * directly beneath the floating window's top bar.
     */
    fun computeMenuPosition(
        windowX: Int,
        windowY: Int,
        windowWidth: Int,
        headerHeight: Int,
        menuWidth: Int,
        menuHeight: Int,
        screen: ScreenBounds,
    ): Pair<Int, Int> {
        val margin = screen.dp(10)
        val centeredX = windowX + (windowWidth - menuWidth) / 2
        val x = centeredX.coerceIn(margin, max(margin, screen.width - menuWidth - margin))
        val belowHeaderY = windowY + headerHeight + screen.dp(4)
        val maxY = max(screen.topInset + margin, screen.height - screen.bottomInset - menuHeight - margin)
        val y = belowHeaderY.coerceIn(screen.topInset + margin, maxY)
        return x to y
    }

    fun clampWindowPosition(
        rect: WindowRect,
        screen: ScreenBounds,
        marginX: Int,
    ): WindowRect {
        val clampedX = rect.x.coerceIn(marginX, max(marginX, screen.width - rect.width - marginX))
        val clampedY = clampY(rect.y, rect.height, screen)
        return rect.copy(x = clampedX, y = clampedY)
    }

    fun clampY(y: Int, height: Int, screen: ScreenBounds): Int {
        val minY = screen.topInset + screen.dp(8)
        val maxY = max(minY, screen.height - screen.bottomInset - height - screen.dp(8))
        return y.coerceIn(minY, maxY)
    }

    private fun dominantSignedDelta(a: Float, b: Float): Float =
        if (abs(a) >= abs(b)) a else b
}

/**
 * Pure-Kotlin state machine coordinating floating-overlay suppression while
 * [VScreenFullscreenActivity] is visible.
 *
 * Tracks active fullscreen viewer instances by unique token so overlapping
 * Activity lifecycles (e.g. recreation) never flicker the overlay back on
 * prematurely, and repeated exit signals (collapse button + `onPause` + `onStop`)
 * are idempotent.
 */
internal class FullscreenOverlayCoordinator {
    private val activeTokens = LinkedHashSet<Long>()
    private var restoreOverlayOnExit = false
    private var savedPlacement: VScreenOverlayGeometry.SavedPlacement? = null

    val isFullscreenActive: Boolean
        get() = activeTokens.isNotEmpty()

    /**
     * Marks a fullscreen viewer instance as active.
     *
     * @return `true` if the floating overlay was visible and should now be detached.
     */
    fun onFullscreenStarted(
        token: Long,
        overlayCurrentlyShown: Boolean,
        placement: VScreenOverlayGeometry.SavedPlacement? = null,
    ): Boolean {
        activeTokens.add(token)
        if (overlayCurrentlyShown) {
            restoreOverlayOnExit = true
            if (placement != null) {
                savedPlacement = placement
            }
        }
        return overlayCurrentlyShown
    }

    /**
     * Records that a show request arrived while fullscreen was active so the
     * floating overlay appears once fullscreen closes.
     */
    fun onOverlayShowSuppressed() {
        if (isFullscreenActive) {
            restoreOverlayOnExit = true
        }
    }

    /**
     * Marks a fullscreen viewer instance as stopped/closed.
     *
     * @return `true` when the last fullscreen instance exits and the floating
     *   overlay should be restored now.
     */
    fun onFullscreenStopped(
        token: Long,
        displayActive: Boolean,
        forceRestoreOverlay: Boolean = false,
    ): Boolean {
        if (!activeTokens.remove(token)) {
            return false
        }
        if (activeTokens.isNotEmpty()) {
            if (forceRestoreOverlay) {
                restoreOverlayOnExit = true
            }
            return false
        }
        val shouldRestore = displayActive && (restoreOverlayOnExit || forceRestoreOverlay)
        restoreOverlayOnExit = false
        if (!shouldRestore) {
            savedPlacement = null
        }
        return shouldRestore
    }

    /** Consumes any saved placement captured when hiding the overlay for fullscreen. */
    fun consumeSavedPlacement(): VScreenOverlayGeometry.SavedPlacement? {
        val placement = savedPlacement
        savedPlacement = null
        return placement
    }

    /** Clears pending restore state when the overlay is explicitly hidden (e.g. session closed). */
    fun onOverlayHidden() {
        restoreOverlayOnExit = false
        savedPlacement = null
    }

    /** Full reset when [VScreenOverlay] detaches. */
    fun reset() {
        activeTokens.clear()
        restoreOverlayOnExit = false
        savedPlacement = null
    }
}
