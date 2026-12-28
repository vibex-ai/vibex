package ai.vibex.mobile.live

import org.json.JSONObject
import java.util.Locale

/** Lifecycle phase of the Android Live Update / lock-screen status card. */
enum class LiveActivityPhase(val wireValue: String) {
    IDLE("idle"),
    WAITING("waiting"),
    RUNNING("running"),
    COMPLETED("completed"),
    FAILED("failed");

    val isActive: Boolean
        get() = this == WAITING || this == RUNNING

    companion object {
        fun parse(raw: String?): LiveActivityPhase = when (raw?.trim()?.lowercase(Locale.ROOT)) {
            "waiting" -> WAITING
            "running" -> RUNNING
            "completed" -> COMPLETED
            "failed" -> FAILED
            else -> IDLE
        }
    }
}

enum class LivePlanStepStatus {
    PENDING,
    RUNNING,
    COMPLETED,
    FAILED;

    companion object {
        fun parse(raw: String?): LivePlanStepStatus = when (raw?.trim()?.lowercase(Locale.ROOT)) {
            "completed" -> COMPLETED
            "running" -> RUNNING
            "failed" -> FAILED
            else -> PENDING
        }
    }
}

data class LivePlanStep(
    val title: String,
    val status: LivePlanStepStatus,
)

data class LivePlanState(
    val done: Int,
    val total: Int,
    val currentIndex: Int,
    val currentText: String?,
    val steps: List<LivePlanStep>,
)

data class LiveActiveItem(
    val sessionId: String,
    val title: String,
    val agentId: String,
    val agentName: String,
    val isWaiting: Boolean,
    val startedAtMs: Long,
)

data class LiveApprovalState(
    val sessionId: String,
    val requestId: String,
    val title: String,
    val summary: String,
    val allowProviderId: String?,
    val allowLabel: String?,
    val allowOnceAvailable: Boolean,
    val denyProviderId: String?,
    val denyLabel: String?,
    val denyAvailable: Boolean,
    val isQuestion: Boolean,
)

