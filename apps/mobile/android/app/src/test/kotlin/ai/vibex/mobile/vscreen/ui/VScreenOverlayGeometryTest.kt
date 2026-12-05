package ai.vibex.mobile.vscreen.ui

import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.DockSide
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.ResizeEdge
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.SavedPlacement
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.ScreenBounds
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.WindowMode
import ai.vibex.mobile.vscreen.ui.VScreenOverlayGeometry.WindowRect
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VScreenOverlayGeometryTest {

    private val tallPhone = ScreenBounds(
        width = 1264,
        height = 2780,
        density = 3.25f,
        topInset = 110,
        bottomInset = 80,
    )

    @Test
    fun computeSizeSpecProducesCompactDefaultAndOrderedBounds() {
        val spec = VScreenOverlayGeometry.computeSizeSpec(tallPhone, 720, 1584)
        assertTrue(spec.minWidth < spec.miniSnapWidth)
        assertTrue(spec.miniSnapWidth < spec.defaultNormalWidth)
        assertTrue(spec.defaultNormalWidth < spec.maxWidth)

        val defaultTotalH = spec.totalHeightFor(spec.defaultNormalWidth, WindowMode.NORMAL)
        assertTrue(
            "Default floating window should stay compact vertically (got $defaultTotalH / ${tallPhone.height})",
            defaultTotalH <= (tallPhone.height * 0.36f).toInt(),
        )
        val miniTotalH = spec.totalHeightFor(spec.minWidth, WindowMode.MINI)
        assertTrue(
            "Mini window should be shorter than normal window without top bar",
            miniTotalH < defaultTotalH,
        )
    }

    @Test
    fun hitTestResizeEdgeDistinguishesNormalAndMiniModes() {
        val spec = VScreenOverlayGeometry.computeSizeSpec(tallPhone, 720, 1584)
        val w = spec.defaultNormalWidth
        val h = spec.totalHeightFor(w, WindowMode.NORMAL)

        // Top handle bar belongs to move/menu, never resize in NORMAL mode.
        assertEquals(
            ResizeEdge.NONE,
            VScreenOverlayGeometry.hitTestResizeEdge(
                localX = 4f,
                localY = (spec.headerHeight / 2).toFloat(),
                viewWidth = w,
                viewHeight = h,
                mode = WindowMode.NORMAL,
                headerHeight = spec.headerHeight,
                density = tallPhone.density,
            ),
        )
        // Center canvas is free for touch forwarding / long-press.
        assertEquals(
            ResizeEdge.NONE,
            VScreenOverlayGeometry.hitTestResizeEdge(
                localX = w / 2f,
                localY = h / 2f,
                viewWidth = w,
                viewHeight = h,
                mode = WindowMode.NORMAL,
                headerHeight = spec.headerHeight,
                density = tallPhone.density,
            ),
        )
        assertEquals(
            ResizeEdge.LEFT,
            VScreenOverlayGeometry.hitTestResizeEdge(
                localX = 10f,
                localY = h / 2f,
                viewWidth = w,
                viewHeight = h,
                mode = WindowMode.NORMAL,
                headerHeight = spec.headerHeight,
                density = tallPhone.density,
            ),
        )
        assertEquals(
            ResizeEdge.BOTTOM_RIGHT,
            VScreenOverlayGeometry.hitTestResizeEdge(
                localX = w - 10f,
                localY = h - 10f,
                viewWidth = w,
                viewHeight = h,
                mode = WindowMode.NORMAL,
                headerHeight = spec.headerHeight,
                density = tallPhone.density,
            ),
        )

        // In MINI mode the top bar is hidden, so top corners can resize while center stays free for tap/drag.
        val mw = spec.minWidth
        val mh = spec.totalHeightFor(mw, WindowMode.MINI)
        assertEquals(
            ResizeEdge.TOP_LEFT,
            VScreenOverlayGeometry.hitTestResizeEdge(
                localX = 12f,
                localY = 12f,
                viewWidth = mw,
                viewHeight = mh,
                mode = WindowMode.MINI,
                headerHeight = spec.headerHeight,
                density = tallPhone.density,
            ),
        )
        assertEquals(
            ResizeEdge.NONE,
            VScreenOverlayGeometry.hitTestResizeEdge(
                localX = mw / 2f,
                localY = mh / 2f,
                viewWidth = mw,
                viewHeight = mh,
                mode = WindowMode.MINI,
                headerHeight = spec.headerHeight,
                density = tallPhone.density,
            ),
        )
    }

    @Test
    fun applyEdgeResizeAnchorsOppositeEdgeAndClampsBounds() {
        val spec = VScreenOverlayGeometry.computeSizeSpec(tallPhone, 720, 1584)
        val startW = spec.defaultNormalWidth
        val startH = spec.totalHeightFor(startW, WindowMode.NORMAL)
        val start = WindowRect(x = 700, y = 300, width = startW, height = startH)

        // Dragging LEFT edge left expands leftward while keeping the right edge fixed.
        val widened = VScreenOverlayGeometry.applyEdgeResize(
            edge = ResizeEdge.LEFT,
            startRect = start,
            dx = -120,
            dy = 0,
            spec = spec,
            screen = tallPhone,
            showHeader = true,
        )
        assertEquals(start.x + start.width, widened.x + widened.width)
        assertTrue(widened.width > start.width)

        // Dragging RIGHT edge far left clamps cleanly to minWidth.
        val shrunk = VScreenOverlayGeometry.applyEdgeResize(
            edge = ResizeEdge.RIGHT,
            startRect = start,
            dx = -600,
            dy = 0,
            spec = spec,
            screen = tallPhone,
            showHeader = true,
        )
        assertEquals(spec.minWidth, shrunk.width)
        assertEquals(start.x, shrunk.x)
    }

    @Test
    fun miniSnapAndExpandStayWithinScreenBoundsOnSameSide() {
        val spec = VScreenOverlayGeometry.computeSizeSpec(tallPhone, 720, 1584)
        val miniH = spec.totalHeightFor(spec.minWidth, WindowMode.MINI)

        val (snappedRight, sideRight) = VScreenOverlayGeometry.snapToNearestEdge(
            x = 850,
            y = 400,
            width = spec.minWidth,
            height = miniH,
            screen = tallPhone,
        )
        assertEquals(DockSide.RIGHT, sideRight)
        assertTrue(snappedRight.x + snappedRight.width < tallPhone.width)

        val expanded = VScreenOverlayGeometry.expandFromMini(
            miniRect = snappedRight,
            side = sideRight,
            spec = spec,
            screen = tallPhone,
        )
        assertTrue(expanded.width > spec.miniSnapWidth)
        assertTrue(expanded.x >= 0)
        assertTrue(expanded.x + expanded.width <= tallPhone.width)
        assertTrue(expanded.y >= tallPhone.topInset)
        assertTrue(expanded.y + expanded.height <= tallPhone.height - tallPhone.bottomInset)
    }

    @Test
    fun bubbleDockDetectionAndRestoreWorkOnBothEdges() {
        val spec = VScreenOverlayGeometry.computeSizeSpec(tallPhone, 720, 1584)
        val w = spec.defaultNormalWidth

        assertNull(
            VScreenOverlayGeometry.detectBubbleDockSide(
                windowX = 300,
                windowWidth = w,
                lastRawX = 480f,
                screen = tallPhone,
            ),
        )
        assertEquals(
            DockSide.LEFT,
            VScreenOverlayGeometry.detectBubbleDockSide(
                windowX = -120,
                windowWidth = w,
                lastRawX = 100f,
                screen = tallPhone,
            ),
        )
        assertEquals(
            DockSide.RIGHT,
            VScreenOverlayGeometry.detectBubbleDockSide(
                windowX = tallPhone.width - w + 120,
                windowWidth = w,
                lastRawX = tallPhone.width - 20f,
                screen = tallPhone,
            ),
        )

        val bubbleW = tallPhone.dp(30)
        val bubbleH = tallPhone.dp(54)
        val (bx, by) = VScreenOverlayGeometry.bubblePosition(
            side = DockSide.RIGHT,
            currentY = 1200,
            bubbleWidth = bubbleW,
            bubbleHeight = bubbleH,
            screen = tallPhone,
        )
        assertEquals(tallPhone.width - bubbleW, bx)

        val restored = VScreenOverlayGeometry.restoreFromBubble(
            side = DockSide.RIGHT,
            bubbleY = by,
            bubbleHeight = bubbleH,
            targetMode = WindowMode.NORMAL,
            targetWidth = w,
            spec = spec,
            screen = tallPhone,
        )
        assertEquals(w, restored.width)
        assertTrue(restored.x + restored.width <= tallPhone.width)
    }

    @Test
    fun menuPositionClampsInsideScreenEdges() {
        val menuW = tallPhone.dp(168)
        val menuH = tallPhone.dp(260)
        val (x, y) = VScreenOverlayGeometry.computeMenuPosition(
            windowX = tallPhone.width - 100,
            windowY = tallPhone.height - 150,
            windowWidth = 300,
            headerHeight = tallPhone.dp(22),
            menuWidth = menuW,
            menuHeight = menuH,
            screen = tallPhone,
        )
        assertTrue(x >= 0 && x + menuW <= tallPhone.width)
        assertTrue(y >= tallPhone.topInset && y + menuH <= tallPhone.height - tallPhone.bottomInset)
    }

    @Test
    fun fullscreenCoordinatorHidesOverlayAndRestoresOnCollapseIdempotently() {
        val coordinator = FullscreenOverlayCoordinator()
        val placement = SavedPlacement(
            x = 96,
            y = 420,
            widthPx = 460,
            lastNormalWidthPx = 460,
            dockSide = DockSide.LEFT,
        )

        // Opening fullscreen from a visible floating overlay detaches it and remembers placement.
        assertTrue(
            coordinator.onFullscreenStarted(
                token = 1L,
                overlayCurrentlyShown = true,
                placement = placement,
            ),
        )
        assertTrue(coordinator.isFullscreenActive)

        // Clicking "收起浮窗" restores the floating overlay immediately and preserves placement.
        assertTrue(
            coordinator.onFullscreenStopped(
                token = 1L,
                displayActive = true,
                forceRestoreOverlay = true,
            ),
        )
        assertFalse(coordinator.isFullscreenActive)
        assertEquals(placement, coordinator.consumeSavedPlacement())
        assertNull(coordinator.consumeSavedPlacement())

        // Subsequent onPause / onStop / onDestroy callbacks for the same token are no-ops.
        assertFalse(
            coordinator.onFullscreenStopped(
                token = 1L,
                displayActive = true,
                forceRestoreOverlay = false,
            ),
        )
    }

    @Test
    fun fullscreenCoordinatorDoesNotRestoreWhenDisplayClosedOrOverlappingInstanceActive() {
        val coordinator = FullscreenOverlayCoordinator()
        val placement = SavedPlacement(80, 300, 440, 440, DockSide.RIGHT)

        // Overlapping fullscreen instances (e.g. recreation): old onStop must not restore early.
        assertTrue(coordinator.onFullscreenStarted(token = 1L, overlayCurrentlyShown = true, placement = placement))
        assertFalse(coordinator.onFullscreenStarted(token = 2L, overlayCurrentlyShown = false, placement = null))
        assertFalse(coordinator.onFullscreenStopped(token = 1L, displayActive = true, forceRestoreOverlay = false))
        assertTrue(coordinator.isFullscreenActive)
        assertTrue(coordinator.onFullscreenStopped(token = 2L, displayActive = true, forceRestoreOverlay = false))
        assertFalse(coordinator.isFullscreenActive)
        assertEquals(placement, coordinator.consumeSavedPlacement())

        // Display closing while fullscreen is active clears restore state and suppresses re-show.
        assertTrue(coordinator.onFullscreenStarted(token = 3L, overlayCurrentlyShown = true, placement = placement))
        coordinator.onOverlayHidden()
        assertFalse(coordinator.onFullscreenStopped(token = 3L, displayActive = false, forceRestoreOverlay = false))
        assertFalse(coordinator.isFullscreenActive)
        assertNull(coordinator.consumeSavedPlacement())
    }

    @Test
    fun fullscreenCoordinatorRestoresWhenForceCollapsedOrShowSuppressedDuringFullscreen() {
        val coordinator = FullscreenOverlayCoordinator()

        // Fullscreen opened directly without an overlay: explicit collapse button still opens overlay.
        assertFalse(coordinator.onFullscreenStarted(token = 10L, overlayCurrentlyShown = false))
        assertTrue(
            coordinator.onFullscreenStopped(
                token = 10L,
                displayActive = true,
                forceRestoreOverlay = true,
            ),
        )

        // If an overlay show request arrived during fullscreen (e.g. launch_app), exiting restores it.
        assertFalse(coordinator.onFullscreenStarted(token = 11L, overlayCurrentlyShown = false))
        coordinator.onOverlayShowSuppressed()
        assertTrue(
            coordinator.onFullscreenStopped(
                token = 11L,
                displayActive = true,
                forceRestoreOverlay = false,
            ),
        )
    }

    @Test
    fun resolveInitialNormalRectRestoresAndClampsSavedPlacement() {
        val spec = VScreenOverlayGeometry.computeSizeSpec(tallPhone, 720, 1584)

        val defaultRect = VScreenOverlayGeometry.resolveInitialNormalRect(null, spec, tallPhone)
        assertEquals(spec.defaultNormalWidth, defaultRect.width)
        assertTrue(defaultRect.x + defaultRect.width <= tallPhone.width)

        val saved = SavedPlacement(
            x = 120,
            y = 540,
            widthPx = spec.defaultNormalWidth + 60,
            lastNormalWidthPx = spec.defaultNormalWidth + 60,
            dockSide = DockSide.LEFT,
        )
        val restored = VScreenOverlayGeometry.resolveInitialNormalRect(saved, spec, tallPhone)
        assertEquals(120, restored.x)
        assertEquals(540, restored.y)
        assertEquals(spec.defaultNormalWidth + 60, restored.width)

        // Out-of-bounds saved placement (e.g. after orientation change) clamps cleanly.
        val offscreen = SavedPlacement(
            x = 9999,
            y = 9999,
            widthPx = 9999,
            lastNormalWidthPx = 9999,
            dockSide = DockSide.RIGHT,
        )
        val clamped = VScreenOverlayGeometry.resolveInitialNormalRect(offscreen, spec, tallPhone)
        assertEquals(spec.maxWidth, clamped.width)
        assertTrue(clamped.x >= 0 && clamped.x + clamped.width <= tallPhone.width)
        assertTrue(clamped.y >= tallPhone.topInset && clamped.y + clamped.height <= tallPhone.height - tallPhone.bottomInset)
    }
}
