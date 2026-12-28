package ai.vibex.mobile.live

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LiveActivityTests {

    @Test
    fun detectsColorOsOxygenOsRealmeUiAndStandardAndroid16() {
        val colorOs16 = LiveActivityPlatform.detectEnvironment(
            manufacturer = "OPPO",
            brand = "OPPO",
            oplusRomProp = "V16.0.0",
            sdkInt = 36,
        )
        assertEquals(OemLiveBrand.COLOR_OS, colorOs16.brand)
        assertEquals(16, colorOs16.majorVersion)
        assertTrue(colorOs16.supportsPromotedLiveUpdates)
        assertTrue(colorOs16.supportsNativeFluidCloud)
        assertFalse(colorOs16.isLegacyOplus)
        assertEquals("ColorOS 16", colorOs16.romBadgeLabel())

        val oxygenOs16 = LiveActivityPlatform.detectEnvironment(
            manufacturer = "OnePlus",
            brand = "OnePlus",
            oxygenProp = "OxygenOS 16.0.1",
            sdkInt = 36,
        )
        assertEquals(OemLiveBrand.OXYGEN_OS, oxygenOs16.brand)
        assertEquals(16, oxygenOs16.majorVersion)
        assertEquals("OxygenOS 16", oxygenOs16.romBadgeLabel())

        val realme7 = LiveActivityPlatform.detectEnvironment(
            manufacturer = "realme",
            brand = "realme",
            realmeProp = "RMX_V7.0",
            sdkInt = 36,
        )
        assertEquals(OemLiveBrand.REALME_UI, realme7.brand)
        assertEquals(7, realme7.majorVersion)
        assertEquals("realme UI 7", realme7.romBadgeLabel())

        val legacyColorOs15 = LiveActivityPlatform.detectEnvironment(
            manufacturer = "OnePlus",
            brand = "OnePlus",
            oplusRomProp = "V15.0.0",
            sdkInt = 35,
        )
        assertEquals(OemLiveBrand.COLOR_OS, legacyColorOs15.brand)
        assertFalse(legacyColorOs15.supportsPromotedLiveUpdates)
        assertTrue(legacyColorOs15.isLegacyOplus)
        assertEquals("ColorOS 15 · Android 15", legacyColorOs15.romBadgeLabel())

        val pixel16 = LiveActivityPlatform.detectEnvironment(
            manufacturer = "Google",
            brand = "google",
            sdkInt = 36,
        )
        assertEquals(OemLiveBrand.STANDARD, pixel16.brand)
        assertTrue(pixel16.supportsPromotedLiveUpdates)
        assertFalse(pixel16.isOplusFamily)
        assertEquals("", pixel16.romBadgeLabel())
    }

    @Test
    fun singleRunningSessionWithoutPlanLeavesChipNullForNativeChronometer() {
        val state = LiveActivityState(
            phase = LiveActivityPhase.RUNNING,
            enabled = true,
            locale = "zh-CN",
            hostName = "dev",
            leadKey = "running:s1",
            leadSessionId = "s1",
            leadTitle = "排查移动端构建问题",
            leadAgentId = "antigravity",
            leadAgentName = "Antigravity",
            runningCount = 1,
            totalActiveCount = 1,
            startedAtMs = 1_000_000L,
        )

        val content = LiveActivityPresentation.buildRenderedContent(state)
        assertEquals("排查移动端构建问题", content.title)
        assertEquals("处理中…", content.body)
        assertEquals("Antigravity · dev", content.subText)
        assertNull(content.chipText)
        assertTrue(LiveActivityPresentation.showsLiveClock(state))
        assertFalse(LiveActivityPresentation.shouldUseBrandFallbackIcon(state))
        assertNull(LiveActivityPresentation.resolveProgressBarSpec(state))
        assertEquals(LiveActionsSpec.None, LiveActivityPresentation.resolveActions(state))
    }

    @Test
    fun singleRunningSessionWithMultiStepPlanShowsStepChipAndSegmentedProgress() {
        val plan = LivePlanState(
            done = 2,
            total = 4,
            currentIndex = 2,
            currentText = "Run verification suite",
            steps = listOf(
                LivePlanStep("Inspect code", LivePlanStepStatus.COMPLETED),
                LivePlanStep("Implement bridge", LivePlanStepStatus.COMPLETED),
                LivePlanStep("Run verification suite", LivePlanStepStatus.RUNNING),
                LivePlanStep("Summarize", LivePlanStepStatus.PENDING),
            ),
        )
        val state = LiveActivityState(
            phase = LiveActivityPhase.RUNNING,
            enabled = true,
            locale = "en",
            hostName = "MacBook Pro",
            leadKey = "running:s1",
            leadSessionId = "s1",
            leadTitle = "Ship live updates",
            leadAgentId = "claude",
            leadAgentName = "Claude Code",
            runningCount = 1,
            totalActiveCount = 1,
            startedAtMs = 500_000L,
            plan = plan,
        )

        val content = LiveActivityPresentation.buildRenderedContent(state)
        assertEquals("3/4", content.chipText)
        assertEquals("Step 3/4 · Run verification suite", content.body)
        assertEquals("Claude Code · MacBook Pro", content.subText)

        val spec = LiveActivityPresentation.resolveProgressBarSpec(state)
        assertTrue(spec is LiveProgressBarSpec.Segmented)
        val segmented = spec as LiveProgressBarSpec.Segmented
        assertEquals(
            listOf(
                LiveProgressSegmentKind.COMPLETED,
                LiveProgressSegmentKind.COMPLETED,
                LiveProgressSegmentKind.ACTIVE,
                LiveProgressSegmentKind.PENDING,
            ),
            segmented.segments,
        )
        assertEquals(250, segmented.progress)
    }

    @Test
    fun waitingApprovalProducesActionsAndSuppressesProgressBar() {
        val state = LiveActivityState(
            phase = LiveActivityPhase.WAITING,
            enabled = true,
            lockScreenDetails = true,
            locale = "zh-CN",
            hostName = "dev",
            leadKey = "waiting:s1",
            leadSessionId = "s1",
            leadTitle = "修复构建脚本",
            leadAgentId = "codex",
            leadAgentName = "Codex",
            waitingCount = 1,
            totalActiveCount = 1,
            startedAtMs = 900_000L,
            plan = LivePlanState(done = 1, total = 3, currentIndex = 1, currentText = "Run", steps = emptyList()),
            approval = LiveApprovalState(
                sessionId = "s1",
                requestId = "req_42",
                title = "执行终端命令",
                summary = "cargo test -p vibex-mobile",
                allowProviderId = "opt_allow",
                allowLabel = "允许一次",
                allowOnceAvailable = true,
                denyProviderId = "opt_deny",
                denyLabel = "拒绝",
                denyAvailable = true,
                isQuestion = false,
            ),
        )

        val content = LiveActivityPresentation.buildRenderedContent(state)
        assertEquals("待确认", content.chipText)
        assertEquals("修复构建脚本", content.title)
        assertEquals("执行终端命令 · cargo test -p vibex-mobile", content.body)
        // Lock-screen redacted text never leaks session title or command details.
        assertEquals("1 项待处理", content.redactedTitle)
        assertEquals("解锁后在 Vibex 中处理", content.redactedBody)

        // Approval card uses BigTextStyle rather than ProgressStyle so full command stays readable.
        assertNull(LiveActivityPresentation.resolveProgressBarSpec(state))

        val actions = LiveActivityPresentation.resolveActions(state)
        assertTrue(actions is LiveActionsSpec.Approval)
        val approval = actions as LiveActionsSpec.Approval
        assertTrue(approval.allowOnceEnabled)
        assertTrue(approval.denyEnabled)
        assertEquals("opt_allow", approval.allowProviderId)
        assertEquals("opt_deny", approval.denyProviderId)
    }

    @Test
    fun heterogeneousMultiSessionAggregatesTitlesAndUsesBrandFallback() {
        val state = LiveActivityState(
            phase = LiveActivityPhase.WAITING,
            enabled = true,
            locale = "zh-CN",
            hostName = "studio",
            leadKey = "waiting:s1",
            leadSessionId = "s1",
            leadTitle = "Session A",
            leadAgentId = "claude",
            leadAgentName = "Claude",
            isHeterogeneous = true,
            waitingCount = 1,
            runningCount = 3,
            totalActiveCount = 4,
            activeItems = listOf(
                LiveActiveItem("s1", "Session A", "claude", "Claude", isWaiting = true, startedAtMs = 1L),
                LiveActiveItem("s2", "Session B", "codex", "Codex", isWaiting = false, startedAtMs = 2L),
                LiveActiveItem("s3", "Session C", "gemini", "Gemini", isWaiting = false, startedAtMs = 3L),
                LiveActiveItem("s4", "Session D", "opencode", "OpenCode", isWaiting = false, startedAtMs = 4L),
            ),
        )

        val content = LiveActivityPresentation.buildRenderedContent(state)
        assertEquals("1 项待处理 · 3 个运行中", content.title)
        assertEquals("studio", content.subText)
        assertTrue(LiveActivityPresentation.shouldUseBrandFallbackIcon(state))
        assertTrue(content.body.contains("Session A"))
        assertTrue(content.body.contains("+2 个"))
        assertTrue(content.expandedBody.contains("• Session A · 等待确认"))
        assertTrue(content.expandedBody.contains("+1 个会话"))
    }

    @Test
    fun completedAndFailedStatesProvideDismissActionAndFullSuccessBarWhenPlanned() {
        val completed = LiveActivityState(
            phase = LiveActivityPhase.COMPLETED,
            enabled = true,
            locale = "en",
            hostName = "dev",
            leadKey = "completed:s1:200",
            leadSessionId = "s1",
            leadTitle = "Release notes",
            leadAgentId = "claude",
            leadAgentName = "Claude",
            endedAtMs = 200_000L,
            expiresAtMs = 320_000L,
            plan = LivePlanState(done = 3, total = 3, currentIndex = 2, currentText = null, steps = emptyList()),
        )

        val content = LiveActivityPresentation.buildRenderedContent(completed)
        assertEquals("Done", content.chipText)
        assertEquals("Completed 3/3 steps", content.body)
        assertFalse(LiveActivityPresentation.showsLiveClock(completed))
        assertEquals(LiveProgressBarSpec.FullSuccess, LiveActivityPresentation.resolveProgressBarSpec(completed))
        assertEquals(120_000L, LiveActivityPresentation.resolveTimeoutMs(completed, nowMs = 200_000L))
        val dismiss = LiveActivityPresentation.resolveActions(completed)
        assertTrue(dismiss is LiveActionsSpec.Dismiss)
        assertNotNull(dismiss)
    }

    @Test
    fun singleIslandAttachPolicyDetachesOnlyWhenUsingLiveId() {
        val fallbackId = 0x564258
        val liveId = LiveActivityController.LIVE_ACTIVITY_NOTIFICATION_ID

        assertFalse(SingleIslandAttachPolicy.shouldDetachOnStop(null, fallbackId))
        assertFalse(SingleIslandAttachPolicy.shouldDetachOnStop(fallbackId, fallbackId))
        assertTrue(SingleIslandAttachPolicy.shouldDetachOnStop(liveId, fallbackId))

        assertTrue(SingleIslandAttachPolicy.shouldPostFallbackBanner(fallbackId, fallbackId, hasActiveLive = true))
        assertFalse(SingleIslandAttachPolicy.shouldPostFallbackBanner(liveId, fallbackId, hasActiveLive = true))
        assertTrue(SingleIslandAttachPolicy.shouldPostFallbackBanner(liveId, fallbackId, hasActiveLive = false))
    }
}
