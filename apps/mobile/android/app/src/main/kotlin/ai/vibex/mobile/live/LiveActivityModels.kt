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

/** One distinct Agent or Bot visual participant shown in capsules and multi-logo clusters. */
data class LiveParticipant(
    val kind: String,
    val id: String,
    val name: String,
    val expression: String = "",
    val avatarRevision: Long = 0L,
) {
    val isBot: Boolean
        get() = kind.equals("bot", ignoreCase = true) && id.isNotBlank()
}

data class LiveActiveItem(
    val sessionId: String,
    val title: String,
    val agentId: String,
    val agentName: String,
    val projectName: String = "",
    val isBot: Boolean = false,
    val botId: String? = null,
    val botExpression: String? = null,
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
    val leadProjectName: String = "",
    val leadIsBot: Boolean = false,
    val leadBotId: String? = null,
    val leadBotExpression: String? = null,
    val leadBotAvatarRevision: Long = 0L,
    val leadDetail: String = "",
    val isHeterogeneous: Boolean = false,
    val waitingCount: Int = 0,
    val runningCount: Int = 0,
    val totalActiveCount: Int = 0,
    val startedAtMs: Long = 0L,
    val endedAtMs: Long = 0L,
    val expiresAtMs: Long = 0L,
    val elapsedMinutes: Int = 0,
    val plan: LivePlanState? = null,
    val approval: LiveApprovalState? = null,
    val participants: List<LiveParticipant> = emptyList(),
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

            val approval = parseApprovalJson(obj.optJSONObject("approval"))

            val participantsArr = obj.optJSONArray("participants")
            val participants = buildList {
                if (participantsArr != null) {
                    for (i in 0 until participantsArr.length()) {
                        val p = participantsArr.optJSONObject(i) ?: continue
                        val kind = p.optString("kind", "agent").trim().ifEmpty { "agent" }
                        val id = p.optString("id", "").trim()
                        val name = p.optString("name", "").trim()
                        if (id.isNotEmpty() || name.isNotEmpty()) {
                            add(
                                LiveParticipant(
                                    kind = kind,
                                    id = id,
                                    name = name,
                                    expression = p.optString("expression", "").trim(),
                                    avatarRevision = p.optLong("avatarRevision", 0L),
                                ),
                            )
                        }
                    }
                }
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
                                projectName = item.optString("projectName", "").trim(),
                                isBot = item.optBoolean("isBot", false),
                                botId = item.optString("botId", "").trim().takeIf { it.isNotEmpty() },
                                botExpression = item.optString("botExpression", "").trim().takeIf { it.isNotEmpty() },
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
                leadProjectName = obj.optString("leadProjectName", "").trim(),
                leadIsBot = obj.optBoolean("leadIsBot", false),
                leadBotId = obj.optString("leadBotId", "").trim().takeIf { it.isNotEmpty() },
                leadBotExpression = obj.optString("leadBotExpression", "").trim().takeIf { it.isNotEmpty() },
                leadBotAvatarRevision = obj.optLong("leadBotAvatarRevision", 0L),
                leadDetail = obj.optString("leadDetail", "").trim(),
                isHeterogeneous = obj.optBoolean("isHeterogeneous", false),
                waitingCount = obj.optInt("waitingCount", 0).coerceAtLeast(0),
                runningCount = obj.optInt("runningCount", 0).coerceAtLeast(0),
                totalActiveCount = obj.optInt("totalActiveCount", 0).coerceAtLeast(0),
                startedAtMs = obj.optLong("startedAtMs", 0L),
                endedAtMs = obj.optLong("endedAtMs", 0L),
                expiresAtMs = obj.optLong("expiresAtMs", 0L),
                elapsedMinutes = obj.optInt("elapsedMinutes", 0).coerceAtLeast(0),
                plan = plan,
                approval = approval,
                participants = participants,
                activeItems = activeItems,
            )
        }.getOrNull()
    }
}