/** Parsed live-activity payload delivered by the Rust mobile runtime. */
data class LiveActivityState(
    val phase: LiveActivityPhase = LiveActivityPhase.IDLE,
    val enabled: Boolean = false,
    val lockScreenDetails: Boolean = true,
    val locale: String = "en",
    val hostName: String = "",
    val leadKey: String = "",
    val leadSessionId: String? = null,
    val leadTitle: String = "",
    val leadAgentId: String = "",
    val leadAgentName: String = "",
    val leadDetail: String = "",
    val isHeterogeneous: Boolean = false,
    val waitingCount: Int = 0,
    val runningCount: Int = 0,
    val totalActiveCount: Int = 0,
    val startedAtMs: Long = 0L,
    val endedAtMs: Long = 0L,
    val expiresAtMs: Long = 0L,
    val plan: LivePlanState? = null,
    val approval: LiveApprovalState? = null,
    val activeItems: List<LiveActiveItem> = emptyList(),
) {
    val isActive: Boolean get() = phase.isActive
    val isMultiSession: Boolean get() = totalActiveCount >= 2

    companion object {
        fun fromJson(rawJson: String): LiveActivityState? = runCatching {
            val obj = JSONObject(rawJson)
            val planObj = obj.optJSONObject("plan")
            val plan = if (planObj != null) {
                val stepsArr = planObj.optJSONArray("steps")
                val steps = buildList {
                    if (stepsArr != null) {
                        for (i in 0 until stepsArr.length()) {
                            val s = stepsArr.optJSONObject(i) ?: continue
                            add(
                                LivePlanStep(
                                    title = s.optString("title", "").trim(),
                                    status = LivePlanStepStatus.parse(s.optString("status", "")),
                                ),
                            )
                        }
                    }
                }
                LivePlanState(
                    done = planObj.optInt("done", 0).coerceAtLeast(0),
                    total = planObj.optInt("total", steps.size).coerceAtLeast(0),
                    currentIndex = planObj.optInt("currentIndex", 0).coerceAtLeast(0),
                    currentText = planObj.optString("currentText", "").trim().takeIf { it.isNotEmpty() },
                    steps = steps,
                )
            } else {
                null
            }

            val approvalObj = obj.optJSONObject("approval")
            val approval = if (approvalObj != null) {
                LiveApprovalState(
                    sessionId = approvalObj.optString("sessionId", "").trim(),
                    requestId = approvalObj.optString("requestId", "").trim(),
                    title = approvalObj.optString("title", "").trim(),
                    summary = approvalObj.optString("summary", "").trim(),
                    allowProviderId = approvalObj.optString("allowProviderId", "").trim().takeIf { it.isNotEmpty() },
                    allowLabel = approvalObj.optString("allowLabel", "").trim().takeIf { it.isNotEmpty() },
                    allowOnceAvailable = approvalObj.optBoolean("allowOnceAvailable", false),
                    denyProviderId = approvalObj.optString("denyProviderId", "").trim().takeIf { it.isNotEmpty() },
                    denyLabel = approvalObj.optString("denyLabel", "").trim().takeIf { it.isNotEmpty() },
                    denyAvailable = approvalObj.optBoolean("denyAvailable", false),
                    isQuestion = approvalObj.optBoolean("isQuestion", false),
                )
            } else {
                null
            }

            val itemsArr = obj.optJSONArray("activeItems")
            val activeItems = buildList {
                if (itemsArr != null) {
                    for (i in 0 until itemsArr.length()) {
                        val item = itemsArr.optJSONObject(i) ?: continue
                        add(
                            LiveActiveItem(
                                sessionId = item.optString("sessionId", "").trim(),
                                title = item.optString("title", "").trim(),
                                agentId = item.optString("agentId", "").trim(),
                                agentName = item.optString("agentName", "").trim(),
                                isWaiting = item.optBoolean("isWaiting", false),
                                startedAtMs = item.optLong("startedAtMs", 0L),
                            ),
                        )
                    }
                }
            }

            LiveActivityState(
                phase = LiveActivityPhase.parse(obj.optString("phase", "idle")),
                enabled = obj.optBoolean("enabled", false),
                lockScreenDetails = obj.optBoolean("lockScreenDetails", true),
                locale = obj.optString("locale", "en").ifBlank { "en" },
                hostName = obj.optString("hostName", "").trim(),
                leadKey = obj.optString("leadKey", "").trim(),
                leadSessionId = obj.optString("leadSessionId", "").trim().takeIf { it.isNotEmpty() },
                leadTitle = obj.optString("leadTitle", "").trim(),
                leadAgentId = obj.optString("leadAgentId", "").trim(),
                leadAgentName = obj.optString("leadAgentName", "").trim(),
                leadDetail = obj.optString("leadDetail", "").trim(),
                isHeterogeneous = obj.optBoolean("isHeterogeneous", false),
                waitingCount = obj.optInt("waitingCount", 0).coerceAtLeast(0),
                runningCount = obj.optInt("runningCount", 0).coerceAtLeast(0),
                totalActiveCount = obj.optInt("totalActiveCount", 0).coerceAtLeast(0),
                startedAtMs = obj.optLong("startedAtMs", 0L),
                endedAtMs = obj.optLong("endedAtMs", 0L),
                expiresAtMs = obj.optLong("expiresAtMs", 0L),
                plan = plan,
                approval = approval,
                activeItems = activeItems,
            )
        }.getOrNull()
    }
}

/** Language bucket resolved from the app's BCP-47 locale tag. */
internal enum class LiveCopyLang {
    EN,
    ZH_CN,
    ZH_TW;

    companion object {
        fun fromLocale(tag: String): LiveCopyLang {
            val lower = tag.trim().lowercase(Locale.ROOT)
            if (!lower.startsWith("zh")) return EN
            return if (lower.contains("tw") || lower.contains("hk") || lower.contains("mo") || lower.contains("hant")) {
                ZH_TW
            } else {
                ZH_CN
            }
        }
    }
}

/** Pure text layout resolved for both normal and lock-screen redacted notification variants. */
data class LiveRenderedContent(
    val title: String,
    val body: String,
    val expandedBody: String,
    val subText: String?,
    val chipText: String?,
    val redactedTitle: String,
    val redactedBody: String,
)

/** Semantic color role for one step segment inside Android 16 `Notification.ProgressStyle`. */
enum class LiveProgressSegmentKind {
    COMPLETED,
    ACTIVE,
    PENDING,
}

sealed interface LiveProgressBarSpec {
    data class Segmented(
        val segments: List<LiveProgressSegmentKind>,
        val progress: Int,
    ) : LiveProgressBarSpec

