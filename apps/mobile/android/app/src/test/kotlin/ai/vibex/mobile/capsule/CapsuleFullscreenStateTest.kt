package ai.vibex.mobile.capsule

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CapsuleFullscreenStateTest {
    @Test
    fun exitsFullscreenImmediatelyWhenRootInsetsRecoverEvenIfMetricsStayStale() {
        val tracker = CapsuleFullscreenTracker()

        assertFalse(tracker.onSample(rootFullscreen = false, metricsFullscreen = false))
        assertFalse(tracker.isFullscreen)

        // Enter fullscreen video (both sources report fullscreen)
        assertTrue(tracker.onSample(rootFullscreen = true, metricsFullscreen = true))
        assertTrue(tracker.isFullscreen)

        // Exit fullscreen: overlay root WindowInsets updates immediately while
        // WindowMetrics stays stale at true in the background.
        assertTrue(tracker.onRootInsets(false))
        assertFalse(tracker.isFullscreen)

        // Subsequent polls with stale metrics=true must NOT hide the capsule again.
        assertFalse(tracker.onSample(rootFullscreen = false, metricsFullscreen = true))
        assertFalse(tracker.isFullscreen)

        // Entering and exiting fullscreen a second time continues to work cleanly.
        assertTrue(tracker.onRootInsets(true))
        assertTrue(tracker.isFullscreen)
        assertTrue(tracker.onRootInsets(false))
        assertFalse(tracker.isFullscreen)
    }

    @Test
    fun fallsBackToWindowMetricsWhenRootInsetsNeverChange() {
        val tracker = CapsuleFullscreenTracker()

        assertFalse(tracker.onSample(rootFullscreen = false, metricsFullscreen = false))
        assertFalse(tracker.isFullscreen)

        // Device/ROM where overlay rootWindowInsets stays false, only WindowMetrics changes.
        assertTrue(tracker.onSample(rootFullscreen = false, metricsFullscreen = true))
        assertTrue(tracker.isFullscreen)

        assertTrue(tracker.onSample(rootFullscreen = false, metricsFullscreen = false))
        assertFalse(tracker.isFullscreen)
    }

    @Test
    fun exitsFullscreenWhenMetricsRecoverEvenIfRootInsetsLag() {
        val tracker = CapsuleFullscreenTracker()

        assertTrue(tracker.onSample(rootFullscreen = true, metricsFullscreen = true))
        assertTrue(tracker.isFullscreen)

        assertTrue(tracker.onSample(rootFullscreen = true, metricsFullscreen = false))
        assertFalse(tracker.isFullscreen)

        // Repeated polls while root lags stay visible.
        assertFalse(tracker.onSample(rootFullscreen = true, metricsFullscreen = false))
        assertFalse(tracker.isFullscreen)

        // When root catches up to false, stays visible with no extra transition.
        assertFalse(tracker.onRootInsets(false))
        assertFalse(tracker.isFullscreen)
    }

    @Test
    fun rootPushBeforeFirstPollDoesNotGetOverriddenByStaleMetrics() {
        val tracker = CapsuleFullscreenTracker()

        // First signal comes from live OnApplyWindowInsetsListener on attach.
        assertFalse(tracker.onRootInsets(false))
        assertFalse(tracker.isFullscreen)

        // First poll has stale WindowMetrics=true while live root is false -> stay visible.
        assertFalse(tracker.onSample(rootFullscreen = false, metricsFullscreen = true))
        assertFalse(tracker.isFullscreen)
    }

    @Test
    fun resetClearsBaselinesAndReflectsCurrentState() {
        val tracker = CapsuleFullscreenTracker()
        assertTrue(tracker.onRootInsets(true))
        assertTrue(tracker.isFullscreen)

        tracker.reset()
        assertFalse(tracker.isFullscreen)

        assertFalse(tracker.onSample(rootFullscreen = false, metricsFullscreen = false))
        assertFalse(tracker.isFullscreen)
    }

    @Test
    fun landscapeToPortraitEdgeXStaysWithinScreenBounds() {
        // Right-docked handle in landscape (2400px wide) vs portrait (1080px wide)
        val landscapeX = computeCapsuleEdgeX(
            screenW = 2400,
            pillW = 66,
            dockedRight = true,
            dockedHalfPill = true,
            edgeMarginPx = 18,
        )
        assertEquals(2334, landscapeX)

        val portraitX = computeCapsuleEdgeX(
            screenW = 1080,
            pillW = 66,
            dockedRight = true,
            dockedHalfPill = true,
            edgeMarginPx = 18,
        )
        assertEquals(1014, portraitX)

        val expandedPortraitX = computeCapsuleEdgeX(
            screenW = 1080,
            pillW = 240,
            dockedRight = true,
            dockedHalfPill = false,
            edgeMarginPx = 18,
        )
        assertEquals(822, expandedPortraitX)

        val leftExpandedX = computeCapsuleEdgeX(
            screenW = 1080,
            pillW = 240,
            dockedRight = false,
            dockedHalfPill = false,
            edgeMarginPx = 18,
        )
        assertEquals(18, leftExpandedX)
    }

    @Test
    fun capsuleYClampsSafelyAcrossPortraitAndLandscapeHeights() {
        val portraitY = computeCapsuleY(
            screenH = 2400,
            yFraction = 0.85f,
            minTopPx = 192,
            bottomMarginPx = 288,
        )
        assertEquals(2040, portraitY)

        // Same fraction in landscape (1080px tall) clamps inside [192, 792]
        val landscapeY = computeCapsuleY(
            screenH = 1080,
            yFraction = 0.85f,
            minTopPx = 192,
            bottomMarginPx = 288,
        )
        assertEquals(792, landscapeY)
    }
}
