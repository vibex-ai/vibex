package ai.vibex.mobile.capsule

/**
 * Live Agent / Bot status mirrored onto the floating status capsule.
 */
object CapsuleStatus {
    enum class State(val wire: String) {
        IDLE("idle"),
        RUNNING("running"),
        APPROVAL_NEEDED("approval_needed"),
        QUESTION_NEEDED("question_needed"),
        COMPLETED("completed"),
        FAILED("failed");

        val isUrgent: Boolean
            get() = this == APPROVAL_NEEDED || this == QUESTION_NEEDED

        companion object {
            fun parse(raw: String?): State = when (raw?.trim()?.lowercase()) {
                "running" -> RUNNING
                "approval_needed", "approval" -> APPROVAL_NEEDED
                "question_needed", "question" -> QUESTION_NEEDED
                "completed", "done" -> COMPLETED
                "failed", "error" -> FAILED
                else -> IDLE
            }
        }
    }

    /** Volumetric 3D Bot identity bound to the capsule's active session, if any. */
    data class BotIdentity(
        val botId: String,
        val botName: String,
        val expression: String,
        val avatarRevision: Long,
    )

    data class Snapshot(
        val state: State = State.IDLE,
        val summary: String = "",
        val sessionId: String = "",
        val bot: BotIdentity? = null,
        val updatedAtMs: Long = 0L,
    )

    @Volatile
    private var currentBot: BotIdentity? = null

    @Volatile
    private var current: Snapshot = Snapshot()

    fun snapshot(): Snapshot = current

    fun update(stateWire: String?, summary: String?, sessionId: String? = null): Snapshot {
        val normalizedSessionId = sessionId?.trim().orEmpty()
        if (normalizedSessionId.isEmpty()) {
            currentBot = null
        }
        val next = Snapshot(
            state = State.parse(stateWire),
            summary = summary?.trim().orEmpty().take(48),
            sessionId = normalizedSessionId,
            bot = currentBot,
            updatedAtMs = System.currentTimeMillis(),
        )
        current = next
        return next
    }

    fun updateBot(
        botId: String?,
        botName: String?,
        expression: String?,
        avatarRevision: Long,
    ): Snapshot {
        val trimmedId = botId?.trim().orEmpty()
        val nextBot = if (trimmedId.isEmpty()) {
            null
        } else {
            BotIdentity(
                botId = trimmedId,
                botName = botName?.trim().orEmpty().take(32),
                expression = expression?.trim().orEmpty().lowercase(),
                avatarRevision = avatarRevision.coerceAtLeast(0L),
            )
        }
        currentBot = nextBot
        val prev = current
        val next = prev.copy(
            bot = nextBot,
            updatedAtMs = System.currentTimeMillis(),
        )
        current = next
        return next
    }

    /**
     * Resolves the expressive 3D Bot motion state from the capsule's live
     * execution state and the Bot's reported expression.
     */
    fun effectiveBotExpression(state: State, bot: BotIdentity?): String = when (state) {
        State.RUNNING -> "working"
        State.APPROVAL_NEEDED, State.QUESTION_NEEDED, State.FAILED -> "needs_you"
        State.COMPLETED -> "celebration"
        State.IDLE -> bot?.expression?.takeIf { it.isNotBlank() } ?: "idle"
    }
}