    data class Continuous(
        val total: Int,
        val done: Int,
    ) : LiveProgressBarSpec

    data object FullSuccess : LiveProgressBarSpec
}

sealed interface LiveActionsSpec {
    data object None : LiveActionsSpec

    data class Approval(
        val sessionId: String,
        val requestId: String,
        val allowProviderId: String?,
        val allowLabel: String,
        val allowOnceEnabled: Boolean,
        val denyProviderId: String?,
        val denyLabel: String,
        val denyEnabled: Boolean,
        val openEnabled: Boolean,
    ) : LiveActionsSpec

    data class OpenSession(
        val sessionId: String?,
        val label: String,
    ) : LiveActionsSpec

    data class Dismiss(
        val leadKey: String,
        val label: String,
    ) : LiveActionsSpec
}

/** Coordinates single-card foreground service attachment with Live Updates. */
object SingleIslandAttachPolicy {
    /** Uses `STOP_FOREGROUND_DETACH` when the service was attached to a Live Update notification ID. */
    fun shouldDetachOnStop(activeForegroundId: Int?, fallbackId: Int): Boolean =
        activeForegroundId != null && activeForegroundId != fallbackId

    /** Suppresses posting the fallback keep-alive banner while attached to an active Live Update. */
    fun shouldPostFallbackBanner(activeForegroundId: Int?, fallbackId: Int, hasActiveLive: Boolean): Boolean =
        !shouldDetachOnStop(activeForegroundId, fallbackId) || !hasActiveLive
}

/** Pure JVM-testable presentation rules for Vibex Android Live Updates. */
object LiveActivityPresentation {
    const val SEGMENT_UNIT = 100
    const val MAX_PLAN_SEGMENTS = 12
    const val MAX_MILESTONE_POINTS = 8
    const val ACTIVE_LEASE_MS = 30 * 60_000L
    const val ACTIVE_RENEW_INTERVAL_MS = 15 * 60_000L
    const val MAX_MULTI_SESSION_LINES = 3

    // Accent ARGB colors aligned with Vibex semantic palette.
    private const val COLOR_WAITING = 0xFFD97706.toInt() // Warm amber
    private const val COLOR_RUNNING = 0xFF2563EB.toInt() // Brand blue
    private const val COLOR_COMPLETED = 0xFF16A34A.toInt() // Emerald
    private const val COLOR_FAILED = 0xFFDC2626.toInt() // Red
    private const val COLOR_DEFAULT = 0xFF18181B.toInt() // Ink

    fun cleanSingleLine(raw: String?, maxChars: Int): String {
        if (raw.isNullOrBlank()) return ""
        val collapsed = raw
            .replace('\r', ' ')
            .replace('\n', ' ')
            .replace(Regex("""\s+"""), " ")
            .trim()
        if (collapsed.length <= maxChars) return collapsed
        return collapsed.take((maxChars - 1).coerceAtLeast(1)).trimEnd() + "…"
    }

    fun shouldUseBrandFallbackIcon(state: LiveActivityState): Boolean =
        state.isHeterogeneous || state.leadAgentId.isBlank()

    fun showsLiveClock(state: LiveActivityState): Boolean = state.isActive

    fun accentColorArgb(phase: LiveActivityPhase): Int = when (phase) {
        LiveActivityPhase.WAITING -> COLOR_WAITING
        LiveActivityPhase.RUNNING -> COLOR_RUNNING
        LiveActivityPhase.COMPLETED -> COLOR_COMPLETED
        LiveActivityPhase.FAILED -> COLOR_FAILED
        LiveActivityPhase.IDLE -> COLOR_DEFAULT
    }

    /** Resolves `setTimeoutAfter` lease so stale cards auto-dismiss if the process is frozen. */
    fun resolveTimeoutMs(state: LiveActivityState, nowMs: Long): Long? = when {
        state.phase == LiveActivityPhase.IDLE -> null
        state.isActive -> ACTIVE_LEASE_MS
        state.expiresAtMs > 0L -> (state.expiresAtMs - nowMs).coerceAtLeast(1_000L)
        else -> 2 * 60_000L
    }

