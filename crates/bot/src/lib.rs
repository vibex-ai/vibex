//! Vibex Bot domain services: templates, isolated home filesystem, bounded
//! Markdown memory with redaction, 14-day Readd Guard, overnight Tidy-up &
//! undo journal, provenance envelopes, prompt assembly, tool-verified First
//! Look state, Items/Today/Snooze/Offers, PR watch, scheduler guardrails,
//! read-only Look-around, `/btw` side queries, `.vibex-bot.tar.gz` bundles,
//! Bot-to-Bot three-semantic collaboration & dual stall breaker, `BotRoom`
//! anti-storm routing, and opt-in cross-session `DREAM` memory distillation.

pub mod awake_clock;
pub mod btw;
pub mod bundle;
pub mod cloud_assistant;
pub mod collaboration;
pub mod dream;
pub mod first_look;
pub mod home_fs;
pub mod items;
pub mod look_around;
pub mod memory;
pub mod offers;
pub mod peer_link;
pub mod precheck;
pub mod prompt;
pub mod provenance;
pub mod read_only_guard;
pub mod readd_guard;
pub mod redaction;
pub mod room;
pub mod templates;
pub mod tidy_up;
pub mod today;
pub mod watch_pr;

pub use awake_clock::{
    AWAKE_CLOCK_SLEEP_JUMP_MS, AwakeClock, BOT_BACKOFF_ALERT_THRESHOLD, BOT_BACKOFF_BASE_MS,
    BOT_BACKOFF_MAX_MS, BOT_CATCHUP_WINDOW_MS, BOT_ROUTINE_STAGGER_MS, BackoffOutcome,
    RoutineBackoffState, coalesce_missed_runs, stagger_routine_starts,
};
pub use btw::{
    BOT_BTW_MAX_CONTEXT_MESSAGES, BtwContextMessage, build_btw_fork_seed, build_btw_prompt,
    evaluate_suggested_reply, extract_btw_context,
};
pub use bundle::{
    BOT_BUNDLE_FORMAT_VERSION, ImportedBotBundle, export_bot_bundle, import_bot_bundle_bytes,
    import_bot_bundle_from_base64,
};
pub use cloud_assistant::{
    CloudOutboundRedactionDecision, assert_not_cloud_assistant_coding_target,
    build_cloud_handoff_timeline_event, evaluate_cloud_handoff_redaction,
    format_cloud_handoff_return_wake_prompt, is_public_ip, narrow_cloud_approval_options,
    normalize_cloud_echo_text_sha256, truncate_utf8_bytes, validate_public_https_url,
};
pub use collaboration::{
    BOT_STALL_MAX_IDENTICAL_ERRORS, BOT_STALL_MAX_ZERO_TOOL_CONTINUATIONS, BotPeerCallerRole,
    BotPeerPolicyDecision, BotStallTracker, PeerEnvelopeGuardError, evaluate_peer_collaboration,
    format_stalled_summary, normalize_error_signature, validate_peer_collaboration_envelope,
};
pub use dream::{
    DREAM_MAX_SESSIONS, DREAM_MIN_CONFIDENCE, DREAM_MIN_SESSIONS, DreamSessionSample,
    DreamSourceTurn, distill_dream_candidates, filter_human_dream_sessions,
};
pub use first_look::{FirstLookTracker, VerifiedCheckOutcome};
pub use home_fs::{
    BotHomeFs, BotHomePaths, branch_to_bot_name, is_reserved_memory_topic, sha256_hex,
    slugify_bot_name,
};
pub use items::{
    BOT_ITEM_STALE_THRESHOLD_MS, BotItemDetail, BotItemFilterCounts, PartitionedBotItems,
    build_item_detail, is_item_stale, partition_bot_items,
};
pub use look_around::{
    LOOK_AROUND_MAX_CONSECUTIVE_FAILURES, LookAroundFailureOutcome, OrphanWorktreeCandidate,
    build_look_around_history_section, filter_new_look_around_suggestions,
    record_look_around_failure, record_look_around_success,
};
pub use memory::{BotMemoryService, MemoryDelta, MemorySaveRequest, MemoryTurnBaseline};
pub use offers::{BotOfferSpec, is_offer_accepted, record_accepted_offer};
pub use peer_link::{
    PEER_INBOUND_RATE_LIMIT_BURST_MAX, PEER_INBOUND_RATE_LIMIT_BURST_WINDOW_MS,
    PEER_INBOUND_RATE_LIMIT_MAX_PER_HOUR, PEER_INBOUND_RATE_LIMIT_WINDOW_MS,
    PEER_NEGOTIATION_DEFAULT_MAX_ROUNDS, PEER_NEGOTIATION_HARD_MAX_ROUNDS,
    PEER_NEGOTIATION_TRANSCRIPT_MAX_BYTES, PEER_NEGOTIATION_TURN_MAX_BYTES, PEER_REPLY_MAX_BYTES,
    PEER_RETURN_PAYLOAD_MAX_BYTES, PeerEgressRedactionDecision, PeerInboundRateLimiter,
    PeerNegotiationGuardDecision, PeerRateLimitExceeded, append_bounded_negotiation_turn,
    build_isolated_peer_consult_prompt, clamp_peer_negotiation_max_rounds,
    evaluate_peer_egress_redaction, evaluate_peer_negotiation_round,
    extract_room_shared_item_updates, format_peer_return_wake_prompt,
    resolve_effective_peer_link_preset,
};
pub use precheck::{BotPrecheckSpec, PrecheckDecision, evaluate_precheck};
pub use prompt::{
    AssembledBotPrompt, BotPromptBuilder, BotPromptContext, LiveCoPilotPromptOptions,
};
pub use provenance::{ProvenanceEnvelope, ProvenancePolicy, resolve_peer_collaboration_authority};
pub use read_only_guard::{ReadOnlyViolation, validate_read_only_command};
pub use readd_guard::{
    READD_GUARD_SIMILARITY_THRESHOLD, READD_GUARD_USER_COVERAGE_THRESHOLD, READD_GUARD_WINDOW_MS,
    ReaddGuardDecision, evaluate_readd_guard,
};
pub use redaction::{
    RedactionResult, SECRET_RULE_IDS, SecretRuleMatch, find_secret_matches, redact_secrets,
};
pub use room::{
    BotRoomDraftAudience, BotRoomMember, MAX_ROOM_HANDOFF_DEPTH, extract_room_mentions,
    extract_room_reply_handoff_mentions, preview_room_draft_audience, route_bot_room_message,
};
pub use templates::{BotTemplateSpec, bot_template_spec, bot_templates};
pub use tidy_up::{
    TIDY_UP_MAX_NEW_LINES, TIDY_UP_MAX_RECATEGORIZED_LINES, TIDY_UP_MAX_TARGET_LINES,
    ValidatedTidyUpPlan, apply_validated_tidy_up, validate_tidy_up_proposal,
};
pub use today::{
    BOT_TODAY_DEFAULT_WINDOW_HOURS, build_bot_today_digest, build_smart_snooze_presets,
};
pub use vibex_core::is_bot_home_root_path;
pub use watch_pr::{BOT_WATCH_PR_DEFAULT_MAX_ATTEMPTS, PrWatchDecision, evaluate_pr_watch_signal};
