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
            hostName = "公司",
            leadKey = "running:s1",
            leadSessionId = "s1",
            leadTitle = "排查移动端构建问题",
            leadAgentId = "antigravity",
            leadAgentName = "antigravity",
            leadProjectName = "vibex",
            runningCount = 1,
            totalActiveCount = 1,
            startedAtMs = 1_000_000L,
        )

        val content = LiveActivityPresentation.buildRenderedContent(state)
        assertEquals("排查移动端构建问题", content.title)
        assertEquals("处理中…", content.body)
        assertEquals("Antigravity · vibex", content.subText)
        assertNull(content.chipText)
        assertTrue(LiveActivityPresentation.showsLiveClock(state))
        val participants = LiveActivityPresentation.resolveParticipants(state)
        assertEquals(1, participants.size)
        assertEquals("agent", participants[0].kind)
        assertEquals("Antigravity", participants[0].name)
        assertNull(LiveActivityPresentation.resolveProgressBarSpec(state))
        assertEquals(LiveActionsSpec.None, LiveActivityPresentation.resolveActions(state))
    }

    @Test
    fun multiSessionSameAgentDisablesLiveClockSoColorOsShowsSessionTitles() {
        val state = LiveActivityState(
            phase = LiveActivityPhase.RUNNING,
            enabled = true,
            locale = "zh-CN",
            hostName = "公司",
            leadKey = "running:s1",
            leadSessionId = "s1",
            leadTitle = "移动端通知优化",
            leadAgentId = "antigravity",
            leadAgentName = "antigravity",
            runningCount = 3,
            totalActiveCount = 3,
            elapsedMinutes = 4,
            activeItems = listOf(
                LiveActiveItem("s1", "移动端通知优化", "antigravity", "Antigravity", isWaiting = false, startedAtMs = 1L),
                LiveActiveItem("s2", "重构路由", "antigravity", "Antigravity", isWaiting = false, startedAtMs = 2L),
                LiveActiveItem("s3", "修复构建", "antigravity", "Antigravity", isWaiting = false, startedAtMs = 3L),
            ),
        )

        val content = LiveActivityPresentation.buildRenderedContent(state)
        assertEquals("3 个会话运行中", content.title)
        assertEquals("3 运行", content.chipText)
        assertEquals("移动端通知优化 · 重构路由 +1", content.body)
        assertEquals("公司 · 4 分钟", content.subText)
        assertFalse(LiveActivityPresentation.showsLiveClock(state))
        assertEquals(1, LiveActivityPresentation.resolveParticipants(state).size)
    }

    @Test
    fun multiSessionLongLeadTitleStaysSingleCleanLineWithoutDoubleEllipsis() {
        val state = LiveActivityState(
            phase = LiveActivityPhase.RUNNING,
            enabled = true,
            locale = "zh-CN",
            hostName = "公司",
            leadKey = "running:s1",
            leadSessionId = "s1",
            leadTitle = "Kettu vs Vibex 产品与 UI/UX 对比分析",
            leadAgentId = "antigravity",
            leadAgentName = "antigravity",
            isHeterogeneous = true,
            runningCount = 2,
            totalActiveCount = 2,
            elapsedMinutes = 2,
            activeItems = listOf(
                LiveActiveItem("s1", "Kettu vs Vibex 产品与 UI/UX 对比分析", "antigravity", "antigravity", isWaiting = false, startedAtMs = 1L),
                LiveActiveItem("s2", "修复后台同步", "deepseek-harness", "deepseek-harness", isWaiting = false, startedAtMs = 2L),
            ),
        )

        val participants = LiveActivityPresentation.resolveParticipants(state)
        assertEquals(listOf("Antigravity", "DeepSeek"), participants.map { it.name })

        val content = LiveActivityPresentation.buildRenderedContent(state)
        assertEquals("2 个会话运行中", content.title)
        assertFalse(content.body.startsWith("•"))
        assertFalse(content.body.contains("运行中"))
        assertFalse(content.body.contains("……"))
        assertTrue(LiveActivityPresentation.visualWidth(content.body) <= 28)
        // Mixed-agent multi-session keeps line 3 to concise host + elapsed (icons already show agents).
        assertEquals("公司 · 2 分钟", content.subText)
    }

    @Test
    fun singleRunningSessionWithMultiStepPlanShowsStepChipAndDisablesLiveClock() {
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
            leadAgentId = "claude-code",
            leadAgentName = "claude-code",
            leadProjectName = "vibex",
            runningCount = 1,
            totalActiveCount = 1,
            startedAtMs = 500_000L,
            elapsedMinutes = 3,
            plan = plan,
        )

        val content = LiveActivityPresentation.buildRenderedContent(state)
        assertEquals("3/4", content.chipText)
        assertEquals("Step 3/4 · Run verification suite", content.body)
        assertEquals("Claude Code · vibex", content.subText)
        assertFalse(LiveActivityPresentation.showsLiveClock(state))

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
    fun waitingApprovalProducesActionsDisablesLiveClockAndSuppressesProgressBar() {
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
            leadProjectName = "vibex",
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
        assertEquals("待审批", content.chipText)
        assertEquals("需你批准 · 修复构建脚本", content.title)
        assertEquals("执行终端命令 · cargo test -p vibex-mobile", content.body)
        assertEquals("Codex · vibex", content.subText)
        assertFalse(LiveActivityPresentation.showsLiveClock(state))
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
        assertEquals("查看", approval.openLabel)
        assertEquals("待处理", content.redactedChipText)
    }

    @Test
    fun heterogeneousMultiSessionCapsParticipantsAtThreeInsteadOfVibexFallback() {
        val state = LiveActivityState(
            phase = LiveActivityPhase.WAITING,
            enabled = true,
            locale = "zh-CN",
            hostName = "studio",
            leadKey = "waiting:s1",
            leadSessionId = "s1",
            leadTitle = "Session A",
            leadAgentId = "claude",
            leadAgentName = "Claude Code",
            isHeterogeneous = true,
            waitingCount = 1,
            runningCount = 3,
            totalActiveCount = 4,
            activeItems = listOf(
                LiveActiveItem("s1", "Session A", "claude", "Claude Code", isWaiting = true, startedAtMs = 1L),
                LiveActiveItem("s2", "Session B", "codex", "Codex", isWaiting = false, startedAtMs = 2L),
                LiveActiveItem("s3", "Session C", "gemini", "Gemini", isWaiting = false, startedAtMs = 3L),
                LiveActiveItem("s4", "Session D", "opencode", "OpenCode", isWaiting = false, startedAtMs = 4L),
            ),
        )

        val participants = LiveActivityPresentation.resolveParticipants(state)
        assertEquals(3, participants.size)
        assertEquals(listOf("Claude Code", "Codex", "Gemini"), participants.map { it.name })

        val content = LiveActivityPresentation.buildRenderedContent(state)
        assertEquals("1 项待审批 · 3 个运行中", content.title)
        assertEquals("studio", content.subText)
        assertTrue(content.body.contains("Session A"))
        assertTrue(content.body.contains("+2"))
        assertTrue(content.expandedBody.contains("Session A · 待审批"))
        assertFalse(content.expandedBody.contains("运行中"))
        assertTrue(content.expandedBody.contains("+1 个会话"))
    }

    @Test
    fun botSessionUsesStateDriven3DExpressionsAndCleanSubText() {
        val state = LiveActivityState(
            phase = LiveActivityPhase.RUNNING,
            enabled = true,
            locale = "zh-CN",
            hostName = "公司",
            leadKey = "running:s_bot",
            leadSessionId = "s_bot",
            leadTitle = "Nova",
            leadAgentId = "claude",
            leadAgentName = "Nova",
            leadIsBot = true,
            leadBotId = "bot_nova",
            leadBotExpression = "working",
            leadBotAvatarRevision = 3L,
            runningCount = 1,
            totalActiveCount = 1,
            startedAtMs = 100_000L,
        )

        val participants = LiveActivityPresentation.resolveParticipants(state)
        assertEquals(1, participants.size)
        assertTrue(participants[0].isBot)
        assertEquals("bot_nova", participants[0].id)
        assertEquals("working", participants[0].expression)

        val content = LiveActivityPresentation.buildRenderedContent(state)
        assertEquals("Nova", content.title)
        assertEquals("Bot · 公司", content.subText)

        val waitingState = state.copy(
            phase = LiveActivityPhase.WAITING,
            leadBotExpression = null,
            waitingCount = 1,
            runningCount = 0,
        )
        assertEquals(
            "needs_you",
            LiveActivityPresentation.resolveParticipants(waitingState).first().expression,
        )

        val completedState = state.copy(
            phase = LiveActivityPhase.COMPLETED,
            leadBotExpression = null,
            runningCount = 0,
            totalActiveCount = 0,
        )
        assertEquals(
            "celebration",
            LiveActivityPresentation.resolveParticipants(completedState).first().expression,
        )
    }

    @Test
    fun botHomePlaceholderTitlesCollapseToBotNameInSingleAndMultiSessionCards() {
        val singleHome = LiveActivityState(
            phase = LiveActivityPhase.RUNNING,
            enabled = true,
            locale = "zh-CN",
            hostName = "公司",
            leadKey = "running:s_cat",
            leadSessionId = "s_cat",
            leadTitle = "小猫 Home",
            leadAgentId = "claude",
            leadAgentName = "小猫",
            leadIsBot = true,
            leadBotId = "bot_cat",
            leadBotExpression = "working",
            runningCount = 1,
            totalActiveCount = 1,
            startedAtMs = 100_000L,
        )
        val singleContent = LiveActivityPresentation.buildRenderedContent(singleHome)
        assertEquals("小猫", singleContent.title)
        assertEquals("Bot · 公司", singleContent.subText)

        val multiMixed = singleHome.copy(
            isHeterogeneous = true,
            runningCount = 2,
            totalActiveCount = 2,
            activeItems = listOf(
                LiveActiveItem(
                    sessionId = "s_cat",
                    title = "小猫 Home",
                    agentId = "claude",
                    agentName = "小猫",
                    isBot = true,
                    botId = "bot_cat",
                    botExpression = "working",
                    isWaiting = false,
                    startedAtMs = 100_000L,
                ),
                LiveActiveItem(
                    sessionId = "s_agent",
                    title = "修复构建",
                    agentId = "antigravity",
                    agentName = "Antigravity",
                    isBot = false,
                    isWaiting = false,
                    startedAtMs = 101_000L,
                ),
            ),
        )
        val multiContent = LiveActivityPresentation.buildRenderedContent(multiMixed)
        assertEquals("2 个会话运行中", multiContent.title)
        assertEquals("小猫 · 修复构建", multiContent.body)
        assertFalse(multiContent.body.contains("Home"))
        assertFalse(multiContent.expandedBody.contains("Home"))
        assertEquals("公司", multiContent.subText)
    }

    @Test
    fun completedAndFailedStatesProvideOpenAndDismissActionsWithDuration() {
        val completed = LiveActivityState(
            phase = LiveActivityPhase.COMPLETED,
            enabled = true,
            locale = "en",
            hostName = "dev",
            leadKey = "completed:s1:200",
            leadSessionId = "s1",
            leadTitle = "Release notes",
            leadAgentId = "claude",
            leadAgentName = "Claude Code",
            leadProjectName = "vibex",
            startedAtMs = 100_000L,
            endedAtMs = 371_000L,
            expiresAtMs = 491_000L,
            plan = LivePlanState(done = 3, total = 3, currentIndex = 2, currentText = null, steps = emptyList()),
        )

        val content = LiveActivityPresentation.buildRenderedContent(completed)
        assertEquals("Done", content.chipText)
        assertEquals("Completed · Release notes", content.title)
        assertEquals("Completed 3/3 steps · 4m 31s", content.body)
        assertEquals("Claude Code · vibex", content.subText)
        assertFalse(LiveActivityPresentation.showsLiveClock(completed))
        assertEquals(LiveProgressBarSpec.FullSuccess, LiveActivityPresentation.resolveProgressBarSpec(completed))
        assertEquals(120_000L, LiveActivityPresentation.resolveTimeoutMs(completed, nowMs = 371_000L))

        val actions = LiveActivityPresentation.resolveActions(completed)
        assertTrue(actions is LiveActionsSpec.Terminal)
        val terminal = actions as LiveActionsSpec.Terminal
        assertEquals("Open", terminal.openLabel)
        assertEquals("Got it", terminal.dismissLabel)
        assertNotNull(terminal)
    }

    @Test
    fun resolvesRichAgentAndBotNotificationVisualMetadata() {
        val botNotif = AgentNotificationState(
            notificationId = "turn-completed.s_bot.1",
            sessionId = "s_bot",
            kind = "completed",
            locale = "zh-CN",
            lockScreenDetails = true,
            title = "已完成 · 发布周报",
            body = "修改 3 个文件 · 已生成本周变更摘要",
            expandedBody = "修改 3 个文件 · 已生成本周变更摘要",
            subText = "Nova · 公司",
            agentId = "claude",
            agentName = "Nova",
            isBot = true,
            botId = "bot_nova",
            botExpression = "celebration",
            botAvatarRevision = 5L,
            approval = null,
        )

        assertFalse(botNotif.isHighPriority)
        val botParticipant = botNotif.toParticipant()
        assertTrue(botParticipant.isBot)
        assertEquals("bot_nova", botParticipant.id)
        assertEquals("celebration", botParticipant.expression)
        assertEquals(5L, botParticipant.avatarRevision)
        assertEquals(LiveActivityPhase.COMPLETED, botNotif.toVisualPhase())

        val agentApproval = AgentNotificationState(
            notificationId = "approval.s1.req1",
            sessionId = "s1",
            kind = "approval",
            locale = "zh-CN",
            lockScreenDetails = true,
            title = "需你批准 · 修复构建脚本",
            body = "执行终端命令 · cargo test",
            expandedBody = "执行终端命令 · cargo test",
            subText = "Antigravity · vibex · 公司",
            agentId = "antigravity",
            agentName = "antigravity",
            isBot = false,
            botId = null,
            botExpression = "",
            botAvatarRevision = 0L,
            approval = null,
        )

        assertTrue(agentApproval.isHighPriority)
        val agentParticipant = agentApproval.toParticipant()
        assertFalse(agentParticipant.isBot)
        assertEquals("Antigravity", agentParticipant.name)
        assertEquals(LiveActivityPhase.WAITING, agentApproval.toVisualPhase())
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

    @Test
    fun buildsBackgroundKeepalivePlanForRestrictedAndUnrestrictedDevices() {
        val restrictedColorOs = LiveActivityPlatform.buildBackgroundKeepalivePlan(
            batteryUnrestricted = false,
            brand = OemLiveBrand.COLOR_OS,
            packageName = "ai.vibex.mobile",
        )
        assertEquals(
            android.provider.Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
            restrictedColorOs.first().action,
        )
        assertEquals("package:ai.vibex.mobile", restrictedColorOs.first().dataUri)
        assertTrue(restrictedColorOs.any { it.componentPackage == "com.oplus.battery" })
        assertTrue(restrictedColorOs.any { it.action == android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS })

        val unrestrictedColorOs = LiveActivityPlatform.buildBackgroundKeepalivePlan(
            batteryUnrestricted = true,
            brand = OemLiveBrand.COLOR_OS,
            packageName = "ai.vibex.mobile",
        )
        assertFalse(
            unrestrictedColorOs.any {
                it.action == android.provider.Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS
            },
        )
        assertEquals("com.oplus.battery", unrestrictedColorOs.first().componentPackage)

        val restrictedStandard = LiveActivityPlatform.buildBackgroundKeepalivePlan(
            batteryUnrestricted = false,
            brand = OemLiveBrand.STANDARD,
            packageName = "ai.vibex.mobile",
        )
        assertEquals(
            android.provider.Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
            restrictedStandard.first().action,
        )
        assertFalse(restrictedStandard.any { it.componentPackage == "com.oplus.battery" })
    }

    @Test
    fun decidesNotificationPermissionActionAcrossAndroidVersionsAndStates() {
        assertEquals(
            NotificationPermissionAction.ALREADY_GRANTED,
            LiveActivityPlatform.decideNotificationPermissionAction(
                sdkInt = 36,
                notificationsGranted = true,
                hasAskedBefore = false,
                shouldShowRationale = false,
            ),
        )
        assertEquals(
            NotificationPermissionAction.REQUEST_RUNTIME_DIALOG,
            LiveActivityPlatform.decideNotificationPermissionAction(
                sdkInt = 36,
                notificationsGranted = false,
                hasAskedBefore = false,
                shouldShowRationale = false,
            ),
        )
        assertEquals(
            NotificationPermissionAction.REQUEST_RUNTIME_DIALOG,
            LiveActivityPlatform.decideNotificationPermissionAction(
                sdkInt = 33,
                notificationsGranted = false,
                hasAskedBefore = true,
                shouldShowRationale = true,
            ),
        )
        assertEquals(
            NotificationPermissionAction.OPEN_SYSTEM_SETTINGS,
            LiveActivityPlatform.decideNotificationPermissionAction(
                sdkInt = 36,
                notificationsGranted = false,
                hasAskedBefore = true,
                shouldShowRationale = false,
            ),
        )
        assertEquals(
            NotificationPermissionAction.OPEN_SYSTEM_SETTINGS,
            LiveActivityPlatform.decideNotificationPermissionAction(
                sdkInt = 32,
                notificationsGranted = false,
                hasAskedBefore = false,
                shouldShowRationale = false,
            ),
        )
    }

    @Test
    fun singleRunningWithDetailOrTestPreviewAlwaysProvidesCapsuleChipAndAvoidsVibexDupSubText() {
        val testPreview = LiveActivityState(
            phase = LiveActivityPhase.RUNNING,
            enabled = true,
            locale = "zh-CN",
            hostName = "",
            leadKey = "test:live-preview",
            leadTitle = "流体云与实时状态测试",
            leadAgentId = "vibex",
            leadAgentName = "Vibex",
            leadDetail = "正在演示顶部胶囊与锁屏卡片（10 秒后自动消失）",
            runningCount = 1,
            totalActiveCount = 1,
            startedAtMs = 1_000L,
        )

        val previewContent = LiveActivityPresentation.buildRenderedContent(testPreview)
        assertFalse(LiveActivityPresentation.showsLiveClock(testPreview))
        assertEquals("运行中", previewContent.chipText)
        assertEquals("运行中", previewContent.redactedChipText)
        assertEquals("Vibex", previewContent.redactedTitle)
        assertNull(previewContent.subText)

        val singleWithLiveAction = LiveActivityState(
            phase = LiveActivityPhase.RUNNING,
            enabled = true,
            locale = "en",
            hostName = "Studio Mac",
            leadKey = "running:s_action",
            leadSessionId = "s_action",
            leadTitle = "Fix build",
            leadAgentId = "codex",
            leadAgentName = "Codex",
            leadProjectName = "vibex",
            leadDetail = "Running · cargo clippy -p vibex-mobile",
            runningCount = 1,
            totalActiveCount = 1,
            startedAtMs = 1_000L,
        )
        val actionContent = LiveActivityPresentation.buildRenderedContent(singleWithLiveAction)
        assertFalse(LiveActivityPresentation.showsLiveClock(singleWithLiveAction))
        assertEquals("Running", actionContent.chipText)
        assertEquals("Running", actionContent.redactedChipText)
        assertEquals("Vibex", actionContent.redactedTitle)
        assertTrue(LiveActivityPresentation.visualWidth(actionContent.body) <= 34)
        assertEquals("Codex · vibex", actionContent.subText)
    }

    @Test
    fun progressBarHandlesPartialCompletionFailedSegmentsAndNonContiguousRunningIndex() {
        // Active plan with a FAILED step before the RUNNING step: segment colors
        // must preserve FAILED (red) and progress head must align to RUNNING index 2.
        val activeWithFailure = LiveActivityState(
            phase = LiveActivityPhase.RUNNING,
            enabled = true,
            locale = "zh-CN",
            leadKey = "running:s_plan",
            leadSessionId = "s_plan",
            leadTitle = "发布校验",
            leadAgentId = "claude",
            leadAgentName = "Claude Code",
            runningCount = 1,
            totalActiveCount = 1,
            plan = LivePlanState(
                done = 1,
                total = 4,
                currentIndex = 2,
                currentText = "重试打包",
                steps = listOf(
                    LivePlanStep("拉取依赖", LivePlanStepStatus.COMPLETED),
                    LivePlanStep("首次构建", LivePlanStepStatus.FAILED),
                    LivePlanStep("重试打包", LivePlanStepStatus.RUNNING),
                    LivePlanStep("上传产物", LivePlanStepStatus.PENDING),
                ),
            ),
        )
        val activeSpec = LiveActivityPresentation.resolveProgressBarSpec(activeWithFailure)
        assertTrue(activeSpec is LiveProgressBarSpec.Segmented)
        val segmentedActive = activeSpec as LiveProgressBarSpec.Segmented
        assertEquals(
            listOf(
                LiveProgressSegmentKind.COMPLETED,
                LiveProgressSegmentKind.FAILED,
                LiveProgressSegmentKind.ACTIVE,
                LiveProgressSegmentKind.PENDING,
            ),
            segmentedActive.segments,
        )
        assertEquals(250, segmentedActive.progress)

        // Completed turn with only 2/4 plan steps done must render a 50% segmented bar,
        // NOT FullSuccess (100% green).
        val partialCompleted = activeWithFailure.copy(
            phase = LiveActivityPhase.COMPLETED,
            runningCount = 0,
            totalActiveCount = 0,
            plan = LivePlanState(
                done = 2,
                total = 4,
                currentIndex = 3,
                currentText = null,
                steps = emptyList(),
            ),
        )
        val partialSpec = LiveActivityPresentation.resolveProgressBarSpec(partialCompleted)
        assertTrue(partialSpec is LiveProgressBarSpec.Segmented)
        val segmentedPartial = partialSpec as LiveProgressBarSpec.Segmented
        assertEquals(
            listOf(
                LiveProgressSegmentKind.COMPLETED,
                LiveProgressSegmentKind.COMPLETED,
                LiveProgressSegmentKind.PENDING,
                LiveProgressSegmentKind.PENDING,
            ),
            segmentedPartial.segments,
        )
        assertEquals(200, segmentedPartial.progress)
    }
}