    /**
     * Resolves concise right-wing pill text (`setShortCriticalText` on API 36+).
     *
     * Returns `null` for a single running session without an active multi-step plan
     * so Android 16 / ColorOS 16 naturally shows the session title / live chronometer
     * in the status-bar capsule.
     */
    fun buildShortCriticalChip(state: LiveActivityState): String? {
        val lang = LiveCopyLang.fromLocale(state.locale)
        return when (state.phase) {
            LiveActivityPhase.WAITING -> {
                val count = state.waitingCount.coerceAtLeast(1)
                if (count > 1) {
                    when (lang) {
                        LiveCopyLang.ZH_CN -> "${count} 待确认"
                        LiveCopyLang.ZH_TW -> "${count} 待確認"
                        LiveCopyLang.EN -> "$count wait"
                    }
                } else {
                    when (lang) {
                        LiveCopyLang.ZH_CN -> "待确认"
                        LiveCopyLang.ZH_TW -> "待確認"
                        LiveCopyLang.EN -> "Needs OK"
                    }
                }
            }
            LiveActivityPhase.RUNNING -> {
                val ratio = activePlanRatio(state.plan)
                when {
                    state.totalActiveCount >= 2 -> when (lang) {
                        LiveCopyLang.ZH_CN -> "${state.totalActiveCount} 运行中"
                        LiveCopyLang.ZH_TW -> "${state.totalActiveCount} 執行中"
                        LiveCopyLang.EN -> "${state.totalActiveCount} run"
                    }
                    ratio != null -> ratio
                    else -> null
                }
            }
            LiveActivityPhase.COMPLETED -> when (lang) {
                LiveCopyLang.ZH_CN -> "已完成"
                LiveCopyLang.ZH_TW -> "已完成"
                LiveCopyLang.EN -> "Done"
            }
            LiveActivityPhase.FAILED -> when (lang) {
                LiveCopyLang.ZH_CN -> "已失败"
                LiveCopyLang.ZH_TW -> "已失敗"
                LiveCopyLang.EN -> "Failed"
            }
            LiveActivityPhase.IDLE -> null
        }
    }

    fun resolveProgressBarSpec(state: LiveActivityState): LiveProgressBarSpec? {
        if (state.phase == LiveActivityPhase.COMPLETED) {
            val plan = state.plan
            return if (plan != null && plan.total >= 2) LiveProgressBarSpec.FullSuccess else null
        }
        if (!state.isActive || state.isMultiSession) return null
        if (resolveActions(state) is LiveActionsSpec.Approval) return null

        val plan = state.plan ?: return null
        if (plan.total < 2 || plan.done >= plan.total) return null

        if (plan.steps.size in 2..MAX_PLAN_SEGMENTS) {
            var completedCount = 0
            var hasRunning = false
            val segments = plan.steps.map { step ->
                when (step.status) {
                    LivePlanStepStatus.COMPLETED -> {
                        completedCount++
                        LiveProgressSegmentKind.COMPLETED
                    }
                    LivePlanStepStatus.RUNNING -> {
                        hasRunning = true
                        LiveProgressSegmentKind.ACTIVE
                    }
                    LivePlanStepStatus.PENDING, LivePlanStepStatus.FAILED ->
                        LiveProgressSegmentKind.PENDING
                }
            }
            val totalSpan = plan.steps.size * SEGMENT_UNIT
            val progress = (completedCount * SEGMENT_UNIT + if (hasRunning) SEGMENT_UNIT / 2 else 0)
                .coerceIn(0, totalSpan)
            return LiveProgressBarSpec.Segmented(segments = segments, progress = progress)
        }

        val done = plan.done.coerceIn(0, plan.total)
        return if (plan.total <= MAX_PLAN_SEGMENTS) {
            val segments = List(plan.total) { idx ->
                when {
                    idx < done -> LiveProgressSegmentKind.COMPLETED
                    idx == done -> LiveProgressSegmentKind.ACTIVE
                    else -> LiveProgressSegmentKind.PENDING
                }
            }
            val totalSpan = plan.total * SEGMENT_UNIT
            val progress = (done * SEGMENT_UNIT + SEGMENT_UNIT / 2).coerceIn(0, totalSpan)
            LiveProgressBarSpec.Segmented(segments = segments, progress = progress)
        } else {
            LiveProgressBarSpec.Continuous(total = plan.total, done = done)
        }
    }

