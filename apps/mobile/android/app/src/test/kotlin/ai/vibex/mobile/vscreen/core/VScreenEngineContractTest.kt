package ai.vibex.mobile.vscreen.core

import ai.vibex.mobile.vscreen.core.VScreenEngine.ControlState
import ai.vibex.mobile.vscreen.ocr.OcrTextBox
import ai.vibex.mobile.vscreen.ocr.VScreenOcr
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VScreenEngineContractTest {

    @Test
    fun normalizesBothSurfaceRotationConstantsAndDegrees() {
        assertEquals(0, VScreenEngine.normalizeRotationDegrees(0))
        assertEquals(90, VScreenEngine.normalizeRotationDegrees(1))
        assertEquals(180, VScreenEngine.normalizeRotationDegrees(2))
        assertEquals(270, VScreenEngine.normalizeRotationDegrees(3))

        assertEquals(90, VScreenEngine.normalizeRotationDegrees(90))
        assertEquals(180, VScreenEngine.normalizeRotationDegrees(180))
        assertEquals(270, VScreenEngine.normalizeRotationDegrees(270))

        // Invalid values fall back safely to portrait (0 degrees).
        assertEquals(0, VScreenEngine.normalizeRotationDegrees(-1))
        assertEquals(0, VScreenEngine.normalizeRotationDegrees(45))
    }

    @Test
    fun parsesSwipeCoordsFromCanonicalAndLegacyWireKeys() {
        val canonical = VScreenEngine.parseSwipeCoords(
            x = 120.0,
            y = 900.0,
            x1 = null,
            y1 = null,
            x2 = 120.0,
            y2 = 250.0,
        )
        assertArrayEquals(floatArrayOf(120f, 900f, 120f, 250f), canonical, 0.001f)

        val legacy = VScreenEngine.parseSwipeCoords(
            x = null,
            y = null,
            x1 = 50.0,
            y1 = 60.0,
            x2 = 300.0,
            y2 = 400.0,
        )
        assertArrayEquals(floatArrayOf(50f, 60f, 300f, 400f), legacy, 0.001f)

        assertNull(
            VScreenEngine.parseSwipeCoords(
                x = 100.0,
                y = null,
                x1 = null,
                y1 = null,
                x2 = 200.0,
                y2 = 300.0,
            ),
        )
    }

    @Test
    fun parsesLaunchErrorsFromBothPrimaryAndLegacyJsonKeys() {
        assertEquals(
            "APP_NOT_FOUND" to "Missing package",
            VScreenEngine.parseLaunchError(
                code = "APP_NOT_FOUND",
                legacyCode = "OLD_CODE",
                message = "Missing package",
                legacyMessage = "Old message",
            ),
        )
        assertEquals(
            "SELF_PACKAGE_FORBIDDEN" to "Vibex cannot launch itself",
            VScreenEngine.parseLaunchError(
                code = "",
                legacyCode = "SELF_PACKAGE_FORBIDDEN",
                message = "",
                legacyMessage = "Vibex cannot launch itself",
            ),
        )
        assertEquals(
            "LAUNCH_FAILED" to "Failed to launch app",
            VScreenEngine.parseLaunchError(null, null, null, null),
        )
    }

    @Test
    fun remoteResumeFromUserNeverOverridesManualTakeoverOrUserStop() {
        // Hard stop is never remotely resumable.
        assertFalse(
            VScreenEngine.canRemoteResumeFromUser(
                state = ControlState.USER_STOPPED,
                manualTakeoverLocked = false,
                agentRequestedHandoff = true,
            ),
        )
        // Explicit on-device manual takeover cannot be overridden remotely.
        assertFalse(
            VScreenEngine.canRemoteResumeFromUser(
                state = ControlState.USER_TAKEOVER,
                manualTakeoverLocked = true,
                agentRequestedHandoff = false,
            ),
        )
        // Defensive: even if manualTakeoverLocked wasn't set, USER_TAKEOVER without agent handoff stays locked.
        assertFalse(
            VScreenEngine.canRemoteResumeFromUser(
                state = ControlState.USER_TAKEOVER,
                manualTakeoverLocked = false,
                agentRequestedHandoff = false,
            ),
        )
        // Agent-requested to_user handoff can be resumed via remote from_user.
        assertTrue(
            VScreenEngine.canRemoteResumeFromUser(
                state = ControlState.USER_TAKEOVER,
                manualTakeoverLocked = false,
                agentRequestedHandoff = true,
            ),
        )
    }

    @Test
    fun ocrNodeIdsOffsetAfterAccessibilityNodesWithoutCollision() {
        val nextId = VScreenEngine.nextNodeIdAfter(listOf(1, 2, 3))
        assertEquals(4, nextId)
        assertEquals(1, VScreenEngine.nextNodeIdAfter(emptyList()))

        val numbered = VScreenOcr.assignNodeIds(
            boxes = listOf(
                OcrTextBox("   ", 0, 0, 100, 40),
                OcrTextBox("Tiny", 0, 0, 2, 2),
                OcrTextBox("Settings", 10, 20, 150, 70, clickable = true),
                OcrTextBox("Skip", 200, 20, 280, 70, clickable = false),
            ),
            startId = nextId,
        )
        assertEquals(2, numbered.size)
        assertEquals(4, numbered[0].id)
        assertEquals("Settings", numbered[0].text)
        assertTrue(numbered[0].clickable)
        assertEquals(5, numbered[1].id)
        assertEquals("Skip", numbered[1].text)
        assertFalse(numbered[1].clickable)
    }

    @Test
    fun classifiesDisplayLivenessAcrossActiveInactiveAndRestartedDaemon() {
        assertEquals(
            VScreenEngine.DisplayLiveness.LOCAL_INACTIVE,
            VScreenEngine.classifyDisplayLiveness(localDisplayId = -1, serviceDisplayId = -1),
        )
        assertEquals(
            VScreenEngine.DisplayLiveness.LOCAL_INACTIVE,
            VScreenEngine.classifyDisplayLiveness(localDisplayId = 0, serviceDisplayId = 27),
        )
        // Restarted privileged daemon resets its VirtualDisplay to -1 while engine still held 27.
        assertEquals(
            VScreenEngine.DisplayLiveness.PRIVILEGED_MISMATCH,
            VScreenEngine.classifyDisplayLiveness(localDisplayId = 27, serviceDisplayId = -1),
        )
        // Recreated VirtualDisplay on a different display ID also mismatches the cached local ID.
        assertEquals(
            VScreenEngine.DisplayLiveness.PRIVILEGED_MISMATCH,
            VScreenEngine.classifyDisplayLiveness(localDisplayId = 27, serviceDisplayId = 29),
        )
        assertEquals(
            VScreenEngine.DisplayLiveness.ACTIVE,
            VScreenEngine.classifyDisplayLiveness(localDisplayId = 29, serviceDisplayId = 29),
        )
    }

    @Test
    fun detectsStaleActionEpochOnlyWhenExpectedAndCurrentDiffer() {
        assertFalse(VScreenEngine.isExpectedEpochStale(expectedEpoch = 0L, currentEpoch = 2L))
        assertFalse(VScreenEngine.isExpectedEpochStale(expectedEpoch = 2L, currentEpoch = 2L))
        assertFalse(VScreenEngine.isExpectedEpochStale(expectedEpoch = 2L, currentEpoch = 0L))
        assertTrue(VScreenEngine.isExpectedEpochStale(expectedEpoch = 2L, currentEpoch = 1L))
        assertTrue(VScreenEngine.isExpectedEpochStale(expectedEpoch = 2L, currentEpoch = 3L))
    }

    @Test
    fun classifiesActionFailureIntoDisplayNotActiveStaleEpochAndControlStates() {
        val stopped = VScreenEngine.classifyActionFailure(
            action = "tap",
            controlState = ControlState.USER_STOPPED,
            localDisplayId = 29,
            serviceDisplayId = 29,
            expectedEpoch = 2L,
            currentEpoch = 2L,
        )
        assertEquals("USER_STOPPED", stopped.errorCode)
        assertFalse(stopped.retryable)
        assertFalse(stopped.displayLost)

        val takeover = VScreenEngine.classifyActionFailure(
            action = "tap",
            controlState = ControlState.USER_TAKEOVER,
            localDisplayId = 29,
            serviceDisplayId = 29,
            expectedEpoch = 2L,
            currentEpoch = 2L,
        )
        assertEquals("USER_TAKEOVER", takeover.errorCode)
        assertTrue(takeover.retryable)
        assertFalse(takeover.displayLost)

        val restartedDaemon = VScreenEngine.classifyActionFailure(
            action = "tap",
            controlState = ControlState.AI_ACTIVE,
            localDisplayId = 29,
            serviceDisplayId = -1,
            expectedEpoch = 2L,
            currentEpoch = 1L,
        )
        assertEquals("DISPLAY_NOT_ACTIVE", restartedDaemon.errorCode)
        assertFalse(restartedDaemon.retryable)
        assertTrue(restartedDaemon.displayLost)

        val deadBinder = VScreenEngine.classifyActionFailure(
            action = "swipe",
            controlState = ControlState.AI_ACTIVE,
            localDisplayId = 29,
            serviceDisplayId = null,
            expectedEpoch = 2L,
            currentEpoch = null,
        )
        assertEquals("DISPLAY_NOT_ACTIVE", deadBinder.errorCode)
        assertTrue(deadBinder.displayLost)

        val staleEpoch = VScreenEngine.classifyActionFailure(
            action = "tap",
            controlState = ControlState.AI_ACTIVE,
            localDisplayId = 29,
            serviceDisplayId = 29,
            expectedEpoch = 2L,
            currentEpoch = 3L,
        )
        assertEquals("STALE_EPOCH", staleEpoch.errorCode)
        assertTrue(staleEpoch.retryable)
        assertFalse(staleEpoch.displayLost)

        val genericFailure = VScreenEngine.classifyActionFailure(
            action = "tap",
            controlState = ControlState.AI_ACTIVE,
            localDisplayId = 29,
            serviceDisplayId = 29,
            expectedEpoch = 2L,
            currentEpoch = 2L,
        )
        assertEquals("ACTION_FAILED", genericFailure.errorCode)
        assertFalse(genericFailure.retryable)
        assertFalse(genericFailure.displayLost)
    }

    @Test
    fun suppressesTransientUnreadyEventsOnlyDuringActiveRecoveryWhenEnabled() {
        assertTrue(
            PhoneRpcDispatcher.shouldSuppressTransientUnreadyEvent(
                statusReady = false,
                enabledByUser = true,
                capabilityPreservedDuringRecovery = true,
            ),
        )
        // Never suppress when recovery is no longer active.
        assertFalse(
            PhoneRpcDispatcher.shouldSuppressTransientUnreadyEvent(
                statusReady = false,
                enabledByUser = true,
                capabilityPreservedDuringRecovery = false,
            ),
        )
        // Never suppress when user disabled phone control.
        assertFalse(
            PhoneRpcDispatcher.shouldSuppressTransientUnreadyEvent(
                statusReady = false,
                enabledByUser = false,
                capabilityPreservedDuringRecovery = true,
            ),
        )
        // Ready=true updates always emit normally.
        assertFalse(
            PhoneRpcDispatcher.shouldSuppressTransientUnreadyEvent(
                statusReady = true,
                enabledByUser = true,
                capabilityPreservedDuringRecovery = true,
            ),
        )
    }

    @Test
    fun parkedIdleVirtualDisplayReportsInactiveForUiWhileActiveControlReportsActive() {
        // No virtual display at all -> inactive even if self-test flag is set.
        assertFalse(
            VScreenEngine.isDisplayActiveForUi(
                displayId = -1,
                state = ControlState.AI_ACTIVE,
                selfTestActive = false,
            ),
        )
        assertFalse(
            VScreenEngine.isDisplayActiveForUi(
                displayId = 0,
                state = ControlState.IDLE,
                selfTestActive = true,
            ),
        )
        // Parked display (displayId > 0, IDLE, not self-test) must not keep UI banners/overlays alive.
        assertFalse(
            VScreenEngine.isDisplayActiveForUi(
                displayId = 14,
                state = ControlState.IDLE,
                selfTestActive = false,
            ),
        )
        // Active AI control, manual takeover, or local self-test keeps UI active.
        assertTrue(
            VScreenEngine.isDisplayActiveForUi(
                displayId = 14,
                state = ControlState.AI_ACTIVE,
                selfTestActive = false,
            ),
        )
        assertTrue(
            VScreenEngine.isDisplayActiveForUi(
                displayId = 14,
                state = ControlState.USER_TAKEOVER,
                selfTestActive = false,
            ),
        )
        assertTrue(
            VScreenEngine.isDisplayActiveForUi(
                displayId = 14,
                state = ControlState.IDLE,
                selfTestActive = true,
            ),
        )
    }
}