/** Parsed rich native event notification delivered by Rust for the notification shade. */
data class AgentNotificationState(
    val notificationId: String,
    val sessionId: String,
    val kind: String,
    val locale: String,
    val lockScreenDetails: Boolean,
    val title: String,
    val body: String,
    val expandedBody: String,
    val subText: String?,
    val agentId: String,
    val agentName: String,
    val isBot: Boolean,
    val botId: String?,
    val botExpression: String,
    val botAvatarRevision: Long,
    val approval: LiveApprovalState?,
) {
    val isHighPriority: Boolean
        get() = kind == "approval" || kind == "input" || kind == "failed"

    fun toParticipant(): LiveParticipant = if (isBot && !botId.isNullOrBlank()) {
        LiveParticipant(
            kind = "bot",
            id = botId,
            name = agentName.ifBlank { "Bot" },
            expression = botExpression.ifBlank {
                when (kind) {
                    "completed" -> "celebration"
                    "approval", "input", "failed" -> "needs_you"
                    else -> "idle"
                }
            },
            avatarRevision = botAvatarRevision,
        )
    } else {
        LiveParticipant(
            kind = "agent",
            id = agentId,
            name = LiveActivityPresentation.formatAgentDisplayName(agentId, agentName),
        )
    }

    fun toVisualPhase(): LiveActivityPhase = when (kind) {
        "approval", "input" -> LiveActivityPhase.WAITING
        "failed" -> LiveActivityPhase.FAILED
        "completed" -> LiveActivityPhase.COMPLETED
        else -> LiveActivityPhase.RUNNING
    }

    companion object {
        fun fromJson(rawJson: String): AgentNotificationState? = runCatching {
            val obj = JSONObject(rawJson)
            AgentNotificationState(
                notificationId = obj.optString("notificationId", "").trim(),
                sessionId = obj.optString("sessionId", "").trim(),
                kind = obj.optString("kind", "completed").trim().lowercase(Locale.ROOT),
                locale = obj.optString("locale", "en").ifBlank { "en" },
                lockScreenDetails = obj.optBoolean("lockScreenDetails", true),
                title = obj.optString("title", "").trim(),
                body = obj.optString("body", "").trim(),
                expandedBody = obj.optString("expandedBody", "").trim(),
                subText = obj.optString("subText", "").trim().takeIf { it.isNotEmpty() },
                agentId = obj.optString("agentId", "").trim(),
                agentName = obj.optString("agentName", "").trim(),
                isBot = obj.optBoolean("isBot", false),
                botId = obj.optString("botId", "").trim().takeIf { it.isNotEmpty() },
                botExpression = obj.optString("botExpression", "").trim(),
                botAvatarRevision = obj.optLong("botAvatarRevision", 0L),
                approval = parseApprovalJson(obj.optJSONObject("approval")),
            )
        }.getOrNull()
    }
}