    fun resolveActions(state: LiveActivityState): LiveActionsSpec {
        val lang = LiveCopyLang.fromLocale(state.locale)
        return when (state.phase) {
            LiveActivityPhase.WAITING -> {
                val approval = state.approval
                if (approval != null && !approval.isQuestion && approval.requestId.isNotBlank()) {
                    LiveActionsSpec.Approval(
                        sessionId = approval.sessionId.ifBlank { state.leadSessionId.orEmpty() },
                        requestId = approval.requestId,
                        allowProviderId = approval.allowProviderId,
                        allowLabel = approval.allowLabel?.takeIf { it.isNotBlank() }
                            ?: tr(lang, "Allow once", "允许一次", "允許一次"),
                        allowOnceEnabled = approval.allowOnceAvailable,
                        denyProviderId = approval.denyProviderId,
                        denyLabel = approval.denyLabel?.takeIf { it.isNotBlank() }
                            ?: tr(lang, "Deny", "拒绝", "拒絕"),
                        denyEnabled = approval.denyAvailable,
                        openEnabled = true,
                    )
                } else {
                    LiveActionsSpec.OpenSession(
                        sessionId = state.leadSessionId,
                        label = tr(lang, "Open", "查看", "查看"),
                    )
                }
            }
            LiveActivityPhase.COMPLETED, LiveActivityPhase.FAILED -> LiveActionsSpec.Dismiss(
                leadKey = state.leadKey,
                label = tr(lang, "Got it", "知道了", "知道了"),
            )
            LiveActivityPhase.RUNNING, LiveActivityPhase.IDLE -> LiveActionsSpec.None
        }
    }

    fun buildRenderedContent(state: LiveActivityState): LiveRenderedContent {
        val lang = LiveCopyLang.fromLocale(state.locale)
        val hostName = cleanSingleLine(state.hostName, 48).ifBlank { "Vibex" }
        val agentName = cleanSingleLine(state.leadAgentName, 36).takeIf { it.isNotEmpty() }
        val sessionTitle = cleanSingleLine(state.leadTitle, 120)
            .ifBlank { tr(lang, "Untitled session", "未命名会话", "未命名工作階段") }

        val subText = listOfNotNull(
            agentName.takeIf { !state.isHeterogeneous },
            cleanSingleLine(state.hostName, 48).takeIf { it.isNotEmpty() },
        ).joinToString(" · ").ifBlank { null }

        val chipText = buildShortCriticalChip(state)
        val redactedTitle = buildRedactedTitle(state, lang, hostName)
        val redactedBody = buildRedactedBody(state, lang)

        return when (state.phase) {
            LiveActivityPhase.WAITING -> {
                val approvalTitle = cleanSingleLine(state.approval?.title, 120)
                val approvalSummary = cleanSingleLine(state.approval?.summary, 140)
                val singleDetail = when {
                    approvalTitle.isNotEmpty() && approvalSummary.isNotEmpty() -> "$approvalTitle · $approvalSummary"
                    approvalTitle.isNotEmpty() -> approvalTitle
                    approvalSummary.isNotEmpty() -> approvalSummary
                    state.leadDetail.isNotBlank() -> cleanSingleLine(state.leadDetail, 140)
                    state.approval?.isQuestion == true -> tr(lang, "Waiting for your answer", "等待你的回答", "等待你的回答")
                    else -> tr(lang, "Waiting for approval", "等待批准", "等待核准")
                }

                if (state.isMultiSession) {
                    val title = buildMultiSessionTitle(state, lang)
                    val collapsed = buildMultiSessionCollapsedBody(state, singleDetail, lang)
                    val expanded = buildMultiSessionExpandedBody(state, singleDetail, lang)
                    LiveRenderedContent(title, collapsed, expanded, subText, chipText, redactedTitle, redactedBody)
                } else {
                    LiveRenderedContent(sessionTitle, singleDetail, singleDetail, subText, chipText, redactedTitle, redactedBody)
                }
            }

            LiveActivityPhase.RUNNING -> {
                val stepBody = formatActivePlanStep(state.plan, lang)
                val singleBody = stepBody
                    ?: cleanSingleLine(state.leadDetail, 140).takeIf { it.isNotEmpty() }
                    ?: tr(lang, "Working…", "处理中…", "處理中…")

                if (state.isMultiSession) {
                    val title = buildMultiSessionTitle(state, lang)
                    val collapsed = buildMultiSessionCollapsedBody(state, singleBody, lang)
                    val expanded = buildMultiSessionExpandedBody(state, singleBody, lang)
                    LiveRenderedContent(title, collapsed, expanded, subText, chipText, redactedTitle, redactedBody)
                } else {
                    LiveRenderedContent(sessionTitle, singleBody, singleBody, subText, chipText, redactedTitle, redactedBody)
                }
            }

            LiveActivityPhase.COMPLETED -> {
                val plan = state.plan
                val body = when {
                    plan != null && plan.total >= 2 -> when (lang) {
                        LiveCopyLang.ZH_CN -> "已完成 ${plan.done.coerceIn(0, plan.total)}/${plan.total} 步"
                        LiveCopyLang.ZH_TW -> "已完成 ${plan.done.coerceIn(0, plan.total)}/${plan.total} 步"
                        LiveCopyLang.EN -> "Completed ${plan.done.coerceIn(0, plan.total)}/${plan.total} steps"
                    }
                    state.leadDetail.isNotBlank() -> cleanSingleLine(state.leadDetail, 160)
                    else -> tr(lang, "Turn finished", "回合已完成", "回合已完成")
                }
                LiveRenderedContent(sessionTitle, body, body, subText, chipText, redactedTitle, redactedBody)
            }

            LiveActivityPhase.FAILED -> {
                val body = cleanSingleLine(state.leadDetail, 160).ifBlank {
                    tr(lang, "Turn stopped with an error", "回合因错误停止", "回合因錯誤停止")
                }
                LiveRenderedContent(sessionTitle, body, body, subText, chipText, redactedTitle, redactedBody)
            }

            LiveActivityPhase.IDLE -> LiveRenderedContent(
                title = hostName,
                body = "",
                expandedBody = "",
                subText = null,
                chipText = null,
                redactedTitle = hostName,
                redactedBody = "",
            )
        }
    }

