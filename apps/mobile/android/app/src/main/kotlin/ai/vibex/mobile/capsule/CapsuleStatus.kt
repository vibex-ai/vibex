package ai.vibex.mobile.capsule

/**
 * Live Agent status mirrored onto the floating status capsule.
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

    data class Snapshot(
        val state: State = State.IDLE,
        val summary: String = "",
        val sessionId: String = "",
        val updatedAtMs: Long = 0L,
    )

    @Volatile
    private var current: Snapshot = Snapshot()

    fun snapshot(): Snapshot = current

    fun update(stateWire: String?, summary: String?, sessionId: String? = null): Snapshot {
        val next = Snapshot(
            state = State.parse(stateWire),
            summary = summary?.trim().orEmpty().take(48),
            sessionId = sessionId?.trim().orEmpty(),
            updatedAtMs = System.currentTimeMillis(),
        )
        current = next
        return next
    }
}