private fun parseApprovalJson(approvalObj: JSONObject?): LiveApprovalState? {
    if (approvalObj == null) return null
    return LiveApprovalState(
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
    val redactedChipText: String? = null,
)

/** Semantic color role for one step segment inside Android 16 `Notification.ProgressStyle`. */
enum class LiveProgressSegmentKind {
    COMPLETED,
    ACTIVE,
    FAILED,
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
        val openLabel: String,
    ) : LiveActionsSpec

    data class OpenSession(
        val sessionId: String?,
        val label: String,
    ) : LiveActionsSpec

    data class Terminal(
        val sessionId: String?,
        val openLabel: String,
        val leadKey: String,
        val dismissLabel: String,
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

/** Pure JVM-testable presentation rules for Vibex Android Live Updates and native notifications. */
object LiveActivityPresentation {
    const val SEGMENT_UNIT = 100
    const val MAX_PLAN_SEGMENTS = 12
    const val MAX_MILESTONE_POINTS = 8
    const val MAX_PARTICIPANTS = 3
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

    /** Visual column width where wide CJK / full-width glyphs count as 2 columns. */
    fun visualWidth(text: String): Int {
        var width = 0
        for (ch in text) {
            width += if (ch.code > 0x024F) 2 else 1
        }
        return width
    }

    /** Truncates a single line by visual display columns so ColorOS Fluid Cloud never wraps. */
    fun truncateVisual(raw: String?, maxColumns: Int): String {
        val collapsed = cleanSingleLine(raw, maxColumns * 2)
        if (collapsed.isEmpty() || visualWidth(collapsed) <= maxColumns) return collapsed
        val limit = (maxColumns - 2).coerceAtLeast(2)
        val out = StringBuilder()
        var cols = 0
        for (ch in collapsed) {
            val w = if (ch.code > 0x024F) 2 else 1
            if (cols + w > limit) break
            out.append(ch)
            cols += w
        }
        return out.toString().trimEnd() + "…"
    }

    /** Formats raw Agent ids (e.g. `"antigravity"`, `"deepseek-harness"`, `"claude-code~work"`) into clean brand labels. */
    fun formatAgentDisplayName(agentId: String?, agentName: String?): String {
        val preferred = agentName?.trim()?.takeIf { it.isNotEmpty() }
            ?: agentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: return ""
        val base = preferred.substringBefore('~').trim()
        if (base.isEmpty()) return ""
        val stripped = base.lowercase(Locale.ROOT)
            .removeSuffix("-harness")
            .removeSuffix("_harness")
            .removeSuffix(" harness")
            .removeSuffix("-cli")
            .removeSuffix("_cli")
            .removeSuffix("-agent")
            .removeSuffix("_agent")
            .trim()
        val canonical = when (stripped) {
            "antigravity", "agy" -> "Antigravity"
            "claude", "claude-code", "claude_code", "anthropic" -> "Claude Code"
            "codex", "openai-codex" -> "Codex"
            "openai" -> "OpenAI"
            "gemini" -> "Gemini"
            "opencode", "open-code", "open_code" -> "OpenCode"
            "qwen", "qwen-code", "qwen_code" -> "Qwen"
            "copilot", "github-copilot", "github_copilot" -> "Copilot"
            "cursor" -> "Cursor"
            "cline" -> "Cline"
            "aider" -> "Aider"
            "kimi" -> "Kimi"
            "deepseek" -> "DeepSeek"
            "manus" -> "Manus"
            "windsurf" -> "Windsurf"
            "amp" -> "Amp"
            "goose" -> "Goose"
            "devin" -> "Devin"
            else -> null
        }
        if (canonical != null) return canonical
        if (base.any { it.isUpperCase() }) return base
        return stripped.split('-', '_', ' ')
            .filter { it.isNotEmpty() }
            .joinToString(" ") { part ->
                part.replaceFirstChar { ch -> ch.titlecase(Locale.ROOT) }
            }
    }

    /**
     * Resolves up to 3 distinct visual participants (Agents and/or Bots) for both
     * the status-bar/capsule source mark (`smallIcon`) and card badge (`largeIcon`).
     *
     * Never collapses heterogeneous Agents into the generic Vibex mark — users
     * always see the actual Agent logos or 3D Bot avatars (up to 3).
     */
    fun resolveParticipants(state: LiveActivityState): List<LiveParticipant> {
        if (state.participants.isNotEmpty()) {
            return state.participants.take(MAX_PARTICIPANTS).map { p ->
                if (p.isBot) {
                    p
                } else {
                    p.copy(name = formatAgentDisplayName(p.id, p.name))
                }
            }
        }

        val seen = LinkedHashSet<String>()
        val out = ArrayList<LiveParticipant>(MAX_PARTICIPANTS)

        fun addCandidate(
            isBot: Boolean,
            botId: String?,
            agentId: String,
            agentName: String,
            botExpression: String?,
            botAvatarRevision: Long,
        ) {
            if (out.size >= MAX_PARTICIPANTS) return
            if (isBot && !botId.isNullOrBlank()) {
                val key = "bot:${botId.lowercase(Locale.ROOT)}"
                if (seen.add(key)) {
                    val expr = botExpression?.takeIf { it.isNotBlank() } ?: defaultBotExpression(state.phase)
                    out += LiveParticipant(
                        kind = "bot",
                        id = botId,
                        name = agentName.ifBlank { "Bot" },
                        expression = expr,
                        avatarRevision = botAvatarRevision,
                    )
                }
            } else {
                val norm = (agentId.ifBlank { agentName }).substringBefore('~').trim().lowercase(Locale.ROOT)
                if (norm.isNotEmpty() && seen.add("agent:$norm")) {
                    out += LiveParticipant(
                        kind = "agent",
                        id = agentId.ifBlank { agentName },
                        name = formatAgentDisplayName(agentId, agentName),
                    )
                }
            }
        }

        // Lead participant always comes first.
        addCandidate(
            isBot = state.leadIsBot,
            botId = state.leadBotId,
            agentId = state.leadAgentId,
            agentName = state.leadAgentName,
            botExpression = state.leadBotExpression,
            botAvatarRevision = state.leadBotAvatarRevision,
        )

        for (item in state.activeItems) {
            addCandidate(
                isBot = item.isBot,
                botId = item.botId,
                agentId = item.agentId,
                agentName = item.agentName,
                botExpression = item.botExpression,
                botAvatarRevision = 0L,
            )
        }

        return out
    }

    /**
     * Enables the live chronometer ONLY for a single running session without a
     * multi-step plan or specific detail line, so ColorOS 16 Fluid Cloud never
     * replaces multi-session titles, plan steps, or approval commands with a bare timer.
     */
    fun showsLiveClock(state: LiveActivityState): Boolean =
        state.phase == LiveActivityPhase.RUNNING &&
            !state.isMultiSession &&
            activePlanRatio(state.plan) == null &&
            state.leadDetail.isBlank()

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
     * or detail so Android 16 / ColorOS 16 naturally shows the live chronometer
     * in the status-bar capsule.
     */
    fun buildShortCriticalChip(state: LiveActivityState): String? {
        val lang = LiveCopyLang.fromLocale(state.locale)
        return when (state.phase) {
            LiveActivityPhase.WAITING -> {
                val count = state.waitingCount.coerceAtLeast(1)
                if (count > 1) {
                    when (lang) {
                        LiveCopyLang.ZH_CN -> "$count 待批"
                        LiveCopyLang.ZH_TW -> "$count 待批"
                        LiveCopyLang.EN -> "$count wait"
                    }
                } else if (state.approval?.isQuestion == true) {
                    when (lang) {
                        LiveCopyLang.ZH_CN -> "待回复"
                        LiveCopyLang.ZH_TW -> "待回覆"
                        LiveCopyLang.EN -> "Reply"
                    }
                } else {
                    when (lang) {
                        LiveCopyLang.ZH_CN -> "待审批"
                        LiveCopyLang.ZH_TW -> "待核准"
                        LiveCopyLang.EN -> "Approve"
                    }
                }
            }
            LiveActivityPhase.RUNNING -> {
                val ratio = activePlanRatio(state.plan)
                when {
                    state.totalActiveCount >= 2 -> when (lang) {
                        LiveCopyLang.ZH_CN -> "${state.totalActiveCount} 运行"
                        LiveCopyLang.ZH_TW -> "${state.totalActiveCount} 執行"
                        LiveCopyLang.EN -> "${state.totalActiveCount} run"
                    }
                    ratio != null -> ratio
                    // Guarantee the status-bar capsule right wing is never empty when
                    // the live chronometer is disabled (e.g. live action detail, 1-step
                    // plan, or 10s test preview).
                    !showsLiveClock(state) -> when (lang) {
                        LiveCopyLang.ZH_CN -> "运行中"
                        LiveCopyLang.ZH_TW -> "執行中"
                        LiveCopyLang.EN -> "Running"
                    }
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
            val plan = state.plan ?: return null
            if (plan.total < 2) return null
            if (plan.done >= plan.total) return LiveProgressBarSpec.FullSuccess
            val done = plan.done.coerceIn(0, plan.total)
            if (plan.steps.size in 2..MAX_PLAN_SEGMENTS) {
                var completedCount = 0
                val segments = plan.steps.map { step ->
                    when (step.status) {
                        LivePlanStepStatus.COMPLETED -> {
                            completedCount++
                            LiveProgressSegmentKind.COMPLETED
                        }
                        LivePlanStepStatus.FAILED -> LiveProgressSegmentKind.FAILED
                        LivePlanStepStatus.RUNNING, LivePlanStepStatus.PENDING ->
                            LiveProgressSegmentKind.PENDING
                    }
                }
                val totalSpan = plan.steps.size * SEGMENT_UNIT
                val progress = (completedCount * SEGMENT_UNIT).coerceIn(0, totalSpan)
                return LiveProgressBarSpec.Segmented(segments = segments, progress = progress)
            }
            return if (plan.total <= MAX_PLAN_SEGMENTS) {
                val segments = List(plan.total) { idx ->
                    if (idx < done) LiveProgressSegmentKind.COMPLETED else LiveProgressSegmentKind.PENDING
                }
                LiveProgressBarSpec.Segmented(
                    segments = segments,
                    progress = (done * SEGMENT_UNIT).coerceIn(0, plan.total * SEGMENT_UNIT),
                )
            } else {
                LiveProgressBarSpec.Continuous(total = plan.total, done = done)
            }
        }
        if (!state.isActive || state.isMultiSession) return null
        if (resolveActions(state) is LiveActionsSpec.Approval) return null

        val plan = state.plan ?: return null
        if (plan.total < 2 || plan.done >= plan.total) return null

        if (plan.steps.size in 2..MAX_PLAN_SEGMENTS) {
            var completedCount = 0
            var runningIndex = -1
            val segments = plan.steps.mapIndexed { idx, step ->
                when (step.status) {
                    LivePlanStepStatus.COMPLETED -> {
                        completedCount++
                        LiveProgressSegmentKind.COMPLETED
                    }
                    LivePlanStepStatus.RUNNING -> {
                        if (runningIndex < 0) runningIndex = idx
                        LiveProgressSegmentKind.ACTIVE
                    }
                    LivePlanStepStatus.FAILED -> LiveProgressSegmentKind.FAILED
                    LivePlanStepStatus.PENDING -> LiveProgressSegmentKind.PENDING
                }
            }
            val totalSpan = plan.steps.size * SEGMENT_UNIT
            val progress = when {
                runningIndex >= 0 -> runningIndex * SEGMENT_UNIT + SEGMENT_UNIT / 2
                plan.currentIndex in plan.steps.indices &&
                    segments[plan.currentIndex] != LiveProgressSegmentKind.COMPLETED ->
                    plan.currentIndex * SEGMENT_UNIT + SEGMENT_UNIT / 2
                else -> completedCount * SEGMENT_UNIT
            }.coerceIn(0, totalSpan)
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
                        openLabel = tr(lang, "Open", "查看", "查看"),
                    )
                } else {
                    LiveActionsSpec.OpenSession(
                        sessionId = state.leadSessionId,
                        label = tr(lang, "Open", "查看", "查看"),
                    )
                }
            }
            LiveActivityPhase.COMPLETED, LiveActivityPhase.FAILED -> LiveActionsSpec.Terminal(
                sessionId = state.leadSessionId,
                openLabel = tr(lang, "Open", "打开查看", "開啟查看"),
                leadKey = state.leadKey,
                dismissLabel = tr(lang, "Got it", "知道了", "知道了"),
            )
            LiveActivityPhase.RUNNING, LiveActivityPhase.IDLE -> LiveActionsSpec.None
        }
    }

    /**
     * Normalizes a session title for display, stripping locked Bot Home/Topic
     * placeholder titles (`"{botName} Home"`, `"{botName} Topic"`, `"Home"`,
     * `"Topic"`) back to the Bot's clean display name.
     */
    internal fun resolveSessionTitle(
        rawTitle: String?,
        isBot: Boolean,
        actorName: String?,
        lang: LiveCopyLang,
    ): String {
        val cleaned = cleanSingleLine(rawTitle, 120)
        if (!isBot) {
            return cleaned.ifBlank { tr(lang, "Untitled session", "未命名会话", "未命名工作階段") }
        }
        val botLabel = cleanSingleLine(actorName, 64)
        val isPlaceholder = cleaned.isEmpty() ||
            cleaned.equals("home", ignoreCase = true) ||
            cleaned.equals("topic", ignoreCase = true) ||
            cleaned.equals("main", ignoreCase = true) ||
            cleaned.equals("main chat", ignoreCase = true) ||
            cleaned.equals("new session", ignoreCase = true) ||
            cleaned == "新会话" ||
            cleaned == "新工作階段" ||
            cleaned == "主会话" ||
            cleaned == "主工作階段" ||
            cleaned == "主对话" ||
            cleaned == "主對話" ||
            cleaned == "主话题" ||
            cleaned == "主話題" ||
            (botLabel.isNotEmpty() && (
                cleaned.equals(botLabel, ignoreCase = true) ||
                    cleaned.equals("$botLabel Home", ignoreCase = true) ||
                    cleaned.equals("$botLabel Topic", ignoreCase = true)
                ))
        if (!isPlaceholder) {
            if (cleaned.length > 5 && cleaned.endsWith(" Home", ignoreCase = true)) {
                val stripped = cleaned.dropLast(5).trim()
                if (stripped.isNotEmpty()) return stripped
            }
            return cleaned
        }
        return botLabel.ifBlank { tr(lang, "Bot session", "Bot 会话", "Bot 工作階段") }
    }

    fun buildRenderedContent(state: LiveActivityState): LiveRenderedContent {
        val lang = LiveCopyLang.fromLocale(state.locale)
        val hostName = cleanSingleLine(state.hostName, 48).ifBlank { "Vibex" }
        val sessionTitle = resolveSessionTitle(state.leadTitle, state.leadIsBot, state.leadAgentName, lang)
        val participants = resolveParticipants(state)

        val subText = buildSubText(state, participants, sessionTitle, lang)
        val chipText = buildShortCriticalChip(state)
        val redactedTitle = buildRedactedTitle(state, lang)
        val redactedBody = buildRedactedBody(state, lang)
        val redactedChipText = buildRedactedChip(state, lang)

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
                    else -> tr(lang, "Waiting for approval", "等待你的批准", "等待你的核准")
                }

                if (state.isMultiSession) {
                    val title = buildMultiSessionTitle(state, lang)
                    val collapsed = if (singleDetail.isNotBlank() && state.approval != null && (approvalTitle.isNotEmpty() || approvalSummary.isNotEmpty())) {
                        cleanSingleLine("$sessionTitle · $singleDetail", 140)
                    } else {
                        buildMultiSessionCollapsedBody(state, singleDetail, lang)
                    }
                    val expanded = buildMultiSessionExpandedBody(state, singleDetail, lang)
                    LiveRenderedContent(title, collapsed, expanded, subText, chipText, redactedTitle, redactedBody, redactedChipText)
                } else {
                    val prefix = if (state.approval?.isQuestion == true) {
                        tr(lang, "Reply needed", "等待回复", "等待回覆")
                    } else {
                        tr(lang, "Approval needed", "需你批准", "需你核准")
                    }
                    val title = "$prefix · $sessionTitle"
                    LiveRenderedContent(title, singleDetail, singleDetail, subText, chipText, redactedTitle, redactedBody, redactedChipText)
                }
            }

            LiveActivityPhase.RUNNING -> {
                val stepBody = formatActivePlanStep(state.plan, lang)
                val singleBody = stepBody
                    ?: truncateVisual(state.leadDetail, 34).takeIf { it.isNotEmpty() }
                    ?: tr(lang, "Working…", "处理中…", "處理中…")

                if (state.isMultiSession) {
                    val title = buildMultiSessionTitle(state, lang)
                    val collapsed = buildMultiSessionCollapsedBody(state, singleBody, lang)
                    val expanded = buildMultiSessionExpandedBody(state, singleBody, lang)
                    LiveRenderedContent(title, collapsed, expanded, subText, chipText, redactedTitle, redactedBody, redactedChipText)
                } else {
                    LiveRenderedContent(sessionTitle, singleBody, singleBody, subText, chipText, redactedTitle, redactedBody, redactedChipText)
                }
            }

            LiveActivityPhase.COMPLETED -> {
                val prefix = tr(lang, "Completed", "已完成", "已完成")
                val title = "$prefix · $sessionTitle"
                val plan = state.plan
                val core = when {
                    plan != null && plan.total >= 2 -> when (lang) {
                        LiveCopyLang.ZH_CN -> "已完成 ${plan.done.coerceIn(0, plan.total)}/${plan.total} 步"
                        LiveCopyLang.ZH_TW -> "已完成 ${plan.done.coerceIn(0, plan.total)}/${plan.total} 步"
                        LiveCopyLang.EN -> "Completed ${plan.done.coerceIn(0, plan.total)}/${plan.total} steps"
                    }
                    state.leadDetail.isNotBlank() -> cleanSingleLine(state.leadDetail, 140)
                    else -> tr(lang, "Turn finished", "回合已完成", "回合已完成")
                }
                val duration = formatElapsedDuration(state.startedAtMs, state.endedAtMs, lang)
                val body = if (duration != null) "$core · $duration" else core
                LiveRenderedContent(title, body, body, subText, chipText, redactedTitle, redactedBody, redactedChipText)
            }

            LiveActivityPhase.FAILED -> {
                val prefix = tr(lang, "Failed", "执行失败", "執行失敗")
                val title = "$prefix · $sessionTitle"
                val core = cleanSingleLine(state.leadDetail, 140).ifBlank {
                    tr(lang, "Turn stopped with an error", "回合因错误停止", "回合因錯誤停止")
                }
                LiveRenderedContent(title, core, core, subText, chipText, redactedTitle, redactedBody, redactedChipText)
            }

            LiveActivityPhase.IDLE -> LiveRenderedContent(
                title = hostName,
                body = "",
                expandedBody = "",
                subText = null,
                chipText = null,
                redactedTitle = "Vibex",
                redactedBody = "",
                redactedChipText = null,
            )
        }
    }

    private fun buildSubText(
        state: LiveActivityState,
        participants: List<LiveParticipant>,
        sessionTitle: String,
        lang: LiveCopyLang,
    ): String? {
        // Keep subText strictly to at most 2 concise segments so ColorOS 16
        // Fluid Cloud stays a crisp 3-line card and never wraps onto 4–5 lines.
        val parts = ArrayList<String>(2)
        val rawHost = cleanSingleLine(state.hostName, 20)
            .takeIf { it.isNotEmpty() && !it.equals("Vibex", ignoreCase = true) }
        val project = cleanSingleLine(state.leadProjectName, 20).takeIf { it.isNotEmpty() }
        val elapsedLabel = if (state.isActive && !showsLiveClock(state) && state.elapsedMinutes >= 1) {
            when (lang) {
                LiveCopyLang.ZH_CN -> "${state.elapsedMinutes} 分钟"
                LiveCopyLang.ZH_TW -> "${state.elapsedMinutes} 分鐘"
                LiveCopyLang.EN -> "${state.elapsedMinutes}m"
            }
        } else {
            null
        }

        if (state.isMultiSession) {
            // In multi-session cards, the left & right icons already identify the
            // Agent(s)/Bot(s). Keep line 3 calm and scannable: host + elapsed,
            // or single actor + host before the first minute.
            if (participants.size >= 2) {
                if (rawHost != null) parts += rawHost
                if (elapsedLabel != null) parts += elapsedLabel
                if (parts.isEmpty()) {
                    val names = participants.take(2).mapNotNull {
                        cleanSingleLine(it.name, 14).takeIf { n -> n.isNotEmpty() }
                    }
                    if (names.isNotEmpty()) parts += names.joinToString(" · ")
                }
            } else {
                val actorName = cleanSingleLine(
                    participants.firstOrNull()?.name
                        ?: formatAgentDisplayName(state.leadAgentId, state.leadAgentName),
                    18,
                ).takeIf { it.isNotEmpty() }
                if (elapsedLabel != null) {
                    if (rawHost != null) {
                        parts += rawHost
                    } else if (actorName != null) {
                        parts += actorName
                    }
                    parts += elapsedLabel
                } else {
                    if (actorName != null) parts += actorName
                    if (rawHost != null && !parts.any { it.equals(rawHost, ignoreCase = true) }) {
                        parts += rawHost
                    }
                }
            }
            return parts.joinToString(" · ").ifBlank { null }
        }

        val single = participants.firstOrNull()
        val actorName = cleanSingleLine(
            single?.name ?: formatAgentDisplayName(state.leadAgentId, state.leadAgentName),
            20,
        ).takeIf { it.isNotEmpty() }

        if (single?.isBot == true || state.leadIsBot) {
            if (actorName != null && !actorName.equals(sessionTitle, ignoreCase = true)) {
                parts += actorName
            } else {
                parts += "Bot"
            }
        } else if (actorName != null && !actorName.equals("Vibex", ignoreCase = true)) {
            // Avoid rendering "Vibex · Vibex" next to Android's built-in app header.
            parts += actorName
        }

        // Second slot: prefer project name for workspace sessions, else host name.
        val secondary = when {
            project != null &&
                !parts.any { it.equals(project, ignoreCase = true) } &&
                !project.equals(sessionTitle, ignoreCase = true) -> project
            rawHost != null && !parts.any { it.equals(rawHost, ignoreCase = true) } -> rawHost
            elapsedLabel != null -> elapsedLabel
            else -> null
        }
        if (secondary != null) {
            parts += secondary
        }

        return parts.joinToString(" · ").ifBlank { null }
    }

    private fun formatElapsedDuration(startedAtMs: Long, endedAtMs: Long, lang: LiveCopyLang): String? {
        if (startedAtMs <= 0L || endedAtMs <= startedAtMs) return null
        val totalSecs = ((endedAtMs - startedAtMs) / 1000L).coerceAtLeast(1L)
        if (totalSecs < 3L || totalSecs > 12 * 3600L) return null
        val hours = totalSecs / 3600L
        val mins = (totalSecs % 3600L) / 60L
        val secs = totalSecs % 60L
        val span = when {
            hours > 0 -> "${hours}h ${mins}m"
            mins > 0 -> "${mins}m ${secs}s"
            else -> "${secs}s"
        }
        return when (lang) {
            LiveCopyLang.ZH_CN, LiveCopyLang.ZH_TW, LiveCopyLang.EN -> span
        }
    }

    private fun defaultBotExpression(phase: LiveActivityPhase): String = when (phase) {
        LiveActivityPhase.WAITING, LiveActivityPhase.FAILED -> "needs_you"
        LiveActivityPhase.COMPLETED -> "celebration"
        LiveActivityPhase.RUNNING -> "working"
        LiveActivityPhase.IDLE -> "idle"
    }

    private fun activePlanRatio(plan: LivePlanState?): String? {
        if (plan == null || plan.total < 2 || plan.done >= plan.total) return null
        val stepNumber = (plan.currentIndex + 1).coerceIn(1, plan.total)
        return "$stepNumber/${plan.total}"
    }

    private fun formatActivePlanStep(plan: LivePlanState?, lang: LiveCopyLang): String? {
        if (plan == null || plan.total < 2 || plan.done >= plan.total) return null
        val stepNumber = (plan.currentIndex + 1).coerceIn(1, plan.total)
        val stepText = truncateVisual(plan.currentText, 24)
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
                    LiveCopyLang.ZH_CN -> "$w 项待审批 · $r 个运行中"
                    LiveCopyLang.ZH_TW -> "$w 項待核准 · $r 個執行中"
                    LiveCopyLang.EN -> if (w == 1) "1 needs you · $r running" else "$w need you · $r running"
                }
            } else {
                when (lang) {
                    LiveCopyLang.ZH_CN -> "$w 项待审批"
                    LiveCopyLang.ZH_TW -> "$w 項待核准"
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
        if (state.activeItems.isEmpty()) return truncateVisual(fallback, 28)
        val titles = state.activeItems.map { item ->
            cleanSingleLine(
                resolveSessionTitle(item.title, item.isBot, item.agentName, lang),
                64,
            )
        }
        val first = titles[0]
        if (titles.size >= 2) {
            val overflow = (maxOf(state.totalActiveCount, titles.size) - 2).coerceAtLeast(0)
            val suffix = if (overflow > 0) " +$overflow" else ""
            val combined = "${titles[0]} · ${titles[1]}$suffix"
            if (visualWidth(combined) <= 30) {
                return combined
            }
        }
        // When the lead title is long, show one clean, un-bulleted line rather than
        // cramming clipped fragments onto two wrapped lines.
        return truncateVisual(first, 28)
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
                val title = truncateVisual(
                    resolveSessionTitle(item.title, item.isBot, item.agentName, lang),
                    26,
                )
                if (item.isWaiting) {
                    val tag = tr(lang, "Approval", "待审批", "待核准")
                    add("$title · $tag")
                } else {
                    add(title)
                }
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

    private fun buildRedactedTitle(state: LiveActivityState, lang: LiveCopyLang): String =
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
                "Vibex"
            }
            LiveActivityPhase.COMPLETED, LiveActivityPhase.FAILED, LiveActivityPhase.IDLE -> "Vibex"
        }

    private fun buildRedactedChip(state: LiveActivityState, lang: LiveCopyLang): String? =
        when (state.phase) {
            LiveActivityPhase.WAITING -> {
                val count = state.waitingCount.coerceAtLeast(1)
                if (count > 1) {
                    when (lang) {
                        LiveCopyLang.ZH_CN, LiveCopyLang.ZH_TW -> "$count 待批"
                        LiveCopyLang.EN -> "$count wait"
                    }
                } else {
                    when (lang) {
                        LiveCopyLang.ZH_CN -> "待处理"
                        LiveCopyLang.ZH_TW -> "待處理"
                        LiveCopyLang.EN -> "Action"
                    }
                }
            }
            LiveActivityPhase.RUNNING -> when {
                state.isMultiSession -> when (lang) {
                    LiveCopyLang.ZH_CN -> "${state.totalActiveCount} 运行"
                    LiveCopyLang.ZH_TW -> "${state.totalActiveCount} 執行"
                    LiveCopyLang.EN -> "${state.totalActiveCount} run"
                }
                !showsLiveClock(state) -> when (lang) {
                    LiveCopyLang.ZH_CN -> "运行中"
                    LiveCopyLang.ZH_TW -> "執行中"
                    LiveCopyLang.EN -> "Running"
                }
                else -> null
            }
            LiveActivityPhase.COMPLETED -> when (lang) {
                LiveCopyLang.ZH_CN, LiveCopyLang.ZH_TW -> "已完成"
                LiveCopyLang.EN -> "Done"
            }
            LiveActivityPhase.FAILED -> when (lang) {
                LiveCopyLang.ZH_CN -> "已失败"
                LiveCopyLang.ZH_TW -> "已失敗"
                LiveCopyLang.EN -> "Failed"
            }
            LiveActivityPhase.IDLE -> null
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