    private fun activePlanRatio(plan: LivePlanState?): String? {
        if (plan == null || plan.total < 2 || plan.done >= plan.total) return null
        val stepNumber = (plan.currentIndex + 1).coerceIn(1, plan.total)
        return "$stepNumber/${plan.total}"
    }

    private fun formatActivePlanStep(plan: LivePlanState?, lang: LiveCopyLang): String? {
        if (plan == null || plan.total < 2 || plan.done >= plan.total) return null
        val stepNumber = (plan.currentIndex + 1).coerceIn(1, plan.total)
        val stepText = cleanSingleLine(plan.currentText, 96)
        return if (stepText.isNotEmpty()) {
            when (lang) {
                LiveCopyLang.ZH_CN -> "步骤 $stepNumber/${plan.total} · $stepText"
                LiveCopyLang.ZH_TW -> "步驟 $stepNumber/${plan.total} · $stepText"
                LiveCopyLang.EN -> "Step $stepNumber/${plan.total} · $stepText"
            }
        } else {
            when (lang) {
                LiveCopyLang.ZH_CN -> "步骤 $stepNumber/${plan.total}"
                LiveCopyLang.ZH_TW -> "步驟 $stepNumber/${plan.total}"
                LiveCopyLang.EN -> "Step $stepNumber/${plan.total}"
            }
        }
    }

    private fun buildMultiSessionTitle(state: LiveActivityState, lang: LiveCopyLang): String = when (state.phase) {
        LiveActivityPhase.WAITING -> {
            val w = state.waitingCount.coerceAtLeast(1)
            val r = state.runningCount
            if (r > 0) {
                when (lang) {
                    LiveCopyLang.ZH_CN -> "$w 项待处理 · $r 个运行中"
                    LiveCopyLang.ZH_TW -> "$w 項待處理 · $r 個執行中"
                    LiveCopyLang.EN -> if (w == 1) "1 needs you · $r running" else "$w need you · $r running"
                }
            } else {
                when (lang) {
                    LiveCopyLang.ZH_CN -> "$w 项待处理"
                    LiveCopyLang.ZH_TW -> "$w 項待處理"
                    LiveCopyLang.EN -> if (w == 1) "1 needs you" else "$w need you"
                }
            }
        }
        LiveActivityPhase.RUNNING -> {
            val count = state.totalActiveCount.coerceAtLeast(2)
            when (lang) {
                LiveCopyLang.ZH_CN -> "$count 个会话运行中"
                LiveCopyLang.ZH_TW -> "$count 個工作階段執行中"
                LiveCopyLang.EN -> "$count sessions running"
            }
        }
        else -> "Vibex"
    }

    private fun buildMultiSessionCollapsedBody(
        state: LiveActivityState,
        fallback: String,
        lang: LiveCopyLang,
    ): String {
        if (state.activeItems.isEmpty()) return fallback
        val preview = state.activeItems.take(2).map { item ->
            cleanSingleLine(item.title, 32).ifBlank {
                tr(lang, "Untitled session", "未命名会话", "未命名工作階段")
            }
        }
        val overflow = (maxOf(state.totalActiveCount, state.activeItems.size) - preview.size).coerceAtLeast(0)
        val parts = buildList {
            addAll(preview)
            if (overflow > 0) {
                add(
                    when (lang) {
                        LiveCopyLang.ZH_CN -> "+$overflow 个"
                        LiveCopyLang.ZH_TW -> "+$overflow 個"
                        LiveCopyLang.EN -> "+$overflow more"
                    },
                )
            }
        }
        return cleanSingleLine(parts.joinToString(" · "), 140)
    }

    private fun buildMultiSessionExpandedBody(
        state: LiveActivityState,
        fallback: String,
        lang: LiveCopyLang,
    ): String {
        if (state.activeItems.isEmpty()) return fallback
        val visible = state.activeItems.take(MAX_MULTI_SESSION_LINES)
        val overflow = (maxOf(state.totalActiveCount, state.activeItems.size) - visible.size).coerceAtLeast(0)
        val lines = buildList {
            visible.forEach { item ->
                val title = cleanSingleLine(item.title, 56).ifBlank {
                    tr(lang, "Untitled session", "未命名会话", "未命名工作階段")
                }
                val status = if (item.isWaiting) {
                    tr(lang, "Waiting for approval", "等待确认", "等待確認")
                } else {
                    tr(lang, "Working…", "运行中…", "執行中…")
                }
                add("• $title · $status")
            }
            if (overflow > 0) {
                add(
                    when (lang) {
                        LiveCopyLang.ZH_CN -> "+$overflow 个会话"
                        LiveCopyLang.ZH_TW -> "+$overflow 個工作階段"
                        LiveCopyLang.EN -> "+$overflow more"
                    },
                )
            }
        }
        return lines.joinToString("\n")
    }

    private fun buildRedactedTitle(state: LiveActivityState, lang: LiveCopyLang, hostName: String): String =
        when (state.phase) {
            LiveActivityPhase.WAITING -> {
                val w = state.waitingCount.coerceAtLeast(1)
                when (lang) {
                    LiveCopyLang.ZH_CN -> "$w 项待处理"
                    LiveCopyLang.ZH_TW -> "$w 項待處理"
                    LiveCopyLang.EN -> if (w == 1) "1 needs you" else "$w need you"
                }
            }
            LiveActivityPhase.RUNNING -> if (state.isMultiSession) {
                buildMultiSessionTitle(state, lang)
            } else {
                hostName
            }
            LiveActivityPhase.COMPLETED, LiveActivityPhase.FAILED, LiveActivityPhase.IDLE -> hostName
        }

    private fun buildRedactedBody(state: LiveActivityState, lang: LiveCopyLang): String = when (state.phase) {
        LiveActivityPhase.WAITING -> tr(lang, "Unlock to review in Vibex", "解锁后在 Vibex 中处理", "解鎖後在 Vibex 中處理")
        LiveActivityPhase.RUNNING -> tr(lang, "Agent session running", "Agent 会话运行中", "Agent 工作階段執行中")
        LiveActivityPhase.COMPLETED -> tr(lang, "Turn finished", "回合已完成", "回合已完成")
        LiveActivityPhase.FAILED -> tr(lang, "Session needs attention", "会话需要处理", "工作階段需要處理")
        LiveActivityPhase.IDLE -> ""
    }

    private fun tr(lang: LiveCopyLang, en: String, zhCn: String, zhTw: String): String = when (lang) {
        LiveCopyLang.EN -> en
        LiveCopyLang.ZH_CN -> zhCn
        LiveCopyLang.ZH_TW -> zhTw
    }
}
