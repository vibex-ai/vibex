//! The Vibex-use domain service.
//!
//! This is one service behind two front doors: the Agent-facing MCP sidecar
//! and the product's own user intents. Both go through the same identity,
//! scope, idempotency and orchestration rules, so an Agent cannot reach a
//! session state a user could not, and a user action cannot bypass the task
//! ledger the Agent reads.
//!
//! What the service is not: a second scheduler. Sessions, turns and message
//! delivery stay owned by [`AgentManager`] and the message-submission
//! coordinator; this module decides *what a caller may ask for*, records the
//! acceptance, and projects the resulting facts back out.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::OptionalExtension as _;
use tokio::sync::Notify;
use vibex_agent::manager::{DEFAULT_UI_SURFACE_WAIT_TIMEOUT_MS, DelegationStartOutcome};
use vibex_agent::observability::{RuntimeMetricName, RuntimeMetricResult};
use vibex_agent::{AgentManager, AgentSessionTitleOutcome};
use vibex_core::{
    AgentDelegation, AgentDelegationId, AgentDelegationStatus, AgentId, AgentSession,
    AgentSessionState, CreateAgentDelegationRequest, CreateAgentSessionRequest, DelegationAccepted,
    DelegationBlockedOn, DelegationCompletionPolicy, DelegationContextRef, DelegationExecution,
    DelegationOwnershipKind, DelegationRuntimeSummary, DelegationTaskEventKind,
    DelegationTaskPhase, DelegationTaskView, DiscoverResponse, DismissUiSurfaceRequest,
    ErrorCategory, ExecutionOutcome, GroupPresentationCommand, MessageAccepted, MessageProvenance,
    MessageSubmissionId, PresentationActivationPolicy, PresentationOutcome, PresentationState,
    SendAgentMessageRequest, SessionGroupId, SessionGroupLayoutIntent, SessionGroupLayoutPreset,
    SessionGroupScope, SessionListPage, SessionReadAnchor, SessionReadCursor, SessionReadEntry,
    SessionReadPage, SessionReadView, SessionRuntimeOption, SessionRuntimeSelection,
    SessionTreeNode, SteerAgentMessageRequest, SteerMessageOutcome, SystemNoticeLevel,
    SystemNoticePayload, TaskListPage, TimelineItem, TimelineItemKind, TimelinePayload,
    TimelineRedactionState, TimelineSource, UiInteractionMode, UiResolutionKind, UiSurfaceId,
    UiSurfaceStatus, UserMessageDelivery, VIBEX_USE_APPROVAL_READ_CHARS,
    VIBEX_USE_APPROVAL_UNTRUSTED_NOTICE, VIBEX_USE_DEFAULT_READ_CHARS,
    VIBEX_USE_DEFAULT_READ_ITEMS, VIBEX_USE_IDEMPOTENCY_KEY_CHARS, VIBEX_USE_MAX_BATCH_REFS,
    VIBEX_USE_MAX_CONTEXT_REFS, VIBEX_USE_MAX_GROUP_MEMBERS, VIBEX_USE_MAX_LIVE_PANES,
    VIBEX_USE_MAX_READ_CHARS, VIBEX_USE_MAX_READ_ITEMS, VIBEX_USE_MAX_WAIT_MS,
    VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX, VIBEX_USE_REACTION_CORRELATION_PREFIX,
    VIBEX_USE_REACTION_MAX_CHARS, VIBEX_USE_SUMMARY_CHARS, VIBEX_USE_TITLE_CHARS, VibexError,
    VibexExecutionId, VibexOperationId, VibexResult, VibexSessionId, VibexUseActor,
    VibexUseCapabilitySnapshot, VibexUseDelivery, VibexUseDynamicToolFuture, VibexUseGroupSummary,
    VibexUseMention, VibexUseMentionKind, VibexUseOperation, VibexUseOperationResource,
    VibexUseOperationState, VibexUsePresentationCapability, VibexUseRef, VibexUseResourceKind,
    VibexUseRuntimeOption, VibexUseScope, VibexUseSendDelivery, VibexUseSessionSummary,
    VibexUseTool, VibexUseToolDefinition, VibexUseToolFuture, VibexUseToolHost,
    VibexUseUnavailableReason, VibexUseWorkspaceOption, WaitOutcome, WaitResponse, WorkspaceRecord,
    bounded_chars, unix_timestamp_ms, vibex_use_codes as use_codes,
};
use vibex_db::{
    AgentDelegationRepository, AgentSessionRuntimeRepository, DbConnection, ElicitationRepository,
    GroupPresentationRecord, GroupPresentationRepository, GroupPresentationReservation,
    GroupPresentationState, PermissionRepository, SessionControllerClaim,
    SessionControllerRepository, SessionGrantRepository, SessionOwnershipRepository,
    SessionRepository, TimelineRepository, VibexUseEventRepository, VibexUseExecutionRepository,
    VibexUseOperationRepository, VibexUseOperationReservation, WorkspaceRepository,
    apply_migrations, database_is_current, open_database,
};
use vibex_remote::RemoteSidebarOrganizationSource;

use crate::catalog::RuntimeOptionCatalogService;
use crate::sidebar_organization::SessionGroupPresentationBridge;

mod budget;
mod forge;
mod operations;
pub(crate) use budget::load_budget_policy;
#[cfg(test)]
mod integration_tests;
#[cfg(test)]
mod item_tests;
mod read;
mod remote;
#[cfg(test)]
mod routine_tests;
mod selection;
mod team;
pub use team::ReferenceableSessionSummary;

/// Where a Vibex-use reference is resolved. Only the authority that minted a
/// reference may resolve it.
pub const LOCAL_AUTHORITY: &str = "local";

/// Backstop cadence for a bounded wait whose fact was written by another
/// process. The wait itself is notification-driven; this keeps a missed
/// in-process signal from turning into a silent timeout.
const WAIT_FALLBACK_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// Internal argument marking a delegation the human started from the composer's
/// own Delegate action.
///
/// That action already resolved and displayed one exact `selectionRef`; binding
/// it again to the newest user message would let an older mention override the
/// row the reader just clicked. The marker never comes from a model-facing tool
/// schema, so an Agent has no reason to send it.
pub(crate) const HUMAN_DIRECT_DELEGATION: &str = "humanDirectDelegation";

/// Host-side execution bridge for enabled `nsh(js)` plugin `contributes.agentTools`.
///
/// Installed on [`VibexUseService`] by the desktop shell so any Agent (Claude,
/// Codex, Gemini, Antigravity, etc.) connected to `Agent-delegation` discovers
/// and invokes `plugin__<slug>__<tool>` tools without external stdio servers.
pub trait PluginAgentToolRuntime: Send + Sync + 'static {
    fn list_exposed_tools(&self) -> Vec<VibexUseToolDefinition>;

    fn invoke_tool<'a>(
        &'a self,
        tool_name: &'a str,
        arguments: serde_json::Value,
    ) -> VibexUseDynamicToolFuture<'a>;
}

#[cfg(unix)]
type VibexUseDbFileIdentity = (u64, u64);

#[cfg(not(unix))]
type VibexUseDbFileIdentity = ();

fn vibex_use_db_file_identity(path: &std::path::Path) -> Option<VibexUseDbFileIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;

        let metadata = std::fs::metadata(path).ok()?;
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Some(())
    }
}

struct CachedVibexUseDbConnection {
    conn: DbConnection,
    file_identity: Option<VibexUseDbFileIdentity>,
}

pub struct VibexUseService {
    db_path: PathBuf,
    read_connection: std::sync::Mutex<Option<CachedVibexUseDbConnection>>,
    home_dir: std::sync::OnceLock<PathBuf>,
    authority: String,
    manager: Arc<AgentManager>,
    runtime_catalog: Arc<RuntimeOptionCatalogService>,
    presentation: Arc<SessionGroupPresentationBridge>,
    /// Kept so a future typed sidebar capability can share the same single
    /// writer as the group bridge instead of opening a second path.
    #[allow(dead_code)]
    sidebar: Arc<dyn RemoteSidebarOrganizationSource>,
    activation_revision: AtomicU64,
    /// Wakes a bounded `vibex_wait` when any task fact changes.
    progress: Arc<Notify>,
    operation_gates: std::sync::Mutex<
        std::collections::HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>,
    >,
    bots: std::sync::OnceLock<crate::BotHandle>,
    git: std::sync::OnceLock<crate::GitHandle>,
    forge: std::sync::OnceLock<crate::ForgeHandle>,
    peer_pool: std::sync::OnceLock<crate::PeerPoolHandle>,
    compute: std::sync::OnceLock<Arc<crate::ComputeRuntime>>,
    plugin_tools: std::sync::OnceLock<Arc<dyn PluginAgentToolRuntime>>,
    plugin_change_observer:
        std::sync::OnceLock<Arc<dyn Fn(vibex_core::RemotePluginChangedEvent) + Send + Sync>>,
}

impl VibexUseService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db_path: impl Into<PathBuf>,
        authority: impl Into<String>,
        manager: Arc<AgentManager>,
        runtime_catalog: Arc<RuntimeOptionCatalogService>,
        presentation: Arc<SessionGroupPresentationBridge>,
        sidebar: Arc<dyn RemoteSidebarOrganizationSource>,
        activation_revision: u64,
    ) -> Arc<Self> {
        Arc::new(Self {
            db_path: db_path.into(),
            read_connection: std::sync::Mutex::new(None),
            home_dir: std::sync::OnceLock::new(),
            authority: authority.into(),
            progress: manager.execution_progress(),
            manager,
            runtime_catalog,
            presentation,
            sidebar,
            activation_revision: AtomicU64::new(activation_revision.max(1)),
            operation_gates: Default::default(),
            bots: std::sync::OnceLock::new(),
            git: std::sync::OnceLock::new(),
            forge: std::sync::OnceLock::new(),
            peer_pool: std::sync::OnceLock::new(),
            compute: std::sync::OnceLock::new(),
            plugin_tools: std::sync::OnceLock::new(),
            plugin_change_observer: std::sync::OnceLock::new(),
        })
    }

    pub fn attach_bots(&self, bots: crate::BotHandle) {
        let _ = self.bots.set(bots);
    }

    pub fn attach_git(&self, git: crate::GitHandle) {
        let _ = self.git.set(git);
    }

    pub fn attach_forge(&self, forge: crate::ForgeHandle) {
        let _ = self.forge.set(forge);
    }

    pub fn attach_peer_pool(&self, peer_pool: crate::PeerPoolHandle) {
        let _ = self.peer_pool.set(peer_pool);
    }

    pub fn attach_compute(&self, compute: Arc<crate::ComputeRuntime>) {
        let _ = self.compute.set(compute);
    }

    pub fn attach_plugin_tools(&self, runtime: Arc<dyn PluginAgentToolRuntime>) {
        let _ = self.plugin_tools.set(runtime);
    }

    pub fn attach_plugin_change_observer(
        &self,
        observer: Arc<dyn Fn(vibex_core::RemotePluginChangedEvent) + Send + Sync>,
    ) {
        let _ = self.plugin_change_observer.set(observer);
    }

    pub fn plugin_tool_runtime(&self) -> Option<Arc<dyn PluginAgentToolRuntime>> {
        self.plugin_tools.get().cloned()
    }

    pub fn set_home_dir(&self, home_dir: PathBuf) {
        let _ = self.home_dir.set(home_dir);
    }

    fn plugin_home_dir(&self) -> PathBuf {
        self.home_dir
            .get()
            .cloned()
            .or_else(|| self.db_path.parent().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Restores retained definitions into a connected client's registry. The
    /// client may recreate a missing group, but never replace its own layout.
    pub async fn recover_presentations(&self) -> VibexResult<usize> {
        let mut after = None;
        let mut offered = 0;
        while self.presentation.is_attached() {
            let records = GroupPresentationRepository::list_for_recovery(
                &self.open()?,
                after.as_deref(),
                50,
            )?;
            if records.is_empty() {
                break;
            }
            for record in records {
                after = Some(record.group_id.clone());
                let present = matches!(
                    record.state,
                    GroupPresentationState::Prepared
                        | GroupPresentationState::Deferred
                        | GroupPresentationState::Presented
                );
                let mut command = record_group_command(&record, present);
                command.activation_policy = PresentationActivationPolicy::WhenUserReturns;
                command.presentation_only = true;
                let outcome = self.present_record(command).await;
                let outcome = self.record_presentation_outcome(&record, &outcome)?;
                if matches!(
                    outcome.state,
                    PresentationState::Applied | PresentationState::Presented
                ) {
                    offered += 1;
                }
            }
        }
        Ok(offered)
    }

    /// The local authority UI calls this synchronously after a manual edit.
    /// A manual edit transfers ownership and invalidates in-flight Agent replies.
    pub fn sync_user_group(
        &self,
        group_id: &str,
        name: &str,
        members: &[VibexSessionId],
        layout: &SessionGroupLayoutIntent,
        client_revision: u64,
    ) -> VibexResult<()> {
        let conn = self.open()?;
        let Some(record) = GroupPresentationRepository::get(&conn, group_id)? else {
            return Ok(());
        };
        if members.is_empty() {
            return self.remove_user_group(group_id);
        }
        let name = name.trim();
        if name.is_empty() || name.chars().count() > VIBEX_USE_TITLE_CHARS {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "group name is invalid",
            ));
        }
        self.validate_group_definition(&conn, None, &record.workspace_id, members, layout)?;
        if record.client_revision == Some(client_revision) {
            if record.name != name
                || record.member_session_ids != members
                || record.layout != *layout
            {
                return Err(group_revision_conflict());
            }
            if !record.created_by_caller {
                return Ok(());
            }
        }
        if !GroupPresentationRepository::sync_user(
            &conn,
            &record,
            name,
            members,
            layout,
            client_revision,
        )? {
            return Err(group_revision_conflict());
        }
        self.notify_progress();
        Ok(())
    }

    /// Removes only the saved presentation; sessions and tasks retain their
    /// independent lifecycle. Missing definitions are an idempotent success.
    pub fn remove_user_group(&self, group_id: &str) -> VibexResult<()> {
        GroupPresentationRepository::delete(&self.open()?, group_id)?;
        self.notify_progress();
        Ok(())
    }

    /// Settles executions whose prompt crossed the dispatch boundary and whose
    /// outcome can no longer be established.
    ///
    /// Only executions no watcher owns are touched: a task that is still active
    /// has a watcher that will settle it from real evidence, and marking those
    /// ambiguous would replace a fact with a guess.
    pub fn recover_ambiguous_executions(&self) -> VibexResult<usize> {
        let conn = self.open()?;
        let open = VibexUseExecutionRepository::list_open(&conn)?;
        let mut marked = 0;
        for execution in open {
            let submission =
                vibex_db::MessageSubmissionRepository::get(&conn, &execution.submission_id)?;
            let Some(submission) = submission else {
                continue;
            };
            if !matches!(
                submission.status,
                vibex_core::MessageSubmissionStatus::AboutToPrompt
                    | vibex_core::MessageSubmissionStatus::AmbiguousPromptDispatch
            ) {
                continue;
            }
            if let Some(task_ref) = execution.task_ref.as_ref()
                && let Some(task_id) = task_ref.task_id()
                && let Some(task) = AgentDelegationRepository::get(&conn, &task_id)?
                && task.phase().is_active()
            {
                continue;
            }
            let settled = vibex_db::mark_execution_ambiguous(
                &conn,
                &execution.id,
                use_codes::DISPATCH_AMBIGUOUS,
            )?;
            if let Some(settled) = settled {
                if let Some(task_ref) = settled.task_ref.as_ref()
                    && let Some(task_id) = task_ref.task_id()
                    && let Some(task) = AgentDelegationRepository::get(&conn, &task_id)?
                {
                    let _ = self.append_execution_event(
                        &conn,
                        &task,
                        DelegationTaskEventKind::ExecutionAmbiguous,
                        serde_json::json!({
                            "executionRef": settled.execution_ref.as_uri(),
                            "stopReason": "prompt_dispatch_ambiguous",
                        }),
                    );
                }
                marked += 1;
            }
        }
        Ok(marked)
    }

    /// Appends one task event with a deterministic id, so recovery re-announces
    /// a fact instead of duplicating it.
    fn append_execution_event(
        &self,
        conn: &DbConnection,
        task: &AgentDelegation,
        kind: DelegationTaskEventKind,
        payload: serde_json::Value,
    ) -> VibexResult<()> {
        let root = task
            .root_session_id
            .clone()
            .unwrap_or_else(|| task.parent_session_id.clone());
        let event_id = format!("event_{}_{}", kind.as_str(), task.id.as_str());
        VibexUseEventRepository::append(
            conn,
            &event_id,
            Some(&root),
            kind,
            Some(&task.id),
            task.child_session_id.as_ref(),
            task.revision,
            &payload,
        )?;
        Ok(())
    }

    /// The signal a bounded wait listens on.
    pub fn progress_signal(&self) -> Arc<Notify> {
        self.progress.clone()
    }

    pub fn authority(&self) -> &str {
        &self.authority
    }

    /// The live runtime option catalogue this service resolves against.
    pub fn runtime_option_catalog(&self) -> Arc<RuntimeOptionCatalogService> {
        self.runtime_catalog.clone()
    }

    pub fn activation_revision(&self) -> u64 {
        self.activation_revision.load(Ordering::Acquire)
    }

    /// Revokes every credential from the previous delivery activation.
    pub fn revoke_activation(&self) -> u64 {
        let revision = self.activation_revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.notify_progress();
        revision
    }

    fn open(&self) -> VibexResult<DbConnection> {
        let mut conn = open_database(&self.db_path)?;
        if !database_is_current(&conn)? {
            apply_migrations(&mut conn)?;
        }
        Ok(conn)
    }

    /// Runs a short read-only query against a reusable connection with a warm
    /// SQLite schema and statement cache, avoiding repeated cold opens on
    /// high-frequency sidebar tree refreshes. Reopens automatically if the
    /// database file is replaced on disk (e.g. restore) or a query errors.
    pub(super) fn with_read_connection<R>(
        &self,
        f: impl FnOnce(&DbConnection) -> VibexResult<R>,
    ) -> VibexResult<R> {
        let mut guard = self
            .read_connection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let current_identity = vibex_use_db_file_identity(&self.db_path);
        if guard
            .as_ref()
            .is_some_and(|cached| cached.file_identity != current_identity)
        {
            *guard = None;
        }
        if guard.is_none() {
            let conn = self.open()?;
            conn.set_prepared_statement_cache_capacity(64);
            let file_identity = vibex_use_db_file_identity(&self.db_path);
            *guard = Some(CachedVibexUseDbConnection {
                conn,
                file_identity,
            });
        }
        let cached = guard
            .as_ref()
            .expect("the VibexUseService read connection was opened just above");
        match f(&cached.conn) {
            Ok(value) => Ok(value),
            Err(error) => {
                *guard = None;
                Err(error)
            }
        }
    }

    fn notify_progress(&self) {
        self.progress.notify_waiters();
    }

    /// The durable send path, or a failure that says why it is unavailable.
    ///
    /// Failing closed matters here: an Agent must never be told a message was
    /// queued when this runtime has no durable coordinator to queue it into.
    fn require_coordinator(
        &self,
    ) -> VibexResult<Arc<vibex_agent::message_submission::MessageSubmissionCoordinator>> {
        self.manager
            .message_submission_coordinator()
            .ok_or_else(|| {
                VibexError::capability(
                    "message_submission_coordinator_unavailable",
                    "this runtime cannot accept durable messages",
                )
            })
    }

    // -----------------------------------------------------------------------
    // Scope
    // -----------------------------------------------------------------------

    fn actor_root(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
    ) -> VibexResult<VibexSessionId> {
        vibex_db::vibex_use_root_session(conn, &actor.session_id)
    }

    /// How the caller relates to one target session.
    ///
    /// A session the caller created — directly or through a task it started —
    /// is owned. A session it was handed is controlled. A session the user
    /// referenced is readable. Anything else stays invisible, and the caller is
    /// told "not found or not authorized" rather than learning that the session
    /// exists at all.
    fn resolve_scope(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        target: &VibexSessionId,
    ) -> VibexResult<VibexUseScope> {
        vibex_db::vibex_use_session_scope(conn, &actor.session_id, target)
    }

    fn require_readable(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        target: &VibexSessionId,
    ) -> VibexResult<VibexUseScope> {
        let scope = self.resolve_scope(conn, actor, target)?;
        if !scope.can_read_content() {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "that session is not visible to this caller",
            ));
        }
        Ok(scope)
    }

    fn require_writable(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        target: &VibexSessionId,
    ) -> VibexResult<VibexUseScope> {
        let scope = self.require_readable(conn, actor, target)?;
        if !scope.can_write() {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::SCOPE_DENIED,
                "this caller may read that session but not write to it",
            ));
        }
        Ok(scope)
    }

    // -----------------------------------------------------------------------
    // Capability
    // -----------------------------------------------------------------------

    pub fn capability(&self, actor: &VibexUseActor) -> VibexResult<VibexUseCapabilitySnapshot> {
        let conn = self.open()?;
        self.capability_on(&conn, actor)
    }

    fn capability_on(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
    ) -> VibexResult<VibexUseCapabilitySnapshot> {
        let parent = SessionRepository::get(conn, &actor.session_id)?.ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "session not found",
            )
        })?;
        let root_session_id = self.actor_root(conn, actor)?;
        let budget_policy = vibex_db::VibexUseBudgetRepository::policy(conn)?;
        let reported_tokens =
            vibex_db::VibexUseBudgetRepository::reported_tokens(conn, &root_session_id)?;
        let depth = vibex_db::vibex_use_delegation_depth(conn, &actor.session_id)?;
        let remaining_depth = budget_policy.max_depth.saturating_sub(depth);
        let active = vibex_db::count_active_executions_for_root(conn, &root_session_id)?;
        let remaining_executions = budget_policy.root_execution_limit.saturating_sub(active);
        let current_task = self.current_task_for_session(conn, &actor.session_id)?;
        let presentation = self.presentation_capability();
        // A cancel that is still being confirmed fences the whole subtree. The
        // catalogue omits the writing tools instead of advertising work that the
        // fence would refuse a moment later.
        let fenced = vibex_db::delegation_cancellation_fence(conn, &actor.session_id)?.is_some();
        let deadline_reached = match vibex_db::VibexUseBudgetRepository::check_session_deadline(
            conn,
            &actor.session_id,
            unix_timestamp_ms(),
        ) {
            Ok(()) => false,
            Err(error) if error.code == "vibex_use_task_deadline_exceeded" => true,
            Err(error) => return Err(error),
        };
        let tokens_reached = budget_policy
            .max_reported_tokens
            .zip(reported_tokens)
            .is_some_and(|(limit, total)| total >= limit);
        let bot_session_link =
            vibex_db::BotSessionRepository::get_by_session(conn, &actor.session_id)?;
        let bot_tools_available = bot_session_link.is_some();
        let bot_home_tools_available = match &bot_session_link {
            Some(link) if link.kind == vibex_core::BotSessionKind::Home && link.is_home => {
                vibex_db::BotRepository::get(conn, &link.bot_id)?.is_some_and(|bot| {
                    bot.archived_at_ms.is_none()
                        && bot.home_session_id.as_ref() == Some(&actor.session_id)
                })
            }
            _ => false,
        };
        let bot_peer_consult_tools_available = matches!(
            &bot_session_link,
            Some(link) if link.kind == vibex_core::BotSessionKind::PeerConsult
        );
        let mut capability = VibexUseCapabilitySnapshot {
            delivery: VibexUseDelivery::Mcp,
            delivery_reason: None,
            authority: self.authority.clone(),
            caller_session_ref: VibexUseRef::session(&actor.session_id),
            root_session_ref: VibexUseRef::session(&root_session_id),
            current_task_ref: current_task
                .as_ref()
                .map(|task| VibexUseRef::task(&task.id)),
            current_workspace_ref: VibexUseRef::workspace(parent.workspace_id.as_str()),
            catalog_revision: 0,
            activation_revision: actor.activation_revision.max(1),
            remaining_executions,
            max_depth: budget_policy.max_depth,
            budget_policy,
            reported_tokens,
            remaining_depth,
            can_delegate: remaining_depth > 0
                && remaining_executions > 0
                && !fenced
                && !deadline_reached
                && !tokens_reached,
            delegation_blocked_by: if fenced {
                Some(use_codes::TASK_CANCELLING.to_string())
            } else if deadline_reached {
                Some("vibex_use_task_deadline_exceeded".to_string())
            } else if tokens_reached {
                Some("vibex_use_token_budget_exceeded".to_string())
            } else {
                None
            },
            can_read_any_session: false,
            reactions_available: self.manager.message_reactions_enabled(),
            auto_session_title_available: self.manager.auto_session_title_enabled(),
            predicted_input_available: self.manager.predicted_input_enabled(),
            intelligent_ui_available: self.manager.intelligent_ui_mode().is_tier1_enabled(),
            intelligent_ui_html_available: self.manager.intelligent_ui_mode().is_tier2_enabled(),
            bot_tools_available,
            bot_home_tools_available,
            bot_peer_consult_tools_available,
            forge_tools_available: self.forge_tools_available_for_actor(conn, actor),
            remote_exec_available: false,
            remote_jobs_available: false,
            presentation,
            available_tools: Vec::new(),
        };
        if let Some(compute) = self.compute.get() {
            let (exec, jobs) = compute.availability(&actor.session_id);
            capability.remote_exec_available = exec && !Self::is_read_only_run(conn, actor)?;
            capability.remote_jobs_available = jobs;
        }
        capability.available_tools = vibex_core::vibex_use_tool_definitions(&capability)
            .into_iter()
            .map(|definition| definition.name)
            .collect();
        Ok(capability)
    }

    fn presentation_capability(&self) -> VibexUsePresentationCapability {
        let mut capability = self.presentation.capability();
        if !self.presentation.is_attached() {
            capability.available = false;
            capability.reason = Some(VibexUseUnavailableReason::NoShell);
            capability.supports_layout = false;
            capability.supports_focus = false;
        }
        capability.max_live_panes = capability.max_live_panes.min(VIBEX_USE_MAX_LIVE_PANES);
        capability.max_members = capability.max_members.min(VIBEX_USE_MAX_GROUP_MEMBERS);
        capability
    }

    fn current_task_for_session(
        &self,
        conn: &DbConnection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<AgentDelegation>> {
        Ok(vibex_db::list_delegations_for_child(conn, session_id)?
            .into_iter()
            .rfind(|task| !task.phase().is_terminal()))
    }

    fn pending_attention(
        &self,
        conn: &DbConnection,
        session_id: &VibexSessionId,
    ) -> Option<DelegationBlockedOn> {
        if let Ok(pending) = PermissionRepository::pending_for_session(conn, session_id)
            && let Some(request) = pending.first()
        {
            return Some(DelegationBlockedOn::Permission {
                request_id: request.id.as_str().to_string(),
            });
        }
        if let Ok(pending) = ElicitationRepository::pending_for_session(conn, session_id)
            && let Some(request) = pending.first()
        {
            return Some(DelegationBlockedOn::Question {
                request_id: request.id.as_str().to_string(),
            });
        }
        None
    }

    // -----------------------------------------------------------------------
    // Discovery
    // -----------------------------------------------------------------------

    async fn discover(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let mut capability = {
            let conn = self.open()?;
            self.capability_on(&conn, actor)?
        };
        let agent_filter = optional_string(arguments, "agentId", 256)
            .map(AgentId::parse)
            .transpose()?;
        let include_unavailable = optional_bool(arguments, "includeUnavailable", false);

        let catalog = self.runtime_catalog.list().await?;
        capability.catalog_revision = u64::try_from(catalog.revision).unwrap_or_default();
        // The catalogue is recomputed against the revision just observed, so a
        // caller that stores it knows exactly what it saw.
        capability.available_tools = vibex_core::vibex_use_tool_definitions(&capability)
            .into_iter()
            .map(|definition| definition.name)
            .collect();

        let options: Vec<VibexUseRuntimeOption> = catalog
            .options
            .iter()
            .filter(|option| {
                agent_filter
                    .as_ref()
                    .is_none_or(|agent_id| &option.selection.agent_id == agent_id)
            })
            .filter_map(|option| {
                let unavailable = runtime_option_unavailable(option);
                if unavailable.is_some() && !include_unavailable {
                    return None;
                }
                Some(runtime_option(option, unavailable))
            })
            .collect();
        // A catalogue can be long, so the option list pages like every other
        // list instead of growing without a bound the caller can plan around.
        let offset = cursor_offset(optional_string(arguments, "cursor", 64).as_deref());
        let max_items = bounded_usize(
            arguments,
            "maxItems",
            VIBEX_USE_DEFAULT_READ_ITEMS,
            VIBEX_USE_MAX_READ_ITEMS,
        );
        let has_more = options.len() > offset.saturating_add(max_items);
        let runtime_options: Vec<VibexUseRuntimeOption> =
            options.into_iter().skip(offset).take(max_items).collect();

        let (workspaces, groups) = {
            let conn = self.open()?;
            (
                self.workspace_options(&conn, actor, &capability)?,
                self.group_summaries(&conn, actor)?,
            )
        };
        let remote_instances = self.remote_discover_instances(actor, arguments).await?;
        serde_json::to_value(DiscoverResponse {
            capability,
            runtime_options,
            workspaces,
            groups,
            remote_instances,
            guidance: vec![
                "Use one idempotency key per task. Reuse a key to retry the same request; never to start different work.".to_string(),
                "A settled phase is not the result: read it with vibex_get_tasks and vibex_read_session, then accept it with vibex_finish_task.".to_string(),
                "A presentation failure never fails the task. Keep the group reference and retry the display later.".to_string(),
                format!(
                    "vibex_wait is bounded to {VIBEX_USE_MAX_WAIT_MS} ms; timeoutMs 0 returns an immediate snapshot, and a timeout is not a task failure."
                ),
            ],
            next_cursor: has_more.then(|| format!("offset:{}", offset + max_items)),
            has_more,
        })
        .map_err(internal_encode_error)
    }

    fn workspace_options(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        capability: &VibexUseCapabilitySnapshot,
    ) -> VibexResult<Vec<VibexUseWorkspaceOption>> {
        let caller_workspace = capability.current_workspace_ref.id.clone();
        let caller_bot = self.actor_bot(conn, &actor.session_id)?;
        let bot_home_workspaces: std::collections::HashSet<String> =
            vibex_db::BotRepository::list(conn, true)
                .unwrap_or_default()
                .into_iter()
                .map(|b| b.home_workspace_id.as_str().to_string())
                .collect();
        Ok(WorkspaceRepository::list(conn)?
            .into_iter()
            .filter(|(_, workspace)| {
                workspace.id.as_str() == caller_workspace
                    || !bot_home_workspaces.contains(workspace.id.as_str())
            })
            .map(|(project, workspace)| {
                let shareable = workspace.id.as_str() == caller_workspace
                    || caller_bot
                        .as_ref()
                        .is_some_and(|bot| bot.allowed_project_ids.contains(&project.id));
                VibexUseWorkspaceOption {
                    reference: VibexUseRef::workspace(workspace.id.as_str()),
                    project_id: project.id.as_str().to_string(),
                    label: workspace.root_path.clone(),
                    workspace_mode: workspace_mode_name(workspace.mode).to_string(),
                    shareable_with_caller: shareable,
                }
            })
            .collect())
    }

    // -----------------------------------------------------------------------
    // Session reads
    // -----------------------------------------------------------------------

    fn session_summary(
        &self,
        conn: &DbConnection,
        session: &AgentSession,
        scope: VibexUseScope,
    ) -> VibexResult<VibexUseSessionSummary> {
        let parent = SessionOwnershipRepository::parent_of(conn, &session.id)?;
        let created_by_delegation = parent.is_some();
        let children = SessionOwnershipRepository::child_count(conn, &session.id)?;
        let current_task = self.current_task_for_session(conn, &session.id)?;
        let attention = current_task
            .as_ref()
            .and_then(|task| task.blocked_on.clone())
            .or_else(|| self.pending_attention(conn, &session.id));
        let parent_session_ref = parent.map(|parent| VibexUseRef::session(&parent));
        Ok(VibexUseSessionSummary {
            session_ref: VibexUseRef::session(&session.id),
            title: session.title.clone(),
            state: agent_session_state_name(session.state).to_string(),
            scope,
            agent_id: Some(session.agent_id.clone()),
            workspace_ref: VibexUseRef::workspace(session.workspace_id.as_str()),
            project_id: session.project_id.as_str().to_string(),
            parent_session_ref,
            child_count: children,
            has_more_children: false,
            current_task_ref: current_task
                .as_ref()
                .map(|task| VibexUseRef::task(&task.id)),
            current_execution_ref: current_task
                .as_ref()
                .and_then(|task| task.current_execution_id.as_ref())
                .map(VibexUseRef::execution),
            blocked_on: attention,
            attention_count: usize::from(
                current_task
                    .as_ref()
                    .is_some_and(|task| task.blocked_on.is_some()),
            ),
            created_by_delegation,
            archived: session.archived_at_ms.is_some(),
            updated_at_ms: session.updated_at_ms,
        })
    }

    fn list_sessions(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let conn = self.open()?;
        let roots_only = optional_bool(arguments, "rootsOnly", false);
        let include_archived = optional_bool(arguments, "includeArchived", false);
        let max_items = bounded_usize(
            arguments,
            "maxItems",
            VIBEX_USE_DEFAULT_READ_ITEMS,
            VIBEX_USE_MAX_READ_ITEMS,
        );
        let offset = cursor_offset(optional_string(arguments, "cursor", 128).as_deref());
        let parent =
            parse_optional_ref(arguments, "parentSessionRef", VibexUseResourceKind::Session)?
                .map(|reference| session_reference(&reference))
                .transpose()?;

        let sessions: Vec<AgentSession> = match parent.as_ref() {
            Some(parent) => {
                self.require_readable(&conn, actor, parent)?;
                let mut sessions = Vec::new();
                for child_id in SessionOwnershipRepository::child_ids(&conn, parent)? {
                    if let Some(session) = SessionRepository::get(&conn, &child_id)? {
                        sessions.push(session);
                    }
                }
                sessions
            }
            None if roots_only => SessionRepository::list_root_sessions(&conn, include_archived)?,
            None => {
                // Even without `roots_only`, a caller receives only sessions it
                // may read: its own subtree plus anything explicitly shared.
                let mut visible = Vec::new();
                for session in SessionRepository::list(&conn, include_archived)? {
                    if self
                        .resolve_scope(&conn, actor, &session.id)?
                        .can_read_content()
                    {
                        visible.push(session);
                    }
                }
                visible
            }
        };

        let sessions = sessions
            .into_iter()
            .filter_map(
                |session| match self.resolve_scope(&conn, actor, &session.id) {
                    Ok(scope) if scope.can_read_content() => Some(Ok(session)),
                    Ok(_) => None,
                    Err(error) => Some(Err(error)),
                },
            )
            .collect::<VibexResult<Vec<_>>>()?;

        let page: Vec<&AgentSession> = sessions.iter().skip(offset).take(max_items).collect();
        let mut summaries = Vec::new();
        for session in &page {
            let scope = self.resolve_scope(&conn, actor, &session.id)?;
            summaries.push(self.session_summary(&conn, session, scope)?);
        }
        let consumed = offset + page.len();
        let has_more = sessions.len() > consumed;
        serde_json::to_value(SessionListPage {
            sessions: summaries,
            next_cursor: has_more.then(|| format!("offset:{consumed}")),
            has_more,
        })
        .map_err(internal_encode_error)
    }

    async fn get_session(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let session_ref = parse_ref(arguments, "sessionRef", VibexUseResourceKind::Session)?;
        if let Some(instance_id) = session_ref.instance_id.clone() {
            return self
                .remote_get_session(actor, session_ref, instance_id)
                .await;
        }
        let conn = self.open()?;
        let session_id = session_reference(&session_ref)?;
        let scope = self.require_readable(&conn, actor, &session_id)?;
        let session = SessionRepository::get(&conn, &session_id)?.ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "session not found",
            )
        })?;
        let summary = self.session_summary(&conn, &session, scope)?;
        let mut value = serde_json::to_value(&summary).map_err(internal_encode_error)?;
        let tasks: VibexResult<Vec<DelegationTaskView>> =
            vibex_db::list_delegations_for_child(&conn, &session_id)?
                .iter()
                .map(|task| self.task_view(&conn, task))
                .collect();
        let runtime_state = AgentSessionRuntimeRepository::get_runtime_state(&conn, &session_id)?;
        drop(conn);
        let supports_native_steering = self
            .manager
            .native_steering_supported(&session_id)
            .await
            .unwrap_or(false);
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "tasks".to_string(),
                serde_json::to_value(tasks?).map_err(internal_encode_error)?,
            );
            object.insert(
                "supportsNativeSteering".to_string(),
                serde_json::Value::Bool(supports_native_steering),
            );
            object.insert(
                "desiredRuntime".to_string(),
                runtime_state
                    .as_ref()
                    .and_then(|state| state.desired_runtime_selection.clone())
                    .map(|selection| {
                        serde_json::to_value(delegation_runtime_summary(&selection))
                            .unwrap_or(serde_json::Value::Null)
                    })
                    .unwrap_or(serde_json::Value::Null),
            );
            object.insert(
                "effectiveRuntime".to_string(),
                runtime_state
                    .and_then(|state| state.effective_runtime_selection)
                    .map(|selection| {
                        serde_json::to_value(delegation_runtime_summary(&selection))
                            .unwrap_or(serde_json::Value::Null)
                    })
                    .unwrap_or(serde_json::Value::Null),
            );
        }
        Ok(value)
    }

    async fn read_session(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let session_ref = parse_ref(arguments, "sessionRef", VibexUseResourceKind::Session)?;
        if let Some(instance_id) = session_ref.instance_id.clone() {
            return self
                .remote_read_session(actor, session_ref, instance_id, arguments)
                .await;
        }
        let conn = self.open()?;
        let session_id = session_reference(&session_ref)?;
        self.require_readable(&conn, actor, &session_id)?;
        let cursor = parse_read_cursor(&conn, arguments, &session_ref)?;
        let page = self.session_read_page(&conn, &session_ref, cursor, arguments)?;
        serde_json::to_value(page).map_err(internal_encode_error)
    }

    /// Searches one readable session. The same read grant that admits
    /// `vibex_read_session` admits this, and hits carry only the text a read
    /// would return.
    fn search_session(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let conn = self.open()?;
        let session_ref = parse_ref(arguments, "sessionRef", VibexUseResourceKind::Session)?;
        let session_id = session_reference(&session_ref)?;
        self.require_readable(&conn, actor, &session_id)?;
        let page = read::session_search(&conn, &session_ref, arguments)?;
        serde_json::to_value(page).map_err(internal_encode_error)
    }

    /// Builds one bounded page of product-visible session content.
    ///
    /// Raw provider logs, credentials and private authentication paths never
    /// travel here. What is returned is what the product already shows, cut on
    /// character boundaries with the cut reported.
    fn session_read_page(
        &self,
        conn: &DbConnection,
        session_ref: &VibexUseRef,
        cursor: SessionReadCursor,
        arguments: &serde_json::Value,
    ) -> VibexResult<SessionReadPage> {
        read::session_read_page(conn, session_ref, cursor, arguments)
    }

    // -----------------------------------------------------------------------
    // Operations
    // -----------------------------------------------------------------------

    /// Reserves one write request under its caller key.
    ///
    /// A retry with the same key and the same payload resolves to the original
    /// operation. A different payload under the same key is refused rather than
    /// silently reusing somebody else's work.
    fn reserve_operation(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        tool: VibexUseTool,
        caller_key: &str,
        fingerprint: &str,
        arguments: &serde_json::Value,
    ) -> VibexResult<(VibexUseOperation, bool)> {
        if caller_key.trim().is_empty()
            || caller_key.chars().count() > VIBEX_USE_IDEMPOTENCY_KEY_CHARS
        {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("idempotencyKey must be 1..={VIBEX_USE_IDEMPOTENCY_KEY_CHARS} characters"),
            ));
        }
        let operation = VibexUseOperation {
            id: VibexOperationId::new(),
            operation_ref: VibexUseRef::new(VibexUseResourceKind::Operation, ""),
            authority: actor.authority.clone(),
            actor_key: actor.session_id.as_str().to_string(),
            tool: tool.name().to_string(),
            caller_key: caller_key.to_string(),
            payload_fingerprint: fingerprint.to_string(),
            state: VibexUseOperationState::Accepted,
            error_code: None,
            error_message: None,
            retryable: false,
            resources: Vec::new(),
            checkpoint: BTreeMap::from([(
                "request".to_string(),
                serde_json::to_string(arguments).map_err(internal_encode_error)?,
            )]),
            created_at_ms: unix_timestamp_ms(),
            updated_at_ms: unix_timestamp_ms(),
        };
        let operation = VibexUseOperation {
            operation_ref: VibexUseRef::operation(&operation.id),
            ..operation
        };
        match VibexUseOperationRepository::reserve(conn, &operation, caller_key)? {
            VibexUseOperationReservation::Claimed(operation) => Ok((operation, true)),
            VibexUseOperationReservation::Existing(operation) => {
                let resume = !operation.state.is_terminal()
                    || operation.retryable
                    || tool == VibexUseTool::PresentGroup;
                Ok((operation, resume))
            }
            VibexUseOperationReservation::Conflict(existing) => Err(VibexError::conflict(
                use_codes::IDEMPOTENCY_PAYLOAD_CONFLICT,
                "this idempotency key was already used for a different request",
            )
            .with_diagnostic("operationRef", existing.operation_ref.as_uri())),
        }
    }

    fn record_operation_resource(
        &self,
        conn: &DbConnection,
        operation: &VibexUseOperation,
        kind: &str,
        reference: VibexUseRef,
    ) -> VibexResult<()> {
        VibexUseOperationRepository::append_resource(
            conn,
            &operation.id,
            &VibexUseOperationResource {
                kind: kind.to_string(),
                reference,
            },
        )?
        .ok_or_else(|| {
            VibexError::storage("vibex_use_operation_missing", "operation disappeared")
        })?;
        Ok(())
    }

    fn settle_operation(
        &self,
        conn: &DbConnection,
        operation: &VibexUseOperation,
        state: VibexUseOperationState,
        error: Option<&VibexError>,
    ) -> VibexResult<()> {
        VibexUseOperationRepository::update_state(
            conn,
            &operation.id,
            state,
            error.map(|error| error.code.as_str()),
            error.map(|error| error.message.as_str()),
            error.is_some_and(|error| error.category == ErrorCategory::Conflict),
        )?
        .ok_or_else(|| {
            VibexError::storage("vibex_use_operation_missing", "operation disappeared")
        })?;
        Ok(())
    }

    /// Renders the durable resources of an accepted operation.
    ///
    /// A retry must never start a second team, so it answers with what the
    /// first request already produced.
    fn operation_view(
        &self,
        conn: &DbConnection,
        operation: &VibexUseOperation,
    ) -> VibexResult<serde_json::Value> {
        let stored = VibexUseOperationRepository::get(conn, &operation.id)?
            .unwrap_or_else(|| operation.clone());
        let stored = self.refresh_cancel_operation(conn, stored)?;
        let operation = &stored;
        let actor = VibexUseActor::new(
            operation.authority.clone(),
            VibexSessionId::parse(&operation.actor_key)?,
            self.activation_revision(),
        );
        let mut tasks = Vec::new();
        let mut sessions = Vec::new();
        let mut groups = Vec::new();
        let mut executions = Vec::new();
        let mut submissions = Vec::new();
        for resource in &operation.resources {
            match resource.reference.kind {
                VibexUseResourceKind::Task => {
                    if let Some(task_id) = resource.reference.task_id()
                        && let Some(task) = AgentDelegationRepository::get(conn, &task_id)?
                        && self
                            .require_readable(
                                conn,
                                &actor,
                                task.child_session_id
                                    .as_ref()
                                    .unwrap_or(&task.parent_session_id),
                            )
                            .is_ok()
                    {
                        tasks.push(self.task_view(conn, &task)?);
                    }
                }
                VibexUseResourceKind::Session => sessions.push(resource.reference.as_uri()),
                VibexUseResourceKind::Group => groups.push(resource.reference.as_uri()),
                VibexUseResourceKind::Execution => {
                    executions.push(resource.reference.as_uri());
                    // A retried send has to answer with the submission the first
                    // call enqueued: "return the original submission" is the
                    // promise that makes the retry safe, and an execution ref
                    // alone does not let the caller watch it.
                    if let Some(execution_id) = resource.reference.execution_id()
                        && let Some(execution) =
                            VibexUseExecutionRepository::get(conn, &execution_id)?
                    {
                        submissions.push(execution.submission_id);
                    }
                }
                _ => {}
            }
        }
        let mut value = serde_json::json!({
            "operationRef": operation.operation_ref.as_uri(),
            "state": operation.state,
            "tool": operation.tool,
            "authority": operation.authority,
            "tasks": tasks,
            "sessionRefs": sessions,
            "groupRefs": groups,
            "executionRefs": executions,
            "submissionIds": submissions,
            "errorCode": operation.error_code,
            "errorMessage": operation.error_message,
            "retryable": operation.retryable,
            "replayed": true,
        });
        if let Some(response) = operation.checkpoint.get("response")
            && let Ok(serde_json::Value::Object(response)) = serde_json::from_str(response)
            && let Some(object) = value.as_object_mut()
        {
            for (key, value) in response {
                object.entry(key).or_insert(value);
            }
        }
        if operation.tool == VibexUseTool::CancelTask.name() {
            value["cancelled"] = serde_json::json!(
                operation.state == VibexUseOperationState::Succeeded
                    && operation
                        .checkpoint
                        .get("cancellation_noop")
                        .map(String::as_str)
                        != Some("true")
                    && !tasks.is_empty()
            );
        }
        Ok(value)
    }

    fn get_operation(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let conn = self.open()?;
        let operation =
            match parse_optional_ref(arguments, "operationRef", VibexUseResourceKind::Operation)? {
                Some(reference) => {
                    let operation_id = reference.operation_id().ok_or_else(|| {
                        VibexError::validation(
                            use_codes::REQUEST_INVALID,
                            "operationRef is invalid",
                        )
                    })?;
                    VibexUseOperationRepository::get(&conn, &operation_id)?
                }
                None => {
                    let tool_name = required_string(arguments, "tool", 64)?;
                    let tool = VibexUseTool::parse(&tool_name).ok_or_else(|| {
                        VibexError::validation(
                            use_codes::REQUEST_INVALID,
                            "tool is not a Vibex-use tool",
                        )
                    })?;
                    let caller_key = required_string(
                        arguments,
                        "idempotencyKey",
                        VIBEX_USE_IDEMPOTENCY_KEY_CHARS,
                    )?;
                    VibexUseOperationRepository::get_by_key(
                        &conn,
                        &actor.key(),
                        tool.name(),
                        &caller_key,
                    )?
                }
            };
        let operation = operation.ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "operation not found",
            )
        })?;
        if operation.actor_key != actor.session_id.as_str()
            || operation.authority != actor.authority
        {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "operation not found",
            ));
        }
        self.operation_view(&conn, &operation)
    }

    // -----------------------------------------------------------------------
    // Task projection
    // -----------------------------------------------------------------------

    fn task_view(
        &self,
        conn: &DbConnection,
        task: &AgentDelegation,
    ) -> VibexResult<DelegationTaskView> {
        let root = task
            .root_session_id
            .clone()
            .unwrap_or_else(|| task.parent_session_id.clone());
        let result_refs = VibexUseExecutionRepository::list_for_task(conn, &task.id)?
            .into_iter()
            .filter(DelegationExecution::is_settled)
            .map(|execution| execution.result_ref())
            .collect();
        Ok(DelegationTaskView {
            task_ref: VibexUseRef::task(&task.id),
            session_ref: task.child_session_id.as_ref().map(VibexUseRef::session),
            parent_session_ref: VibexUseRef::session(&task.parent_session_id),
            root_session_ref: VibexUseRef::session(&root),
            title: task.title.clone(),
            task_summary: task.task_summary.clone(),
            phase: task.phase(),
            legacy_status: legacy_status_name(task.status).to_string(),
            ownership_kind: task.ownership_kind,
            completion_policy: task.completion_policy,
            parent_task_ref: None,
            follows_task_ref: task.follows_task_id.as_ref().map(VibexUseRef::task),
            blocked_on: task.blocked_on.clone(),
            current_execution_ref: task
                .current_execution_id
                .as_ref()
                .map(VibexUseRef::execution),
            result_refs,
            acceptance_criteria: task.acceptance_criteria.clone(),
            requested_runtime: task.requested_runtime.clone(),
            effective_runtime: task.effective_runtime.clone(),
            error_code: task.error_code.clone(),
            revision: task.revision,
            created_at_ms: task.created_at_ms,
            updated_at_ms: task.updated_at_ms,
            completed_at_ms: task.completed_at_ms,
            cancellation_requested_at_ms: task.cancellation_requested_at_ms,
        })
    }

    fn get_tasks(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let conn = self.open()?;
        let include_finished = optional_bool(arguments, "includeFinished", false);
        let include_team = optional_bool(arguments, "includeTeam", false);
        let mut tasks: Vec<AgentDelegation> = Vec::new();
        let mut explicit_remote_refs: Vec<VibexUseRef> = Vec::new();
        let has_explicit_refs = arguments
            .get("taskRefs")
            .and_then(serde_json::Value::as_array)
            .is_some();
        if let Some(list) = arguments
            .get("taskRefs")
            .and_then(serde_json::Value::as_array)
        {
            if list.len() > VIBEX_USE_MAX_BATCH_REFS {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!("at most {VIBEX_USE_MAX_BATCH_REFS} task references are accepted"),
                ));
            }
            for entry in list {
                let raw = entry.as_str().ok_or_else(|| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "taskRefs entries must be strings",
                    )
                })?;
                let reference = VibexUseRef::parse(raw).ok_or_else(|| {
                    VibexError::validation(use_codes::REQUEST_INVALID, "taskRefs entry is invalid")
                })?;
                if reference.is_remote() {
                    if reference.kind != VibexUseResourceKind::Task {
                        return Err(VibexError::validation(
                            use_codes::REQUEST_INVALID,
                            "taskRefs entry is not a task",
                        ));
                    }
                    explicit_remote_refs.push(reference);
                    continue;
                }
                let task_id = reference.task_id().ok_or_else(|| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "taskRefs entry is not a task",
                    )
                })?;
                let Some(task) = AgentDelegationRepository::get(&conn, &task_id)? else {
                    continue;
                };
                self.require_readable(
                    &conn,
                    actor,
                    task.child_session_id
                        .as_ref()
                        .unwrap_or(&task.parent_session_id),
                )?;
                tasks.push(task);
            }
        } else {
            let root = self.actor_root(&conn, actor)?;
            tasks = vibex_db::list_delegations_for_root(&conn, &root, include_finished)?;
        }
        // `includeTeam` widens an explicit list into the whole team instead of
        // replacing it, so a caller can ask about two tasks and still see what
        // else its own team is running.
        if include_team && has_explicit_refs {
            let root = self.actor_root(&conn, actor)?;
            for task in vibex_db::list_delegations_for_root(&conn, &root, include_finished)? {
                if !tasks.iter().any(|known| known.id == task.id) {
                    tasks.push(task);
                }
            }
        }
        let mut views = Vec::new();
        for task in tasks
            .iter()
            .filter(|task| include_finished || !task.phase().is_terminal())
        {
            if !self
                .resolve_scope(
                    &conn,
                    actor,
                    task.child_session_id
                        .as_ref()
                        .unwrap_or(&task.parent_session_id),
                )?
                .can_read_content()
            {
                continue;
            }
            views.push(self.task_view(&conn, task)?);
        }
        if !has_explicit_refs || include_team || !explicit_remote_refs.is_empty() {
            let filter_refs: &[VibexUseRef] = if has_explicit_refs && !include_team {
                &explicit_remote_refs
            } else {
                &[]
            };
            views.extend(self.remote_task_views(&conn, actor, filter_refs, include_finished)?);
        }
        // A long-lived root can accumulate far more tasks than one page. The
        // order is stable, so an offset cursor continues exactly where the
        // previous page stopped.
        let offset = cursor_offset(optional_string(arguments, "cursor", 64).as_deref());
        let max_items = bounded_usize(
            arguments,
            "maxItems",
            VIBEX_USE_DEFAULT_READ_ITEMS,
            VIBEX_USE_MAX_READ_ITEMS,
        );
        let has_more = views.len() > offset.saturating_add(max_items);
        let tasks: Vec<DelegationTaskView> =
            views.into_iter().skip(offset).take(max_items).collect();
        serde_json::to_value(TaskListPage {
            tasks,
            next_cursor: has_more.then(|| format!("offset:{}", offset + max_items)),
            has_more,
        })
        .map_err(internal_encode_error)
    }

    // -----------------------------------------------------------------------
    // create_session
    // -----------------------------------------------------------------------

    async fn create_session(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        if let Some(instance_id) = remote::extract_remote_instance_for_create_session(arguments)? {
            return self
                .remote_create_session(actor, arguments, instance_id)
                .await;
        }
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        // `selectionRef` is read by `resolve_selection` straight off the
        // arguments; the workspace is the only other reference this tool
        // resolves itself.
        let workspace_ref = optional_string(arguments, "workspaceRef", 512);
        let workspace_mode_arg = optional_string(arguments, "workspaceMode", 32);
        let title = optional_string(arguments, "title", VIBEX_USE_TITLE_CHARS);
        let first_message = optional_string(arguments, "firstMessage", 64 * 1024);
        let fingerprint = arguments_fingerprint(arguments);
        let (operation, claimed) = {
            let conn = self.open()?;
            self.reserve_operation(
                &conn,
                actor,
                VibexUseTool::CreateSession,
                &caller_key,
                &fingerprint,
                arguments,
            )?
        };
        if !claimed {
            let conn = self.open()?;
            return self.operation_view(&conn, &operation);
        }
        let (workspace, caller_bot) = {
            let conn = self.open()?;
            let capability = self.capability_on(&conn, actor)?;
            if !capability.can_delegate {
                let error = budget_error(&capability);
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
            let base_workspace =
                match self.resolve_workspace(&conn, actor, workspace_ref.as_deref(), &capability) {
                    Ok(ws) => ws,
                    Err(error) => {
                        self.settle_operation(
                            &conn,
                            &operation,
                            VibexUseOperationState::Failed,
                            Some(&error),
                        )?;
                        return Err(error);
                    }
                };
            if let Err(error) =
                self.enforce_bot_code_mutation_authority(&conn, actor, "create a new session")
            {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
            if let Err(error) = self.enforce_bot_project_scope(
                &conn,
                actor,
                &base_workspace.id,
                &base_workspace.project_id,
                "create sessions",
            ) {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
            match self.prepare_target_workspace_for_new_session(
                &conn,
                actor,
                &operation,
                base_workspace,
                workspace_mode_arg.as_deref(),
                title.as_deref(),
            ) {
                Ok(pair) => pair,
                Err(error) => {
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
            }
        };
        // A new session is a child of the caller in the permission sense too.
        // Handing it the product default instead of the parent's own safety
        // would let a strictly restricted Agent open a looser sibling and do
        // the work it was just denied.
        let parent_safety = {
            let conn = self.open()?;
            SessionRepository::get(&conn, &actor.session_id)?
                .ok_or_else(|| {
                    VibexError::new(
                        ErrorCategory::Permission,
                        use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                        "session not found",
                    )
                })?
                .safety
        };
        // Creating a session is the other way an Agent starts a child runtime,
        // so it answers to the same user-facing promise: the collaborator and
        // configuration the composer showed is the one this session runs.
        let selection = self
            .operation_selection(&operation, actor, arguments, true)
            .await?;
        // A session created with a first message takes the same declared
        // context a delegation would: creating a session and delegating work
        // are one workflow with one context rule, not two.
        let context_refs = {
            let conn = self.open()?;
            match self.operation_context(&conn, &operation, actor, arguments) {
                Ok(context_refs) => context_refs,
                Err(error) => {
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
            }
        };
        let session_id = self.operation_session_id(&operation)?;
        let existing = SessionRepository::get(&self.open()?, &session_id)?;
        let session_was_created = existing.is_none();
        let session = if let Some(existing) = existing {
            Ok(existing)
        } else {
            self.manager
                .create_owned_session_with_id(
                    CreateAgentSessionRequest {
                        session_id: None,
                        defer_runtime_materialization: false,
                        runtime: selection.clone(),
                        workspace_root: workspace.root_path.clone(),
                        workspace_mode: workspace.mode,
                        title: Some(title.unwrap_or_else(|| "New Agent session".to_string())),
                        safety: Some(parent_safety),
                        tools: Default::default(),
                        side_chat_parent_session_id: None,
                    },
                    session_id.clone(),
                )
                .await
        };
        let session = match session {
            Ok(session) => session,
            Err(error) => {
                let conn = self.open()?;
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };
        let created_managed_record = {
            let conn = self.open()?;
            let record = if let Some(bot) = caller_bot
                .as_ref()
                .filter(|b| session.workspace_id != b.home_workspace_id)
            {
                let now_ms = unix_timestamp_ms();
                let record = vibex_core::BotManagedSessionRecord {
                    bot_id: bot.id.clone(),
                    session_id: session.id.clone(),
                    project_id: session.project_id.clone(),
                    workspace_id: session.workspace_id.clone(),
                    origin: vibex_core::BotManagedSessionOrigin::Created,
                    state: vibex_core::BotManagedSessionState::Controlled,
                    keep_open: false,
                    item_id: None,
                    note: None,
                    created_at_ms: now_ms,
                    updated_at_ms: now_ms,
                };
                vibex_db::BotManagedSessionRepository::upsert(&conn, &record)?;
                Some(record)
            } else {
                // A session an Agent created belongs under the Agent's session in
                // the ownership tree. It is not a task, so no task row is written.
                SessionOwnershipRepository::upsert(&conn, &session.id, &actor.session_id, None)?;
                None
            };
            self.record_operation_resource(
                &conn,
                &operation,
                "session",
                VibexUseRef::session(&session.id),
            )?;
            record
        };
        if let Some(record) = created_managed_record
            && let Some(bots) = self.bots.get()
        {
            bots.notify_managed_session(record);
        }
        // Announced only now that the edge is committed: a client that hears
        // about the child before its parent is known reads the row as a root of
        // its own. A session that already existed was announced when created.
        if session_was_created {
            self.manager.announce_created_session(&session);
        }

        let mut execution_ref = None;
        if let Some(text) = first_message {
            let (prompt_context, actor_bot_id, actor_bot_name) = {
                let conn = self.open()?;
                let prompt_context =
                    self.operation_prompt_context(&conn, &operation, &context_refs)?;
                let (bot_id, bot_name) = self.actor_bot_attribution(&conn, &actor.session_id);
                (prompt_context, bot_id, bot_name)
            };
            let message_key = format!("vibex-use:{}:first", operation.id.as_str());
            let submission_id =
                match self
                    .require_coordinator()?
                    .prepare_submission(SendAgentMessageRequest {
                        mentions: Vec::new(),
                        session_id: session.id.clone(),
                        message_idempotency_key: message_key.clone(),
                        desired_runtime: selection.clone(),
                        text,
                        attachments: Vec::new(),
                        reasoning_effort: selection.reasoning_effort.clone(),
                        correlation_id: None,
                        delivery: UserMessageDelivery::Prompt,
                        prompt_context,
                        // The authority fills this in; the caller cannot.
                        provenance: vibex_core::MessageProvenance::DelegatedInput {
                            actor_session_ref: VibexUseRef::session(&actor.session_id),
                            task_ref: None,
                            operation_ref: operation.operation_ref.clone(),
                            actor_bot_id,
                            actor_bot_name,
                        },
                    }) {
                    Ok(submission_id) => submission_id,
                    Err(error) => {
                        let conn = self.open()?;
                        self.settle_operation(
                            &conn,
                            &operation,
                            VibexUseOperationState::Failed,
                            Some(&error),
                        )?;
                        return Err(error);
                    }
                };
            let conn = self.open()?;
            let execution = self.accepted_execution(&conn, &submission_id)?;
            execution_ref = Some(execution.execution_ref);
        }
        {
            let conn = self.open()?;
            self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;
        }
        self.notify_progress();
        Ok(serde_json::json!({
            "status": "accepted",
            "sessionRef": VibexUseRef::session(&session.id).as_uri(),
            "workspaceRef": VibexUseRef::workspace(session.workspace_id.as_str()).as_uri(),
            "operationRef": operation.operation_ref.as_uri(),
            "executionRef": execution_ref.map(|reference| reference.as_uri()),
            "effectiveTarget": serde_json::to_value(delegation_runtime_summary(&selection))
                .map_err(internal_encode_error)?,
        }))
    }

    // -----------------------------------------------------------------------
    // archive_session / unarchive_session
    // -----------------------------------------------------------------------

    async fn archive_session(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let reference = parse_ref(arguments, "sessionRef", VibexUseResourceKind::Session)?;
        let session_id = session_reference(&reference)?;
        if session_id == actor.session_id {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "a session cannot archive itself",
            ));
        }

        let already_archived = {
            let conn = self.open()?;
            let scope = self.resolve_scope(&conn, actor, &session_id)?;
            if !scope.can_read_content() {
                return Err(VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "that session is not visible to this caller",
                ));
            }
            if scope != VibexUseScope::Owned {
                return Err(VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::SCOPE_DENIED,
                    "only owned child sessions may be archived",
                ));
            }
            let session = SessionRepository::get(&conn, &session_id)?.ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "that session is not visible to this caller",
                )
            })?;
            if session.state == AgentSessionState::Closed {
                return Err(VibexError::conflict(
                    "session_closed",
                    "cannot archive a closed session",
                )
                .with_diagnostic("state", agent_session_state_name(session.state)));
            }
            let has_active_execution =
                vibex_db::VibexUseInterruptRepository::current_execution(&conn, &session_id)?
                    .is_some();
            if matches!(
                session.state,
                AgentSessionState::Initializing
                    | AgentSessionState::Running
                    | AgentSessionState::NeedsInput
            ) || has_active_execution
            {
                return Err(VibexError::conflict(
                    "session_running",
                    "cannot archive a running or initializing session; interrupt or cancel its active task first",
                )
                .with_diagnostic("state", agent_session_state_name(session.state)));
            }
            session.archived_at_ms.is_some() || session.state == AgentSessionState::Archived
        };

        if !already_archived {
            self.manager.archive_session(&session_id).await?;
            self.notify_progress();
        }
        Ok(serde_json::json!({
            "sessionRef": VibexUseRef::session(&session_id).as_uri(),
            "archived": true,
            "alreadyArchived": already_archived,
        }))
    }

    async fn unarchive_session(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let reference = parse_ref(arguments, "sessionRef", VibexUseResourceKind::Session)?;
        let session_id = session_reference(&reference)?;
        if session_id == actor.session_id {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "a session cannot unarchive itself",
            ));
        }

        let was_archived = {
            let conn = self.open()?;
            let scope = self.resolve_scope(&conn, actor, &session_id)?;
            if !scope.can_read_content() {
                return Err(VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "that session is not visible to this caller",
                ));
            }
            if scope != VibexUseScope::Owned {
                return Err(VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::SCOPE_DENIED,
                    "only owned child sessions may be unarchived",
                ));
            }
            let session = SessionRepository::get(&conn, &session_id)?.ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "that session is not visible to this caller",
                )
            })?;
            if session.state == AgentSessionState::Closed {
                return Err(VibexError::conflict(
                    "session_closed",
                    "cannot unarchive a closed session",
                )
                .with_diagnostic("state", agent_session_state_name(session.state)));
            }
            session.archived_at_ms.is_some() || session.state == AgentSessionState::Archived
        };

        if was_archived {
            self.manager.unarchive_session(&session_id).await?;
            self.notify_progress();
        }
        Ok(serde_json::json!({
            "sessionRef": VibexUseRef::session(&session_id).as_uri(),
            "archived": false,
            "alreadyActive": !was_archived,
        }))
    }

    // -----------------------------------------------------------------------
    // delegate
    // -----------------------------------------------------------------------

    async fn delegate(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        if let Some(instance_id) = remote::extract_remote_instance_for_delegate(arguments)? {
            return self.remote_delegate(actor, arguments, instance_id).await;
        }
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let task_object = arguments.get("task").cloned().unwrap_or_default();
        let prompt = required_string(&task_object, "prompt", 64 * 1024)?;
        let attachments: Vec<vibex_core::MessageAttachment> = arguments
            .get("attachments")
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()
            .map_err(|_| {
                VibexError::validation(use_codes::REQUEST_INVALID, "attachments are invalid")
            })?
            .unwrap_or_default();
        let title = optional_string(&task_object, "title", VIBEX_USE_TITLE_CHARS)
            .unwrap_or_else(|| "Delegated task".to_string());
        let criteria = string_array(&task_object, "acceptanceCriteria", 16, 512);
        let completion_policy =
            match optional_string(&task_object, "completionPolicy", 32).as_deref() {
                Some("single_turn_legacy") => DelegationCompletionPolicy::SingleTurnLegacy,
                _ => DelegationCompletionPolicy::OwnerReview,
            };
        // Target, session kind, task policy, context window and acceptance
        // criteria all change what the request does; the whole payload is
        // fingerprinted so none of them can silently reuse an earlier task.
        let fingerprint = arguments_fingerprint(arguments);

        let conn = self.open()?;
        let (operation, claimed) = self.reserve_operation(
            &conn,
            actor,
            VibexUseTool::Delegate,
            &caller_key,
            &fingerprint,
            arguments,
        )?;
        if !claimed {
            return self.operation_view(&conn, &operation);
        }
        let capability = self.capability_on(&conn, actor)?;
        let reserved_task = AgentDelegationRepository::get_by_parent_and_idempotency(
            &conn,
            &actor.session_id,
            &format!("{}:{}", operation.id.as_str(), caller_key),
        )?;
        if !capability.can_delegate && reserved_task.is_none() {
            let error = budget_error(&capability);
            self.settle_operation(
                &conn,
                &operation,
                VibexUseOperationState::Failed,
                Some(&error),
            )?;
            return Err(error);
        }
        let selection = match self
            .operation_selection(&operation, actor, arguments, true)
            .await
        {
            Ok(selection) => selection,
            Err(error) => {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };
        let context_refs = match self.operation_context(&conn, &operation, actor, arguments) {
            Ok(context_refs) => context_refs,
            Err(error) => {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };
        let follows_task_id =
            parse_optional_ref(arguments, "followsTaskRef", VibexUseResourceKind::Task)?
                .map(|reference| {
                    reference.task_id().ok_or_else(|| {
                        VibexError::validation(
                            use_codes::REQUEST_INVALID,
                            "followsTaskRef is invalid",
                        )
                    })
                })
                .transpose()?;
        // Following is the documented way to continue finished work: the old
        // task stays an immutable record, and only a task that actually ended
        // can be followed. Following a running task would create two owners
        // for one outcome.
        if let Some(follows) = follows_task_id.as_ref() {
            let followed = AgentDelegationRepository::get(&conn, follows)?.ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "followsTaskRef does not reference a task of this authority",
                )
            })?;
            if !followed.phase().is_terminal() {
                return Err(VibexError::conflict(
                    use_codes::REQUEST_INVALID,
                    "the task being followed has not finished yet; continue it instead",
                )
                .with_diagnostic("phase", followed.phase().as_str()));
            }
            let scope = match followed.child_session_id.as_ref() {
                Some(child) => self.require_readable(&conn, actor, child).map(|_| ()),
                None => self
                    .require_readable(&conn, actor, &followed.parent_session_id)
                    .map(|_| ()),
            };
            if let Err(error) = scope {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        }

        let session_spec = arguments.get("session").cloned().unwrap_or_default();
        let kind = optional_string(&session_spec, "kind", 32).unwrap_or_else(|| "new".to_string());
        let existing = match kind.as_str() {
            "existing" | "controlled_existing" | "controlledExisting" => {
                let reference =
                    parse_ref(&session_spec, "sessionRef", VibexUseResourceKind::Session)?;
                let session_id = session_reference(&reference)?;
                if session_id == actor.session_id {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "a session cannot delegate a task to itself",
                    ));
                }
                match self.require_writable(&conn, actor, &session_id) {
                    Ok(_) => {}
                    Err(error) => {
                        self.settle_operation(
                            &conn,
                            &operation,
                            VibexUseOperationState::Failed,
                            Some(&error),
                        )?;
                        return Err(error);
                    }
                }
                Some(session_id)
            }
            "new" => None,
            other => {
                let error = VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!("session.kind must be new or existing, not {other}"),
                );
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };

        if let Err(error) = self.enforce_bot_code_mutation_authority(&conn, actor, "delegate work")
        {
            self.settle_operation(
                &conn,
                &operation,
                VibexUseOperationState::Failed,
                Some(&error),
            )?;
            return Err(error);
        }

        let started = if let Some(session_id) = existing {
            if let Ok(Some(target_session)) = SessionRepository::get(&conn, &session_id)
                && let Err(error) = self.enforce_bot_project_scope(
                    &conn,
                    actor,
                    &target_session.workspace_id,
                    &target_session.project_id,
                    "delegate work",
                )
            {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
            if vibex_db::BotSessionRepository::get_by_session(&conn, &actor.session_id)?.is_none()
                && vibex_db::BotSessionRepository::get_by_session(&conn, &session_id)?.is_some()
            {
                let caller_is_bot_worker = AgentDelegationRepository::list_active(&conn)
                    .ok()
                    .and_then(|active| {
                        active
                            .into_iter()
                            .find(|d| d.child_session_id.as_ref() == Some(&actor.session_id))
                    })
                    .and_then(|d| {
                        vibex_db::BotSessionRepository::get_by_session(&conn, &d.parent_session_id)
                            .ok()
                            .flatten()
                    })
                    .is_some();
                if caller_is_bot_worker {
                    let error = VibexError::validation(
                        "worker_cannot_handoff_to_bot",
                        "Delegated Worker sessions cannot hand off work directly to a Bot; report back to the owning Manager Bot instead.",
                    );
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
            }
            match self.delegate_into_existing_session(
                &conn,
                actor,
                &operation,
                &session_id,
                &prompt,
                &attachments,
                &title,
                &selection,
                completion_policy,
                criteria,
                context_refs.clone(),
                follows_task_id,
            ) {
                Ok(started) => started,
                Err(error) => {
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
            }
        } else {
            let workspace_ref = optional_string(&session_spec, "workspaceRef", 512);
            let workspace_mode_arg = optional_string(&session_spec, "workspaceMode", 32);
            let session_title = optional_string(&session_spec, "title", VIBEX_USE_TITLE_CHARS);
            let base_workspace =
                match self.resolve_workspace(&conn, actor, workspace_ref.as_deref(), &capability) {
                    Ok(ws) => ws,
                    Err(error) => {
                        self.settle_operation(
                            &conn,
                            &operation,
                            VibexUseOperationState::Failed,
                            Some(&error),
                        )?;
                        return Err(error);
                    }
                };
            if let Err(error) = self.enforce_bot_project_scope(
                &conn,
                actor,
                &base_workspace.id,
                &base_workspace.project_id,
                "delegate work",
            ) {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
            let (target_workspace, caller_bot) = match self
                .prepare_target_workspace_for_new_session(
                    &conn,
                    actor,
                    &operation,
                    base_workspace,
                    workspace_mode_arg.as_deref(),
                    Some(session_title.as_deref().unwrap_or(&title)),
                ) {
                Ok(pair) => pair,
                Err(error) => {
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
            };
            let detach_from_parent_tree = caller_bot
                .as_ref()
                .is_some_and(|bot| target_workspace.id != bot.home_workspace_id);
            let prompt_context = self.operation_prompt_context(&conn, &operation, &context_refs)?;
            let request = CreateAgentDelegationRequest {
                parent_session_id: actor.session_id.clone(),
                idempotency_key: format!("{}:{}", operation.id.as_str(), caller_key),
                task: prompt,
                attachments,
                title: Some(session_title.unwrap_or(title)),
                agent_id: Some(selection.agent_id.clone()),
                provider_profile_id: selection.provider_profile_id().cloned(),
                model: selection.model_id().map(ToString::to_string),
                reasoning_effort: selection.reasoning_effort.clone(),
                mode_id: selection.mode_id.clone(),
                completion_policy,
                ownership_kind: DelegationOwnershipKind::OwnedChild,
                context_refs,
                acceptance_criteria: criteria,
                follows_task_id,
                existing_session_id: None,
                runtime_selection: Some(selection.clone()),
                prompt_context,
                operation_id: Some(operation.id.clone()),
                workspace_root: Some(target_workspace.root_path.clone()),
                workspace_mode: Some(target_workspace.mode),
                detach_from_parent_tree,
            };
            match self.manager.create_task_delegation(request).await {
                Ok(started) => {
                    if detach_from_parent_tree
                        && let Some(bot) = caller_bot.as_ref()
                        && let Ok(Some(record)) = vibex_db::BotManagedSessionRepository::get(
                            &conn,
                            &bot.id,
                            &started.child_session_id,
                        )
                        && let Some(bots) = self.bots.get()
                    {
                        bots.notify_managed_session(record);
                    }
                    started
                }
                Err(error) => {
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
            }
        };

        if let Some(_link) =
            vibex_db::BotSessionRepository::get_by_session(&conn, &actor.session_id)?
        {
            let collaboration_kind = match arguments
                .get("collaborationKind")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
            {
                Some("handoff") => vibex_core::DelegationCollaborationKind::Handoff,
                Some("consult") => vibex_core::DelegationCollaborationKind::Consult,
                _ => vibex_core::DelegationCollaborationKind::WorkerTask,
            };
            let _ = vibex_db::set_delegation_wake_policy(
                &conn,
                &started.delegation.id,
                vibex_core::DelegationWakeMode::AutoWakeParent,
                collaboration_kind,
            );
        }

        self.record_operation_resource(
            &conn,
            &operation,
            "task",
            VibexUseRef::task(&started.delegation.id),
        )?;
        self.record_operation_resource(
            &conn,
            &operation,
            "session",
            VibexUseRef::session(&started.child_session_id),
        )?;
        self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;
        let _ = self.record_accepted_event(&conn, &started.delegation);
        let (presentation, presentation_error) =
            match self.apply_presentation(actor, &operation, arguments).await {
                Ok(outcome) => (outcome, None),
                Err(error) => (None, Some(error)),
            };
        self.notify_progress();
        let mut accepted =
            self.acceptance_value(&conn, &operation, &started.delegation, presentation);
        if let Some(error) = presentation_error {
            accepted["presentationError"] =
                serde_json::json!({"code": error.code, "message": error.message});
        }
        Ok(accepted)
    }

    /// Registers a task over a session that already exists.
    ///
    /// The session is not adopted: the task records that it was granted
    /// control, so it never enters the creation tree and never cascades a
    /// delete over somebody else's session.
    #[allow(clippy::too_many_arguments)]
    fn delegate_into_existing_session(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        operation: &VibexUseOperation,
        session_id: &VibexSessionId,
        prompt: &str,
        attachments: &[vibex_core::MessageAttachment],
        title: &str,
        selection: &SessionRuntimeSelection,
        completion_policy: DelegationCompletionPolicy,
        criteria: Vec<String>,
        context_refs: Vec<DelegationContextRef>,
        follows_task_id: Option<AgentDelegationId>,
    ) -> VibexResult<DelegationStartOutcome> {
        // The task belongs to the team that registered it, not to the team the
        // target session happens to live in. Filing it under the target's root
        // would hide it from the caller's own `get_tasks`, `get_events` and
        // `wait`, and would spend somebody else's execution budget.
        let root = self.actor_root(conn, actor)?;
        let now = unix_timestamp_ms();
        let mut task = AgentDelegation::single_turn_legacy(
            actor.session_id.clone(),
            format!("{}:{}", operation.id.as_str(), operation.caller_key),
            title,
            bounded_chars(prompt, VIBEX_USE_SUMMARY_CHARS).0,
            Some(selection.agent_id.clone()),
            AgentDelegationStatus::Running,
            now,
        );
        task.child_session_id = Some(session_id.clone());
        task.completion_policy = completion_policy;
        task.phase = DelegationTaskPhase::Active;
        task.ownership_kind =
            if self.resolve_scope(conn, actor, session_id)? == VibexUseScope::Owned {
                DelegationOwnershipKind::OwnedChild
            } else {
                DelegationOwnershipKind::ControlledExisting
            };
        task.root_session_id = Some(root);
        task.follows_task_id = follows_task_id;
        task.context_refs = context_refs.clone();
        task.acceptance_criteria = criteria;
        task.requested_runtime = Some(delegation_runtime_summary(selection));
        task.payload_fingerprint = Some(operation.payload_fingerprint.clone());
        let mut writable = self.open()?;
        let task = match AgentDelegationRepository::reserve_or_get(&mut writable, &task, u32::MAX)?
        {
            vibex_db::AgentDelegationReservation::Claimed(task)
            | vibex_db::AgentDelegationReservation::Existing(task) => task,
        };
        let prompt_context = vibex_agent::manager::delegation_prompt_context(
            self.operation_prompt_context(&self.open()?, operation, &context_refs)?
                .as_deref(),
            &task.acceptance_criteria,
        );
        let (actor_bot_id, actor_bot_name) = self.actor_bot_attribution(conn, &actor.session_id);
        let message_key = format!("vibex-use:{}:first", operation.id.as_str());
        let submission_id =
            self.require_coordinator()?
                .prepare_submission(SendAgentMessageRequest {
                    mentions: Vec::new(),
                    session_id: session_id.clone(),
                    message_idempotency_key: message_key.clone(),
                    desired_runtime: selection.clone(),
                    text: prompt.to_string(),
                    attachments: attachments.to_vec(),
                    reasoning_effort: selection.reasoning_effort.clone(),
                    correlation_id: None,
                    delivery: UserMessageDelivery::Prompt,
                    prompt_context,
                    provenance: vibex_core::MessageProvenance::DelegatedInput {
                        actor_session_ref: VibexUseRef::session(&actor.session_id),
                        task_ref: Some(VibexUseRef::task(&task.id)),
                        operation_ref: operation.operation_ref.clone(),
                        actor_bot_id,
                        actor_bot_name,
                    },
                })?;
        let execution = self.accepted_execution(conn, &submission_id)?;
        Ok(DelegationStartOutcome {
            delegation: task,
            child_session_id: session_id.clone(),
            submission_id,
            execution_id: execution.id,
        })
    }

    /// Observes the execution that committed atomically with its submission.
    fn accepted_execution(
        &self,
        conn: &DbConnection,
        submission_id: &MessageSubmissionId,
    ) -> VibexResult<DelegationExecution> {
        let execution = VibexUseExecutionRepository::get_by_submission(conn, submission_id)?
            .ok_or_else(|| {
                VibexError::storage(
                    "vibex_use_execution_missing",
                    "accepted input has no execution",
                )
            })?;
        self.manager.start_execution_observer(&execution.id)?;
        Ok(execution)
    }

    fn record_accepted_event(
        &self,
        conn: &DbConnection,
        task: &AgentDelegation,
    ) -> VibexResult<()> {
        let root = task
            .root_session_id
            .clone()
            .unwrap_or_else(|| task.parent_session_id.clone());
        VibexUseEventRepository::append(
            conn,
            &DelegationTaskEventKind::TaskAccepted.stable_id(&task.id, None),
            Some(&root),
            DelegationTaskEventKind::TaskAccepted,
            Some(&task.id),
            task.child_session_id.as_ref(),
            task.revision,
            &serde_json::json!({
                "taskRef": VibexUseRef::task(&task.id).as_uri(),
                "sessionRef": task
                    .child_session_id
                    .as_ref()
                    .map(VibexUseRef::session)
                    .map(|reference| reference.as_uri()),
            }),
        )?;
        // The acceptance says the request was recorded; this says the child
        // session exists and the work was actually handed over. A parent
        // waiting on a task that never gets this far learns it from the event
        // stream instead of from a timeout.
        VibexUseEventRepository::append(
            conn,
            &format!("task_started_{}", task.id.as_str()),
            Some(&root),
            DelegationTaskEventKind::TaskStarted,
            Some(&task.id),
            task.child_session_id.as_ref(),
            task.revision,
            &serde_json::json!({ "taskRef": VibexUseRef::task(&task.id).as_uri() }),
        )?;
        Ok(())
    }

    fn acceptance_value(
        &self,
        conn: &DbConnection,
        operation: &VibexUseOperation,
        task: &AgentDelegation,
        presentation: Option<PresentationOutcome>,
    ) -> serde_json::Value {
        let mut warnings = Vec::new();
        if let Some(outcome) = presentation.as_ref()
            && !matches!(
                outcome.state,
                PresentationState::Applied | PresentationState::Presented
            )
        {
            warnings
                .push("the task is accepted and running; the group is not visible yet".to_string());
        }
        let execution_ref = task
            .current_execution_id
            .as_ref()
            .map(VibexUseRef::execution)
            .or_else(|| {
                task.child_session_id.as_ref().and_then(|child| {
                    VibexUseExecutionRepository::get_by_input(
                        conn,
                        Some(child),
                        &format!("delegation:{}", task.id.as_str()),
                    )
                    .ok()
                    .flatten()
                    .map(|execution| execution.execution_ref)
                })
            });
        serde_json::to_value(DelegationAccepted {
            status: DelegationAccepted::ACCEPTED,
            task_ref: Some(VibexUseRef::task(&task.id)),
            session_ref: task.child_session_id.as_ref().map(VibexUseRef::session),
            operation_ref: operation.operation_ref.clone(),
            execution_ref,
            phase: task.phase(),
            effective_target: task.effective_runtime.clone(),
            presentation,
            warnings,
            context: task.context_refs.clone(),
        })
        .unwrap_or(serde_json::Value::Null)
    }

    // -----------------------------------------------------------------------
    // Presentation
    // -----------------------------------------------------------------------

    /// A presentation failure is reported separately from accepted execution.
    async fn apply_presentation(
        &self,
        actor: &VibexUseActor,
        operation: &VibexUseOperation,
        arguments: &serde_json::Value,
    ) -> VibexResult<Option<PresentationOutcome>> {
        let Some((record, command)) = self.presentation_command(actor, operation, arguments)?
        else {
            return Ok(None);
        };
        let outcome = self.present_record(command).await;
        let outcome = self.record_presentation_outcome(&record, &outcome)?;
        Ok(Some(outcome))
    }

    fn record_presentation_outcome(
        &self,
        record: &GroupPresentationRecord,
        outcome: &PresentationOutcome,
    ) -> VibexResult<PresentationOutcome> {
        let applied = outcome
            .applied_layout
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(internal_encode_error)?;
        let conn = self.open()?;
        let recorded = GroupPresentationRepository::record_presentation(
            &conn,
            &record.group_id,
            record.revision,
            presentation_state_to_db(outcome.state),
            applied.as_ref(),
            outcome.reason.map(|reason| reason.as_str()),
            matches!(
                outcome.state,
                PresentationState::Applied | PresentationState::Presented
            )
            .then_some(outcome.revision),
        )?;
        let mut outcome = outcome.clone();
        if recorded.is_none() {
            outcome.state = PresentationState::Deferred;
            outcome.reason = None;
            outcome.applied_layout = None;
            outcome.message =
                Some("the group changed while the display request was pending".to_string());
            if let Some(current) = GroupPresentationRepository::get(&conn, &record.group_id)? {
                outcome.revision = current.presentation_revision();
            }
        }
        self.manager.observability().increment(
            RuntimeMetricName::DelegationPresentation,
            None,
            match outcome.state {
                PresentationState::Applied | PresentationState::Presented => {
                    RuntimeMetricResult::Success
                }
                PresentationState::Created | PresentationState::Prepared => {
                    RuntimeMetricResult::Created
                }
                PresentationState::Deferred => RuntimeMetricResult::Waited,
                PresentationState::Unavailable => RuntimeMetricResult::Unsupported,
            },
        );
        Ok(outcome)
    }

    /// Reads the operation after acceptance, so automatic membership includes
    /// the actual worker persisted by the execution path.
    fn presentation_command(
        &self,
        actor: &VibexUseActor,
        operation: &VibexUseOperation,
        arguments: &serde_json::Value,
    ) -> VibexResult<Option<(GroupPresentationRecord, GroupPresentationCommand)>> {
        let Some(presentation) = arguments.get("presentation") else {
            return Ok(None);
        };
        let group_ref = parse_optional_ref(presentation, "groupRef", VibexUseResourceKind::Group)?;
        let group_name = optional_string(presentation, "groupName", VIBEX_USE_TITLE_CHARS);
        let present = optional_bool(presentation, "present", false);
        if group_ref.is_none() && group_name.is_none() {
            return Ok(None);
        }
        let conn = self.open()?;
        let operation =
            VibexUseOperationRepository::get(&conn, &operation.id)?.ok_or_else(|| {
                VibexError::storage("vibex_use_operation_missing", "operation not found")
            })?;
        let mut session_ids = vec![actor.session_id.clone()];
        for resource in &operation.resources {
            if let Some(session_id) = resource.reference.session_id()
                && !session_ids.contains(&session_id)
            {
                session_ids.push(session_id);
            }
        }
        let record = if let Some(reference) = group_ref {
            let group_id = reference.group_id().ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "groupRef is invalid")
            })?;
            let record = GroupPresentationRepository::get(&conn, group_id.as_str())?
                .ok_or_else(group_not_found)?;
            if record.actor_key != actor.session_id.as_str() || !record.created_by_caller {
                return Err(group_not_found());
            }
            let mut members = record.member_session_ids.clone();
            for session_id in session_ids {
                if !members.contains(&session_id) {
                    members.push(session_id);
                }
            }
            self.validate_group_definition(
                &conn,
                Some(actor),
                &record.workspace_id,
                &members,
                &record.layout,
            )?;
            let expected = optional_u64(presentation, "expectedRevision")
                .unwrap_or(record.presentation_revision());
            if expected != record.presentation_revision() {
                return Err(group_revision_conflict());
            }
            if members == record.member_session_ids {
                record
            } else {
                GroupPresentationRepository::update(
                    &conn,
                    group_id.as_str(),
                    Some(expected),
                    None,
                    Some(&members),
                    None,
                )?
                .ok_or_else(group_revision_conflict)?
            }
        } else {
            let name = group_name.expect("a name or reference was required above");
            let workspace = self.capability_on(&conn, actor)?.current_workspace_ref;
            let layout = SessionGroupLayoutIntent {
                preset: SessionGroupLayoutPreset::LeadAndWorkers,
                lead_session_ref: Some(VibexUseRef::session(&actor.session_id)),
                preferred_live_panes: Some(session_ids.len().min(VIBEX_USE_MAX_LIVE_PANES)),
            };
            self.validate_group_definition(
                &conn,
                Some(actor),
                &workspace.id,
                &session_ids,
                &layout,
            )?;
            let scope = SessionGroupScope::Workspace {
                workspace_ref: workspace,
            };
            let fingerprint = fingerprint_of(&[operation.id.as_str(), &name]);
            let group_id = SessionGroupId::new();
            match GroupPresentationRepository::reserve_or_get(
                &conn,
                Some(&operation.id),
                &operation.actor_key,
                group_id.as_str(),
                &scope,
                &name,
                &session_ids,
                &layout,
                &fingerprint,
            )? {
                GroupPresentationReservation::Claimed(record)
                | GroupPresentationReservation::Existing(record) => record,
                GroupPresentationReservation::Conflict(_) => return Err(group_revision_conflict()),
            }
        };
        self.record_operation_resource(
            &conn,
            &operation,
            "group",
            VibexUseRef::group(&record.group_id),
        )?;
        let command = record_group_command(&record, present);
        Ok(Some((record, command)))
    }

    fn validate_group_definition(
        &self,
        conn: &DbConnection,
        actor: Option<&VibexUseActor>,
        workspace_id: &str,
        members: &[VibexSessionId],
        layout: &SessionGroupLayoutIntent,
    ) -> VibexResult<()> {
        if members.is_empty() || members.len() > VIBEX_USE_MAX_GROUP_MEMBERS {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "group member count is invalid",
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for member in members {
            if !seen.insert(member) {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "group members must be unique",
                ));
            }
            if let Some(actor) = actor {
                self.require_readable(conn, actor, member)?;
            }
            let session = SessionRepository::get(conn, member)?.ok_or_else(group_not_found)?;
            if session.workspace_id.as_str() != workspace_id {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "every member must belong to the group's workspace",
                )
                .with_diagnostic("reason", "cross_workspace_unsupported"));
            }
        }
        if let Some(reference) = &layout.lead_session_ref
            && !members.contains(&session_reference(reference)?)
        {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "the lead session must be a group member",
            ));
        }
        if layout
            .preferred_live_panes
            .is_some_and(|count| count == 0 || count > VIBEX_USE_MAX_LIVE_PANES)
        {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "the live pane count is outside the supported range",
            ));
        }
        Ok(())
    }

    async fn present_record(&self, command: GroupPresentationCommand) -> PresentationOutcome {
        let group_ref = VibexUseRef::group(command.group_id.as_str());
        if !self.presentation.is_attached() {
            return PresentationOutcome {
                group_ref,
                state: PresentationState::Prepared,
                reason: Some(VibexUseUnavailableReason::NoShell),
                message: Some(
                    "no display client is connected; the group is stored and can be shown later"
                        .to_string(),
                ),
                applied_layout: None,
                revision: 0,
            };
        }
        match self.presentation.apply(command).await {
            Ok(reply) => PresentationOutcome {
                group_ref,
                state: reply.state,
                reason: reply.reason,
                message: reply.message,
                applied_layout: reply.applied_layout,
                revision: reply.revision,
            },
            Err(error) => PresentationOutcome {
                group_ref,
                state: PresentationState::Deferred,
                reason: Some(VibexUseUnavailableReason::NoShell),
                message: Some(error.message),
                applied_layout: None,
                revision: 0,
            },
        }
    }

    fn group_summaries(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
    ) -> VibexResult<Vec<VibexUseGroupSummary>> {
        let records =
            GroupPresentationRepository::list_for_actor(conn, actor.session_id.as_str(), 100)?;
        let capability = self.presentation_capability();
        Ok(records
            .into_iter()
            .map(|record| group_summary(&record, &capability))
            .collect())
    }

    fn list_groups(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let conn = self.open()?;
        let capability = self.presentation_capability();
        let groups = match parse_optional_ref(arguments, "groupRef", VibexUseResourceKind::Group)? {
            Some(reference) => {
                let group_id = reference.group_id().ok_or_else(|| {
                    VibexError::validation(use_codes::REQUEST_INVALID, "groupRef is invalid")
                })?;
                let record = GroupPresentationRepository::get(&conn, group_id.as_str())?
                    .ok_or_else(|| {
                        VibexError::new(
                            ErrorCategory::Permission,
                            use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                            "group not found",
                        )
                    })?;
                if record.actor_key != actor.session_id.as_str() {
                    return Err(VibexError::new(
                        ErrorCategory::Permission,
                        use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                        "group not found",
                    ));
                }
                vec![group_summary(&record, &capability)]
            }
            None => self.group_summaries(&conn, actor)?,
        };
        // Members are the expensive part of a long group list, so a client that
        // only wants the overview can leave them out.
        let groups = if optional_bool(arguments, "includeMembers", true) {
            groups
        } else {
            groups
                .into_iter()
                .map(|mut group| {
                    group.member_session_refs.clear();
                    group
                })
                .collect()
        };
        Ok(serde_json::json!({
            "capability": capability,
            "groups": groups,
        }))
    }

    async fn create_group(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let name = required_string(arguments, "name", VIBEX_USE_TITLE_CHARS)?;
        let fingerprint = arguments_fingerprint(arguments);
        let conn = self.open()?;
        let (operation, claimed) = self.reserve_operation(
            &conn,
            actor,
            VibexUseTool::CreateGroup,
            &caller_key,
            &fingerprint,
            arguments,
        )?;
        if !claimed {
            return self.operation_view(&conn, &operation);
        }
        let members = match self.resolve_group_members(&conn, actor, arguments) {
            Ok(members) => members,
            Err(error) => {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };
        let scope = match self.resolve_group_scope(&conn, actor, arguments) {
            Ok(scope) => scope,
            Err(error) => {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };
        let layout = parse_layout_intent(arguments)?;
        let SessionGroupScope::Workspace { workspace_ref } = &scope else {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "group workspace is required",
            ));
        };
        self.validate_group_definition(&conn, Some(actor), &workspace_ref.id, &members, &layout)?;
        let group_id = SessionGroupId::new();
        let reservation = GroupPresentationRepository::reserve_or_get(
            &conn,
            Some(&operation.id),
            &operation.actor_key,
            group_id.as_str(),
            &scope,
            &name,
            &members,
            &layout,
            &fingerprint,
        )?;
        let record = match reservation {
            GroupPresentationReservation::Claimed(record) => record,
            GroupPresentationReservation::Existing(record) => record,
            GroupPresentationReservation::Conflict(existing) => {
                return Err(VibexError::conflict(
                    use_codes::IDEMPOTENCY_PAYLOAD_CONFLICT,
                    "this idempotency key was already used for a different group",
                )
                .with_diagnostic("groupRef", VibexUseRef::group(&existing.group_id).as_uri()));
            }
        };
        self.record_operation_resource(
            &conn,
            &operation,
            "group",
            VibexUseRef::group(&record.group_id),
        )?;
        self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;

        // Without a display client the definition is still stored: a headless
        // runtime must not claim it drew anything, and it must not lose the
        // team either.
        let outcome = if self.presentation.is_attached() {
            self.present_record(record_group_command(&record, false))
                .await
        } else {
            PresentationOutcome {
                group_ref: VibexUseRef::group(&record.group_id),
                state: PresentationState::Prepared,
                reason: Some(VibexUseUnavailableReason::NoShell),
                message: Some(
                    "the group is stored; connect a display client to show it".to_string(),
                ),
                applied_layout: None,
                revision: record.revision,
            }
        };
        let outcome = self.record_presentation_outcome(&record, &outcome)?;
        let record = GroupPresentationRepository::get(&conn, &record.group_id)?.unwrap_or(record);
        Ok(serde_json::json!({
            "groupRef": VibexUseRef::group(&record.group_id).as_uri(),
            "state": outcome.state,
            "reason": outcome.reason,
            "message": outcome.message,
            "members": record
                .member_session_ids
                .iter()
                .map(VibexUseRef::session)
                .map(|reference| reference.as_uri())
                .collect::<Vec<String>>(),
            "layout": record.layout,
            "revision": record.presentation_revision(),
            "operationRef": operation.operation_ref.as_uri(),
        }))
    }

    async fn update_group(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let group_ref = parse_ref(arguments, "groupRef", VibexUseResourceKind::Group)?;
        let fingerprint = arguments_fingerprint(arguments);
        let conn = self.open()?;
        let (operation, claimed) = self.reserve_operation(
            &conn,
            actor,
            VibexUseTool::UpdateGroup,
            &caller_key,
            &fingerprint,
            arguments,
        )?;
        if !claimed {
            return self.operation_view(&conn, &operation);
        }
        let group_id = group_ref.group_id().ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "groupRef is invalid")
        })?;
        let record =
            GroupPresentationRepository::get(&conn, group_id.as_str())?.ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "group not found",
                )
            })?;
        if record.actor_key != actor.session_id.as_str() || !record.created_by_caller {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::SCOPE_DENIED,
                "this group belongs to the user and cannot be rewritten by an Agent",
            ));
        }
        let expected_revision = optional_u64(arguments, "expectedRevision");
        let name = optional_string(arguments, "name", VIBEX_USE_TITLE_CHARS);
        let members = if arguments.get("memberSessionRefs").is_some() {
            Some(self.resolve_group_members(&conn, actor, arguments)?)
        } else {
            None
        };
        let layout = if arguments.get("layout").is_some() {
            Some(parse_layout_intent(arguments)?)
        } else {
            None
        };
        self.validate_group_definition(
            &conn,
            Some(actor),
            &record.workspace_id,
            members.as_deref().unwrap_or(&record.member_session_ids),
            layout.as_ref().unwrap_or(&record.layout),
        )?;
        let updated = GroupPresentationRepository::update(
            &conn,
            group_id.as_str(),
            Some(expected_revision.unwrap_or(record.presentation_revision())),
            name.as_deref(),
            members.as_deref(),
            layout.as_ref(),
        )?
        .ok_or_else(|| {
            VibexError::conflict(
                use_codes::PRESENTATION_LAYOUT_CONFLICT,
                "the group changed since it was read; read it again before updating",
            )
        })?;
        self.record_operation_resource(&conn, &operation, "group", group_ref)?;
        let outcome = self
            .present_record(record_group_command(&updated, false))
            .await;
        let outcome = self.record_presentation_outcome(&updated, &outcome)?;
        let updated = if optional_bool(arguments, "releaseOwnership", false) {
            GroupPresentationRepository::release_to_user(&conn, group_id.as_str())?
                .unwrap_or(updated)
        } else {
            GroupPresentationRepository::get(&conn, group_id.as_str())?.unwrap_or(updated)
        };
        self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;
        Ok(serde_json::json!({
            "groupRef": VibexUseRef::group(&updated.group_id).as_uri(),
            "state": outcome.state,
            "reason": outcome.reason,
            "appliedLayout": outcome.applied_layout,
            "revision": updated.presentation_revision(),
            "members": updated
                .member_session_ids
                .iter()
                .map(VibexUseRef::session)
                .map(|reference| reference.as_uri())
                .collect::<Vec<String>>(),
        }))
    }

    async fn present_group(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let group_ref = parse_ref(arguments, "groupRef", VibexUseResourceKind::Group)?;
        let fingerprint = arguments_fingerprint(arguments);
        let conn = self.open()?;
        let (operation, claimed) = self.reserve_operation(
            &conn,
            actor,
            VibexUseTool::PresentGroup,
            &caller_key,
            &fingerprint,
            arguments,
        )?;
        if !claimed {
            return self.operation_view(&conn, &operation);
        }
        let group_id = group_ref.group_id().ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "groupRef is invalid")
        })?;
        let record =
            GroupPresentationRepository::get(&conn, group_id.as_str())?.ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "group not found",
                )
            })?;
        if record.actor_key != actor.session_id.as_str() {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "group not found",
            ));
        }
        if !record.created_by_caller {
            // The group was handed back to the user. Showing it is still a
            // write to the live layout, so it needs the same ownership the other
            // mutations do.
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::SCOPE_DENIED,
                "this group belongs to the user; it can be read but not rearranged by an Agent",
            ));
        }
        let activation_policy = match optional_string(arguments, "activationPolicy", 32).as_deref()
        {
            Some("when_user_returns") => PresentationActivationPolicy::WhenUserReturns,
            _ => PresentationActivationPolicy::IfCurrentTeam,
        };
        let command = present_only_group_command(
            &record,
            activation_policy,
            parse_optional_ref(arguments, "focusSessionRef", VibexUseResourceKind::Session)?,
        );
        let outcome = self.present_record(command).await;
        let applied = outcome
            .applied_layout
            .as_ref()
            .and_then(|layout| serde_json::to_value(layout).ok());
        GroupPresentationRepository::record_presentation(
            &conn,
            &record.group_id,
            record.revision,
            presentation_state_to_db(outcome.state),
            applied.as_ref(),
            outcome.reason.map(|reason| reason.as_str()),
            (outcome.state == PresentationState::Applied
                || outcome.state == PresentationState::Presented)
                .then_some(outcome.revision),
        )?;
        self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;
        serde_json::to_value(outcome).map_err(internal_encode_error)
    }

    async fn dissolve_group(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let group_ref = parse_ref(arguments, "groupRef", VibexUseResourceKind::Group)?;
        let fingerprint = arguments_fingerprint(arguments);
        let conn = self.open()?;
        let (operation, claimed) = self.reserve_operation(
            &conn,
            actor,
            VibexUseTool::DissolveGroup,
            &caller_key,
            &fingerprint,
            arguments,
        )?;
        if !claimed {
            return self.operation_view(&conn, &operation);
        }
        let group_id = group_ref.group_id().ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "groupRef is invalid")
        })?;
        let record =
            GroupPresentationRepository::get(&conn, group_id.as_str())?.ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "group not found",
                )
            })?;
        if record.actor_key != actor.session_id.as_str() || !record.created_by_caller {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::SCOPE_DENIED,
                "only the group's creator may dissolve it",
            ));
        }
        if let Some(expected) = optional_u64(arguments, "expectedRevision")
            && expected != record.revision
        {
            return Err(VibexError::conflict(
                use_codes::PRESENTATION_LAYOUT_CONFLICT,
                "the group changed since it was read",
            ));
        }
        GroupPresentationRepository::delete(&conn, group_id.as_str())?;
        if self.presentation.is_attached() {
            let _ = self.presentation.dissolve(&group_id).await;
        }
        self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;
        Ok(serde_json::json!({
            "groupRef": group_ref.as_uri(),
            "dissolved": true,
            "message": "the group is gone; its sessions and tasks are unchanged",
        }))
    }

    /// Attach an emoji reaction to a user message in the caller's session.
    ///
    /// A reaction is presentation, not another message: it is a hidden system
    /// notice whose provider correlation names the target item. The shell finds
    /// it there and draws it on the bubble; a client that does not know the
    /// convention still reads the emoji as a harmless notice. Any emoji is
    /// accepted — whether to react at all is the Agent's judgment.
    fn react(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        if !self.manager.message_reactions_enabled() {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "message reactions are disabled",
            ));
        }
        let emoji = arguments
            .get("emoji")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|emoji| !emoji.is_empty())
            .ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "emoji is required")
            })?;
        if emoji.chars().count() > VIBEX_USE_REACTION_MAX_CHARS {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("emoji must be at most {VIBEX_USE_REACTION_MAX_CHARS} characters"),
            ));
        }
        if emoji.chars().any(char::is_control) {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "emoji must not contain control characters",
            ));
        }
        let mut conn = self.open()?;
        let target_sequence = match optional_i64(arguments, "sequence") {
            Some(sequence) => Some(sequence),
            None => conn
                .query_row(
                    "SELECT sequence FROM agent_timeline_items
                     WHERE session_id = ?1 AND kind = 'user_message'
                     ORDER BY sequence DESC LIMIT 1",
                    rusqlite::params![actor.session_id.as_str()],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .map_err(|_| {
                    VibexError::storage(
                        "reaction_target_read_failed",
                        "failed to find the user message to react to",
                    )
                })?,
        };
        let target = match target_sequence {
            Some(sequence) => TimelineRepository::fetch_item(&conn, &actor.session_id, sequence)?,
            None => None,
        }
        .filter(|item| item.kind == TimelineItemKind::UserMessage)
        .ok_or_else(|| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                "the session has no user message to react to",
            )
        })?;
        let correlation = format!("{VIBEX_USE_REACTION_CORRELATION_PREFIX}{}", target.id);
        let notice = TimelineRepository::append(
            &mut conn,
            &actor.session_id,
            TimelineSource::System,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Info,
                message: emoji.to_string(),
            }),
            None,
            Some(&correlation),
            TimelineRedactionState::None,
        )?;
        self.manager.publish_external_timeline_item(notice)?;
        Ok(serde_json::json!({
            "status": "reacted",
            "sessionRef": VibexUseRef::session(&actor.session_id).as_uri(),
            "messageId": target.id.to_string(),
            "sequence": target.sequence,
            "emoji": emoji,
        }))
    }

    /// Update the caller's session title (or an owned child session's title
    /// when `sessionRef` is provided) based on the latest task or message.
    ///
    /// Leaves the title unlocked so later turns can keep updating it as the
    /// topic evolves, while respecting titles that the user manually locked.
    fn set_session_title(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        if !self.manager.auto_session_title_enabled() {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "automatic session title updates are disabled",
            ));
        }
        let title = arguments
            .get("title")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "title is required")
            })?;
        let target_session_id = match arguments.get("sessionRef") {
            None | Some(serde_json::Value::Null) => actor.session_id.clone(),
            Some(_) => {
                let reference = parse_ref(arguments, "sessionRef", VibexUseResourceKind::Session)?;
                let target_id = session_reference(&reference)?;
                if target_id != actor.session_id {
                    let conn = self.open()?;
                    let scope = self.resolve_scope(&conn, actor, &target_id)?;
                    if !scope.can_read_content() {
                        return Err(VibexError::new(
                            ErrorCategory::Permission,
                            use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                            "that session is not visible to this caller",
                        ));
                    }
                    if scope != VibexUseScope::Owned {
                        return Err(VibexError::new(
                            ErrorCategory::Permission,
                            use_codes::SCOPE_DENIED,
                            "only the caller's session or an owned child session may be renamed",
                        ));
                    }
                    if SessionRepository::get(&conn, &target_id)?.is_none() {
                        return Err(VibexError::new(
                            ErrorCategory::Permission,
                            use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                            "that session is not visible to this caller",
                        ));
                    }
                }
                target_id
            }
        };
        let outcome = self
            .manager
            .apply_agent_session_title(&target_session_id, title)?;
        let (status, session) = match outcome {
            AgentSessionTitleOutcome::Updated(session) => {
                if let Some(bots) = self.bots.get() {
                    bots.notify_direct_topic_updated(&target_session_id);
                }
                ("updated", session)
            }
            AgentSessionTitleOutcome::Unchanged(session) => ("unchanged", session),
            AgentSessionTitleOutcome::Locked(session) => ("locked", session),
        };
        Ok(serde_json::json!({
            "status": status,
            "sessionRef": VibexUseRef::session(&target_session_id).as_uri(),
            "title": session.title,
        }))
    }

    /// Record a predicted next user message for the composer placeholder.
    ///
    /// Like reactions, the prediction is stored as a hidden system notice whose
    /// provider correlation names the newest user message in the session. That
    /// automatically expires the prediction as soon as the user sends a new
    /// message, without requiring a separate database table.
    fn predict_input(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        if !self.manager.predicted_input_enabled() {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "predicted session input is disabled",
            ));
        }
        let raw_text = arguments
            .get("text")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "text is required")
            })?;
        let text = self.manager.normalize_predicted_input(raw_text)?;
        let mut conn = self.open()?;
        let target_sequence = conn
            .query_row(
                "SELECT sequence FROM agent_timeline_items
                 WHERE session_id = ?1 AND kind = 'user_message'
                 ORDER BY sequence DESC LIMIT 1",
                rusqlite::params![actor.session_id.as_str()],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|_| {
                VibexError::storage(
                    "predicted_input_target_read_failed",
                    "failed to find the user message for the predicted input",
                )
            })?;
        let target = match target_sequence {
            Some(sequence) => TimelineRepository::fetch_item(&conn, &actor.session_id, sequence)?,
            None => None,
        }
        .filter(|item| item.kind == TimelineItemKind::UserMessage)
        .ok_or_else(|| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                "the session has no user message to predict a follow-up for",
            )
        })?;
        let correlation = format!(
            "{VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX}{}",
            target.id
        );
        let notice = TimelineRepository::append(
            &mut conn,
            &actor.session_id,
            TimelineSource::System,
            TimelinePayload::SystemNotice(SystemNoticePayload {
                level: SystemNoticeLevel::Info,
                message: text.clone(),
            }),
            None,
            Some(&correlation),
            TimelineRedactionState::None,
        )?;
        self.manager.publish_external_timeline_item(notice)?;
        Ok(serde_json::json!({
            "status": "predicted",
            "sessionRef": VibexUseRef::session(&actor.session_id).as_uri(),
            "messageId": target.id.to_string(),
            "sequence": target.sequence,
            "text": text,
        }))
    }

    async fn render_ui(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        if !self.manager.intelligent_ui_mode().is_tier1_enabled() {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "Intelligent UI is disabled",
            ));
        }
        let title = arguments
            .get("title")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "title is required")
            })?;
        let subtitle = arguments
            .get("subtitle")
            .and_then(serde_json::Value::as_str);
        let interaction = match arguments
            .get("interaction")
            .and_then(serde_json::Value::as_str)
        {
            None | Some("passive") => UiInteractionMode::Passive,
            Some("blocking") => UiInteractionMode::Blocking,
            Some(other) => {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!("unsupported interaction mode `{other}`"),
                ));
            }
        };
        let spec_value = arguments.get("spec").ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "spec is required")
        })?;
        let fallback_markdown = arguments
            .get("fallbackMarkdown")
            .and_then(serde_json::Value::as_str);
        let timeout_ms = arguments
            .get("timeoutMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(DEFAULT_UI_SURFACE_WAIT_TIMEOUT_MS);

        let is_blocking = interaction == UiInteractionMode::Blocking;
        let (record, _item, waiter) = self.manager.render_ui_surface_with_waiter(
            &actor.session_id,
            title,
            subtitle,
            interaction,
            spec_value,
            fallback_markdown,
            is_blocking,
        )?;
        let surface_ref = VibexUseRef::ui_surface(&record.id).as_uri();

        if let Some(rx) = waiter {
            if let Some(action) = self
                .manager
                .wait_ui_surface(&record.id, timeout_ms, rx)
                .await
            {
                let status = match action.action {
                    UiResolutionKind::Submit => "submitted",
                    UiResolutionKind::Dismiss => "dismissed",
                    UiResolutionKind::Action => "action",
                };
                return Ok(serde_json::json!({
                    "status": status,
                    "surfaceRef": surface_ref,
                    "revision": action.revision,
                    "actionId": action.action_id,
                    "values": action.values,
                    "summary": action.summary,
                }));
            }
            let _ = self
                .manager
                .dismiss_ui_surface(DismissUiSurfaceRequest {
                    session_id: actor.session_id.clone(),
                    surface_id: record.id.clone(),
                    revision: record.revision,
                    reason: Some("timeout".to_string()),
                    actor_device_id: None,
                })
                .await;
            return Ok(serde_json::json!({
                "status": "timed_out",
                "surfaceRef": surface_ref,
                "revision": record.revision,
            }));
        }

        Ok(serde_json::json!({
            "status": "rendered",
            "surfaceRef": surface_ref,
            "revision": record.revision,
            "mode": "spec",
        }))
    }

    fn resolve_session_asset_roots(&self, session_id: &VibexSessionId) -> Vec<std::path::PathBuf> {
        let mut roots = Vec::new();
        if let Ok(conn) = self.open()
            && let Ok(Some(session)) = SessionRepository::get(&conn, session_id)
            && let Ok(workspaces) = WorkspaceRepository::list(&conn)
            && let Some((_, workspace)) = workspaces
                .into_iter()
                .find(|(_, ws)| ws.id == session.workspace_id)
        {
            roots.push(std::path::PathBuf::from(workspace.root_path));
        }
        let session_temp = self
            .manager
            .ui_surface_blob_dir()
            .join("session-assets")
            .join(session_id.as_str());
        if session_temp.exists() {
            roots.push(session_temp);
        }
        roots
    }

    fn parse_html_assets(
        arguments: &serde_json::Value,
    ) -> VibexResult<Vec<vibex_core::UiHtmlAssetInput>> {
        let Some(raw_assets) = arguments.get("assets") else {
            return Ok(Vec::new());
        };
        if raw_assets.is_null() {
            return Ok(Vec::new());
        }
        serde_json::from_value(raw_assets.clone()).map_err(|err| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("invalid assets array: {err}"),
            )
        })
    }

    async fn render_html(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        if !self.manager.intelligent_ui_mode().is_tier2_enabled() {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "Sandboxed HTML UI surfaces are disabled",
            ));
        }
        let title = arguments
            .get("title")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "title is required")
            })?;
        let subtitle = arguments
            .get("subtitle")
            .and_then(serde_json::Value::as_str);
        let raw_html = arguments
            .get("html")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "html is required")
            })?;
        let fallback_markdown = arguments
            .get("fallbackMarkdown")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "fallbackMarkdown is required for vibex_render_html",
                )
            })?;
        let preferred_height_px = arguments
            .get("preferredHeightPx")
            .and_then(serde_json::Value::as_u64)
            .map(|h| h.min(u64::from(u32::MAX)) as u32);
        let assets = Self::parse_html_assets(arguments)?;

        let allowed_roots = self.resolve_session_asset_roots(&actor.session_id);
        let inlined_html =
            crate::ui_sandbox::inline_workspace_html_assets(raw_html, &assets, &allowed_roots)?;
        let surface_id = UiSurfaceId::new();
        let sandboxed_html = crate::ui_sandbox::build_sandboxed_html_document(
            title,
            &inlined_html,
            surface_id.as_str(),
            1,
            None,
        )?;

        let snap_height = preferred_height_px
            .unwrap_or(vibex_core::UI_SURFACE_DEFAULT_HTML_HEIGHT_PX)
            .clamp(
                vibex_core::UI_SURFACE_MIN_HTML_HEIGHT_PX,
                vibex_core::UI_SURFACE_MAX_HTML_HEIGHT_PX,
            );
        let captured = crate::ui_sandbox::capture_html_snapshot_png(
            &sandboxed_html,
            900,
            snap_height,
            &self.manager.ui_surface_scratch_dir(),
        )
        .await;

        let snapshot_ref = captured
            .as_ref()
            .map(|snap| (snap.png_bytes.as_slice(), snap.width, snap.height));
        let (record, _item) = self.manager.render_html_ui_surface(
            &actor.session_id,
            surface_id,
            title,
            subtitle,
            &sandboxed_html,
            fallback_markdown,
            preferred_height_px,
            snapshot_ref,
        )?;

        Ok(serde_json::json!({
            "status": "rendered",
            "surfaceRef": VibexUseRef::ui_surface(&record.id).as_uri(),
            "revision": record.revision,
            "mode": "html",
            "hasSnapshot": captured.is_some(),
            "htmlBytes": sandboxed_html.len(),
        }))
    }

    async fn update_ui(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        if !self.manager.intelligent_ui_mode().is_tier1_enabled() {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "Intelligent UI is disabled",
            ));
        }
        let surface_ref =
            vibex_core::parse_ref(arguments, "surfaceRef", VibexUseResourceKind::UiSurface)?;
        let surface_id = UiSurfaceId::parse(&surface_ref.id).map_err(|err| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("invalid surfaceRef: {err}"),
            )
        })?;
        let title = arguments.get("title").and_then(serde_json::Value::as_str);
        let subtitle = arguments.get("subtitle").map(|value| value.as_str());
        let spec_value = arguments.get("spec").filter(|value| !value.is_null());
        let raw_html = arguments.get("html").and_then(serde_json::Value::as_str);
        let fallback_markdown = arguments
            .get("fallbackMarkdown")
            .and_then(serde_json::Value::as_str);
        let status = match arguments.get("status") {
            Some(value) if !value.is_null() => {
                let parsed: UiSurfaceStatus =
                    serde_json::from_value(value.clone()).map_err(|err| {
                        VibexError::validation(
                            use_codes::REQUEST_INVALID,
                            format!("invalid UI surface status: {err}"),
                        )
                    })?;
                Some(parsed)
            }
            _ => None,
        };

        if let Some(raw_html) = raw_html {
            if !self.manager.intelligent_ui_mode().is_tier2_enabled() {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "Sandboxed HTML UI surfaces are disabled",
                ));
            }
            let preferred_height_px = arguments
                .get("preferredHeightPx")
                .and_then(serde_json::Value::as_u64)
                .map(|h| h.min(u64::from(u32::MAX)) as u32);
            let assets = Self::parse_html_assets(arguments)?;
            let allowed_roots = self.resolve_session_asset_roots(&actor.session_id);
            let inlined_html =
                crate::ui_sandbox::inline_workspace_html_assets(raw_html, &assets, &allowed_roots)?;
            let doc_title = title.unwrap_or("Agent Canvas");
            let sandboxed_html = crate::ui_sandbox::build_sandboxed_html_document(
                doc_title,
                &inlined_html,
                surface_id.as_str(),
                0,
                None,
            )?;
            let snap_height = preferred_height_px
                .unwrap_or(vibex_core::UI_SURFACE_DEFAULT_HTML_HEIGHT_PX)
                .clamp(
                    vibex_core::UI_SURFACE_MIN_HTML_HEIGHT_PX,
                    vibex_core::UI_SURFACE_MAX_HTML_HEIGHT_PX,
                );
            let captured = crate::ui_sandbox::capture_html_snapshot_png(
                &sandboxed_html,
                900,
                snap_height,
                &self.manager.ui_surface_scratch_dir(),
            )
            .await;
            let snapshot_ref = captured
                .as_ref()
                .map(|snap| (snap.png_bytes.as_slice(), snap.width, snap.height));
            let (updated, _item) = self.manager.update_html_ui_surface(
                &actor.session_id,
                &surface_id,
                title,
                subtitle,
                &sandboxed_html,
                fallback_markdown,
                preferred_height_px,
                snapshot_ref,
                status,
            )?;
            return Ok(serde_json::json!({
                "status": "updated",
                "surfaceRef": VibexUseRef::ui_surface(&updated.id).as_uri(),
                "revision": updated.revision,
                "mode": "html",
                "hasSnapshot": captured.is_some(),
            }));
        }

        let (updated, _item) = self.manager.update_ui_surface(
            &actor.session_id,
            &surface_id,
            title,
            subtitle,
            spec_value,
            fallback_markdown,
            status,
        )?;

        Ok(serde_json::json!({
            "status": "updated",
            "surfaceRef": VibexUseRef::ui_surface(&updated.id).as_uri(),
            "revision": updated.revision,
        }))
    }

    fn resolve_group_members(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<Vec<VibexSessionId>> {
        let entries = arguments
            .get("memberSessionRefs")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "memberSessionRefs is required")
            })?;
        if entries.is_empty() || entries.len() > VIBEX_USE_MAX_GROUP_MEMBERS {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("memberSessionRefs must hold 1..={VIBEX_USE_MAX_GROUP_MEMBERS} entries"),
            ));
        }
        let mut members = Vec::new();
        for entry in entries {
            let raw = entry.as_str().ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "memberSessionRefs entries must be strings",
                )
            })?;
            let reference = VibexUseRef::parse(raw).ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "memberSessionRefs entry is invalid",
                )
            })?;
            let session_id = session_reference(&reference)?;
            // Being able to see a session is what allows showing it. Group
            // membership never grants control over a member.
            self.require_readable(conn, actor, &session_id)?;
            if !members.contains(&session_id) {
                members.push(session_id);
            }
        }
        Ok(members)
    }

    fn resolve_group_scope(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<SessionGroupScope> {
        let scope = arguments.get("scope").cloned().unwrap_or_default();
        let kind = optional_string(&scope, "kind", 32);
        if matches!(kind.as_deref(), Some("project_team") | Some("projectTeam")) {
            // The first version groups one Worktree. Reporting the limit is
            // better than silently dropping members that live elsewhere.
            return Err(VibexError::capability(
                use_codes::CAPABILITY_UNAVAILABLE,
                "a group spanning several Worktrees is not supported yet",
            )
            .with_diagnostic(
                "reason",
                VibexUseUnavailableReason::CrossWorkspaceUnsupported.as_str(),
            ));
        }
        let reference =
            match parse_optional_ref(&scope, "workspaceRef", VibexUseResourceKind::Workspace)? {
                Some(reference) => reference,
                None => {
                    let parent =
                        SessionRepository::get(conn, &actor.session_id)?.ok_or_else(|| {
                            VibexError::new(
                                ErrorCategory::Permission,
                                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                                "session not found",
                            )
                        })?;
                    VibexUseRef::workspace(parent.workspace_id.as_str())
                }
            };
        // Members and scope have to agree *before* the request is accepted. A
        // client can only drop a foreign-workspace member silently, and a group
        // whose stored members are not the ones on screen is a lie the caller
        // would keep reading back.
        if let Some(members) = arguments
            .get("memberSessionRefs")
            .and_then(|value| value.as_array())
        {
            let mut foreign = Vec::new();
            for entry in members.iter().take(VIBEX_USE_MAX_GROUP_MEMBERS) {
                let session_ref = entry.as_str().and_then(VibexUseRef::parse).ok_or_else(|| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "group session reference is invalid",
                    )
                })?;
                let Ok(session_id) = session_reference(&session_ref) else {
                    continue;
                };
                let Some(session) = SessionRepository::get(conn, &session_id)? else {
                    continue;
                };
                if session.workspace_id.as_str() != reference.id {
                    foreign.push(session_ref.as_uri());
                }
            }
            if !foreign.is_empty() {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "every member of a group must belong to the group's workspace",
                )
                .with_diagnostic("reason", "cross_workspace_unsupported")
                .with_diagnostic("members", foreign.join(",")));
            }
        }
        Ok(SessionGroupScope::Workspace {
            workspace_ref: reference,
        })
    }

    // -----------------------------------------------------------------------
    // Selection, context and workspace resolution
    // -----------------------------------------------------------------------

    /// Resolves the runtime a new task should start on.
    ///
    /// `bind_human_mentions` makes a delegation obey the collaborator the user
    /// addressed in the turn that is running. An Agent may otherwise choose any
    /// catalogue entry it likes, and the target it sends is the only thing the
    /// authority would see; binding the newest user message's Agent mention here
    /// is what keeps the child session on the provider and model the composer
    /// showed. A direct human delegation carries its own exact reference and
    /// skips the binding.
    ///
    /// It deliberately owns no connection: a check that needs the database
    /// opens one for the synchronous part only, so this future stays `Send`.
    async fn resolve_selection(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
        bind_human_mentions: bool,
    ) -> VibexResult<SessionRuntimeSelection> {
        let mut target = arguments.get("target").cloned().unwrap_or_default();
        let mut selection_ref = optional_string(&target, "selectionRef", 512)
            .or_else(|| optional_string(arguments, "selectionRef", 512));
        let mut bound_mention = false;
        if bind_human_mentions && !optional_bool(arguments, HUMAN_DIRECT_DELEGATION, false) {
            let conn = self.open()?;
            let mentions = latest_agent_mentions(&conn, &actor.session_id)?;
            if let Some(reference) =
                bound_mention_target(&mentions, &target, selection_ref.as_deref())?
            {
                // The chip's tuning is part of what the user chose, and the
                // reference alone cannot carry it: a tuned reference fingerprints
                // a selection the catalogue never publishes, so resolving it
                // needs the same overrides the chip holds. Without this the
                // delegation either failed to find the entry or silently ran at
                // the option's default depth while the composer showed the
                // reader's.
                if let Some(tuning) = mentions
                    .iter()
                    .find(|mention| mention.reference == reference)
                    .and_then(|mention| mention.tuning.as_ref())
                {
                    apply_mention_tuning(&mut target, tuning)?;
                }
                selection_ref = Some(reference.as_uri());
                bound_mention = true;
            }
        }
        let Some(selection_ref) = selection_ref else {
            // No explicit option: the caller may still have named an Agent and
            // a configuration. That is a *typed* selection, so it resolves
            // against the same catalogue instead of guessing an account.
            let agent_id = optional_string(&target, "agentId", 128);
            let model = optional_string(&target, "model", 256);
            let reasoning_effort = optional_string(&target, "reasoningEffort", 128);
            let mode_id = optional_string(&target, "modeId", 128);
            if agent_id.is_none()
                && model.is_none()
                && reasoning_effort.is_none()
                && mode_id.is_none()
                && target.get("providerProfileId").is_none()
                && target.get("authSource").is_none()
                && target.get("modelSelection").is_none()
                && target.get("configValues").is_none()
            {
                // A legacy-shaped call inherits the caller's effective runtime.
                let conn = self.open()?;
                return self.effective_selection(&conn, &actor.session_id);
            }
            return self
                .resolve_typed_selection(
                    &target,
                    agent_id.as_deref(),
                    model.as_deref(),
                    reasoning_effort.as_deref(),
                    mode_id.as_deref(),
                )
                .await;
        };
        let reference = VibexUseRef::parse(&selection_ref).ok_or_else(|| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                "selectionRef is not a vibex resource reference",
            )
        })?;
        if reference.kind != VibexUseResourceKind::RuntimeOption {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "selectionRef must reference a runtime option",
            ));
        }
        let catalog = self.runtime_catalog.list().await?;
        if let Some(expected) = optional_u64(&target, "catalogRevision")
            .or_else(|| optional_u64(arguments, "catalogRevision"))
            && i64::try_from(expected).unwrap_or(i64::MAX) != catalog.revision
        {
            return Err(VibexError::conflict(
                use_codes::CATALOG_STALE,
                "the runtime option catalogue changed; discover the available targets again",
            )
            .with_diagnostic("catalogRevision", catalog.revision.to_string()));
        }
        let option =
            resolve_runtime_option_reference(&catalog, &reference, &target).ok_or_else(|| {
                VibexError::validation(
                    use_codes::TARGET_UNAVAILABLE,
                    "that runtime option is no longer offered by this runtime",
                )
            })?;
        if let Some(reason) = runtime_option_unavailable(option) {
            return Err(VibexError::capability(
                use_codes::TARGET_UNAVAILABLE,
                "that runtime option cannot start a session right now",
            )
            .with_diagnostic("reason", reason.as_str()));
        }
        let selected = selection::select_option(option, &target)?;
        if bound_mention {
            // The user's own row is the answer, not a starting point for the
            // caller to overrule. A field that disagrees with it is a conflict;
            // a field that merely restates it is allowed, and a field that tunes
            // how it runs (depth, mode, feature values) is the reader's own
            // edit, which `select_option` already validated against the choices
            // that row publishes.
            selected.ok_or_else(|| {
                VibexError::validation(
                    use_codes::TARGET_MISMATCH,
                    "the delegation target conflicts with the collaborator and configuration the user addressed",
                )
            })
        } else {
            selected.ok_or_else(|| {
                VibexError::validation(
                    use_codes::TARGET_UNAVAILABLE,
                    "target fields conflict with selectionRef",
                )
            })
        }
    }

    /// Resolves a selection the caller named field by field.
    ///
    /// Only the catalogue decides what is real, and an ambiguous match is
    /// refused rather than resolved: picking one of two accounts on the user's
    /// behalf could silently move the work onto a paid plan the caller never
    /// asked for. When more than one configuration matches, the caller is told
    /// to choose with `selectionRef`.
    async fn resolve_typed_selection(
        &self,
        target: &serde_json::Value,
        agent_id: Option<&str>,
        model: Option<&str>,
        _reasoning_effort: Option<&str>,
        _mode_id: Option<&str>,
    ) -> VibexResult<SessionRuntimeSelection> {
        let catalog = self.runtime_catalog.list().await?;
        if let Some(expected) = optional_u64(target, "catalogRevision")
            && i64::try_from(expected).unwrap_or(i64::MAX) != catalog.revision
        {
            return Err(VibexError::conflict(
                use_codes::CATALOG_STALE,
                "the runtime option catalogue changed; discover the available targets again",
            )
            .with_diagnostic("catalogRevision", catalog.revision.to_string()));
        }
        let agent_id = agent_id.map(|value| {
            AgentId::parse(value).map_err(|_| {
                VibexError::validation(use_codes::REQUEST_INVALID, "target.agentId is invalid")
            })
        });
        let agent_id = agent_id.transpose()?;
        let mut candidates = Vec::new();
        for option in &catalog.options {
            if let Some(agent_id) = agent_id.as_ref()
                && &option.selection.agent_id != agent_id
            {
                continue;
            }
            if let Some(model) = model
                && option.selection.model_id() != Some(model)
                && !(model == "agent-default" && option.selection.model_id().is_none())
            {
                continue;
            }
            if runtime_option_unavailable(option).is_none()
                && let Some(selection) = selection::select_option(option, target)?
                && !candidates.contains(&selection)
            {
                candidates.push(selection);
            }
        }
        match candidates.len() {
            0 => Err(VibexError::new(
                ErrorCategory::Capability,
                use_codes::TARGET_UNAVAILABLE,
                "no enabled configuration matches that target",
            )),
            1 => Ok(candidates[0].clone()),
            _ => Err(VibexError::conflict(
                use_codes::TARGET_UNAVAILABLE,
                "several configurations match that target; choose one with selectionRef",
            )
            .with_diagnostic(
                "candidates",
                candidates
                    .iter()
                    .map(|selection| {
                        VibexUseRef::runtime_option(&selection_fingerprint(selection)).as_uri()
                    })
                    .collect::<Vec<String>>()
                    .join(","),
            )),
        }
    }

    /// The runtime option reference of a session's *effective* configuration.
    ///
    /// Desired and effective are different facts while a switch is in flight;
    /// when an effective selection already exists we always prefer it. For a
    /// newly created deferred session that has not materialized its initial
    /// runtime yet, fall back to its durable desired selection so callers can
    /// submit through the durable message queue (which waits for readiness).
    fn effective_selection_ref(
        &self,
        conn: &DbConnection,
        session_id: &VibexSessionId,
    ) -> Option<String> {
        let state = AgentSessionRuntimeRepository::get_runtime_state(conn, session_id).ok()??;
        let selection = state
            .effective_runtime_selection
            .or(state.desired_runtime_selection)?;
        Some(VibexUseRef::runtime_option(&selection_fingerprint(&selection)).as_uri())
    }

    /// Renders the declared context windows into the provider-only preamble.
    ///
    /// Only the declared range travels: the referenced session's remaining
    /// history is not shared, which is what makes "reference a range" different
    /// from "hand over the conversation".
    fn render_context_block(
        &self,
        conn: &DbConnection,
        refs: &[DelegationContextRef],
    ) -> VibexResult<Option<String>> {
        if refs.is_empty() {
            return Ok(None);
        }
        let mut rendered = vec!["Declared context for this task:".to_string()];
        for reference in refs {
            if reference.included_chars == 0 {
                continue;
            }
            let cursor = match reference.read_cursor.clone() {
                Some(cursor) => cursor,
                None => parse_read_cursor(
                    conn,
                    &serde_json::json!({
                        "fromSequence": reference.from_sequence, "throughSequence": reference.through_sequence,
                        "view": reference.view.unwrap_or_default(),
                    }),
                    &reference.session_ref,
                )?,
            };
            let page = self.session_read_page(
                conn,
                &reference.session_ref,
                cursor,
                &serde_json::json!({
                    "maxItems": if reference.max_items == 0 { VIBEX_USE_DEFAULT_READ_ITEMS } else { reference.max_items },
                    "maxChars": reference.included_chars,
                }),
            )?;
            rendered.push(format!("--- {} ---", reference.session_ref.as_uri()));
            for item in page.items {
                rendered.push(format!("[{}] {}", item.sequence, item.text));
            }
            if reference.truncated {
                rendered.push("[Context was truncated to its declared budget.]".to_string());
            }
        }
        Ok(Some(rendered.join("\n")))
    }

    fn effective_selection(
        &self,
        conn: &DbConnection,
        session_id: &VibexSessionId,
    ) -> VibexResult<SessionRuntimeSelection> {
        let state = AgentSessionRuntimeRepository::get_runtime_state(conn, session_id)?
            .ok_or_else(|| {
                VibexError::conflict(
                    "agent_delegation_parent_runtime_missing",
                    "the session has no durable runtime selection",
                )
            })?;
        state
            .effective_runtime_selection
            .or(state.desired_runtime_selection)
            .ok_or_else(|| {
                VibexError::conflict(
                    "agent_delegation_parent_runtime_missing",
                    "the session has no effective runtime selection",
                )
            })
    }

    fn actor_bot(
        &self,
        conn: &DbConnection,
        actor_session_id: &VibexSessionId,
    ) -> VibexResult<Option<vibex_core::BotRecord>> {
        let Some(link) = vibex_db::BotSessionRepository::get_by_session(conn, actor_session_id)?
        else {
            return Ok(None);
        };
        vibex_db::BotRepository::get(conn, &link.bot_id)
    }

    fn actor_bot_attribution(
        &self,
        conn: &DbConnection,
        actor_session_id: &VibexSessionId,
    ) -> (Option<vibex_core::BotId>, Option<String>) {
        self.actor_bot(conn, actor_session_id)
            .ok()
            .flatten()
            .map(|bot| (Some(bot.id), Some(bot.name)))
            .unwrap_or((None, None))
    }

    fn resolve_workspace(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        workspace_ref: Option<&str>,
        capability: &VibexUseCapabilitySnapshot,
    ) -> VibexResult<WorkspaceRecord> {
        let workspace_id = match workspace_ref {
            Some(value) => {
                let reference = VibexUseRef::parse(value).ok_or_else(|| {
                    VibexError::validation(use_codes::REQUEST_INVALID, "workspaceRef is invalid")
                })?;
                if reference.kind != VibexUseResourceKind::Workspace {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "workspaceRef must reference a workspace",
                    ));
                }
                reference.id
            }
            None => capability.current_workspace_ref.id.clone(),
        };
        let caller_bot = self.actor_bot(conn, &actor.session_id)?;
        WorkspaceRepository::list(conn)?
            .into_iter()
            .map(|(_, workspace)| workspace)
            .find(|workspace| workspace.id.as_str() == workspace_id)
            .filter(|workspace| {
                // Discovery marks the caller's own checkout as shareable, and
                // for persistent Bots also opens projects explicitly listed in
                // `allowed_project_ids`. Anything else stays unreachable.
                workspace.id.as_str() == capability.current_workspace_ref.id
                    || caller_bot
                        .as_ref()
                        .is_some_and(|bot| bot.allowed_project_ids.contains(&workspace.project_id))
            })
            .ok_or_else(|| {
                VibexError::new(
                    ErrorCategory::Permission,
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "workspace not found",
                )
            })
    }

    /// Resolves the actual workspace for a newly created session.
    ///
    /// When a Bot creates a session inside an authorized Git repository project
    /// (not its own Home directory), `"auto"` (the default) isolates the work
    /// in a fresh Git worktree so the owner's active checkout is not disturbed.
    /// Non-Git directories, existing worktrees, or explicit `"checkout"` mode
    /// open directly on `base_workspace`.
    fn prepare_target_workspace_for_new_session(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        operation: &VibexUseOperation,
        base_workspace: WorkspaceRecord,
        workspace_mode_arg: Option<&str>,
        title: Option<&str>,
    ) -> VibexResult<(WorkspaceRecord, Option<vibex_core::BotRecord>)> {
        let caller_bot = self.actor_bot(conn, &actor.session_id)?;
        let Some(bot) = caller_bot.as_ref() else {
            return Ok((base_workspace, None));
        };
        if base_workspace.id == bot.home_workspace_id {
            return Ok((base_workspace, caller_bot));
        }
        enum RequestedMode {
            Auto,
            Worktree,
            Checkout,
        }
        let requested_mode = match workspace_mode_arg.map(str::trim).filter(|s| !s.is_empty()) {
            None | Some("auto") => RequestedMode::Auto,
            Some("worktree") => RequestedMode::Worktree,
            Some("checkout") | Some("direct") => RequestedMode::Checkout,
            Some(other) => {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!(
                        "workspaceMode must be one of auto, worktree, or checkout (got '{other}')"
                    ),
                ));
            }
        };
        if matches!(requested_mode, RequestedMode::Checkout)
            || base_workspace.mode == vibex_core::WorkspaceMode::VibexWorktree
        {
            return Ok((base_workspace, caller_bot));
        }

        // Reuse any worktree already provisioned by a previous attempt of this
        // same idempotent operation.
        if let Some(existing_ws_id) = operation.checkpoint.get("bot_worktree_workspace_id")
            && let Ok(ws_id) = vibex_core::WorkspaceId::parse(existing_ws_id.clone())
            && let Some((_, ws)) = WorkspaceRepository::get(conn, &ws_id)?
        {
            return Ok((ws, caller_bot));
        }

        let eligibility = vibex_git::project_git_eligibility(
            base_workspace.project_id.clone(),
            &base_workspace.root_path,
        );
        let can_create_worktree = eligibility.is_eligible();
        if !can_create_worktree {
            return match requested_mode {
                RequestedMode::Worktree => Err(VibexError::validation(
                    "bot_worktree_not_eligible",
                    "workspaceMode 'worktree' requires an eligible Git repository with a named branch",
                )),
                RequestedMode::Auto | RequestedMode::Checkout => Ok((base_workspace, caller_bot)),
            };
        }

        let bot_slug = vibex_core::managed_worktree_name_slug(&bot.slug);
        let title_slug = vibex_core::managed_worktree_name_slug(title.unwrap_or("session"));
        let title_trimmed: String = title_slug.chars().take(28).collect();
        let short_op: String = operation
            .id
            .as_str()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .rev()
            .take(6)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let branch_name = format!("bot/{bot_slug}/{title_trimmed}-{short_op}");
        let worktree_name = format!("{bot_slug}-{title_trimmed}-{short_op}");
        let request = vibex_core::GitWorktreeCreateRequest {
            workspace_id: base_workspace.id.clone(),
            branch_name,
            base_ref: None,
            name: Some(worktree_name),
            worktree_path: None,
            target_workspace_id: None,
            target_branch: None,
        };
        let context = crate::worktree::WorktreeCreateContext::new(
            vibex_core::RequestId::new(),
            Some(format!("bot-session-wt:{}", operation.id.as_str())),
        );
        let created = if let Some(git) = self.git.get() {
            git.worktree_create_with_context(&request, context)?
        } else {
            crate::worktree::WorktreeCoordinator::new(self.db_path.clone())
                .create(&request, context)?
        };
        let _ = VibexUseOperationRepository::set_checkpoint_once(
            conn,
            &operation.id,
            "bot_worktree_workspace_id",
            created.workspace.id.as_str(),
        );
        Ok((created.workspace, caller_bot))
    }

    /// Builds the explicit context windows a child receives.
    ///
    /// Only the declared range travels: the parent transcript is never copied
    /// wholesale, and a reference the caller may not read is refused rather
    /// than quietly emptied.
    fn resolve_context(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<Vec<DelegationContextRef>> {
        let Some(entries) = arguments
            .get("context")
            .and_then(serde_json::Value::as_array)
        else {
            return Ok(Vec::new());
        };
        if entries.len() > VIBEX_USE_MAX_CONTEXT_REFS {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("at most {VIBEX_USE_MAX_CONTEXT_REFS} context windows are accepted"),
            ));
        }
        let mut refs = Vec::new();
        let mut remaining = VIBEX_USE_MAX_READ_CHARS;
        for entry in entries {
            let session_ref = parse_ref(entry, "sessionRef", VibexUseResourceKind::Session)?;
            let session_id = session_reference(&session_ref)?;
            self.require_readable(conn, actor, &session_id)?;
            let mut cursor = parse_read_cursor(conn, entry, &session_ref)?;
            cursor.snapshot_end_sequence =
                Some(TimelineRepository::latest_sequence(conn, &session_id)?);
            let budget = bounded_usize(
                entry,
                "maxChars",
                VIBEX_USE_DEFAULT_READ_CHARS,
                VIBEX_USE_MAX_READ_CHARS,
            )
            .min(remaining);
            if budget == 0 {
                refs.push(DelegationContextRef {
                    session_ref,
                    read_cursor: Some(cursor.clone()),
                    max_items: 0,
                    from_sequence: cursor.range.map(|range| range.start_sequence),
                    through_sequence: cursor.range.map(|range| range.end_sequence),
                    view: Some(cursor.view),
                    included_chars: 0,
                    truncated: true,
                });
                continue;
            }
            let mut bounded = entry.clone();
            bounded["maxChars"] = serde_json::json!(budget);
            let page = self.session_read_page(conn, &session_ref, cursor.clone(), &bounded)?;
            let from = page.items.iter().map(|item| item.sequence).min();
            let through = page.items.iter().map(|item| item.sequence).max();
            let included_chars = page
                .items
                .iter()
                .map(|item| item.text.chars().count())
                .sum();
            remaining = remaining.saturating_sub(included_chars);
            refs.push(DelegationContextRef {
                read_cursor: Some(cursor.clone()),
                max_items: bounded_usize(
                    entry,
                    "maxItems",
                    VIBEX_USE_DEFAULT_READ_ITEMS,
                    VIBEX_USE_MAX_READ_ITEMS,
                ),
                session_ref,
                from_sequence: from,
                through_sequence: through,
                view: Some(cursor.view),
                included_chars,
                truncated: page.truncated || page.has_more,
            });
        }
        Ok(refs)
    }

    // -----------------------------------------------------------------------
    // send_message
    // -----------------------------------------------------------------------

    async fn send_message(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let delivery = parse_send_delivery(arguments)?;
        let session_ref = parse_ref(arguments, "sessionRef", VibexUseResourceKind::Session)?;
        if let Some(instance_id) = session_ref.instance_id.clone() {
            return self
                .remote_send_message(actor, session_ref, instance_id, delivery, arguments)
                .await;
        }
        let session_id = session_reference(&session_ref)?;
        let text = required_string(arguments, "text", 64 * 1024)?;
        let fingerprint = arguments_fingerprint(arguments);
        let conn = self.open()?;
        let (operation, claimed) = self.reserve_operation(
            &conn,
            actor,
            VibexUseTool::SendMessage,
            &caller_key,
            &fingerprint,
            arguments,
        )?;
        if !claimed {
            return self.operation_view(&conn, &operation);
        }
        if let Err(error) = self.require_writable(&conn, actor, &session_id) {
            self.settle_operation(
                &conn,
                &operation,
                VibexUseOperationState::Failed,
                Some(&error),
            )?;
            return Err(error);
        }
        let session = SessionRepository::get(&conn, &session_id)?.ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "session not found",
            )
        })?;
        if let Err(error) = self.enforce_bot_code_mutation_authority(
            &conn,
            actor,
            "send messages to other sessions",
        ) {
            self.settle_operation(
                &conn,
                &operation,
                VibexUseOperationState::Failed,
                Some(&error),
            )?;
            return Err(error);
        }
        if let Err(error) = self.enforce_bot_project_scope(
            &conn,
            actor,
            &session.workspace_id,
            &session.project_id,
            "send messages",
        ) {
            self.settle_operation(
                &conn,
                &operation,
                VibexUseOperationState::Failed,
                Some(&error),
            )?;
            return Err(error);
        }
        if matches!(
            session.state,
            AgentSessionState::Closed | AgentSessionState::Archived
        ) {
            let error = VibexError::conflict(
                use_codes::SCOPE_DENIED,
                "that session is closed and cannot accept messages",
            );
            self.settle_operation(
                &conn,
                &operation,
                VibexUseOperationState::Failed,
                Some(&error),
            )?;
            return Err(error);
        }
        let task = match parse_optional_ref(arguments, "taskRef", VibexUseResourceKind::Task)? {
            Some(reference) => {
                let task_id = reference.task_id().ok_or_else(|| {
                    VibexError::validation(use_codes::REQUEST_INVALID, "taskRef is invalid")
                })?;
                let task = AgentDelegationRepository::get(&conn, &task_id)?.ok_or_else(|| {
                    VibexError::new(
                        ErrorCategory::Permission,
                        use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                        "task not found",
                    )
                })?;
                if task.child_session_id.as_ref() != Some(&session_id) {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "taskRef does not belong to that session",
                    ));
                }
                if task.phase().is_terminal() {
                    return Err(VibexError::conflict(
                        use_codes::TASK_TERMINAL,
                        "that task is already finished; start a new task that follows it",
                    ));
                }
                // A cancel that has already been accepted is a fence. Accepting
                // a follow-up here would silently undo the stop the caller was
                // promised, and would let a cancelled task drift back to active.
                if task.phase() == DelegationTaskPhase::Cancelling {
                    return Err(VibexError::conflict(
                        use_codes::TASK_CANCELLING,
                        "that task is stopping and cannot accept new messages",
                    ));
                }
                Some(task)
            }
            None => self.current_task_for_session(&conn, &session_id)?,
        };
        if let Some(task) = task.as_ref()
            && (task.phase().is_terminal() || task.phase() == DelegationTaskPhase::Cancelling)
        {
            return Err(VibexError::conflict(
                use_codes::TASK_CANCELLING,
                "this task no longer accepts messages",
            ));
        }

        // A caller that names the execution it is answering must be told when
        // that execution is already gone. Silently appending to whatever is
        // running now would attach the follow-up to a different round.
        if let Some(expected) = parse_optional_ref(
            arguments,
            "expectedExecutionRef",
            VibexUseResourceKind::Execution,
        )? {
            let expected_id = expected.execution_id().ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "expectedExecutionRef is invalid",
                )
            })?;
            let current = task
                .as_ref()
                .and_then(|task| task.current_execution_id.clone());
            if current.as_ref() != Some(&expected_id) {
                let error = VibexError::conflict(
                    use_codes::REVISION_CONFLICT,
                    "the execution this message answers is no longer the current one",
                )
                .with_diagnostic("expectedExecutionRef", expected.as_uri())
                .with_diagnostic(
                    "currentExecutionRef",
                    current
                        .as_ref()
                        .map(VibexUseRef::execution)
                        .map(|reference| reference.as_uri())
                        .unwrap_or_default(),
                );
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        }
        // The declared context window is authorized and bounded here exactly as
        // it is for a delegation; a follow-up must not be able to widen it.
        let context_refs = match self.operation_context(&conn, &operation, actor, arguments) {
            Ok(context_refs) => context_refs,
            Err(error) => {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };
        if let Some(requested) = optional_string(arguments, "selectionRef", 512) {
            // Choosing the configuration a message runs under is a real runtime
            // switch, not a message field. Refusing it by name is honest;
            // ignoring it would send the message under a configuration the
            // caller did not ask for.
            let requested = VibexUseRef::parse(&requested).ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "selectionRef is invalid")
            })?;
            if requested.kind != VibexUseResourceKind::RuntimeOption {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "selectionRef must reference a runtime option",
                ));
            }
            if Some(requested.as_uri()) != self.effective_selection_ref(&conn, &session_id) {
                let error = VibexError::new(
                    ErrorCategory::Capability,
                    use_codes::CAPABILITY_UNAVAILABLE,
                    "changing the configuration of a running task is not available; \
                     switch the session runtime first, then send the message",
                )
                .with_diagnostic("selectionRef", requested.as_uri());
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        }
        // The controller is what keeps two writers from interleaving in one
        // session. A user takeover is respected rather than overridden.
        // For `delivery=steer`, check controller eligibility read-only before
        // steering and only claim once steering succeeds (or when falling back
        // to queued/prioritized dispatch), so a failed `delivery=steer` never
        // mutates session controller state.
        let expected_controller_revision = optional_u64(arguments, "expectedControllerRevision");
        if let Some(task) = task.as_ref() {
            let check_conflict = if delivery == VibexUseSendDelivery::Steer {
                match SessionControllerRepository::get(&conn, &session_id)? {
                    Some(controller) => {
                        if controller.human_controlled {
                            Some(("the user took this session over", controller.revision))
                        } else if controller
                            .owner_task_id
                            .as_ref()
                            .is_some_and(|owner| owner != &task.id)
                        {
                            Some((
                                "another task currently owns this session's message queue",
                                controller.revision,
                            ))
                        } else if expected_controller_revision
                            .is_some_and(|expected| expected != controller.revision)
                        {
                            Some((
                                "the session controller changed since it was read",
                                controller.revision,
                            ))
                        } else {
                            None
                        }
                    }
                    None => expected_controller_revision
                        .filter(|&expected| expected != 1)
                        .map(|_| ("the session controller changed since it was read", 1)),
                }
            } else {
                match SessionControllerRepository::claim(
                    &conn,
                    &session_id,
                    &task.id,
                    &task.parent_session_id,
                    expected_controller_revision,
                )? {
                    SessionControllerClaim::Claimed(_) => None,
                    SessionControllerClaim::Denied(controller) => Some((
                        "another task currently owns this session's message queue",
                        controller.revision,
                    )),
                    SessionControllerClaim::HumanControlled(controller) => {
                        Some(("the user took this session over", controller.revision))
                    }
                    SessionControllerClaim::StaleRevision(controller) => Some((
                        "the session controller changed since it was read",
                        controller.revision,
                    )),
                }
            };
            if let Some((message, revision)) = check_conflict {
                let error = VibexError::conflict(use_codes::CONTROLLER_CHANGED, message)
                    .with_diagnostic("controllerRevision", revision.to_string());
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        }

        // A follow-up keeps the target session's own effective configuration.
        let desired_runtime = match self.effective_selection(&conn, &session_id) {
            Ok(selection) => selection,
            Err(error) => {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };
        let prompt_context = self.operation_prompt_context(&conn, &operation, &context_refs)?;
        let (actor_bot_id, actor_bot_name) = self.actor_bot_attribution(&conn, &actor.session_id);
        let execution_provenance = MessageProvenance::DelegatedInput {
            actor_session_ref: VibexUseRef::session(&actor.session_id),
            task_ref: task.as_ref().map(|task| VibexUseRef::task(&task.id)),
            operation_ref: operation.operation_ref.clone(),
            actor_bot_id,
            actor_bot_name,
        };
        let current_execution =
            vibex_db::VibexUseInterruptRepository::active_running_execution(&conn, &session_id)?;
        let current_operation = VibexUseOperationRepository::get(&conn, &operation.id)?
            .unwrap_or_else(|| operation.clone());
        let saved_delivery = current_operation
            .checkpoint
            .get("send_delivery_mode")
            .and_then(|raw| VibexUseSendDelivery::parse(raw));
        drop(conn);

        // Layer 1: Native mid-turn steering (`steer`, or first layer of `steer_or_interrupt`).
        let should_try_steer = match (saved_delivery, delivery) {
            (Some(VibexUseSendDelivery::Steer), _) => true,
            (Some(_), _) => false,
            (None, VibexUseSendDelivery::Steer | VibexUseSendDelivery::SteerOrInterrupt) => true,
            (None, VibexUseSendDelivery::Queue | VibexUseSendDelivery::InterruptAndSend) => false,
        };
        if should_try_steer {
            let steer_result = self
                .manager
                .steer_message(SteerAgentMessageRequest {
                    session_id: session_id.clone(),
                    text: text.clone(),
                    attachments: Vec::new(),
                    correlation_id: None,
                    prompt_context: prompt_context.clone(),
                    provenance: execution_provenance.clone(),
                })
                .await;
            match steer_result {
                Ok(result) if result.outcome == SteerMessageOutcome::Injected => {
                    let conn = self.open()?;
                    if let Some(task) = task.as_ref()
                        && delivery == VibexUseSendDelivery::Steer
                    {
                        let _ = SessionControllerRepository::claim(
                            &conn,
                            &session_id,
                            &task.id,
                            &task.parent_session_id,
                            expected_controller_revision,
                        )?;
                    }
                    VibexUseOperationRepository::set_checkpoint_once(
                        &conn,
                        &operation.id,
                        "send_delivery_mode",
                        VibexUseSendDelivery::Steer.as_str(),
                    )?;
                    let execution_ref = current_execution
                        .as_ref()
                        .map(|exec| exec.execution_ref.clone())
                        .or_else(|| {
                            task.as_ref()
                                .and_then(|t| t.current_execution_id.as_ref())
                                .map(VibexUseRef::execution)
                        });
                    self.record_operation_resource(
                        &conn,
                        &operation,
                        "session",
                        VibexUseRef::session(&session_id),
                    )?;
                    if let Some(exec_ref) = execution_ref.clone() {
                        self.record_operation_resource(&conn, &operation, "execution", exec_ref)?;
                    }
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Succeeded,
                        None,
                    )?;
                    self.notify_progress();
                    return serde_json::to_value(MessageAccepted {
                        status: MessageAccepted::STEERED,
                        session_ref: VibexUseRef::session(&session_id),
                        submission_id: None,
                        operation_ref: operation.operation_ref.clone(),
                        execution_ref,
                        queued: false,
                        queue_position: 0,
                        provenance: execution_provenance,
                        delivery: VibexUseSendDelivery::Steer,
                        interrupted: false,
                    })
                    .map_err(internal_encode_error);
                }
                Ok(_) if delivery == VibexUseSendDelivery::Steer => {
                    let conn = self.open()?;
                    let error = VibexError::conflict(
                        use_codes::SESSION_NOT_STEERABLE,
                        "target session is not actively running and cannot be steered mid-turn; \
                         use delivery=queue or delivery=steer_or_interrupt instead",
                    );
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
                Err(error) => {
                    let mapped = map_steer_error(error);
                    let can_fallback = delivery == VibexUseSendDelivery::SteerOrInterrupt
                        && is_steer_fallback_eligible(&mapped);
                    if !can_fallback {
                        let conn = self.open()?;
                        self.settle_operation(
                            &conn,
                            &operation,
                            VibexUseOperationState::Failed,
                            Some(&mapped),
                        )?;
                        return Err(mapped);
                    }
                    // `steer_or_interrupt`: fall through cleanly to Layer 2 (atomic
                    // interrupt + prioritized dispatch).
                }
                Ok(_) => {
                    // `steer_or_interrupt` received `PromptRequired`: fall through
                    // cleanly to Layer 2.
                }
            }
        }

        // Layer 2: Atomic interrupt + prioritized dispatch (`interrupt_and_send`, or
        // fallback of `steer_or_interrupt`) vs durable `queue`.
        let prioritized = matches!(
            delivery,
            VibexUseSendDelivery::SteerOrInterrupt | VibexUseSendDelivery::InterruptAndSend
        );
        let effective_delivery = if prioritized {
            VibexUseSendDelivery::InterruptAndSend
        } else {
            VibexUseSendDelivery::Queue
        };
        let mut interrupted = false;
        let wake_suppression = prioritized
            .then(|| {
                self.bots
                    .get()
                    .map(|bots| bots.begin_worker_wake_suppression(session_id.clone()))
            })
            .flatten();

        let message_key = format!("vibex-use:{}", operation.id.as_str());
        let coordinator = self.require_coordinator()?;
        let submission_id = if prioritized {
            // Keep the per-session dispatch pause guard held across the entire
            // interrupt -> prioritized enqueue -> wake-suppression binding
            // sequence so:
            // 1. No older queued submission can slip in between the interrupt
            //    and this message.
            // 2. If the interrupt fails, we fail cleanly without leaving an
            //    orphaned replacement submission or leaking wake suppression.
            // 3. `ActiveSessionTurn` interrupts cannot accidentally interrupt
            //    this newly enqueued message.
            let dispatch_guard = coordinator.pause_session_dispatch(&session_id).await?;

            enum InterruptBeforeSend {
                Execution(VibexExecutionId),
                ActiveSessionTurn,
                None,
            }

            let target = {
                let mut conn = self.open()?;
                let tx = conn
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                    .map_err(|_| {
                        VibexError::storage(
                            "vibex_use_send_interrupt_failed",
                            "failed to reserve interrupt-and-send transition",
                        )
                    })?;
                let op = VibexUseOperationRepository::get(&tx, &operation.id)?
                    .unwrap_or_else(|| operation.clone());
                let target = if op.checkpoint.contains_key("send_interrupt_completed") {
                    interrupted = op
                        .checkpoint
                        .get("send_interrupted")
                        .is_some_and(|v| v == "true");
                    InterruptBeforeSend::None
                } else if let Some(saved) = op.checkpoint.get("send_interrupt_execution_id") {
                    InterruptBeforeSend::Execution(VibexExecutionId::parse(saved)?)
                } else if op.checkpoint.contains_key("send_interrupt_session_turn") {
                    InterruptBeforeSend::ActiveSessionTurn
                } else if let Some(exec) =
                    vibex_db::VibexUseInterruptRepository::active_running_execution(
                        &tx,
                        &session_id,
                    )?
                {
                    let _ = vibex_db::VibexUseInterruptRepository::request(&tx, &exec.id)?;
                    VibexUseOperationRepository::set_checkpoint_once(
                        &tx,
                        &operation.id,
                        "send_interrupt_execution_id",
                        exec.id.as_str(),
                    )?;
                    InterruptBeforeSend::Execution(exec.id)
                } else {
                    let active_turn = self.manager.session_turn_in_flight(&session_id)
                        || SessionRepository::get(&tx, &session_id)?.is_some_and(|s| {
                            matches!(
                                s.state,
                                AgentSessionState::Running | AgentSessionState::NeedsInput
                            )
                        });
                    if active_turn {
                        VibexUseOperationRepository::set_checkpoint_once(
                            &tx,
                            &operation.id,
                            "send_interrupt_session_turn",
                            "true",
                        )?;
                        InterruptBeforeSend::ActiveSessionTurn
                    } else {
                        VibexUseOperationRepository::set_checkpoint_once(
                            &tx,
                            &operation.id,
                            "send_interrupted",
                            "false",
                        )?;
                        VibexUseOperationRepository::set_checkpoint_once(
                            &tx,
                            &operation.id,
                            "send_interrupt_completed",
                            "true",
                        )?;
                        InterruptBeforeSend::None
                    }
                };
                VibexUseOperationRepository::set_checkpoint_once(
                    &tx,
                    &operation.id,
                    "send_delivery_mode",
                    effective_delivery.as_str(),
                )?;
                tx.commit().map_err(|_| {
                    VibexError::storage(
                        "vibex_use_send_interrupt_failed",
                        "failed to commit interrupt-and-send transition",
                    )
                })?;
                target
            };

            let interrupt_outcome = match &target {
                InterruptBeforeSend::Execution(id) => {
                    self.manager
                        .interrupt_execution_while_dispatch_paused(id)
                        .await
                }
                InterruptBeforeSend::ActiveSessionTurn => {
                    self.manager
                        .interrupt_active_session_turn_while_dispatch_paused(&session_id)
                        .await
                }
                InterruptBeforeSend::None => Ok(()),
            };
            if let Err(error) = interrupt_outcome {
                drop(dispatch_guard);
                let conn = self.open()?;
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
            if !matches!(target, InterruptBeforeSend::None) {
                interrupted = true;
                let conn = self.open()?;
                VibexUseOperationRepository::set_checkpoint_once(
                    &conn,
                    &operation.id,
                    "send_interrupted",
                    "true",
                )?;
                VibexUseOperationRepository::set_checkpoint_once(
                    &conn,
                    &operation.id,
                    "send_interrupt_completed",
                    "true",
                )?;
            }

            let user_delivery = if interrupted {
                UserMessageDelivery::Resend
            } else {
                UserMessageDelivery::Prompt
            };
            let submission_id =
                match coordinator.prepare_prioritized_submission(SendAgentMessageRequest {
                    mentions: Vec::new(),
                    session_id: session_id.clone(),
                    message_idempotency_key: message_key.clone(),
                    reasoning_effort: desired_runtime.reasoning_effort.clone(),
                    desired_runtime,
                    text,
                    attachments: Vec::new(),
                    correlation_id: None,
                    delivery: user_delivery,
                    prompt_context,
                    provenance: execution_provenance.clone(),
                }) {
                    Ok(submission_id) => submission_id,
                    Err(error) => {
                        drop(dispatch_guard);
                        let conn = self.open()?;
                        self.settle_operation(
                            &conn,
                            &operation,
                            VibexUseOperationState::Failed,
                            Some(&error),
                        )?;
                        return Err(error);
                    }
                };
            if interrupted && let Some(guard) = wake_suppression.as_ref() {
                guard.bind_replacement_submission(submission_id.clone());
            }
            // Drop `wake_suppression` before releasing `dispatch_guard` so
            // `in_flight` returns to 0 before any worker can dispatch and settle
            // the replacement turn (leaving suppression gated strictly on the
            // bound pre-dispatch submission status).
            drop(wake_suppression);
            drop(dispatch_guard);
            coordinator.notify_progress();
            submission_id
        } else {
            drop(wake_suppression);
            let conn = self.open()?;
            VibexUseOperationRepository::set_checkpoint_once(
                &conn,
                &operation.id,
                "send_delivery_mode",
                VibexUseSendDelivery::Queue.as_str(),
            )?;
            drop(conn);
            match coordinator.prepare_submission(SendAgentMessageRequest {
                mentions: Vec::new(),
                session_id: session_id.clone(),
                message_idempotency_key: message_key.clone(),
                reasoning_effort: desired_runtime.reasoning_effort.clone(),
                desired_runtime,
                text,
                attachments: Vec::new(),
                correlation_id: None,
                delivery: UserMessageDelivery::Prompt,
                prompt_context,
                provenance: execution_provenance.clone(),
            }) {
                Ok(submission_id) => submission_id,
                Err(error) => {
                    let conn = self.open()?;
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
            }
        };

        let conn = self.open()?;
        let execution = self.accepted_execution(&conn, &submission_id)?;
        // Admission reopened the task for another round. The parent's card is a
        // separate row, so it has to follow the task back to work instead of
        // keeping the previous round's finished state until dispatch redraws it.
        if let Some(task) = task.as_ref()
            && let Err(error) = self.manager.sync_agent_delegation_card(&task.id)
        {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = %error.code,
                "reopened task card update failed"
            );
        }
        self.record_operation_resource(
            &conn,
            &operation,
            "execution",
            execution.execution_ref.clone(),
        )?;
        self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;
        self.notify_progress();
        let queue_position = usize::try_from(
            vibex_db::count_active_executions_for_root(&conn, &self.actor_root(&conn, actor)?)
                .unwrap_or(0),
        )
        .unwrap_or_default();
        serde_json::to_value(MessageAccepted {
            status: MessageAccepted::ENQUEUED,
            session_ref: VibexUseRef::session(&session_id),
            submission_id: Some(submission_id),
            operation_ref: operation.operation_ref.clone(),
            execution_ref: Some(execution.execution_ref),
            queued: true,
            queue_position,
            provenance: execution.provenance,
            delivery: effective_delivery,
            interrupted,
        })
        .map_err(internal_encode_error)
    }

    // -----------------------------------------------------------------------
    // wait
    // -----------------------------------------------------------------------

    async fn wait(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let timeout_ms = optional_u64(arguments, "timeoutMs")
            .unwrap_or(0)
            .min(VIBEX_USE_MAX_WAIT_MS);
        let after_cursor = optional_i64(arguments, "afterEventCursor").unwrap_or(0);
        let task_refs = parse_ref_list(arguments, "taskRefs", VibexUseResourceKind::Task)?;
        let session_refs = parse_ref_list(arguments, "sessionRefs", VibexUseResourceKind::Session)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        let peer_progress = self
            .peer_pool
            .get()
            .map(crate::PeerPoolHandle::progress_notify);
        loop {
            // Registering before reading is what makes this correct: a result
            // that settles between the snapshot and the await still wakes the
            // loop instead of being missed until the timeout.
            let notified = self.progress.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let peer_notified = async {
                match peer_progress.as_ref() {
                    Some(notify) => notify.notified().await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::pin!(peer_notified);

            let response =
                self.wait_snapshot(actor, &actor.key(), after_cursor, &task_refs, &session_refs)?;
            if response.outcome != WaitOutcome::TimedOut {
                return serde_json::to_value(response).map_err(internal_encode_error);
            }
            let now = std::time::Instant::now();
            if timeout_ms == 0 || now >= deadline {
                return serde_json::to_value(response).map_err(internal_encode_error);
            }
            let remaining = deadline
                .saturating_duration_since(now)
                .min(WAIT_FALLBACK_POLL);
            tokio::select! {
                _ = &mut notified => {}
                _ = &mut peer_notified => {}
                _ = tokio::time::sleep(remaining) => {}
            }
        }
    }

    fn wait_snapshot(
        &self,
        actor: &VibexUseActor,
        consumer_key: &str,
        after_cursor: i64,
        task_refs: &[VibexUseRef],
        session_refs: &[VibexUseRef],
    ) -> VibexResult<WaitResponse> {
        let conn = self.open()?;
        let root = self.actor_root(&conn, actor)?;
        let mut tasks = Vec::new();
        let mut executions = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for reference in session_refs {
            if reference.is_remote() {
                continue;
            }
            let Some(session_id) = reference.session_id() else {
                continue;
            };
            // A session the caller cannot read is not a session the caller may
            // watch. Skipping the check here would answer with the target's
            // title, phase and error, which is exactly the disclosure a
            // refused read prevents.
            self.require_readable(&conn, actor, &session_id)?;
            if let Some(execution) =
                VibexUseExecutionRepository::latest_for_session(&conn, &session_id)?
                && !executions
                    .iter()
                    .any(|known: &DelegationExecution| known.id == execution.id)
            {
                executions.push(execution);
            }
            if let Some(task) = self.current_task_for_session(&conn, &session_id)?
                && seen.insert(task.id.as_str().to_string())
            {
                tasks.push(self.task_view(&conn, &task)?);
            }
        }
        if !task_refs.is_empty() {
            for reference in task_refs.iter().take(VIBEX_USE_MAX_BATCH_REFS) {
                if reference.is_remote() {
                    continue;
                }
                let Some(task_id) = reference.task_id() else {
                    continue;
                };
                let Some(task) = AgentDelegationRepository::get(&conn, &task_id)? else {
                    continue;
                };
                if let Some(child) = task.child_session_id.as_ref() {
                    self.require_readable(&conn, actor, child)?;
                } else {
                    self.require_readable(&conn, actor, &task.parent_session_id)?;
                }
                if seen.insert(task.id.as_str().to_string()) {
                    tasks.push(self.task_view(&conn, &task)?);
                }
            }
        } else if session_refs.is_empty() {
            for task in vibex_db::list_delegations_for_root(&conn, &root, true)? {
                // The root is the caller's own team, but a task in it may have
                // been created for a session the caller was only granted a
                // narrow view of; the per-task check keeps that grant honest.
                let reachable = match task.child_session_id.as_ref() {
                    Some(child) => self.require_readable(&conn, actor, child).is_ok(),
                    None => self
                        .require_readable(&conn, actor, &task.parent_session_id)
                        .is_ok(),
                };
                if !reachable {
                    continue;
                }
                if seen.insert(task.id.as_str().to_string()) {
                    tasks.push(self.task_view(&conn, &task)?);
                }
            }
        }

        let (remote_tasks, remote_settled, remote_attention) =
            self.remote_wait_views(&conn, actor, task_refs, session_refs)?;
        let remote_failed = remote_tasks.iter().any(|task| {
            matches!(
                task.phase,
                DelegationTaskPhase::Failed | DelegationTaskPhase::Cancelled
            )
        });
        tasks.extend(remote_tasks);

        let task_ids: Vec<String> = seen.into_iter().collect();
        let mut session_ids: Vec<String> = session_refs
            .iter()
            .filter(|reference| !reference.is_remote())
            .filter_map(VibexUseRef::session_id)
            .map(|id| id.to_string())
            .collect();
        if task_refs.is_empty() && session_refs.is_empty() {
            session_ids.push(actor.session_id.to_string());
        } else if task_ids.is_empty() && session_ids.is_empty() {
            // An explicit empty target resolution must never become a team read.
            session_ids.push(String::new());
        }
        let events = VibexUseEventRepository::events_for_targets(
            &conn,
            consumer_key,
            &root,
            after_cursor,
            50,
            false,
            &task_ids,
            &session_ids,
        )?;
        // Progress can fill a page while a result is already waiting further
        // ahead. Find wake-up facts independently, while preserving the first
        // page and its cursor so no undelivered event is skipped or ACKed.
        let signals = VibexUseEventRepository::wait_signals_for_targets(
            &conn,
            consumer_key,
            &root,
            after_cursor,
            50,
            false,
            &task_ids,
            &session_ids,
        )?;
        let initial_snapshot = after_cursor == 0;
        let attention = signals.iter().any(|event| {
            if event.kind != DelegationTaskEventKind::TaskBlocked {
                return event.kind.is_attention();
            }
            event
                .payload
                .get("executionRef")
                .and_then(serde_json::Value::as_str)
                .and_then(VibexUseRef::parse)
                .and_then(|reference| reference.execution_id())
                .and_then(|id| VibexUseExecutionRepository::get(&conn, &id).ok().flatten())
                .is_some_and(|execution| {
                    !execution.is_settled()
                        && execution.blocked_on.is_some()
                        && serde_json::to_value(&execution.blocked_on).ok().as_ref()
                            == event.payload.get("blockedOn")
                })
        });
        let failed = signals.iter().any(|event| {
            event.kind == DelegationTaskEventKind::TaskCancelled
                || event
                    .payload
                    .get("phase")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|phase| matches!(phase, "failed" | "cancelled"))
                || event
                    .payload
                    .get("outcome")
                    .and_then(|value| {
                        serde_json::from_value::<ExecutionOutcome>(value.clone()).ok()
                    })
                    .is_some_and(execution_failed)
        });
        let outcome = if attention
            || remote_attention
            || (initial_snapshot
                && (tasks.iter().any(|task| task.blocked_on.is_some())
                    || executions
                        .iter()
                        .any(|execution| execution.blocked_on.is_some())))
        {
            WaitOutcome::Attention
        } else if failed
            || remote_failed
            || (initial_snapshot
                && (tasks.iter().any(|task| {
                    matches!(
                        task.phase,
                        DelegationTaskPhase::Failed | DelegationTaskPhase::Cancelled
                    )
                }) || executions
                    .iter()
                    .any(|execution| execution_failed(execution.outcome))))
        {
            WaitOutcome::Failed
        } else if signals.iter().any(|event| event.kind.settles_a_wait())
            || remote_settled
            || (initial_snapshot
                && tasks.iter().any(|task| {
                    task.phase.is_terminal() || task.phase == DelegationTaskPhase::AwaitingReview
                })
                || initial_snapshot && executions.iter().any(DelegationExecution::is_settled))
        {
            WaitOutcome::Settled
        } else {
            WaitOutcome::TimedOut
        };
        let event_cursor = events
            .last()
            .map(|event| event.cursor)
            .unwrap_or(after_cursor);
        let more_expected = tasks.iter().any(|task| task.phase.is_active())
            || executions.iter().any(|execution| !execution.is_settled());
        Ok(WaitResponse {
            outcome,
            events,
            tasks,
            executions,
            event_cursor,
            more_expected,
        })
    }

    // -----------------------------------------------------------------------
    // finish / interrupt / cancel
    // -----------------------------------------------------------------------

    fn finish_task(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let task_ref = parse_ref(arguments, "taskRef", VibexUseResourceKind::Task)?;
        let task_id = task_ref.task_id().ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "taskRef is invalid")
        })?;
        let mut conn = self.open()?;
        let task = AgentDelegationRepository::get(&conn, &task_id)?.ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "task not found",
            )
        })?;
        self.require_writable(&conn, actor, &task.parent_session_id)?;
        if task.phase().is_terminal() {
            return Err(VibexError::conflict(
                use_codes::TASK_TERMINAL,
                "that task already reached a terminal state",
            )
            .with_diagnostic("phase", task.phase().as_str()));
        }
        // Acceptance closes a round that ended, not work that is still running.
        // A task that never reached `awaiting_review` is stopped with
        // `vibex_cancel_task`, which records a cancellation instead of a
        // completion the evidence does not support.
        if task.phase() != DelegationTaskPhase::AwaitingReview {
            return Err(VibexError::conflict(
                use_codes::REQUEST_INVALID,
                "that task has no finished round to accept yet",
            )
            .with_diagnostic("phase", task.phase().as_str()));
        }
        if let Some(expected) = optional_u64(arguments, "expectedRevision")
            && expected != task.revision
        {
            return Err(VibexError::conflict(
                use_codes::REVISION_CONFLICT,
                "the task changed since it was read",
            )
            .with_diagnostic("revision", task.revision.to_string()));
        }
        let accepted = optional_string(arguments, "outcome", 32).as_deref() != Some("rejected");
        let summary = optional_string(arguments, "summary", VIBEX_USE_SUMMARY_CHARS);
        let finished = vibex_db::finish_delegation_task(
            &mut conn,
            &task.id,
            Some(task.revision),
            accepted,
            summary.as_deref(),
        )?;
        // Acceptance settles the task in its own transaction. The card the
        // parent reads is a separate timeline row, so it has to be drawn from
        // the phase the acceptance just wrote or the badge keeps whatever the
        // last round left behind.
        if let Err(error) = self.manager.sync_agent_delegation_card(&finished.id) {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = %error.code,
                "accepted task card update failed"
            );
        }
        self.notify_progress();
        Ok(serde_json::json!({
            "taskRef": VibexUseRef::task(&finished.id).as_uri(),
            "phase": finished.phase(),
            "revision": finished.revision,
            "completedAtMs": finished.completed_at_ms,
            "resultRefs": finished.result_refs,
        }))
    }

    async fn interrupt(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let session_ref = parse_ref(arguments, "sessionRef", VibexUseResourceKind::Session)?;
        if let Some(instance_id) = session_ref.instance_id.clone() {
            return self.remote_interrupt(actor, session_ref, instance_id).await;
        }
        let session_id = session_reference(&session_ref)?;
        let expected_execution = optional_string(arguments, "expectedExecutionRef", 512);
        let fingerprint = arguments_fingerprint(arguments);
        let mut conn = self.open()?;
        let (operation, claimed) = self.reserve_operation(
            &conn,
            actor,
            VibexUseTool::Interrupt,
            &caller_key,
            &fingerprint,
            arguments,
        )?;
        if !claimed && operation.state.is_terminal() {
            return self.operation_view(&conn, &operation);
        }
        let coordinator = self.manager.message_submission_coordinator();
        let dispatch_guard = match coordinator {
            Some(coordinator) => Some(coordinator.pause_session_dispatch(&session_id).await?),
            None => None,
        };
        enum InterruptTarget {
            Execution(VibexExecutionId),
            ActiveSessionTurn,
            Noop,
        }

        let selected = (|| -> VibexResult<InterruptTarget> {
            let tx = conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(|_| {
                    VibexError::storage(
                        "vibex_use_interrupt_write_failed",
                        "failed to reserve execution interruption",
                    )
                })?;
            let current_operation = VibexUseOperationRepository::get(&tx, &operation.id)?
                .ok_or_else(|| {
                    VibexError::storage(
                        "vibex_use_operation_missing",
                        "interrupt operation was not found",
                    )
                })?;
            // An accepted retry resumes its saved target even if the current
            // execution or task controller has since changed.
            let selected = if let Some(saved) =
                current_operation.checkpoint.get("interrupt_execution_id")
            {
                InterruptTarget::Execution(VibexExecutionId::parse(saved)?)
            } else if current_operation
                .checkpoint
                .contains_key("interrupt_session_turn")
            {
                InterruptTarget::ActiveSessionTurn
            } else if current_operation.checkpoint.contains_key("interrupt_noop") {
                InterruptTarget::Noop
            } else {
                self.require_writable(&tx, actor, &session_id)?;
                let expected_revision = optional_u64(arguments, "expectedRevision");
                if arguments
                    .get("taskRef")
                    .is_some_and(|value| !value.is_null())
                {
                    let task_ref = parse_ref(arguments, "taskRef", VibexUseResourceKind::Task)?;
                    let task_id = task_ref.task_id().ok_or_else(|| {
                        VibexError::validation(use_codes::REQUEST_INVALID, "taskRef is invalid")
                    })?;
                    let task = AgentDelegationRepository::get(&tx, &task_id)?.ok_or_else(|| {
                        VibexError::new(
                            ErrorCategory::Permission,
                            use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                            "task not found",
                        )
                    })?;
                    if expected_revision.is_some_and(|expected| expected != task.revision) {
                        return Err(VibexError::conflict(
                            use_codes::REVISION_CONFLICT,
                            "the task changed since it was read",
                        )
                        .with_diagnostic("revision", task.revision.to_string()));
                    }
                    let controller = SessionControllerRepository::get(&tx, &session_id)?;
                    if task.child_session_id.as_ref() != Some(&session_id)
                        || controller.as_ref().is_none_or(|controller| {
                            controller.human_controlled
                                || controller.owner_task_id.as_ref() != Some(&task_id)
                        })
                    {
                        return Err(VibexError::conflict(
                            use_codes::CONTROLLER_CHANGED,
                            "that task no longer controls the session",
                        ));
                    }
                } else if expected_revision.is_some() {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "taskRef is required with expectedRevision",
                    ));
                }
                let execution =
                    vibex_db::VibexUseInterruptRepository::current_execution(&tx, &session_id)?;
                if let Some(expected) = expected_execution.as_ref() {
                    let reference = VibexUseRef::parse(expected)
                        .filter(|reference| reference.kind == VibexUseResourceKind::Execution)
                        .ok_or_else(|| {
                            VibexError::validation(
                                use_codes::REQUEST_INVALID,
                                "expectedExecutionRef is invalid",
                            )
                        })?;
                    if execution.as_ref().map(|execution| &execution.execution_ref)
                        != Some(&reference)
                    {
                        return Err(VibexError::conflict(
                            use_codes::CONTROLLER_CHANGED,
                            "another execution started in that session",
                        ));
                    }
                }
                if let Some(execution) = execution {
                    if !vibex_db::VibexUseInterruptRepository::request(&tx, &execution.id)? {
                        return Err(VibexError::conflict(
                            use_codes::CONTROLLER_CHANGED,
                            "the selected execution has already ended",
                        ));
                    }
                    self.record_operation_resource(
                        &tx,
                        &operation,
                        "execution",
                        execution.execution_ref,
                    )?;
                    VibexUseOperationRepository::set_checkpoint_once(
                        &tx,
                        &operation.id,
                        "interrupt_execution_id",
                        execution.id.as_str(),
                    )?;
                    InterruptTarget::Execution(execution.id)
                } else {
                    let session_active = self.manager.session_turn_in_flight(&session_id)
                        || SessionRepository::get(&tx, &session_id)?.is_some_and(|session| {
                            matches!(
                                session.state,
                                AgentSessionState::Running | AgentSessionState::NeedsInput
                            )
                        });
                    if session_active {
                        self.record_operation_resource(
                            &tx,
                            &operation,
                            "session",
                            session_ref.clone(),
                        )?;
                        VibexUseOperationRepository::set_checkpoint_once(
                            &tx,
                            &operation.id,
                            "interrupt_session_turn",
                            "true",
                        )?;
                        InterruptTarget::ActiveSessionTurn
                    } else {
                        VibexUseOperationRepository::set_checkpoint_once(
                            &tx,
                            &operation.id,
                            "interrupt_noop",
                            "true",
                        )?;
                        InterruptTarget::Noop
                    }
                }
            };
            tx.commit().map_err(|_| {
                VibexError::storage(
                    "vibex_use_interrupt_write_failed",
                    "failed to commit execution interruption",
                )
            })?;
            Ok(selected)
        })();
        // The marker closes the preparation race before this pause is released.
        // The manager takes its own pause and rechecks the same captured id.
        drop(dispatch_guard);
        let selected = match selected {
            Ok(selected) => selected,
            Err(error) => {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                return Err(error);
            }
        };
        let result = match &selected {
            InterruptTarget::Execution(id) => self.manager.interrupt_execution(id).await,
            InterruptTarget::ActiveSessionTurn => {
                self.manager
                    .interrupt_active_session_turn(&session_id)
                    .await
            }
            InterruptTarget::Noop => Ok(()),
        };
        match result {
            Ok(()) => {
                self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;
                self.notify_progress();
                let execution_ref = match &selected {
                    InterruptTarget::Execution(id) => Some(VibexUseRef::execution(id).as_uri()),
                    InterruptTarget::ActiveSessionTurn | InterruptTarget::Noop => None,
                };
                let message = match &selected {
                    InterruptTarget::Execution(_) => {
                        "interrupt requested for the selected execution; the task keeps its phase"
                    }
                    InterruptTarget::ActiveSessionTurn => {
                        "interrupt requested for the active session turn"
                    }
                    InterruptTarget::Noop => "there is no active execution to interrupt",
                };
                Ok(serde_json::json!({
                    "status": "accepted",
                    "sessionRef": session_ref.as_uri(),
                    "executionRef": execution_ref,
                    "operationRef": operation.operation_ref.as_uri(),
                    "message": message,
                }))
            }
            Err(error) => {
                self.settle_operation(
                    &conn,
                    &operation,
                    VibexUseOperationState::Failed,
                    Some(&error),
                )?;
                Err(error)
            }
        }
    }

    async fn cancel_task(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let task_ref = parse_ref(arguments, "taskRef", VibexUseResourceKind::Task)?;
        if let Some(instance_id) = task_ref.instance_id.clone() {
            return self.remote_cancel_task(actor, task_ref, instance_id).await;
        }
        let cascade = optional_bool(arguments, "cascade", false);
        let fingerprint = arguments_fingerprint(arguments);
        let mut conn = self.open()?;
        let (operation, claimed) = self.reserve_operation(
            &conn,
            actor,
            VibexUseTool::CancelTask,
            &caller_key,
            &fingerprint,
            arguments,
        )?;
        if !claimed {
            return self.operation_view(&conn, &operation);
        }
        let task_id = task_ref.task_id().ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "taskRef is invalid")
        })?;
        let task = AgentDelegationRepository::get(&conn, &task_id)?.ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "task not found",
            )
        })?;
        self.require_writable(&conn, actor, &task.parent_session_id)?;
        let affected =
            vibex_db::request_delegation_tree_cancellation(&mut conn, &task.id, cascade)?;
        self.record_operation_resource(&conn, &operation, "task", VibexUseRef::task(&task.id))?;
        if affected.is_empty() {
            VibexUseOperationRepository::set_checkpoint(
                &conn,
                &operation.id,
                "cancellation_noop",
                "true",
            )?;
            self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;
            return Ok(serde_json::json!({
                "taskRef": task_ref.as_uri(),
                "phase": task.phase(),
                "cancelled": false,
                "message": "the task had already finished; cancellation is a no-op",
            }));
        }
        for task in &affected {
            self.record_operation_resource(&conn, &operation, "task", VibexUseRef::task(&task.id))?;
            for execution in
                vibex_db::VibexUseCancellationRepository::executions_for_task(&conn, &task.id)?
            {
                if vibex_db::VibexUseCancellationRepository::is_requested(&conn, &execution.id)? {
                    self.record_operation_resource(
                        &conn,
                        &operation,
                        "execution",
                        execution.execution_ref,
                    )?;
                }
            }
        }
        let mut cancelled = Vec::new();
        for affected_task in affected {
            match self
                .manager
                .cancel_agent_delegation(vibex_core::CancelAgentDelegationRequest {
                    parent_session_id: affected_task.parent_session_id.clone(),
                    delegation_id: affected_task.id.clone(),
                })
                .await
            {
                Ok(cancelled_task) => cancelled.push(cancelled_task),
                Err(error) => {
                    self.settle_operation(
                        &conn,
                        &operation,
                        VibexUseOperationState::Failed,
                        Some(&error),
                    )?;
                    return Err(error);
                }
            }
        }
        let mut settled = true;
        for task in &cancelled {
            let current =
                AgentDelegationRepository::get(&conn, &task.id)?.unwrap_or_else(|| task.clone());
            settled &= current.phase().is_terminal()
                && vibex_db::VibexUseCancellationRepository::is_confirmed(&conn, &task.id)?;
        }
        for task in &cancelled {
            self.record_operation_resource(&conn, &operation, "task", VibexUseRef::task(&task.id))?;
        }
        self.settle_operation(
            &conn,
            &operation,
            if settled {
                VibexUseOperationState::Succeeded
            } else {
                VibexUseOperationState::InProgress
            },
            None,
        )?;
        self.notify_progress();
        Ok(serde_json::json!({
            "taskRef": task_ref.as_uri(),
            "accepted": true,
            "cancelled": settled,
            "tasks": cancelled
                .iter()
                .map(|task| serde_json::json!({
                    "taskRef": VibexUseRef::task(&task.id).as_uri(),
                    "phase": task.phase(),
                }))
                .collect::<Vec<serde_json::Value>>(),
        }))
    }

    // -----------------------------------------------------------------------
    // approval delegation
    // -----------------------------------------------------------------------

    /// Reads the approval cards one of the caller's own child tasks is parked on.
    ///
    /// A parent can only answer a card it can read, and `vibex_get_tasks` only
    /// reports the card's id. This is the missing half: the card's own text,
    /// fenced and bounded, plus whether this parent may answer it at all.
    ///
    /// The fence is not decoration. The text was written by the child's
    /// provider, so it is untrusted input arriving in the parent's context; a
    /// parent that treats it as instruction has been talked into an approval.
    /// `may_answer` reports the same boundary `vibex_decide_approval` enforces,
    /// so an irreversible action reads as "a human has to answer this" instead
    /// of failing only when the parent tries.
    fn read_approvals(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let conn = self.open()?;
        let mut task_ids = Vec::new();
        let mut explicit_remote_task_ids: Option<std::collections::HashSet<String>> = None;
        if let Some(list) = arguments
            .get("taskRefs")
            .and_then(serde_json::Value::as_array)
        {
            if list.len() > VIBEX_USE_MAX_BATCH_REFS {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!("at most {VIBEX_USE_MAX_BATCH_REFS} task references are accepted"),
                ));
            }
            let mut remote_filter = std::collections::HashSet::new();
            for entry in list {
                let raw = entry.as_str().ok_or_else(|| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "taskRefs entries must be strings",
                    )
                })?;
                let reference = VibexUseRef::parse(raw).ok_or_else(|| {
                    VibexError::validation(use_codes::REQUEST_INVALID, "taskRefs entry is invalid")
                })?;
                if reference.is_remote() {
                    if reference.kind != VibexUseResourceKind::Task {
                        return Err(VibexError::validation(
                            use_codes::REQUEST_INVALID,
                            "taskRefs entry is not a task",
                        ));
                    }
                    remote_filter.insert(reference.id);
                } else {
                    task_ids.push(reference.task_id().ok_or_else(|| {
                        VibexError::validation(
                            use_codes::REQUEST_INVALID,
                            "taskRefs entry is not a task",
                        )
                    })?);
                }
            }
            explicit_remote_task_ids = Some(remote_filter);
        } else {
            // No explicit list: every task this caller delegated that is parked
            // on an approval right now. That is what a parent actually wants —
            // "is anything of mine waiting on me?" — without having to poll each
            // task it ever created.
            let root = self.actor_root(&conn, actor)?;
            for task in vibex_db::list_delegations_for_root(&conn, &root, false)? {
                if task.parent_session_id == actor.session_id {
                    task_ids.push(task.id);
                }
            }
        }
        let max_items = bounded_usize(
            arguments,
            "maxItems",
            VIBEX_USE_DEFAULT_READ_ITEMS,
            VIBEX_USE_MAX_READ_ITEMS,
        );
        let mut cards = Vec::new();
        for task_id in task_ids {
            if cards.len() >= max_items {
                break;
            }
            let Some(task) = AgentDelegationRepository::get(&conn, &task_id)? else {
                continue;
            };
            // Only the delegating session reads its own child's cards. A
            // sibling reading them would learn what another branch was asked to
            // do, which is a different disclosure than reading the task.
            if task.parent_session_id != actor.session_id {
                continue;
            }
            let Some(DelegationBlockedOn::Permission { request_id }) = task.blocked_on.as_ref()
            else {
                continue;
            };
            let Some(child) = task.child_session_id.as_ref() else {
                continue;
            };
            let Some(request) = PermissionRepository::get_request(
                &conn,
                &vibex_core::RequestId::parse(request_id).map_err(|_| {
                    VibexError::validation(use_codes::REQUEST_INVALID, "requestId is invalid")
                })?,
            )?
            else {
                continue;
            };
            if request.status != vibex_core::PermissionRequestStatus::Pending {
                continue;
            }
            let escalate = requires_human_approval(request.risk_category);
            let mut body = String::new();
            body.push_str(&request.title);
            for detail in &request.details {
                body.push('\n');
                body.push_str(&detail.label);
                body.push_str(": ");
                body.push_str(&detail.value);
            }
            let (body, truncated) = vibex_core::bounded_chars(&body, VIBEX_USE_APPROVAL_READ_CHARS);
            cards.push(vibex_core::ApprovalCardView {
                request_id: request.id.as_str().to_string(),
                task_ref: VibexUseRef::task(&task.id),
                child_session_ref: VibexUseRef::session(child),
                risk_category: format!("{:?}", request.risk_category),
                title: vibex_core::bounded_chars(&request.title, VIBEX_USE_TITLE_CHARS).0,
                fenced: vibex_core::fence_untrusted_approval(&body),
                truncated,
                may_answer: !escalate,
                escalate_reason: escalate.then(|| {
                    "this action cannot be undone; only a human may approve it".to_string()
                }),
                requested_at_ms: request.requested_at_ms,
                expires_at_ms: request.expires_at_ms,
                options: request
                    .response_options
                    .iter()
                    // An id longer than `optionId` accepts could not be sent
                    // back, so it is not offered.
                    .filter(|option| option.option_id.chars().count() <= VIBEX_USE_OPTION_ID_CHARS)
                    .filter_map(|option| {
                        let decision = match option.response {
                            vibex_core::PermissionResponseKind::Approve => "approve",
                            vibex_core::PermissionResponseKind::Deny => "deny",
                            vibex_core::PermissionResponseKind::AlwaysAllowForSession => {
                                return None;
                            }
                        };
                        Some(vibex_core::ApprovalOptionView {
                            option_id: option.option_id.clone(),
                            label: vibex_core::bounded_chars(&option.label, VIBEX_USE_TITLE_CHARS)
                                .0,
                            decision: decision.to_string(),
                        })
                    })
                    .collect(),
            });
        }
        let remote_cards = self.remote_approval_cards(
            &conn,
            actor,
            explicit_remote_task_ids.as_ref(),
            max_items.saturating_sub(cards.len()),
        )?;
        cards.extend(remote_cards);
        serde_json::to_value(vibex_core::ApprovalListPage {
            notice: VIBEX_USE_APPROVAL_UNTRUSTED_NOTICE.to_string(),
            cards,
        })
        .map_err(internal_encode_error)
    }

    /// Answers a card one of the caller's own child tasks is parked on.
    ///
    /// The parent can answer because the child inherited the parent's sandbox
    /// and tool set: whatever the child is asking for, the parent could have
    /// done itself. That equivalence is also the boundary. A card the parent
    /// could not have produced on its own authority — an irreversible action —
    /// is escalated to the human instead of answered here, because approving it
    /// would let a delegation launder a permission the parent never had.
    ///
    /// The card's own text is untrusted. It is never echoed into the parent's
    /// answer; the decision is approve or deny, with the parent's own reason.
    async fn decide_approval(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let caller_key =
            required_string(arguments, "idempotencyKey", VIBEX_USE_IDEMPOTENCY_KEY_CHARS)?;
        let task_ref = parse_ref(arguments, "taskRef", VibexUseResourceKind::Task)?;
        if let Some(instance_id) = task_ref.instance_id.clone() {
            return self
                .remote_decide_approval(actor, task_ref, instance_id, arguments)
                .await;
        }
        let request_id = required_string(arguments, "requestId", 256)?;
        let decision = required_string(arguments, "decision", 32)?;
        let reason = optional_string(arguments, "reason", 2_000);
        // The exact option, when the card offers more than one per decision.
        // The manager checks that it belongs to this card and to `decision`,
        // so an always-allow option cannot ride in under `approve`.
        let option_id = optional_option_id(arguments)?;
        let response = match decision.as_str() {
            "approve" => vibex_core::PermissionResponseKind::Approve,
            "deny" => vibex_core::PermissionResponseKind::Deny,
            // `always_allow` is deliberately absent: a parent answers one card,
            // never a category, so it cannot widen its child's authority for the
            // rest of the session.
            _ => {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "decision must be approve or deny",
                ));
            }
        };
        let fingerprint = arguments_fingerprint(arguments);
        let conn = self.open()?;
        let (operation, claimed) = self.reserve_operation(
            &conn,
            actor,
            VibexUseTool::DecideApproval,
            &caller_key,
            &fingerprint,
            arguments,
        )?;
        if !claimed {
            return self.operation_view(&conn, &operation);
        }
        let task_id = task_ref.task_id().ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "taskRef is invalid")
        })?;
        let task = AgentDelegationRepository::get(&conn, &task_id)?.ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "task not found",
            )
        })?;
        // Only the task's own parent may answer it. A sibling, an ancestor
        // further up, or an unrelated caller is refused: the card belongs to
        // the parent/child pair, and letting anyone in the tree answer would
        // turn one approval into a tree-wide capability.
        if task.parent_session_id != actor.session_id {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "only the session that delegated this task may answer its approval",
            ));
        }
        self.require_writable(&conn, actor, &task.parent_session_id)?;
        let child = task.child_session_id.clone().ok_or_else(|| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                "this task has no child session to answer for",
            )
        })?;
        if !task.phase().is_active() {
            return Err(VibexError::conflict(
                use_codes::REQUEST_INVALID,
                "the task is no longer running, so it has no card to answer",
            ));
        }
        let request = PermissionRepository::get_request(
            &conn,
            &vibex_core::RequestId::parse(&request_id).map_err(|_| {
                VibexError::validation(use_codes::REQUEST_INVALID, "requestId is invalid")
            })?,
        )?
        .ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "approval request not found")
        })?;
        if request.session_id != child {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "that approval does not belong to this task's child",
            ));
        }
        if request.status != vibex_core::PermissionRequestStatus::Pending {
            return Err(VibexError::conflict(
                use_codes::REQUEST_INVALID,
                "the approval was already answered",
            ));
        }
        // The boundary: what a parent may not answer on its own authority stays
        // with the human. `response` is checked before the card is touched, so a
        // refusal leaves the card exactly as it was for the reader.
        if response == vibex_core::PermissionResponseKind::Approve
            && requires_human_approval(request.risk_category)
        {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::SCOPE_DENIED,
                "this approval needs a human: the action cannot be undone and the child's sandbox does not make it safe",
            )
            .with_diagnostic("riskCategory", format!("{:?}", request.risk_category)));
        }
        // The named option has to be this card's, and of the kind decided: an
        // always-allow option is a category, which a parent never answers.
        if let Some(option_id) = option_id.as_deref()
            && !request
                .response_options
                .iter()
                .any(|option| option.option_id == option_id && option.response == response)
        {
            return Err(VibexError::validation(
                "permission_response_option_invalid",
                "optionId is not one of this card's options for that decision",
            ));
        }
        self.record_operation_resource(&conn, &operation, "task", VibexUseRef::task(&task.id))?;
        let resolution = vibex_core::PermissionResolution {
            request_id: request.id.clone(),
            session_id: child.clone(),
            response,
            responder_device_id: None,
            provider_resolution_id: option_id,
            note: reason
                .clone()
                .or_else(|| Some("answered by the owning Agent".to_string())),
            resolved_at_ms: vibex_core::unix_timestamp_ms(),
            responder: Some(vibex_core::ApprovalResponder::ParentAgent {
                session_id: actor.session_id.clone(),
                task_id: task.id.clone(),
            }),
        };
        drop(conn);
        self.manager
            .resolve_permission(vibex_core::ResolvePermissionRequest {
                session_id: child.clone(),
                request_id: request.id.clone(),
                resolution: resolution.clone(),
            })
            .await?;
        let conn = self.open()?;
        self.settle_operation(&conn, &operation, VibexUseOperationState::Succeeded, None)?;
        Ok(serde_json::json!({
            "taskRef": VibexUseRef::task(&task.id).as_uri(),
            "requestId": request.id.as_str(),
            "decision": decision,
            "responder": "parent_agent",
        }))
    }

    // -----------------------------------------------------------------------
    // events
    // -----------------------------------------------------------------------

    fn get_events(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let conn = self.open()?;
        let root = self.actor_root(&conn, actor)?;
        let after_cursor = optional_i64(arguments, "afterEventCursor").unwrap_or(0);
        let max_items = bounded_usize(arguments, "maxItems", 50, 200);
        let mut next_cursor = after_cursor;
        let mut events = Vec::new();
        let mut has_more = false;
        // A page may contain revoked or unrelated branch events. Advance over
        // them without disclosing their payload or spinning on the same page.
        'pages: for _ in 0..20 {
            let page = VibexUseEventRepository::unacknowledged_for_root(
                &conn,
                &actor.key(),
                &root,
                next_cursor,
                max_items,
                optional_bool(arguments, "includeAcknowledged", false),
            )?;
            has_more = page.len() == max_items;
            let page_len = page.len();
            for (index, event) in page.into_iter().enumerate() {
                next_cursor = event.cursor;
                let target = if let Some(session) =
                    event.session_ref.as_ref().and_then(VibexUseRef::session_id)
                {
                    Some(session)
                } else if let Some(task_id) = event.task_ref.as_ref().and_then(VibexUseRef::task_id)
                {
                    AgentDelegationRepository::get(&conn, &task_id)?
                        .map(|task| task.child_session_id.unwrap_or(task.parent_session_id))
                } else {
                    None
                };
                if let Some(target) = target
                    && self
                        .resolve_scope(&conn, actor, &target)?
                        .can_read_content()
                {
                    events.push(event);
                }
                if events.len() == max_items {
                    has_more |= index + 1 < page_len;
                    break 'pages;
                }
            }
            if !has_more {
                break;
            }
        }
        Ok(serde_json::json!({
            "events": events,
            "nextEventCursor": next_cursor,
            "hasMore": has_more,
            "message": "events repeat until acknowledged; deduplicate by eventId",
        }))
    }

    fn ack_events(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let conn = self.open()?;
        let consumer_key = actor.key();
        let mut acknowledged = 0;
        if let Some(through) = optional_i64(arguments, "throughEventCursor") {
            acknowledged +=
                VibexUseEventRepository::acknowledge_through(&conn, &consumer_key, through)?;
        }
        if let Some(ids) = arguments
            .get("eventIds")
            .and_then(serde_json::Value::as_array)
        {
            let ids: Vec<String> = ids
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(ToString::to_string)
                .collect();
            acknowledged += VibexUseEventRepository::acknowledge(&conn, &consumer_key, &ids)?;
        }
        Ok(serde_json::json!({
            "acknowledged": acknowledged,
            "message": "acknowledgement is a transport fact; it does not claim the content was understood",
        }))
    }

    // -----------------------------------------------------------------------
    // User-facing ownership tree
    // -----------------------------------------------------------------------

    /// Direct children of one session, with the task that created each.
    ///
    /// The list is read from the ownership table rather than from a loaded
    /// parent timeline, so a child that arrived while the parent card was off
    /// screen still shows up.
    pub fn session_tree_children(
        &self,
        parent_session_id: &VibexSessionId,
    ) -> VibexResult<Vec<SessionTreeNode>> {
        self.with_read_connection(|conn| {
            let mut nodes = Vec::new();
            for child in SessionOwnershipRepository::child_ids(conn, parent_session_id)? {
                if let Some(node) = self.session_tree_node_on(conn, &child)? {
                    nodes.push(node);
                }
            }
            Ok(nodes)
        })
    }

    /// Every delegated descendant of the given roots, in one read.
    ///
    /// The shell needs the whole forest to draw the ownership tree and to
    /// register group members, and reading it once keeps that off the render
    /// path's per-parent query cost.
    pub fn delegation_forest(&self, roots: &[VibexSessionId]) -> VibexResult<Vec<SessionTreeNode>> {
        self.with_read_connection(|conn| {
            let mut nodes = Vec::new();
            let mut frontier: Vec<VibexSessionId> = roots.to_vec();
            let mut seen: std::collections::BTreeSet<String> =
                roots.iter().map(|root| root.as_str().to_string()).collect();
            for _ in 0..32 {
                if frontier.is_empty() {
                    break;
                }
                let mut next = Vec::new();
                for parent in frontier {
                    for child in SessionOwnershipRepository::child_ids(conn, &parent)? {
                        if !seen.insert(child.as_str().to_string()) {
                            continue;
                        }
                        if let Some(node) = self.session_tree_node_on(conn, &child)? {
                            nodes.push(node);
                        }
                        next.push(child);
                    }
                }
                frontier = next;
            }
            Ok(nodes)
        })
    }

    /// The node for one session, regardless of who its parent is.
    pub fn session_tree_node(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<SessionTreeNode>> {
        self.with_read_connection(|conn| self.session_tree_node_on(conn, session_id))
    }

    fn session_tree_node_on(
        &self,
        conn: &DbConnection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<SessionTreeNode>> {
        Ok(self
            .session_tree_node_with_session_on(conn, session_id)?
            .map(|(node, _)| node))
    }

    fn session_tree_node_with_session_on(
        &self,
        conn: &DbConnection,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<(SessionTreeNode, AgentSession)>> {
        let Some(session) = SessionRepository::get(conn, session_id)? else {
            return Ok(None);
        };
        if session.deleted_at_ms.is_some() {
            return Ok(None);
        }
        let parent = SessionOwnershipRepository::parent_of(conn, session_id)?;
        // The newest task that used this session is the one the row summarises;
        // older ones stay readable in the detail view.
        let tasks = vibex_db::list_delegations_for_child(conn, session_id)?;
        let current = tasks
            .iter()
            .rev()
            .find(|task| !task.phase().is_terminal())
            .or_else(|| tasks.last());
        let child_count = SessionOwnershipRepository::child_count(conn, session_id)?;
        // A session with no children cannot have any descendants; skip the
        // recursive CTE on the common leaf-root path.
        let (active_descendants, blocked_descendants) = if child_count == 0 {
            (0, 0)
        } else {
            self.subtree_activity(conn, session_id)?
        };
        let node = SessionTreeNode {
            session_ref: VibexUseRef::session(&session.id),
            parent_session_ref: parent.map(|parent| VibexUseRef::session(&parent)),
            title: session.title.clone(),
            agent_id: Some(session.agent_id.clone()),
            agent_label: Some(session.agent_id.to_string()),
            task_ref: current.map(|task| VibexUseRef::task(&task.id)),
            task_title: current.map(|task| task.title.clone()),
            task_phase: current.map(AgentDelegation::phase),
            completion_policy: current.map(|task| task.completion_policy),
            child_count,
            has_more_children: false,
            blocked_on: current
                .and_then(|task| task.blocked_on.clone())
                .or_else(|| self.pending_attention(conn, session_id)),
            active_descendants,
            blocked_descendants,
            current_task_ref: current.map(|task| VibexUseRef::task(&task.id)),
            updated_at_ms: session
                .updated_at_ms
                .max(current.map(|task| task.updated_at_ms).unwrap_or_default()),
        };
        Ok(Some((node, session)))
    }

    /// Running and blocked counts across a session's descendants.
    ///
    /// These counts are how a collapsed branch keeps showing that something
    /// inside it needs the user, instead of hiding a pending permission request
    /// behind a closed disclosure. The session itself is not one of its own
    /// descendants: its own running task and its own pending request are already
    /// reported by its row, and counting them here would paint a sub-session
    /// that does not exist beside a session that owns nothing.
    fn subtree_activity(
        &self,
        conn: &DbConnection,
        session_id: &VibexSessionId,
    ) -> VibexResult<(usize, usize)> {
        // Aggregate in SQLite rather than loading each descendant's task and
        // permission payloads. UNION deduplicates corrupt cycles; ownership
        // traversal never decodes a transcript or allocates a Rust forest. The
        // seed is the session's own children, not the session, so the walk
        // visits exactly the descendants — and a corrupt edge leading back to
        // the session cannot re-add it.
        conn.query_row(
            "WITH RECURSIVE subtree(session_id) AS (
                SELECT edge.child_session_id FROM session_ownership_edges edge
                    WHERE edge.parent_session_id = ?1
                UNION
                SELECT edge.child_session_id FROM session_ownership_edges edge
                JOIN subtree parent ON edge.parent_session_id = parent.session_id
             ) SELECT
                COALESCE(SUM(EXISTS(SELECT 1 FROM agent_delegations task
                    WHERE task.child_session_id = s.session_id AND task.task_phase = 'active')), 0),
                COALESCE(SUM(EXISTS(SELECT 1 FROM permission_requests permission
                    WHERE permission.session_id = s.session_id AND permission.status = 'pending')
                  OR EXISTS(SELECT 1 FROM elicitation_requests question
                    WHERE question.session_id = s.session_id AND question.status = 'pending')), 0)
             FROM subtree JOIN agent_sessions s USING(session_id)
             WHERE s.deleted_at_ms IS NULL AND s.session_id <> ?1",
            rusqlite::params![session_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| {
            VibexError::storage("team_activity_read_failed", "failed to read team activity")
        })
    }

    /// Sessions a group needs the shell's own registry to know about.
    ///
    /// A delegated child is deliberately absent from the root session list, so
    /// the shell has to be handed its metadata before a pane can render it.
    pub fn group_member_registry(
        &self,
        session_ids: &[VibexSessionId],
    ) -> VibexResult<Vec<AgentSession>> {
        let conn = self.open()?;
        let mut sessions = Vec::new();
        for session_id in session_ids {
            if let Some(session) = SessionRepository::get(&conn, session_id)?
                && session.deleted_at_ms.is_none()
            {
                sessions.push(session);
            }
        }
        Ok(sessions)
    }

    /// Sessions the user may reference from the composer.
    ///
    /// This is the product's own discovery, not an Agent tool: the user can
    /// reference any session they can see, and referencing one grants read
    /// scope rather than control.
    pub fn referenceable_sessions(
        &self,
        query: &str,
        limit: usize,
    ) -> VibexResult<Vec<AgentSession>> {
        self.human_referenceable_sessions(query, limit)
    }

    /// Lightweight session summary lookup for composer `@` conversation
    /// references without fetching per-session timeline aggregates.
    pub fn referenceable_session_summaries(
        &self,
        query: &str,
        limit: usize,
    ) -> VibexResult<Vec<team::ReferenceableSessionSummary>> {
        self.human_referenceable_session_summaries(query, limit)
    }

    /// Grants a caller read or control access to a session it did not create.
    ///
    /// The product calls this when the user references a session or hands one
    /// to another Agent. An Agent cannot grant itself a scope.
    pub fn grant_session_scope(
        &self,
        grantee: &VibexSessionId,
        target: &VibexSessionId,
        scope: VibexUseScope,
        granted_by: &str,
    ) -> VibexResult<()> {
        let scope = match scope {
            VibexUseScope::Controlled => "controlled",
            _ => "referenced",
        };
        let conn = self.open()?;
        if grantee != target && vibex_db::BotSessionRepository::is_bot_session(&conn, target)? {
            return Err(VibexError::validation(
                "session_not_found",
                "referenced session was not found",
            ));
        }
        SessionGrantRepository::grant(&conn, grantee, target, scope, granted_by)?;
        Ok(())
    }

    pub fn revoke_session_scope(
        &self,
        grantee: &VibexSessionId,
        target: &VibexSessionId,
    ) -> VibexResult<bool> {
        let conn = self.open()?;
        SessionGrantRepository::revoke(&conn, grantee, target)
    }
}

// ---------------------------------------------------------------------------
// Tool host
// ---------------------------------------------------------------------------

impl VibexUseToolHost for VibexUseService {
    fn activation_revision(&self) -> u64 {
        VibexUseService::activation_revision(self)
    }

    fn authorize_actor(&self, actor: &VibexUseActor) -> VibexResult<()> {
        if actor.authority != self.authority
            || actor.activation_revision != self.activation_revision()
        {
            return Err(VibexError::capability(
                use_codes::CAPABILITY_UNAVAILABLE,
                "this tool delivery has been revoked; restart the session",
            ));
        }
        if !SessionRepository::get(&self.open()?, &actor.session_id)?
            .is_some_and(|session| session.deleted_at_ms.is_none())
        {
            return Err(VibexError::capability(
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "caller session is unavailable",
            ));
        }
        Ok(())
    }

    fn response_delivered(
        &self,
        actor: &VibexUseActor,
        tool: VibexUseTool,
        response: &serde_json::Value,
    ) -> VibexResult<()> {
        self.authorize_actor(actor)?;
        if matches!(tool, VibexUseTool::Wait | VibexUseTool::GetEvents) {
            let ids: Vec<String> = response
                .get("events")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|event| event.get("eventId")?.as_str().map(str::to_owned))
                .collect();
            let first_deliveries =
                VibexUseEventRepository::mark_delivered(&self.open()?, &actor.key(), &ids)?;
            for index in 0..ids.len() {
                self.manager.observability().increment(
                    RuntimeMetricName::DelegationDelivery,
                    None,
                    if index < first_deliveries {
                        RuntimeMetricResult::Success
                    } else {
                        RuntimeMetricResult::Reused
                    },
                );
            }
        }
        Ok(())
    }

    fn call(
        &self,
        actor: VibexUseActor,
        tool: VibexUseTool,
        arguments: serde_json::Value,
    ) -> VibexUseToolFuture<'_> {
        Box::pin(async move {
            // The activation the sidecar was launched under must still be the
            // live one, so a revoked delivery stops working without waiting for
            // the Agent to restart.
            self.authorize_actor(&actor)?;
            let _operation_guard = self.lock_operation(&actor, tool, &arguments).await?;
            let result = match tool {
                VibexUseTool::Discover => Box::pin(self.discover(&actor, &arguments)).await,
                VibexUseTool::ListSessions => self.list_sessions(&actor, &arguments),
                VibexUseTool::GetSession => Box::pin(self.get_session(&actor, &arguments)).await,
                VibexUseTool::ReadSession => Box::pin(self.read_session(&actor, &arguments)).await,
                VibexUseTool::SearchSession => self.search_session(&actor, &arguments),
                VibexUseTool::CreateSession => {
                    Box::pin(self.create_session(&actor, &arguments)).await
                }
                VibexUseTool::ArchiveSession => {
                    Box::pin(self.archive_session(&actor, &arguments)).await
                }
                VibexUseTool::UnarchiveSession => {
                    Box::pin(self.unarchive_session(&actor, &arguments)).await
                }
                VibexUseTool::Delegate => Box::pin(self.delegate(&actor, &arguments)).await,
                VibexUseTool::SendMessage => Box::pin(self.send_message(&actor, &arguments)).await,
                VibexUseTool::GetOperation => self.get_operation(&actor, &arguments),
                VibexUseTool::GetTasks => self.get_tasks(&actor, &arguments),
                VibexUseTool::Wait => Box::pin(self.wait(&actor, &arguments)).await,
                VibexUseTool::FinishTask => self.finish_task(&actor, &arguments),
                VibexUseTool::Interrupt => Box::pin(self.interrupt(&actor, &arguments)).await,
                VibexUseTool::CancelTask => Box::pin(self.cancel_task(&actor, &arguments)).await,
                VibexUseTool::DecideApproval => {
                    Box::pin(self.decide_approval(&actor, &arguments)).await
                }
                VibexUseTool::ReadApprovals => self.read_approvals(&actor, &arguments),
                VibexUseTool::GetEvents => self.get_events(&actor, &arguments),
                VibexUseTool::AckEvents => self.ack_events(&actor, &arguments),
                VibexUseTool::ListGroups => self.list_groups(&actor, &arguments),
                VibexUseTool::CreateGroup => Box::pin(self.create_group(&actor, &arguments)).await,
                VibexUseTool::UpdateGroup => Box::pin(self.update_group(&actor, &arguments)).await,
                VibexUseTool::PresentGroup => {
                    Box::pin(self.present_group(&actor, &arguments)).await
                }
                VibexUseTool::DissolveGroup => {
                    Box::pin(self.dissolve_group(&actor, &arguments)).await
                }
                VibexUseTool::React => self.react(&actor, &arguments),
                VibexUseTool::SetSessionTitle => self.set_session_title(&actor, &arguments),
                VibexUseTool::PredictInput => self.predict_input(&actor, &arguments),
                VibexUseTool::RenderUi => Box::pin(self.render_ui(&actor, &arguments)).await,
                VibexUseTool::RenderHtml => Box::pin(self.render_html(&actor, &arguments)).await,
                VibexUseTool::UpdateUi => Box::pin(self.update_ui(&actor, &arguments)).await,
                VibexUseTool::BotMemorySave => self.bot_memory_save(&actor, &arguments),
                VibexUseTool::BotMemoryForget => self.bot_memory_forget(&actor, &arguments),
                VibexUseTool::BotItemList => self.bot_item_list(&actor, &arguments),
                VibexUseTool::BotItemGet => self.bot_item_get(&actor, &arguments),
                VibexUseTool::BotItemUpsert => self.bot_item_upsert(&actor, &arguments),
                VibexUseTool::BotCheckBack => self.bot_check_back(&actor, &arguments),
                VibexUseTool::BotWatchPr => self.bot_watch_pr(&actor, &arguments),
                VibexUseTool::BotNoop => self.bot_noop(&actor, &arguments),
                VibexUseTool::BotOffer => self.bot_offer(&actor, &arguments),
                VibexUseTool::BotCreate => Box::pin(self.bot_create(&actor, &arguments)).await,
                VibexUseTool::BotMessagePeer => {
                    Box::pin(self.bot_message_peer(&actor, &arguments)).await
                }
                VibexUseTool::BotPeerList => Box::pin(self.bot_peer_list(&actor, &arguments)).await,
                VibexUseTool::BotCloudAssistantList => self.bot_cloud_assistant_list(&actor),
                VibexUseTool::BotCloudAssistantHandoff => {
                    Box::pin(self.bot_cloud_assistant_handoff(&actor, &arguments)).await
                }
                VibexUseTool::BotPeerEscalateOwner => {
                    self.bot_peer_escalate_owner(&actor, &arguments)
                }
                VibexUseTool::BotPeerProposeConsensus => {
                    self.bot_peer_propose_consensus(&actor, &arguments)
                }
                VibexUseTool::BotRoutineList => self.bot_routine_list(&actor, &arguments),
                VibexUseTool::BotRoutineCreate => self.bot_routine_create(&actor, &arguments),
                VibexUseTool::BotRoutineUpdate => self.bot_routine_update(&actor, &arguments),
                VibexUseTool::BotRoutineDelete => self.bot_routine_delete(&actor, &arguments),
                VibexUseTool::BotUpdateAvatar => self.bot_update_avatar(&actor, &arguments),
                VibexUseTool::BotTopicList => self.bot_topic_list(&actor, &arguments),
                VibexUseTool::BotTopicCreate => {
                    Box::pin(self.bot_topic_create(&actor, &arguments)).await
                }
                VibexUseTool::BotTopicRename => self.bot_topic_rename(&actor, &arguments),
                VibexUseTool::BotTopicArchive => self.bot_topic_archive(&actor, &arguments),
                VibexUseTool::ForgeGetStatus
                | VibexUseTool::ForgeListPrs
                | VibexUseTool::ForgeGetPr
                | VibexUseTool::ForgeGetPrDiff
                | VibexUseTool::ForgeListIssues
                | VibexUseTool::ForgeGetIssue
                | VibexUseTool::ForgeListCiRuns
                | VibexUseTool::ForgeGetFailedCiLog
                | VibexUseTool::ForgeListLabels
                | VibexUseTool::ForgeStageReviewDraft
                | VibexUseTool::ForgeLinkSession
                | VibexUseTool::ForgeAddReaction
                | VibexUseTool::ForgeUpdateLabels
                | VibexUseTool::ForgePostComment
                | VibexUseTool::ForgeReplyReviewThread
                | VibexUseTool::ForgeResolveThread
                | VibexUseTool::ForgeSubmitReview
                | VibexUseTool::ForgeCreatePr
                | VibexUseTool::ForgeRerunCi
                | VibexUseTool::ForgeRunAiReview
                | VibexUseTool::ForgeDraftPrDescription
                | VibexUseTool::ForgeListWorkflows
                | VibexUseTool::ForgeDispatchWorkflow
                | VibexUseTool::ForgeCancelCiRun
                | VibexUseTool::ForgeListCheckAnnotations
                | VibexUseTool::ForgeTriageCiRun
                | VibexUseTool::ForgeCreateReleaseDraft => {
                    Box::pin(self.dispatch_forge_tool(&actor, tool, &arguments)).await
                }
                VibexUseTool::RemoteExec => Box::pin(self.remote_exec(&actor, &arguments)).await,
                VibexUseTool::RemoteJob => Box::pin(self.remote_job(&actor, &arguments)).await,
                VibexUseTool::RemoteJobCancel => {
                    Box::pin(self.remote_job_cancel(&actor, &arguments)).await
                }
            };
            if result.is_ok()
                && !matches!(tool, VibexUseTool::BotNoop)
                && let Some(bots) = self.bots.get()
            {
                bots.record_productive_tool_call(&actor.session_id);
            }
            self.record_operation_response(&actor, tool, &arguments, &result)?;
            if matches!(
                tool,
                VibexUseTool::Delegate | VibexUseTool::CreateSession | VibexUseTool::SendMessage
            ) {
                self.manager.observability().increment(
                    RuntimeMetricName::DelegationAdmission,
                    None,
                    match &result {
                        Ok(value)
                            if value.get("replayed").and_then(serde_json::Value::as_bool)
                                == Some(true) =>
                        {
                            RuntimeMetricResult::Reused
                        }
                        Ok(_) => RuntimeMetricResult::Success,
                        Err(_) => RuntimeMetricResult::Rejected,
                    },
                );
            }
            result
        })
    }

    fn tool_definitions(&self, actor: &VibexUseActor) -> Vec<VibexUseToolDefinition> {
        if self.authorize_actor(actor).is_err() {
            return Vec::new();
        }
        let Ok(capability) = self.capability(actor) else {
            // Without a readable caller there is no honest catalogue to offer.
            return Vec::new();
        };
        vibex_core::vibex_use_tool_definitions(&capability)
    }

    fn dynamic_tool_definitions(&self, actor: &VibexUseActor) -> Vec<VibexUseToolDefinition> {
        if self.authorize_actor(actor).is_err() {
            return Vec::new();
        }
        let read_only_run = self
            .open()
            .ok()
            .and_then(|conn| Self::is_read_only_run(&conn, actor).ok())
            .unwrap_or(false);
        let mut defs: Vec<VibexUseToolDefinition> =
            vibex_config_switch::plugin_authoring_tool_definitions()
                .into_iter()
                .filter(|def| {
                    !read_only_run
                        || !vibex_config_switch::is_mutating_plugin_authoring_tool(&def.name)
                })
                .collect();
        if let Some(rt) = self.plugin_tools.get() {
            defs.extend(rt.list_exposed_tools());
        }
        defs
    }

    fn call_dynamic_tool<'a>(
        &'a self,
        actor: VibexUseActor,
        name: &'a str,
        arguments: serde_json::Value,
    ) -> VibexUseDynamicToolFuture<'a> {
        Box::pin(async move {
            self.authorize_actor(&actor)?;
            if vibex_config_switch::is_plugin_authoring_tool(name) {
                let value = self
                    .call_plugin_authoring_tool(&actor, name, arguments)
                    .await?;
                return Ok(Some(value));
            }
            let Some(rt) = self.plugin_tools.get() else {
                return Ok(None);
            };
            rt.invoke_tool(name, arguments).await
        })
    }

    fn session_git_identity_env(
        &self,
        session_id: &VibexSessionId,
        credential_helper_executable: Option<&std::path::Path>,
    ) -> Vec<(String, String)> {
        VibexUseService::session_git_identity_env(self, session_id, credential_helper_executable)
    }

    fn resolve_git_credential(
        &self,
        actor: VibexUseActor,
        host: String,
        path: Option<String>,
    ) -> VibexUseToolFuture<'_> {
        Box::pin(async move {
            self.authorize_actor(&actor)?;
            VibexUseService::resolve_session_git_credential(self, &actor, &host, path.as_deref())
                .await
        })
    }
}

fn canonicalize_allowing_missing_tail(path: &std::path::Path) -> VibexResult<PathBuf> {
    if !path.is_absolute() {
        return Err(VibexError::permission(
            "plugin_authoring_path_denied",
            "plugin authoring directory must be an absolute path",
        ));
    }
    let mut missing_tail = Vec::new();
    let mut cursor = path;
    loop {
        if cursor.exists() {
            let mut resolved = std::fs::canonicalize(cursor).map_err(|err| {
                VibexError::permission(
                    "plugin_authoring_path_denied",
                    format!("failed to resolve plugin authoring path: {err}"),
                )
            })?;
            for seg in missing_tail.into_iter().rev() {
                resolved.push(seg);
            }
            return Ok(resolved);
        }
        let Some(name) = cursor.file_name() else {
            return Err(VibexError::permission(
                "plugin_authoring_path_denied",
                "plugin authoring path has no existing ancestor",
            ));
        };
        missing_tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            return Err(VibexError::permission(
                "plugin_authoring_path_denied",
                "plugin authoring path has no existing ancestor",
            ));
        };
        cursor = parent;
    }
}

fn ensure_path_within_allowed_roots(
    candidate: &std::path::Path,
    allowed_roots: &[PathBuf],
) -> VibexResult<()> {
    for component in candidate.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err(VibexError::permission(
                "plugin_authoring_path_denied",
                "plugin authoring path must not contain `..` traversal segments",
            ));
        }
    }
    let resolved_candidate = canonicalize_allowing_missing_tail(candidate)?;
    for root in allowed_roots {
        if let Ok(resolved_root) = canonicalize_allowing_missing_tail(root)
            && resolved_candidate.starts_with(&resolved_root)
        {
            return Ok(());
        }
    }
    Err(VibexError::permission(
        "plugin_authoring_path_denied",
        "plugin authoring path must reside inside the active workspace or `<vibex_home>/plugins/dev`",
    ))
}

impl VibexUseService {
    async fn call_plugin_authoring_tool(
        &self,
        actor: &VibexUseActor,
        tool_name: &str,
        arguments: serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let conn = self.open()?;
        if vibex_config_switch::is_mutating_plugin_authoring_tool(tool_name)
            && Self::is_read_only_run(&conn, actor)?
        {
            return Err(VibexError::capability(
                use_codes::CAPABILITY_UNAVAILABLE,
                format!("read-only Look Around run cannot invoke `{tool_name}`"),
            ));
        }
        let session = SessionRepository::get(&conn, &actor.session_id)?.ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "session not found",
            )
        })?;
        let home_dir = self.plugin_home_dir();
        let allowed_roots = [
            PathBuf::from(&session.workspace_root),
            home_dir.join("plugins").join("dev"),
        ];

        // Confine any caller-supplied directory path to either the session's
        // workspace or `<vibex_home>/plugins/dev` so Agents cannot probe
        // unrelated host directories.
        let path_key = match tool_name {
            "plugin_scaffold" => Some("targetParentDir"),
            "plugin_check" | "plugin_preview_load" | "plugin_publish" => Some("directory"),
            _ => None,
        };
        if let Some(key) = path_key
            && let Some(raw_dir) = arguments
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            ensure_path_within_allowed_roots(std::path::Path::new(raw_dir), &allowed_roots)?;
        }

        let db_path = self.db_path.clone();
        let tool_name_owned = tool_name.to_owned();
        let session_id = actor.session_id.as_str().to_owned();
        let value = tokio::task::spawn_blocking(move || {
            let svc = vibex_config_switch::PluginConfigService::new(home_dir, db_path);
            svc.execute_authoring_tool_for_session(&tool_name_owned, arguments, Some(&session_id))
        })
        .await
        .map_err(|err| {
            VibexError::storage(
                "plugin_authoring_task_failed",
                format!("plugin authoring task failed: {err}"),
            )
        })??;
        if vibex_config_switch::is_mutating_plugin_authoring_tool(tool_name)
            && let Some(observer) = self.plugin_change_observer.get()
        {
            observer(vibex_core::RemotePluginChangedEvent::CatalogChanged);
        }
        Ok(value)
    }

    fn compute_runtime(&self) -> VibexResult<Arc<crate::ComputeRuntime>> {
        self.compute.get().cloned().ok_or_else(|| {
            VibexError::capability(
                use_codes::CAPABILITY_UNAVAILABLE,
                "compute workers are not available in this runtime",
            )
        })
    }

    /// A Look Around Bot run is read-only: shipping its workspace to another
    /// machine and running code there is never offered to it.
    fn is_read_only_run(conn: &DbConnection, actor: &VibexUseActor) -> VibexResult<bool> {
        Ok(
            vibex_db::BotSessionRepository::get_by_session(conn, &actor.session_id)?
                .is_some_and(|link| link.kind == vibex_core::BotSessionKind::LookAroundRun),
        )
    }

    /// `vibex_remote_exec`: the job ships the caller session's own checkout.
    async fn remote_exec(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let compute = self.compute_runtime()?;
        let conn = self.open()?;
        if Self::is_read_only_run(&conn, actor)? {
            return Err(VibexError::capability(
                use_codes::CAPABILITY_UNAVAILABLE,
                "a read-only Look Around run cannot run commands on a compute worker",
            ));
        }
        let session = SessionRepository::get(&conn, &actor.session_id)?.ok_or_else(|| {
            VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "session not found",
            )
        })?;
        compute.exec(&session, arguments).await
    }

    async fn remote_job(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        self.compute_runtime()?
            .job(&actor.session_id, arguments)
            .await
    }

    async fn remote_job_cancel(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        self.compute_runtime()?
            .cancel_for_session(&actor.session_id, arguments)
            .await
    }

    fn require_bot_context(
        &self,
        actor: &VibexUseActor,
    ) -> VibexResult<(&crate::BotHandle, vibex_core::BotRecord)> {
        let bots = self.bots.get().ok_or_else(|| {
            VibexError::validation(
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "bot runtime is not attached",
            )
        })?;
        let bot = bots
            .get_bot_for_session(&actor.session_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                    "bot tools are only available to persistent Bot sessions",
                )
            })?;
        Ok((bots, bot))
    }

    fn resolve_bot_turn_authority(
        &self,
        bots: &crate::BotHandle,
        session_id: &VibexSessionId,
    ) -> (vibex_core::BotInputAuthority, Option<String>) {
        // Fail-closed: if no active turn context or timeline provenance can be
        // established, treat the turn as untrusted InfoOnly rather than Owner.
        bots.active_turn_context(session_id)
            .unwrap_or((vibex_core::BotInputAuthority::InfoOnly, None))
    }

    fn enforce_bot_project_scope(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        target_workspace_id: &vibex_core::WorkspaceId,
        target_project_id: &vibex_core::ProjectId,
        action_label: &str,
    ) -> VibexResult<()> {
        if let Some(link) = vibex_db::BotSessionRepository::get_by_session(conn, &actor.session_id)?
            && let Some(bot) = vibex_db::BotRepository::get(conn, &link.bot_id)?
            && !bot.allowed_project_ids.is_empty()
            && *target_workspace_id != bot.home_workspace_id
            && !bot.allowed_project_ids.contains(target_project_id)
        {
            return Err(VibexError::validation(
                "bot_project_not_allowed",
                format!(
                    "Bot '{}' is not authorized to {action_label} in project '{}'. Ask the owner to grant project access first.",
                    bot.name,
                    target_project_id.as_str()
                ),
            )
            .with_diagnostic("botId", bot.id.as_str())
            .with_diagnostic("projectId", target_project_id.as_str()));
        }
        Ok(())
    }

    fn enforce_bot_code_mutation_authority(
        &self,
        conn: &DbConnection,
        actor: &VibexUseActor,
        action_label: &str,
    ) -> VibexResult<()> {
        if let Some(bots) = self.bots.get()
            && vibex_db::BotSessionRepository::get_by_session(conn, &actor.session_id)?.is_some()
        {
            let (authority, _) = self.resolve_bot_turn_authority(bots, &actor.session_id);
            if !vibex_bot::ProvenancePolicy::can_dispatch_code_mutation(authority) {
                return Err(VibexError::validation(
                    "bot_authority_denied",
                    format!(
                        "cannot {action_label} during an info-only Bot turn; surface a proposal to the owner instead"
                    ),
                ));
            }
        }
        Ok(())
    }

    fn parse_memory_scope(
        arguments: &serde_json::Value,
    ) -> VibexResult<vibex_core::BotMemoryScope> {
        match optional_string(arguments, "scope", 32).as_deref() {
            None | Some("global") => Ok(vibex_core::BotMemoryScope::Global),
            Some("thread") => Ok(vibex_core::BotMemoryScope::Thread),
            Some("topic") => Ok(vibex_core::BotMemoryScope::Topic),
            Some(other) => Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("invalid memory scope '{other}'"),
            )),
        }
    }

    fn bot_memory_save(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_context(actor)?;
        let fact = required_string(arguments, "fact", 4 * 1024)?;
        let scope = Self::parse_memory_scope(arguments)?;
        let topic = optional_string(arguments, "topic", 128);
        let until = optional_string(arguments, "until", 32);
        let (authority, current_user_turn) =
            self.resolve_bot_turn_authority(bots, &actor.session_id);
        let (entry, diverted_to_archive) = bots.save_memory_guarded(
            &bot.id,
            vibex_bot::MemorySaveRequest {
                scope,
                session_id: Some(actor.session_id.clone()),
                topic,
                section: None,
                content: fact,
                until,
            },
            authority,
            current_user_turn.as_deref(),
        )?;
        let mut value = serde_json::to_value(&entry).map_err(internal_encode_error)?;
        if let Some(obj) = value.as_object_mut() {
            obj.insert(
                "divertedToArchive".to_string(),
                serde_json::Value::Bool(diverted_to_archive),
            );
        }
        Ok(value)
    }

    fn bot_memory_forget(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_context(actor)?;
        let query = required_string(arguments, "query", 512)?;
        let scope = Self::parse_memory_scope(arguments)?;
        let topic = optional_string(arguments, "topic", 128);
        let (authority, _) = self.resolve_bot_turn_authority(bots, &actor.session_id);
        if matches!(
            scope,
            vibex_core::BotMemoryScope::Global | vibex_core::BotMemoryScope::Topic
        ) && !vibex_bot::ProvenancePolicy::can_write_instruction_memory(authority)
        {
            return Err(VibexError::validation(
                "bot_memory_authority_denied",
                "info_only turns cannot delete durable Bot memory",
            ));
        }
        let entry = bots.forget_memory(
            &bot.id,
            scope,
            Some(&actor.session_id),
            topic.as_deref(),
            &query,
        )?;
        Ok(serde_json::json!({
            "removed": entry.is_some(),
            "journalEntry": entry,
        }))
    }

    fn parse_bot_item_status(raw: &str) -> VibexResult<vibex_core::BotItemStatus> {
        match raw {
            "planned" => Ok(vibex_core::BotItemStatus::Planned),
            "working" => Ok(vibex_core::BotItemStatus::Working),
            "waiting" => Ok(vibex_core::BotItemStatus::Waiting),
            "needs_you" => Ok(vibex_core::BotItemStatus::NeedsYou),
            "done" => Ok(vibex_core::BotItemStatus::Done),
            "canceled" => Ok(vibex_core::BotItemStatus::Canceled),
            other => Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("invalid bot item status '{other}'"),
            )),
        }
    }

    fn resolve_bot_item_ref(
        bots: &crate::BotHandle,
        bot: &vibex_core::BotRecord,
        raw: &str,
    ) -> VibexResult<vibex_core::BotItemId> {
        let trimmed = raw.trim();
        let num_candidate = trimmed.strip_prefix('#').unwrap_or(trimmed);
        if !num_candidate.is_empty()
            && num_candidate.chars().all(|c| c.is_ascii_digit())
            && let Ok(number) = num_candidate.parse::<u64>()
        {
            let resolved = bots
                .get_item_by_number(&bot.id, number)
                .map_err(|err| {
                    if err.code == "bot_item_not_found" {
                        VibexError::validation(
                            "bot_item_not_found",
                            format!("bot item #{number} not found for Bot '{}'", bot.name),
                        )
                    } else {
                        err
                    }
                })?
                .id;
            Ok(resolved)
        } else {
            vibex_core::BotItemId::parse(trimmed.to_string())
        }
    }

    fn bot_item_list(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_context(actor)?;
        let status = match arguments.get("status") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(raw)) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(Self::parse_bot_item_status(trimmed)?)
                }
            }
            Some(_) => {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "status must be a string",
                ));
            }
        };
        let limit = match arguments.get("limit") {
            None | Some(serde_json::Value::Null) => 50usize,
            Some(value) => {
                let raw = value.as_u64().ok_or_else(|| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "limit must be a positive integer",
                    )
                })?;
                if raw == 0 {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "limit must be at least 1",
                    ));
                }
                usize::try_from(raw.min(200)).unwrap_or(200)
            }
        };
        let items = bots.list_items_filtered(&bot.id, status, limit)?;
        Ok(serde_json::json!({
            "botId": bot.id.as_str(),
            "botName": bot.name,
            "count": items.len(),
            "items": items,
        }))
    }

    fn bot_item_get(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_context(actor)?;
        let raw_item_id = optional_string(arguments, "itemId", 128);
        let number = match arguments.get("number") {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => {
                let raw = value.as_u64().ok_or_else(|| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "number must be a positive integer",
                    )
                })?;
                if raw == 0 {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "number must be at least 1",
                    ));
                }
                Some(raw)
            }
        };
        let item = match (raw_item_id, number) {
            (Some(raw_id), maybe_number) => {
                let item_id = Self::resolve_bot_item_ref(bots, &bot, &raw_id)?;
                let item = bots.get_item_for_bot(&bot.id, &item_id)?;
                if let Some(expected_number) = maybe_number
                    && item.number != expected_number
                {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        format!(
                            "itemId '{}' resolves to item #{}, which does not match number #{}",
                            item.id.as_str(),
                            item.number,
                            expected_number
                        ),
                    ));
                }
                item
            }
            (None, Some(num)) => bots.get_item_by_number(&bot.id, num).map_err(|err| {
                if err.code == "bot_item_not_found" {
                    VibexError::validation(
                        "bot_item_not_found",
                        format!("bot item #{num} not found for Bot '{}'", bot.name),
                    )
                } else {
                    err
                }
            })?,
            (None, None) => {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "itemId or number is required",
                ));
            }
        };
        serde_json::to_value(&item).map_err(internal_encode_error)
    }

    fn bot_item_upsert(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_context(actor)?;
        let item_id = match optional_string(arguments, "itemId", 128) {
            Some(raw) => Some(Self::resolve_bot_item_ref(bots, &bot, &raw)?),
            None => None,
        };
        let title = required_string(arguments, "title", 256)?;
        let summary = optional_string(arguments, "summary", 2048);
        let status_str = required_string(arguments, "status", 32)?;
        let status = Self::parse_bot_item_status(&status_str)?;
        let expected_status = match arguments.get("expectedStatus") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(raw)) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(Self::parse_bot_item_status(trimmed)?)
                }
            }
            Some(_) => {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "expectedStatus must be a string",
                ));
            }
        };
        if expected_status.is_some() && item_id.is_none() {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "expectedStatus requires itemId because optimistic locking applies only to updates",
            ));
        }
        let linked_delegation_ids = optional_string(arguments, "delegationId", 128)
            .map(vibex_core::AgentDelegationId::parse)
            .transpose()?
            .into_iter()
            .collect();
        let mut linked_pr_refs = Vec::new();
        if let (Some(repo), Some(pr_number)) = (
            optional_string(arguments, "prRepo", 256),
            arguments
                .get("prNumber")
                .and_then(serde_json::Value::as_u64),
        ) {
            linked_pr_refs.push(vibex_core::BotPrRef {
                repo,
                number: pr_number,
                url: optional_string(arguments, "prUrl", 1024),
                state: None,
            });
        }
        let mut question_options: Vec<String> = Vec::new();
        if let Some(raw_options) = arguments
            .get("questionOptions")
            .and_then(serde_json::Value::as_array)
        {
            for value in raw_options {
                if question_options.len() >= 4 {
                    break;
                }
                let Some(raw) = value.as_str() else {
                    continue;
                };
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let clamped: String = trimmed.chars().take(120).collect();
                if !question_options.iter().any(|existing| existing == &clamped) {
                    question_options.push(clamped);
                }
            }
        }
        // Leave `session_id: None` so `upsert_item_with_expected_status` acts as the
        // single authority and stamps `question.session_id` only for user-visible
        // interactive topic sessions (never for background RoutineRun/LookAroundRun/TidyUpRun).
        let question = optional_string(arguments, "questionPrompt", 1024).map(|prompt| {
            vibex_core::BotItemQuestion {
                prompt,
                detail: optional_string(arguments, "questionDetail", 2048),
                session_id: None,
                worker_session_id: None,
                approval_request_id: None,
                options: question_options,
            }
        });
        let item = bots.upsert_item_with_expected_status(
            &bot.id,
            item_id,
            title,
            summary,
            status,
            expected_status,
            Some(actor.session_id.clone()),
            linked_delegation_ids,
            linked_pr_refs,
            question,
        )?;
        serde_json::to_value(&item).map_err(internal_encode_error)
    }

    fn bot_check_back(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_context(actor)?;
        let delay_seconds = arguments
            .get("delaySeconds")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "delaySeconds is required")
            })?;
        let note = required_string(arguments, "note", 2048)?;
        let item_id = optional_string(arguments, "itemId", 128)
            .map(vibex_core::BotItemId::parse)
            .transpose()?;
        let wait = bots.schedule_wait(
            &bot.id,
            actor.session_id.clone(),
            item_id,
            vibex_core::BotWaitKind::CheckBack,
            delay_seconds,
            serde_json::json!({ "delaySeconds": delay_seconds }),
            note,
        )?;
        serde_json::to_value(&wait).map_err(internal_encode_error)
    }

    fn bot_watch_pr(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_context(actor)?;
        let repo = required_string(arguments, "repo", 256)?;
        let pr_number = arguments
            .get("prNumber")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "prNumber is required")
            })?;
        let timeout_minutes = arguments
            .get("timeoutMinutes")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(15)
            .clamp(5, 1440);
        let max_attempts = arguments
            .get("maxAttempts")
            .and_then(serde_json::Value::as_u64)
            .map(|v| v.clamp(1, 5) as u32);
        let item_id = optional_string(arguments, "itemId", 128)
            .map(vibex_core::BotItemId::parse)
            .transpose()?;
        let owner_login =
            optional_string(arguments, "ownerLogin", 128).unwrap_or_else(|| bot.slug.clone());
        let trigger = vibex_core::BotPrWatchTrigger {
            repo,
            pr_number,
            pr_url: optional_string(arguments, "prUrl", 1024),
            head_sha: optional_string(arguments, "headSha", 128),
            owner_login,
            worker_session_id: optional_string(arguments, "workerSessionId", 128)
                .map(vibex_core::VibexSessionId::parse)
                .transpose()?,
            delegation_id: optional_string(arguments, "delegationId", 128)
                .map(vibex_core::AgentDelegationId::parse)
                .transpose()?,
            trusted_bot_logins: Vec::new(),
            last_failed_head_sha: None,
            last_failed_run_id: None,
            last_failed_fingerprint: None,
            expires_at_ms: None,
        };
        let wait = bots.register_pr_watch(
            &bot.id,
            actor.session_id.clone(),
            item_id,
            trigger,
            max_attempts,
            timeout_minutes.saturating_mul(60),
        )?;
        serde_json::to_value(&wait).map_err(internal_encode_error)
    }

    fn bot_noop(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_context(actor)?;
        let reason = optional_string(arguments, "reason", 512)
            .unwrap_or_else(|| "nothing new to report".to_string());
        bots.mark_noop_turn(&actor.session_id, &reason)?;
        tracing::debug!(
            target: "vibex_bot",
            bot_id = %bot.id.as_str(),
            reason = %reason,
            "bot completed quiet noop turn"
        );
        Ok(serde_json::json!({
            "noop": true,
            "silent": true,
            "reason": reason,
        }))
    }

    fn bot_offer(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_context(actor)?;
        let offer_id = required_string(arguments, "offerId", 128)?;
        let kind = required_string(arguments, "kind", 64)?;
        let title = required_string(arguments, "title", 256)?;
        let description = required_string(arguments, "description", 1024)?;
        let action_label = required_string(arguments, "actionLabel", 64)?;
        let payload = arguments
            .get("payload")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let accepted = bot.accepted_offers.contains(&offer_id);
        let card = vibex_core::BotOfferCard {
            offer_id,
            kind,
            title,
            description,
            action_label,
            payload,
            accepted,
            dismissed: false,
            created_at_ms: 0,
            session_id: None,
        };
        let is_look_around_session = bots
            .get_bot_session_link(&actor.session_id)?
            .is_some_and(|link| link.kind == vibex_core::BotSessionKind::LookAroundRun);
        if card.kind == "up_next_suggestion" || is_look_around_session {
            let now_ms = unix_timestamp_ms();
            let project_id = card
                .payload
                .get("projectId")
                .and_then(serde_json::Value::as_str)
                .and_then(|s| vibex_core::ProjectId::parse(s.to_string()).ok());
            let orphan_workspace_id = card
                .payload
                .get("orphanWorkspaceId")
                .or_else(|| card.payload.get("workspaceId"))
                .and_then(serde_json::Value::as_str)
                .and_then(|s| vibex_core::WorkspaceId::parse(s.to_string()).ok());
            let suggestion = vibex_core::BotUpNextSuggestion {
                id: card.offer_id.clone(),
                bot_id: bot.id.clone(),
                title: card.title.clone(),
                detail: card.description.clone(),
                project_id,
                orphan_workspace_id,
                status: vibex_core::BotSuggestionStatus::Listed,
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
            };
            let _ = bots.record_look_around_suggestions(&bot.id, vec![suggestion]);
        }
        let persisted =
            bots.record_offer_for_session(&bot.id, Some(actor.session_id.clone()), card)?;
        serde_json::to_value(&persisted).map_err(internal_encode_error)
    }

    fn resolve_bot_by_ref(
        bots: &crate::bot::BotHandle,
        reference: &str,
    ) -> VibexResult<vibex_core::BotRecord> {
        let needle = reference.trim().trim_start_matches('@');
        if needle.is_empty() {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "targetBot must not be empty",
            ));
        }
        let all = bots.list_bots(false)?;
        let lower = needle.to_ascii_lowercase();
        all.into_iter()
            .find(|bot| {
                bot.id.as_str() == needle
                    || bot.slug.eq_ignore_ascii_case(needle)
                    || bot.name.eq_ignore_ascii_case(needle)
                    || bot.name.to_ascii_lowercase().replace(' ', "-") == lower
            })
            .ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!("could not find bot matching '{needle}'"),
                )
            })
    }

    async fn bot_create(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, caller_bot) = self.require_bot_context(actor)?;
        let (authority, _) = self.resolve_bot_turn_authority(bots, &actor.session_id);
        if !vibex_bot::ProvenancePolicy::can_dispatch_code_mutation(authority) {
            return Err(VibexError::validation(
                "bot_authority_denied",
                "info_only turns cannot create new Bots; ask the owner first",
            ));
        }
        let name = required_string(arguments, "name", 80)?;
        let description = optional_string(arguments, "description", 512);
        let soul = optional_string(arguments, "soul", 16 * 1024);
        let avatar_color = optional_string(arguments, "avatarColor", 32)
            .or_else(|| optional_string(arguments, "tileColor", 32))
            .map(|raw| Self::parse_avatar_color(&raw))
            .transpose()?;
        let avatar_kind = Self::parse_optional_avatar_kind(arguments, Some(&name))?;
        let reply_style = optional_string(arguments, "replyStyle", 32).and_then(|raw| {
            serde_json::from_value::<vibex_core::BotReplyStyle>(serde_json::Value::String(raw)).ok()
        });
        let initial_message = optional_string(arguments, "initialMessage", 4096);

        let avatar = if avatar_color.is_some() || avatar_kind.is_some() {
            let mut next = vibex_core::BotAvatar::default();
            if let Some(tile_color) = avatar_color {
                next.tile_color = tile_color;
            }
            if let Some((kind, _)) = avatar_kind {
                next.kind = kind;
            }
            Some(next)
        } else {
            None
        };

        let created = bots
            .create_bot(vibex_core::CreateBotRequest {
                name: name.clone(),
                description,
                template_id: None,
                avatar,
                reply_style,
                soul,
                default_runtime: caller_bot.default_runtime.clone(),
                autonomy_preset: Some(caller_bot.autonomy_preset),
                execution_policy: Some(caller_bot.execution_policy),
                allowed_project_ids: caller_bot.allowed_project_ids.clone(),
                skill_project_ids: caller_bot.skill_project_ids.clone(),
                memory_config: None,
                look_around: None,
            })
            .await?;

        let _ = bots.append_bot_timeline_event(
            &actor.session_id,
            vibex_core::BotTimelineEventPayload {
                kind: vibex_core::BotTimelineEventKind::CreatedBot,
                bot_id: Some(created.id.clone()),
                bot_name: Some(created.name.clone()),
                task_id: None,
                title: Some(created.name.clone()),
                detail: (!created.description.is_empty()).then(|| created.description.clone()),
                avatar: None,
            },
        );

        let mut messaged = false;
        if let Some(msg) = initial_message.filter(|s| !s.trim().is_empty()) {
            let outcome = bots
                .collaborate_between_bots(vibex_core::BotPeerCollaborationRequest {
                    from_bot_id: caller_bot.id.clone(),
                    from_session_id: Some(actor.session_id.clone()),
                    to_bot_id: created.id.clone(),
                    kind: vibex_core::BotPeerMessageKind::Handoff,
                    title: format!("Intro for {}", created.name),
                    message: msg.clone(),
                    item_id: None,
                    prefer_steer: true,
                    from_instance_id: None,
                    to_instance_id: None,
                    envelope: None,
                })
                .await;
            if outcome.is_ok() {
                messaged = true;
                let preview = msg.chars().take(120).collect::<String>();
                let _ = bots.append_bot_timeline_event(
                    &actor.session_id,
                    vibex_core::BotTimelineEventPayload {
                        kind: vibex_core::BotTimelineEventKind::MessagedBot,
                        bot_id: Some(created.id.clone()),
                        bot_name: Some(created.name.clone()),
                        task_id: None,
                        title: None,
                        detail: Some(preview.clone()),
                        avatar: None,
                    },
                );
                if let Some(target_session_id) = &created.home_session_id {
                    let _ = bots.append_bot_timeline_event(
                        target_session_id,
                        vibex_core::BotTimelineEventPayload {
                            kind: vibex_core::BotTimelineEventKind::MessageFromBot,
                            bot_id: Some(caller_bot.id.clone()),
                            bot_name: Some(caller_bot.name.clone()),
                            task_id: None,
                            title: None,
                            detail: Some(preview),
                            avatar: None,
                        },
                    );
                }
            }
        }

        Ok(serde_json::json!({
            "botId": created.id.as_str(),
            "slug": created.slug,
            "name": created.name,
            "homeSessionId": created.home_session_id.map(|id| id.to_string()),
            "messaged": messaged,
        }))
    }

    fn bot_cloud_assistant_list(&self, actor: &VibexUseActor) -> VibexResult<serde_json::Value> {
        let (bots, _caller_bot) = self.require_bot_context(actor)?;
        let cloud = bots.cloud_assistants().ok_or_else(|| {
            VibexError::capability(
                "cloud_assistant_unavailable",
                "Cloud Assistant runtime is not attached",
            )
        })?;
        let assistants = cloud.list_cloud_assistants_for_tool()?;
        Ok(serde_json::json!({ "cloudAssistants": assistants }))
    }

    async fn bot_cloud_assistant_handoff(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, caller_bot) = self.require_bot_context(actor)?;
        let cloud = bots.cloud_assistants().ok_or_else(|| {
            VibexError::capability(
                "cloud_assistant_unavailable",
                "Cloud Assistant runtime is not attached",
            )
        })?;
        let target_bot = required_string(arguments, "targetBot", 256)?;
        let title = required_string(arguments, "title", 200)?;
        let prompt = required_string(arguments, "prompt", 16384)?;
        let context_summary =
            optional_string(arguments, "contextSummary", 8192).unwrap_or_default();
        let conversation_mode = match optional_string(arguments, "conversationMode", 32).as_deref()
        {
            Some("new_if_supported") => {
                vibex_core::CloudAssistantHandoffConversationMode::NewIfSupported
            }
            _ => vibex_core::CloudAssistantHandoffConversationMode::Primary,
        };
        let idempotency_key = optional_string(arguments, "idempotencyKey", 128);
        let (authority, _source_kind) = self.resolve_bot_turn_authority(bots, &actor.session_id);
        let origin = match authority {
            vibex_core::BotInputAuthority::OwnerRoutine => {
                vibex_core::CloudAssistantHandoffOrigin::RoutineRun
            }
            _ => vibex_core::CloudAssistantHandoffOrigin::BotAutonomous,
        };
        // If the caller Bot is running inside a BotRoom thread and delegates via
        // tool call to a Cloud Assistant that is a member of that room, bind the
        // handoff to `source_room_id` so the reply lands in the group chat.
        let room_target = if origin != vibex_core::CloudAssistantHandoffOrigin::RoutineRun
            && let Ok(conn) = self.open()
            && let Ok(Some(link)) =
                vibex_db::BotSessionRepository::get_by_session(&conn, &actor.session_id)
            && let Some(room_id) = link
                .external_ref
                .as_deref()
                .and_then(|r| r.strip_prefix("bot_room:"))
                .map(str::trim)
                .filter(|r| !r.is_empty())
            && let Ok(target_bot_id) = cloud.resolve_target_bot_id(&target_bot)
            && let Ok(Some(room)) = vibex_db::BotRoomRepository::get(&conn, room_id)
            && room
                .effective_member_refs()
                .iter()
                .any(|m| m.is_local() && m.bot_id == target_bot_id)
        {
            Some(room_id.to_string())
        } else {
            None
        };
        let handoff = if let Some(room_id) = room_target {
            cloud
                .initiate_room_handoff(
                    Some(caller_bot.id),
                    actor.session_id.clone(),
                    room_id,
                    vibex_core::CloudAssistantHandoffOrigin::RoomTurn,
                    &target_bot,
                    title,
                    prompt,
                    context_summary,
                    conversation_mode,
                    idempotency_key,
                )
                .await?
        } else {
            cloud
                .initiate_handoff(
                    Some(caller_bot.id),
                    actor.session_id.clone(),
                    origin,
                    &target_bot,
                    title,
                    prompt,
                    context_summary,
                    conversation_mode,
                    idempotency_key,
                )
                .await?
        };
        serde_json::to_value(handoff).map_err(|err| {
            VibexError::storage(
                "cloud_assistant_handoff_encode_failed",
                format!("failed to encode handoff result: {err}"),
            )
        })
    }

    async fn bot_peer_list(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, _caller_bot) = self.require_bot_context(actor)?;
        let include_offline = arguments
            .get("includeOffline")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let peers = bots.list_peer_instances()?;
        let mut out = Vec::new();
        for peer in peers {
            if !include_offline && !peer.online {
                continue;
            }
            let remote_bots = if peer.online {
                tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    bots.list_remote_discoverable_peer_bots(&peer.instance_id),
                )
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default()
            } else {
                Vec::new()
            };
            let bots_json: Vec<serde_json::Value> = remote_bots
                .into_iter()
                .map(|rb| {
                    let bot_ref =
                        format!("vibex://@{}/bot/{}", peer.instance_id, rb.bot_id.as_str());
                    serde_json::json!({
                        "botId": rb.bot_id.as_str(),
                        "slug": rb.slug,
                        "name": rb.name,
                        "description": rb.description,
                        "paused": rb.paused,
                        "ref": bot_ref,
                    })
                })
                .collect();
            out.push(serde_json::json!({
                "instanceId": peer.instance_id,
                "displayName": peer.display_name,
                "online": peer.online,
                "trustTier": peer.trust_tier,
                "transport": peer.transport_kind,
                "bots": bots_json,
            }));
        }
        Ok(serde_json::json!({ "peers": out }))
    }

    async fn resolve_remote_peer_bot_by_name(
        bots: &crate::bot::BotHandle,
        raw_target: &str,
    ) -> VibexResult<Option<(String, vibex_core::BotId)>> {
        let cleaned = raw_target.trim().trim_start_matches('@').trim();
        if cleaned.is_empty() {
            return Ok(None);
        }
        let (peer_filter, bot_needle) = match cleaned.split_once('/') {
            Some((peer_part, bot_part))
                if !peer_part.trim().is_empty() && !bot_part.trim().is_empty() =>
            {
                (
                    Some(peer_part.trim().to_ascii_lowercase()),
                    bot_part.trim().to_ascii_lowercase(),
                )
            }
            _ => (None, cleaned.to_ascii_lowercase()),
        };
        let peers = bots.list_peer_instances().unwrap_or_default();
        let mut matches: Vec<(String, String, vibex_core::DiscoverablePeerBotSummary)> = Vec::new();
        for peer in peers.into_iter().filter(|p| p.online) {
            if let Some(ref pf) = peer_filter {
                let peer_matches = peer.instance_id.eq_ignore_ascii_case(pf)
                    || peer.display_name.trim().to_ascii_lowercase() == *pf;
                if !peer_matches {
                    continue;
                }
            }
            let catalog = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                bots.list_remote_discoverable_peer_bots(&peer.instance_id),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
            for entry in catalog {
                let name_lower = entry.name.trim().to_ascii_lowercase();
                if entry.bot_id.as_str().eq_ignore_ascii_case(&bot_needle)
                    || entry.slug.eq_ignore_ascii_case(&bot_needle)
                    || name_lower == bot_needle
                    || name_lower.replace(' ', "-") == bot_needle
                {
                    matches.push((peer.instance_id.clone(), peer.display_name.clone(), entry));
                }
            }
        }
        match matches.len() {
            0 => Ok(None),
            1 => {
                let (inst, _name, entry) = matches.remove(0);
                Ok(Some((inst, entry.bot_id)))
            }
            _ => {
                let options: Vec<String> = matches
                    .into_iter()
                    .map(|(inst, peer_name, entry)| {
                        format!(
                            "{} ({peer_name}): vibex://@{inst}/bot/{}",
                            entry.name,
                            entry.bot_id.as_str()
                        )
                    })
                    .collect();
                Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!(
                        "multiple linked peer Bots match '{cleaned}'; specify one using targetBot ref: {}",
                        options.join(", ")
                    ),
                ))
            }
        }
    }

    async fn bot_message_peer(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, caller_bot) = self.require_bot_context(actor)?;
        let target_ref = required_string(arguments, "targetBot", 256)?;
        let message = required_string(arguments, "message", 8192)?;
        let title = optional_string(arguments, "title", 200)
            .unwrap_or_else(|| format!("Message from {}", caller_bot.name));
        let mode_override = optional_string(arguments, "mode", 32)
            .as_deref()
            .and_then(vibex_core::PeerCollaborationMode::parse);
        let max_rounds = arguments
            .get("maxRounds")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u8::try_from(v.clamp(1, 8)).ok());
        let kind = match mode_override {
            Some(vibex_core::PeerCollaborationMode::Consult)
            | Some(vibex_core::PeerCollaborationMode::Negotiate) => {
                vibex_core::BotPeerMessageKind::Consult
            }
            Some(vibex_core::PeerCollaborationMode::Status) => {
                vibex_core::BotPeerMessageKind::Status
            }
            Some(vibex_core::PeerCollaborationMode::Handoff) => {
                vibex_core::BotPeerMessageKind::Handoff
            }
            None => match optional_string(arguments, "kind", 32).as_deref() {
                Some("consult") => vibex_core::BotPeerMessageKind::Consult,
                Some("status") => vibex_core::BotPeerMessageKind::Status,
                _ => vibex_core::BotPeerMessageKind::Handoff,
            },
        };

        let remote_target = if let Some(parsed) = vibex_core::VibexUseRef::parse(&target_ref)
            && parsed.kind == vibex_core::VibexUseResourceKind::Bot
            && let Some(instance_id) = parsed.instance_id
        {
            Some((instance_id, parsed.id))
        } else if let Some(raw_inst) = optional_string(arguments, "instanceId", 128)
            && let Some(instance_id) = vibex_core::normalize_peer_instance_id(&raw_inst)
                .map_err(|msg| VibexError::validation(use_codes::REQUEST_INVALID, msg))?
        {
            Some((instance_id, target_ref.clone()))
        } else if Self::resolve_bot_by_ref(bots, &target_ref).is_err() {
            Self::resolve_remote_peer_bot_by_name(bots, &target_ref)
                .await?
                .map(|(inst, bot_id)| (inst, bot_id.into_string()))
        } else {
            None
        };

        if let Some((target_instance_id, target_bot_str)) = remote_target {
            let target_bot_id = match vibex_core::BotId::parse(&target_bot_str) {
                Ok(id) => id,
                Err(_) => {
                    let catalog = bots
                        .list_remote_discoverable_peer_bots(&target_instance_id)
                        .await?;
                    let needle = target_bot_str.trim().to_ascii_lowercase();
                    catalog
                        .into_iter()
                        .find(|entry| {
                            entry.bot_id.as_str().eq_ignore_ascii_case(&needle)
                                || entry.slug.eq_ignore_ascii_case(&needle)
                                || entry.name.trim().to_ascii_lowercase() == needle
                        })
                        .map(|entry| entry.bot_id)
                        .ok_or_else(|| {
                            VibexError::validation(
                                "remote_bot_not_found",
                                format!(
                                    "remote Bot '{target_bot_str}' not found on peer instance '{target_instance_id}'"
                                ),
                            )
                        })?
                }
            };
            let (requested_authority, _) = self.resolve_bot_turn_authority(bots, &actor.session_id);
            let callback_session_ref =
                Some(vibex_core::VibexUseRef::session(&actor.session_id).to_string());
            let initial_envelope = mode_override.map(|mode| {
                vibex_core::PeerCollaborationEnvelope::new_root(
                    format!("trace-{}", vibex_core::BotWaitId::new().as_str()),
                    format!("idemp-{}", vibex_core::BotWaitId::new().as_str()),
                    String::new(),
                    caller_bot.id.clone(),
                    caller_bot.name.clone(),
                    requested_authority,
                    callback_session_ref.clone(),
                )
                .with_mode(mode, max_rounds)
            });
            let outcome = bots
                .send_peer_collaboration_to_remote(
                    vibex_core::BotPeerCollaborationRequest {
                        from_bot_id: caller_bot.id.clone(),
                        from_session_id: Some(actor.session_id.clone()),
                        to_bot_id: target_bot_id,
                        kind,
                        title,
                        message,
                        item_id: None,
                        prefer_steer: true,
                        from_instance_id: None,
                        to_instance_id: Some(target_instance_id),
                        envelope: initial_envelope,
                    },
                    requested_authority,
                    callback_session_ref,
                )
                .await?;
            return serde_json::to_value(&outcome).map_err(internal_encode_error);
        }

        let target_bot = Self::resolve_bot_by_ref(bots, &target_ref)?;
        let outcome = bots
            .collaborate_between_bots(vibex_core::BotPeerCollaborationRequest {
                from_bot_id: caller_bot.id.clone(),
                from_session_id: Some(actor.session_id.clone()),
                to_bot_id: target_bot.id.clone(),
                kind,
                title,
                message: message.clone(),
                item_id: None,
                prefer_steer: true,
                from_instance_id: None,
                to_instance_id: None,
                envelope: None,
            })
            .await?;

        if !outcome.note.starts_with("Deduplicated ") {
            let preview = message.chars().take(120).collect::<String>();
            let _ = bots.append_bot_timeline_event(
                &actor.session_id,
                vibex_core::BotTimelineEventPayload {
                    kind: vibex_core::BotTimelineEventKind::MessagedBot,
                    bot_id: Some(target_bot.id.clone()),
                    bot_name: Some(target_bot.name.clone()),
                    task_id: None,
                    title: None,
                    detail: Some(preview.clone()),
                    avatar: None,
                },
            );
            if let Some(target_session_id) = outcome
                .target_session_id
                .as_ref()
                .or(target_bot.home_session_id.as_ref())
            {
                let _ = bots.append_bot_timeline_event(
                    target_session_id,
                    vibex_core::BotTimelineEventPayload {
                        kind: vibex_core::BotTimelineEventKind::MessageFromBot,
                        bot_id: Some(caller_bot.id.clone()),
                        bot_name: Some(caller_bot.name.clone()),
                        task_id: None,
                        title: None,
                        detail: Some(preview),
                        avatar: None,
                    },
                );
            }
        }

        serde_json::to_value(&outcome).map_err(internal_encode_error)
    }

    fn bot_peer_escalate_owner(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, _caller_bot) = self.require_bot_context(actor)?;
        let reason = required_string(arguments, "reason", 2048)?;
        let question_prompt = required_string(arguments, "questionPrompt", 2048)?;
        let question_options = arguments
            .get("questionOptions")
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .take(4)
                    .map(|s| s.chars().take(120).collect::<String>())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let draft_reply = optional_string(arguments, "draftReply", 8192);
        let updated = bots.escalate_peer_consult_to_owner(
            &actor.session_id,
            reason,
            question_prompt,
            question_options,
            draft_reply,
        )?;
        Ok(serde_json::json!({
            "escalated": true,
            "collaborationId": updated.id,
            "itemId": updated.linked_item_id,
            "phase": updated.phase.as_str(),
        }))
    }

    fn bot_peer_propose_consensus(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, _caller_bot) = self.require_bot_context(actor)?;
        let summary = required_string(arguments, "summary", 4096)?;
        let parse_actions = |key: &str| -> Vec<String> {
            arguments
                .get(key)
                .and_then(serde_json::Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .take(12)
                        .map(|s| s.chars().take(240).collect::<String>())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let initiator_actions = parse_actions("initiatorActions");
        let responder_actions = parse_actions("responderActions");
        let updated = bots.propose_peer_consult_consensus(
            &actor.session_id,
            summary,
            initiator_actions,
            responder_actions,
        )?;
        Ok(serde_json::json!({
            "proposed": true,
            "collaborationId": updated.id,
            "itemId": updated.linked_item_id,
            "phase": updated.phase.as_str(),
            "heldForRedaction": updated.redaction_warning.is_some(),
        }))
    }

    fn resolve_routine_target_bot(
        bots: &crate::BotHandle,
        caller_bot: &vibex_core::BotRecord,
        authority: vibex_core::BotInputAuthority,
        arguments: &serde_json::Value,
        cross_bot_verb: &str,
    ) -> VibexResult<vibex_core::BotRecord> {
        let target_bot = match optional_string(arguments, "targetBot", 128) {
            Some(target_ref) => Self::resolve_bot_by_ref(bots, &target_ref)?,
            None => caller_bot.clone(),
        };
        if target_bot.id != caller_bot.id && authority != vibex_core::BotInputAuthority::Owner {
            return Err(VibexError::validation(
                "bot_authority_denied",
                format!("only direct owner turns may {cross_bot_verb} routines on another Bot"),
            ));
        }
        Ok(target_bot)
    }

    fn parse_bot_routine_task_id(
        arguments: &serde_json::Value,
    ) -> VibexResult<vibex_core::ScheduledTaskId> {
        let raw = required_string(arguments, "taskId", 128)?;
        vibex_core::ScheduledTaskId::parse(&raw).map_err(|_| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("invalid taskId '{raw}'; expected a scheduled_task_* identifier"),
            )
        })
    }

    fn parse_optional_u64_field(
        arguments: &serde_json::Value,
        key: &str,
    ) -> VibexResult<Option<u64>> {
        match arguments.get(key) {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(value) => value.as_u64().map(Some).ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!("{key} must be a non-negative integer"),
                )
            }),
        }
    }

    fn parse_bot_routine_schedule(
        arguments: &serde_json::Value,
        now_ms: i64,
        existing: Option<&vibex_core::ScheduledTaskSchedule>,
    ) -> VibexResult<Option<vibex_core::ScheduledTaskSchedule>> {
        let is_present = |key: &str| arguments.get(key).is_some_and(|value| !value.is_null());
        let has_kind = is_present("scheduleKind");
        let has_hour = is_present("hour");
        let has_minute = is_present("minute");
        let has_interval = is_present("intervalMinutes");
        let has_delay = is_present("delayMinutes");
        let has_tz = is_present("timezone");

        if existing.is_some()
            && !(has_kind || has_hour || has_minute || has_interval || has_delay || has_tz)
        {
            return Ok(None);
        }

        let schedule_kind = if has_kind {
            let raw = arguments
                .get("scheduleKind")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .ok_or_else(|| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "scheduleKind must be one of 'daily', 'interval', or 'once'",
                    )
                })?;
            match raw {
                "daily" | "interval" | "once" => raw.to_string(),
                other => {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        format!(
                            "invalid scheduleKind '{other}'; expected one of 'daily', 'interval', or 'once'"
                        ),
                    ));
                }
            }
        } else if existing.is_none() {
            "daily".to_string()
        } else {
            let has_daily = has_hour || has_minute || has_tz;
            match (has_daily, has_interval, has_delay) {
                (false, true, false) => "interval".to_string(),
                (false, false, true) => "once".to_string(),
                (true, false, false) => "daily".to_string(),
                _ => {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "conflicting schedule parameters; specify scheduleKind ('daily', 'interval', or 'once')",
                    ));
                }
            }
        };

        let schedule = match schedule_kind.as_str() {
            "interval" => {
                let default_mins = match existing {
                    Some(vibex_core::ScheduledTaskSchedule::Interval(interval)) => {
                        u64::from((interval.every_seconds / 60).max(5))
                    }
                    _ => 60,
                };
                let mins = Self::parse_optional_u64_field(arguments, "intervalMinutes")?
                    .unwrap_or(default_mins)
                    .clamp(5, 10_080) as u32;
                vibex_core::ScheduledTaskSchedule::Interval(
                    vibex_core::ScheduledTaskIntervalSchedule {
                        every_seconds: mins * 60,
                        start_at_ms: now_ms,
                        end_at_ms: None,
                    },
                )
            }
            "once" => {
                let delay_mins = Self::parse_optional_u64_field(arguments, "delayMinutes")?
                    .unwrap_or(30)
                    .clamp(1, 129_600) as i64;
                vibex_core::ScheduledTaskSchedule::OneShot(
                    vibex_core::ScheduledTaskOneShotSchedule {
                        run_at_ms: now_ms.saturating_add(delay_mins * 60_000),
                    },
                )
            }
            _ => {
                let (default_hour, default_minute, default_tz) = match existing {
                    Some(vibex_core::ScheduledTaskSchedule::Daily(daily)) => (
                        u64::from((daily.local_time_minutes / 60).min(23)),
                        u64::from((daily.local_time_minutes % 60).min(59)),
                        daily.timezone.clone(),
                    ),
                    _ => (9, 0, "UTC".to_string()),
                };
                let hour = Self::parse_optional_u64_field(arguments, "hour")?
                    .unwrap_or(default_hour)
                    .min(23) as u16;
                let minute = Self::parse_optional_u64_field(arguments, "minute")?
                    .unwrap_or(default_minute)
                    .min(59) as u16;
                let timezone = if has_tz {
                    optional_string(arguments, "timezone", 64).ok_or_else(|| {
                        VibexError::validation(
                            use_codes::REQUEST_INVALID,
                            "timezone must be a non-empty string",
                        )
                    })?
                } else {
                    default_tz
                };
                if !vibex_agent::scheduler::is_supported_daily_timezone(&timezone) {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        format!(
                            "unsupported timezone '{timezone}'; supported daily timezones are 'UTC', 'Etc/UTC', 'Z', and 'Asia/Shanghai'"
                        ),
                    ));
                }
                vibex_core::ScheduledTaskSchedule::Daily(vibex_core::ScheduledTaskDailySchedule {
                    local_time_minutes: hour * 60 + minute,
                    timezone,
                    start_at_ms: now_ms,
                    end_at_ms: None,
                })
            }
        };

        Ok(Some(schedule))
    }

    fn bot_routine_target_fields(
        task: &vibex_core::ScheduledTask,
    ) -> (
        vibex_core::ScheduledTaskBotRoutineMode,
        Option<&VibexSessionId>,
        Option<&VibexSessionId>,
    ) {
        match &task.target {
            vibex_core::ScheduledTaskTarget::BotRoutine {
                mode,
                target_session_id,
                delivery_session_id,
                ..
            } => (
                *mode,
                target_session_id.as_ref(),
                delivery_session_id.as_ref(),
            ),
            _ => (
                vibex_core::ScheduledTaskBotRoutineMode::HomeSession,
                None,
                None,
            ),
        }
    }

    fn bot_routine_mode(
        task: &vibex_core::ScheduledTask,
    ) -> vibex_core::ScheduledTaskBotRoutineMode {
        Self::bot_routine_target_fields(task).0
    }

    fn parse_bot_routine_mode(
        arguments: &serde_json::Value,
    ) -> VibexResult<Option<vibex_core::ScheduledTaskBotRoutineMode>> {
        match arguments.get("mode") {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::String(raw)) => {
                match raw.trim().to_ascii_lowercase().as_str() {
                    "home_session" => {
                        Ok(Some(vibex_core::ScheduledTaskBotRoutineMode::HomeSession))
                    }
                    "fresh_routine_session" => Ok(Some(
                        vibex_core::ScheduledTaskBotRoutineMode::FreshRoutineSession,
                    )),
                    "look_around" => Err(VibexError::validation(
                        "bot_system_routine_protected",
                        "built-in system routine mode 'look_around' cannot be created or assigned via routine tools; adjust the Bot's Look Around settings instead",
                    )),
                    other => Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        format!(
                            "invalid mode '{other}'; expected 'home_session' or 'fresh_routine_session'"
                        ),
                    )),
                }
            }
            Some(_) => Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "mode must be a string ('home_session' or 'fresh_routine_session')",
            )),
        }
    }

    fn parse_bot_routine_session_id_create(
        arguments: &serde_json::Value,
        key: &str,
    ) -> VibexResult<Option<VibexSessionId>> {
        match arguments.get(key) {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::String(raw)) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        format!("{key} must not be empty"),
                    ));
                }
                VibexSessionId::parse(trimmed).map(Some).map_err(|_| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        format!("invalid {key} '{trimmed}'"),
                    )
                })
            }
            Some(_) => Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("{key} must be a string"),
            )),
        }
    }

    fn parse_bot_routine_session_id_update(
        arguments: &serde_json::Value,
        key: &str,
    ) -> VibexResult<Option<Option<VibexSessionId>>> {
        let Some(value) = arguments.get(key) else {
            return Ok(None);
        };
        match value {
            serde_json::Value::Null => Ok(Some(None)),
            serde_json::Value::String(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Ok(Some(None));
                }
                VibexSessionId::parse(trimmed)
                    .map(|sid| Some(Some(sid)))
                    .map_err(|_| {
                        VibexError::validation(
                            use_codes::REQUEST_INVALID,
                            format!("invalid {key} '{trimmed}'"),
                        )
                    })
            }
            _ => Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("{key} must be a string or null"),
            )),
        }
    }

    fn bot_routine_json(
        task: &vibex_core::ScheduledTask,
        last_run_at_ms: Option<i64>,
    ) -> serde_json::Value {
        let (mode, target_session_id, delivery_session_id) = Self::bot_routine_target_fields(task);
        let system_kind = crate::bot::system_routine_kind(mode);
        serde_json::json!({
            "taskId": task.id.as_str(),
            "title": task.title,
            "status": task.status,
            "paused": task.status == vibex_core::ScheduledTaskStatus::Paused,
            "schedule": crate::bot::describe_routine_schedule(&task.schedule),
            "scheduleSpec": task.schedule,
            "nextRunAtMs": task.next_run_at_ms,
            "lastRunAtMs": last_run_at_ms,
            "prompt": task.prompt,
            "mode": mode,
            "targetSessionId": target_session_id.map(VibexSessionId::as_str),
            "deliverySessionId": delivery_session_id.map(VibexSessionId::as_str),
            "isSystem": system_kind.is_some(),
            "systemKind": system_kind,
        })
    }

    fn bot_routine_list(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, caller_bot) = self.require_bot_context(actor)?;
        let (authority, _) = self.resolve_bot_turn_authority(bots, &actor.session_id);
        let target_bot =
            Self::resolve_routine_target_bot(bots, &caller_bot, authority, arguments, "inspect")?;
        let routines: Vec<serde_json::Value> = bots
            .list_bot_routines_with_last_run(&target_bot.id)?
            .into_iter()
            .map(|(task, last_run_at_ms)| Self::bot_routine_json(&task, last_run_at_ms))
            .collect();
        Ok(serde_json::json!({
            "botId": target_bot.id.as_str(),
            "botName": target_bot.name,
            "count": routines.len(),
            "routines": routines,
        }))
    }

    fn bot_routine_create(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, caller_bot) = self.require_bot_context(actor)?;
        let (authority, _) = self.resolve_bot_turn_authority(bots, &actor.session_id);
        if !vibex_bot::ProvenancePolicy::can_dispatch_code_mutation(authority) {
            return Err(VibexError::validation(
                "bot_authority_denied",
                "info_only turns cannot create scheduled Bot routines; ask the owner first",
            ));
        }
        let title = required_string(arguments, "title", 160)?;
        let prompt = required_string(arguments, "prompt", 8192)?;
        let target_bot =
            Self::resolve_routine_target_bot(bots, &caller_bot, authority, arguments, "schedule")?;
        let now_ms = unix_timestamp_ms();
        let schedule = Self::parse_bot_routine_schedule(arguments, now_ms, None)?
            .expect("create schedule parser always yields a schedule");
        let mode = Self::parse_bot_routine_mode(arguments)?
            .unwrap_or(vibex_core::ScheduledTaskBotRoutineMode::HomeSession);
        let target_session_id =
            Self::parse_bot_routine_session_id_create(arguments, "targetSessionId")?;
        let delivery_session_id =
            Self::parse_bot_routine_session_id_create(arguments, "deliverySessionId")?;

        let task = bots.create_bot_routine(vibex_core::CreateBotRoutineRequest {
            bot_id: target_bot.id.clone(),
            title,
            prompt,
            schedule,
            mode,
            precheck: vibex_core::ScheduledTaskPrecheckKind::None,
            target_session_id,
            delivery_session_id,
        })?;

        // If the caller created a routine on a different Bot (or non-home thread),
        // also emit the inline notice in the caller's active conversation.
        let already_in_caller_session = target_bot
            .home_session_id
            .as_ref()
            .is_some_and(|id| id == &actor.session_id);
        if !already_in_caller_session {
            let _ = bots.append_bot_timeline_event(
                &actor.session_id,
                vibex_core::BotTimelineEventPayload {
                    kind: vibex_core::BotTimelineEventKind::CreatedRoutine,
                    bot_id: Some(target_bot.id.clone()),
                    bot_name: Some(target_bot.name.clone()),
                    task_id: Some(task.id.clone()),
                    title: Some(task.title.clone()),
                    detail: Some(crate::bot::describe_routine_schedule(&task.schedule)),
                    avatar: None,
                },
            );
        }

        let (created_mode, created_target_sid, created_delivery_sid) =
            Self::bot_routine_target_fields(&task);
        Ok(serde_json::json!({
            "taskId": task.id.as_str(),
            "botId": target_bot.id.as_str(),
            "botName": target_bot.name,
            "title": task.title,
            "schedule": crate::bot::describe_routine_schedule(&task.schedule),
            "nextRunAtMs": task.next_run_at_ms,
            "mode": created_mode,
            "targetSessionId": created_target_sid.map(VibexSessionId::as_str),
            "deliverySessionId": created_delivery_sid.map(VibexSessionId::as_str),
        }))
    }

    fn bot_routine_update(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, caller_bot) = self.require_bot_context(actor)?;
        let (authority, _) = self.resolve_bot_turn_authority(bots, &actor.session_id);
        if !vibex_bot::ProvenancePolicy::can_dispatch_code_mutation(authority) {
            return Err(VibexError::validation(
                "bot_authority_denied",
                "info_only turns cannot update scheduled Bot routines; ask the owner first",
            ));
        }
        let target_bot =
            Self::resolve_routine_target_bot(bots, &caller_bot, authority, arguments, "update")?;
        let task_id = Self::parse_bot_routine_task_id(arguments)?;
        let existing = bots.get_owned_bot_routine(&target_bot.id, &task_id)?;
        if let Some(kind) = crate::bot::system_routine_kind(Self::bot_routine_mode(&existing)) {
            return Err(VibexError::validation(
                "bot_system_routine_protected",
                format!(
                    "built-in system routine '{kind}' cannot be modified; adjust the Bot's Look Around settings instead"
                ),
            ));
        }

        let paused = match arguments.get("paused") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Bool(value)) => Some(*value),
            Some(_) => {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "paused must be a boolean",
                ));
            }
        };
        let title = match arguments.get("title") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(raw)) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "title must not be empty",
                    ));
                }
                if trimmed.chars().count() > 160 {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "title must be at most 160 characters",
                    ));
                }
                Some(trimmed.to_string())
            }
            Some(_) => {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "title must be a string",
                ));
            }
        };
        let prompt = match arguments.get("prompt") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(raw)) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "prompt must not be empty",
                    ));
                }
                if trimmed.chars().count() > 8192 {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "prompt must be at most 8192 characters",
                    ));
                }
                Some(trimmed.to_string())
            }
            Some(_) => {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "prompt must be a string",
                ));
            }
        };
        let now_ms = unix_timestamp_ms();
        let schedule =
            Self::parse_bot_routine_schedule(arguments, now_ms, Some(&existing.schedule))?;
        let mode = Self::parse_bot_routine_mode(arguments)?;
        let target_session_id =
            Self::parse_bot_routine_session_id_update(arguments, "targetSessionId")?;
        let delivery_session_id =
            Self::parse_bot_routine_session_id_update(arguments, "deliverySessionId")?;

        if paused.is_none()
            && title.is_none()
            && prompt.is_none()
            && schedule.is_none()
            && mode.is_none()
            && target_session_id.is_none()
            && delivery_session_id.is_none()
        {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "provide at least one field to update (paused, title, prompt, schedule, mode, targetSessionId, or deliverySessionId)",
            ));
        }

        let updated = bots.update_bot_routine_for_bot(
            &target_bot.id,
            &task_id,
            title,
            prompt,
            schedule,
            paused,
            mode,
            target_session_id,
            delivery_session_id,
        )?;
        let (updated_mode, updated_target_sid, updated_delivery_sid) =
            Self::bot_routine_target_fields(&updated);
        let system_kind = crate::bot::system_routine_kind(updated_mode);
        Ok(serde_json::json!({
            "taskId": updated.id.as_str(),
            "botId": target_bot.id.as_str(),
            "botName": target_bot.name,
            "title": updated.title,
            "status": updated.status,
            "paused": updated.status == vibex_core::ScheduledTaskStatus::Paused,
            "schedule": crate::bot::describe_routine_schedule(&updated.schedule),
            "scheduleSpec": updated.schedule,
            "nextRunAtMs": updated.next_run_at_ms,
            "prompt": updated.prompt,
            "mode": updated_mode,
            "targetSessionId": updated_target_sid.map(VibexSessionId::as_str),
            "deliverySessionId": updated_delivery_sid.map(VibexSessionId::as_str),
            "isSystem": system_kind.is_some(),
            "systemKind": system_kind,
            "updatedAtMs": updated.updated_at_ms,
        }))
    }

    fn bot_routine_delete(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, caller_bot) = self.require_bot_context(actor)?;
        let (authority, _) = self.resolve_bot_turn_authority(bots, &actor.session_id);
        if !vibex_bot::ProvenancePolicy::can_dispatch_code_mutation(authority) {
            return Err(VibexError::validation(
                "bot_authority_denied",
                "info_only turns cannot delete scheduled Bot routines; ask the owner first",
            ));
        }
        let target_bot =
            Self::resolve_routine_target_bot(bots, &caller_bot, authority, arguments, "delete")?;
        let task_id = Self::parse_bot_routine_task_id(arguments)?;
        let deleted = bots.delete_bot_routine_for_bot(&target_bot.id, &task_id)?;
        Ok(serde_json::json!({
            "taskId": deleted.id.as_str(),
            "botId": target_bot.id.as_str(),
            "botName": target_bot.name,
            "title": deleted.title,
            "status": deleted.status,
            "deleted": true,
            "deletedAtMs": deleted.deleted_at_ms,
        }))
    }

    fn parse_avatar_color(raw: &str) -> VibexResult<vibex_core::BotAvatarColor> {
        let normalized = raw.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "slate" => Ok(vibex_core::BotAvatarColor::Slate),
            "indigo" | "cobalt" => Ok(vibex_core::BotAvatarColor::Indigo),
            "sky" => Ok(vibex_core::BotAvatarColor::Sky),
            "teal" => Ok(vibex_core::BotAvatarColor::Teal),
            "emerald" => Ok(vibex_core::BotAvatarColor::Emerald),
            "amber" => Ok(vibex_core::BotAvatarColor::Amber),
            "coral" => Ok(vibex_core::BotAvatarColor::Coral),
            "rose" => Ok(vibex_core::BotAvatarColor::Rose),
            "plum" => Ok(vibex_core::BotAvatarColor::Plum),
            "obsidian" => Ok(vibex_core::BotAvatarColor::Obsidian),
            "monochrome" | "mono" | "black" | "white" | "ink" => {
                Ok(vibex_core::BotAvatarColor::Monochrome)
            }
            other => vibex_core::BotAvatarColor::from_rgb_code(raw).ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!(
                        "invalid tileColor '{other}'; expected one of: obsidian, indigo, slate, sky, teal, emerald, amber, coral, rose, plum, or a hex/RGB color (e.g. #FF6B9D or rgb(255, 107, 157))"
                    ),
                )
            }),
        }
    }

    fn slugify_silhouette_id(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len().min(64));
        let mut last_dash = false;
        for ch in raw.chars() {
            if out.len() >= 64 {
                break;
            }
            if ch.is_ascii_alphanumeric() {
                out.push(ch.to_ascii_lowercase());
                last_dash = false;
            } else if !last_dash && !out.is_empty() {
                out.push('-');
                last_dash = true;
            }
        }
        let trimmed = out.trim_matches('-');
        if trimmed.is_empty() {
            "custom-silhouette".to_string()
        } else {
            trimmed.to_string()
        }
    }

    fn parse_silhouette_spec(
        raw: &serde_json::Value,
        fallback_name: Option<&str>,
    ) -> VibexResult<(
        vibex_core::BotSilhouetteSpec,
        vibex_core::bot::silhouette::ValidatedSilhouette,
    )> {
        let owned;
        let obj = if let Some(map) = raw.as_object() {
            map
        } else if let Some(text) = raw.as_str() {
            owned = serde_json::from_str::<serde_json::Value>(text).map_err(|err| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!("silhouette JSON could not be parsed: {err}"),
                )
            })?;
            owned.as_object().ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "silhouette must be a JSON object with bodyPath and eyes",
                )
            })?
        } else {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "silhouette must be a JSON object with bodyPath and eyes",
            ));
        };

        let body_path = obj
            .get("bodyPath")
            .or_else(|| obj.get("body_path"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                obj.get("body")
                    .and_then(serde_json::Value::as_object)
                    .and_then(|body| body.get("path"))
                    .and_then(serde_json::Value::as_str)
            })
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "silhouette.bodyPath is required and must be a non-empty SVG path string in a 0 0 100 100 viewBox",
                )
            })?
            .to_string();

        let eyes_obj = obj
            .get("eyes")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "silhouette.eyes is required and must be an object with numeric x, y, and spacing",
                )
            })?;

        let read_coord = |key: &str| -> VibexResult<f32> {
            let v = eyes_obj
                .get(key)
                .and_then(serde_json::Value::as_f64)
                .ok_or_else(|| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        format!("silhouette.eyes.{key} must be a finite number"),
                    )
                })? as f32;
            if !v.is_finite() {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!("silhouette.eyes.{key} must be a finite number"),
                ));
            }
            Ok(v)
        };

        let x = read_coord("x")?;
        let y = read_coord("y")?;
        let spacing = read_coord("spacing")?;
        let scale = match eyes_obj.get("scale") {
            None | Some(serde_json::Value::Null) => 1.0_f32,
            Some(v) => {
                let s = v.as_f64().ok_or_else(|| {
                    VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "silhouette.eyes.scale must be a finite number between 0.6 and 1.6",
                    )
                })? as f32;
                if !s.is_finite() {
                    return Err(VibexError::validation(
                        use_codes::REQUEST_INVALID,
                        "silhouette.eyes.scale must be a finite number between 0.6 and 1.6",
                    ));
                }
                s
            }
        };

        let name = obj
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(64).collect::<String>())
            .unwrap_or_else(|| {
                fallback_name
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(64).collect::<String>())
                    .unwrap_or_else(|| "Custom Silhouette".to_string())
            });
        let id = obj
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(Self::slugify_silhouette_id)
            .unwrap_or_else(|| Self::slugify_silhouette_id(&name));

        let spec = vibex_core::BotSilhouetteSpec {
            id,
            name,
            body_path,
            eyes: vibex_core::BotSilhouetteEyes {
                x,
                y,
                spacing,
                scale,
            },
        };

        let validated = vibex_core::bot::silhouette::validate_silhouette(&spec).map_err(|issues| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!(
                    "silhouette validation failed: {}. Adjust bodyPath or eye coordinates within the 0 0 100 100 viewBox (keep both eyes well inside the solid silhouette body with clear edge margin) and retry.",
                    issues.join("; ")
                ),
            )
        })?;

        Ok((spec, validated))
    }

    fn parse_optional_avatar_kind(
        arguments: &serde_json::Value,
        fallback_name: Option<&str>,
    ) -> VibexResult<
        Option<(
            vibex_core::BotAvatarKind,
            Option<vibex_core::bot::silhouette::ValidatedSilhouette>,
        )>,
    > {
        let silhouette_val = arguments.get("silhouette").filter(|v| !v.is_null());
        if let Some(raw_silhouette) = silhouette_val {
            let (spec, validated) = Self::parse_silhouette_spec(raw_silhouette, fallback_name)?;
            return Ok(Some((
                vibex_core::BotAvatarKind::Silhouette { spec },
                Some(validated),
            )));
        }
        Ok(None)
    }

    fn bot_update_avatar(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, caller_bot) = self.require_bot_context(actor)?;
        let (authority, _) = self.resolve_bot_turn_authority(bots, &actor.session_id);
        if !vibex_bot::ProvenancePolicy::can_dispatch_code_mutation(authority) {
            return Err(VibexError::validation(
                "bot_authority_denied",
                "info_only turns cannot update Bot avatars; ask the owner first",
            ));
        }
        let caller_bot_id = caller_bot.id.clone();
        let target_bot = match optional_string(arguments, "targetBot", 128) {
            Some(target_ref) => Self::resolve_bot_by_ref(bots, &target_ref)?,
            None => caller_bot,
        };
        let is_self_update = target_bot.id == caller_bot_id;
        if !is_self_update && authority != vibex_core::BotInputAuthority::Owner {
            return Err(VibexError::validation(
                "bot_authority_denied",
                "only direct owner turns may update another Bot's avatar",
            ));
        }

        let tile_color = optional_string(arguments, "tileColor", 32)
            .or_else(|| optional_string(arguments, "color", 32))
            .or_else(|| optional_string(arguments, "avatarColor", 32))
            .map(|raw| Self::parse_avatar_color(&raw))
            .transpose()?;
        let kind_update = Self::parse_optional_avatar_kind(arguments, Some(&target_bot.name))?;

        if tile_color.is_none() && kind_update.is_none() {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "provide at least one of 'silhouette' or 'tileColor'",
            ));
        }

        let mut next_avatar = target_bot.avatar.clone();
        let mut geometry_summary = None;
        if let Some(color) = tile_color {
            next_avatar.tile_color = color;
        }
        if let Some((kind, validated)) = kind_update {
            next_avatar.kind = kind;
            if let Some(v) = validated {
                geometry_summary = Some(serde_json::json!({
                    "bounds": {
                        "minX": (v.bounds.min_x * 100.0).round() / 100.0,
                        "minY": (v.bounds.min_y * 100.0).round() / 100.0,
                        "maxX": (v.bounds.max_x * 100.0).round() / 100.0,
                        "maxY": (v.bounds.max_y * 100.0).round() / 100.0,
                        "width": (v.bounds.width() * 100.0).round() / 100.0,
                        "height": (v.bounds.height() * 100.0).round() / 100.0,
                    },
                    "netArea": (v.net_area * 10.0).round() / 10.0,
                    "polygonCount": v.polygons.len(),
                }));
            }
        }
        next_avatar.revision = target_bot.avatar.revision.saturating_add(1);

        let updated = bots.update_bot(vibex_core::UpdateBotRequest {
            bot_id: target_bot.id.clone(),
            name: None,
            description: None,
            avatar: Some(next_avatar),
            reply_style: None,
            soul: None,
            default_runtime: None,
            autonomy_preset: None,
            execution_policy: None,
            allowed_project_ids: None,
            skill_project_ids: None,
            memory_config: None,
            look_around: None,
        })?;

        let avatar_title = match &updated.avatar.kind {
            vibex_core::BotAvatarKind::Silhouette { spec } => Some(spec.name.clone()),
            vibex_core::BotAvatarKind::Emoji { emoji } => Some(emoji.clone()),
            vibex_core::BotAvatarKind::CustomImage { .. } => None,
        };
        let avatar_detail = Some(format!(
            "{:?} · v{}",
            updated.avatar.tile_color, updated.avatar.revision
        ));
        let event_payload = vibex_core::BotTimelineEventPayload {
            kind: vibex_core::BotTimelineEventKind::UpdatedAvatar,
            bot_id: Some(updated.id.clone()),
            bot_name: Some(updated.name.clone()),
            task_id: None,
            title: avatar_title,
            detail: avatar_detail,
            avatar: Some(updated.avatar.clone()),
        };
        let _ = bots.append_bot_timeline_event(&actor.session_id, event_payload.clone());
        if !is_self_update
            && let Some(target_session_id) = &updated.home_session_id
            && target_session_id != &actor.session_id
        {
            let _ = bots.append_bot_timeline_event(target_session_id, event_payload);
        }

        let mut response = serde_json::json!({
            "botId": updated.id.as_str(),
            "name": updated.name,
            "avatar": updated.avatar,
        });
        if let Some(geometry) = geometry_summary
            && let Some(map) = response.as_object_mut()
        {
            map.insert("geometry".to_string(), geometry);
        }
        Ok(response)
    }

    fn require_bot_home_context(
        &self,
        actor: &VibexUseActor,
    ) -> VibexResult<(&crate::BotHandle, vibex_core::BotRecord)> {
        let (bots, bot) = self.require_bot_context(actor)?;
        if bot.archived_at_ms.is_some() {
            return Err(VibexError::validation(
                "bot_archived",
                "archived bots cannot manage direct topics",
            ));
        }
        let link = bots.get_bot_session_link(&actor.session_id)?;
        let is_pinned_home = link.is_some_and(|link| {
            link.bot_id == bot.id && link.kind == vibex_core::BotSessionKind::Home && link.is_home
        }) && bot.home_session_id.as_ref() == Some(&actor.session_id);
        if !is_pinned_home {
            return Err(VibexError::validation(
                "bot_home_session_required",
                "direct topic management tools may only be called from the Bot's pinned main session",
            ));
        }
        Ok((bots, bot))
    }

    fn require_bot_topic_mutation_authority(
        &self,
        bots: &crate::BotHandle,
        actor: &VibexUseActor,
        action_label: &str,
    ) -> VibexResult<vibex_core::BotInputAuthority> {
        let (authority, _) = self.resolve_bot_turn_authority(bots, &actor.session_id);
        if !vibex_bot::ProvenancePolicy::can_dispatch_code_mutation(authority) {
            return Err(VibexError::validation(
                "bot_authority_denied",
                format!("info_only turns cannot {action_label}; ask the owner first"),
            ));
        }
        Ok(authority)
    }

    fn parse_bot_topic_session_id(arguments: &serde_json::Value) -> VibexResult<VibexSessionId> {
        let raw = optional_string(arguments, "sessionId", 256)
            .or_else(|| optional_string(arguments, "sessionRef", 256))
            .ok_or_else(|| {
                VibexError::validation(use_codes::REQUEST_INVALID, "sessionId is required")
            })?;
        let trimmed = raw.trim();
        if trimmed.starts_with("vibex:") {
            let parsed = VibexUseRef::parse(trimmed).ok_or_else(|| {
                VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    format!("invalid sessionId reference '{trimmed}'"),
                )
            })?;
            if parsed.kind != VibexUseResourceKind::Session {
                return Err(VibexError::validation(
                    use_codes::REQUEST_INVALID,
                    "sessionId must reference a session",
                ));
            }
            return session_reference(&parsed);
        }
        VibexSessionId::parse(trimmed).map_err(|err| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("invalid sessionId '{trimmed}': {}", err.message),
            )
        })
    }

    fn bot_topic_list(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_home_context(actor)?;
        let include_archived = optional_bool(arguments, "includeArchived", false);
        let mut summaries = bots.list_home_sessions(&bot.id)?;
        if !include_archived {
            summaries.retain(|summary| summary.archived_at_ms.is_none());
        }
        let home_session_id = bot
            .home_session_id
            .as_ref()
            .unwrap_or(&actor.session_id)
            .clone();
        let topics: Vec<serde_json::Value> = summaries
            .into_iter()
            .map(|summary| {
                let mut item = serde_json::json!({
                    "sessionId": summary.session_id.as_str(),
                    "sessionRef": VibexUseRef::session(&summary.session_id).as_uri(),
                    "title": summary.title,
                    "isHome": summary.is_home,
                    "state": summary.state,
                    "unreadCount": summary.unread_count,
                    "pendingAttentionCount": summary.pending_attention_count,
                    "messageCount": summary.message_count,
                    "createdAtMs": summary.created_at_ms,
                    "updatedAtMs": summary.updated_at_ms,
                    "archivedAtMs": summary.archived_at_ms,
                });
                if let Some(preview) = summary.preview
                    && let Some(obj) = item.as_object_mut()
                {
                    obj.insert("preview".to_string(), serde_json::Value::String(preview));
                }
                item
            })
            .collect();
        Ok(serde_json::json!({
            "botId": bot.id.as_str(),
            "homeSessionId": home_session_id.as_str(),
            "homeSessionRef": VibexUseRef::session(&home_session_id).as_uri(),
            "includeArchived": include_archived,
            "count": topics.len(),
            "topics": topics,
        }))
    }

    async fn bot_topic_create(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_home_context(actor)?;
        self.require_bot_topic_mutation_authority(bots, actor, "create parallel direct topics")?;
        let title = optional_string(arguments, "title", 120);
        let seed_context = optional_string(arguments, "seedContext", 16 * 1024);
        let initial_prompt = optional_string(arguments, "initialPrompt", 16 * 1024);
        let created = bots
            .create_direct_topic_with_options(&bot.id, title, seed_context, initial_prompt)
            .await?;
        let home_session_id = bot
            .home_session_id
            .as_ref()
            .unwrap_or(&actor.session_id)
            .clone();
        let mut response = serde_json::json!({
            "botId": bot.id.as_str(),
            "homeSessionId": home_session_id.as_str(),
            "sessionId": created.session.id.as_str(),
            "sessionRef": VibexUseRef::session(&created.session.id).as_uri(),
            "title": created.session.title,
            "isHome": false,
            "seeded": created.seeded,
            "started": created.started,
            "state": created.session.state,
            "createdAtMs": created.session.created_at_ms,
            "updatedAtMs": created.session.updated_at_ms,
        });
        if let Some(reason) = created.start_skipped_reason
            && let Some(obj) = response.as_object_mut()
        {
            obj.insert(
                "startSkippedReason".to_string(),
                serde_json::Value::String(reason),
            );
        }
        Ok(response)
    }

    fn bot_topic_rename(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_home_context(actor)?;
        self.require_bot_topic_mutation_authority(bots, actor, "rename direct topics")?;
        let target_session_id = Self::parse_bot_topic_session_id(arguments)?;
        let raw_title = required_string(arguments, "title", 120)?;
        let title = vibex_core::normalize_agent_session_title(&raw_title).ok_or_else(|| {
            VibexError::validation(use_codes::REQUEST_INVALID, "title must not be empty")
        })?;
        let updated = bots.rename_direct_topic(&bot.id, &target_session_id, title)?;
        let is_home = bot.home_session_id.as_ref() == Some(&updated.id);
        Ok(serde_json::json!({
            "botId": bot.id.as_str(),
            "sessionId": updated.id.as_str(),
            "sessionRef": VibexUseRef::session(&updated.id).as_uri(),
            "title": updated.title,
            "isHome": is_home,
            "updatedAtMs": updated.updated_at_ms,
        }))
    }

    fn bot_topic_archive(
        &self,
        actor: &VibexUseActor,
        arguments: &serde_json::Value,
    ) -> VibexResult<serde_json::Value> {
        let (bots, bot) = self.require_bot_home_context(actor)?;
        self.require_bot_topic_mutation_authority(bots, actor, "archive or restore direct topics")?;
        let target_session_id = Self::parse_bot_topic_session_id(arguments)?;
        let archived = optional_bool(arguments, "archived", true);
        let updated = bots.archive_direct_topic(&bot.id, &target_session_id, archived)?;
        let is_home = bot.home_session_id.as_ref() == Some(&updated.id);
        Ok(serde_json::json!({
            "botId": bot.id.as_str(),
            "sessionId": updated.id.as_str(),
            "sessionRef": VibexUseRef::session(&updated.id).as_uri(),
            "title": updated.title,
            "isHome": is_home,
            "archived": updated.archived_at_ms.is_some(),
            "archivedAtMs": updated.archived_at_ms,
            "state": updated.state,
            "updatedAtMs": updated.updated_at_ms,
        }))
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Whether an approval of this risk has to come from a person.
///
/// The parent Agent may answer its child because the child inherited the
/// parent's sandbox and tools — whatever the child asks for, the parent could
/// have done itself. That equivalence is exactly what these categories break:
/// they are irreversible or they reach outside the sandbox, so a parent's
/// approval would let a delegation obtain a permission the parent never had.
/// `Network` is here by default because the sandbox does not bound it.
fn requires_human_approval(category: vibex_core::PermissionRiskCategory) -> bool {
    use vibex_core::PermissionRiskCategory;
    matches!(
        category,
        PermissionRiskCategory::FileDeleteOrMove
            | PermissionRiskCategory::GitDestructive
            | PermissionRiskCategory::ProviderConfigExport
            | PermissionRiskCategory::CustomTool
            | PermissionRiskCategory::Network
    )
}

/// The Agent mentions carried by the newest user message of `session_id`.
///
/// The newest user message is the turn that is running: the authority appends
/// it before the provider is prompted, and queued messages are appended only
/// when their own turn begins. A session mention is not a delegation target and
/// is ignored here.
fn latest_agent_mentions(
    conn: &DbConnection,
    session_id: &VibexSessionId,
) -> VibexResult<Vec<VibexUseMention>> {
    let Some(message) = TimelineRepository::latest_user_message(conn, session_id)? else {
        return Ok(Vec::new());
    };
    Ok(message
        .mentions
        .into_iter()
        .filter(|mention| {
            mention.kind == VibexUseMentionKind::Agent
                && mention.agent_id.is_some()
                && mention.reference.kind == VibexUseResourceKind::RuntimeOption
        })
        .collect())
}

/// Copies a chip's tuning into a delegation target.
///
/// The chip's reference fingerprints a complete selection, so a tuned reference
/// names a configuration the catalogue never publishes as its own entry. The
/// resolver applies the target's overrides before comparing fingerprints, which
/// is why the tuning has to travel here: without it the entry is either not
/// found or found at the option's default depth, and the child would run
/// differently from what the composer showed.
fn apply_mention_tuning(
    target: &mut serde_json::Value,
    tuning: &vibex_core::MentionTuning,
) -> VibexResult<()> {
    let Some(object) = target.as_object_mut() else {
        return Ok(());
    };
    if let Some(effort) = tuning.reasoning_effort.as_ref() {
        object.insert(
            "reasoningEffort".to_string(),
            serde_json::Value::String(effort.clone()),
        );
    }
    if let Some(mode_id) = tuning.mode_id.as_ref() {
        object.insert(
            "modeId".to_string(),
            serde_json::Value::String(mode_id.clone()),
        );
    }
    if !tuning.config_values.is_empty() {
        object.insert(
            "configValues".to_string(),
            serde_json::to_value(&tuning.config_values).map_err(internal_encode_error)?,
        );
    }
    Ok(())
}

/// The reference a user's Agent mention binds one delegation to.
///
/// `None` means the newest user message addressed no collaborator, so the
/// caller's own target stands. A runtime option the user did not mention is a
/// conflict, not a fallback: silently choosing it is exactly the behaviour that
/// let the child session run a different provider or model than the composer
/// displayed.
fn bound_mention_target(
    mentions: &[VibexUseMention],
    target: &serde_json::Value,
    selection_ref: Option<&str>,
) -> VibexResult<Option<VibexUseRef>> {
    if mentions.is_empty() {
        return Ok(None);
    }
    if let Some(value) = selection_ref {
        let Some(reference) = VibexUseRef::parse(value) else {
            // A malformed reference is the normal resolver's error to report.
            return Ok(None);
        };
        if reference.kind != VibexUseResourceKind::RuntimeOption {
            return Ok(None);
        }
        return if mentions
            .iter()
            .any(|mention| mention.reference == reference)
        {
            Ok(Some(reference))
        } else {
            Err(VibexError::validation(
                use_codes::TARGET_MISMATCH,
                "the delegation target does not match the collaborator the user addressed; use the selectionRef carried by the user's mention",
            ))
        };
    }
    // No explicit option: one mention is unambiguous. Several mentions need the
    // caller to name which one it is delegating to, unless its agent id narrows
    // the choice to exactly one of them.
    if mentions.len() == 1 {
        return Ok(Some(mentions[0].reference.clone()));
    }
    let target_agent = target
        .get("agentId")
        .and_then(serde_json::Value::as_str)
        .and_then(|value| AgentId::parse(value).ok());
    if let Some(target_agent) = target_agent {
        let mut matching = mentions
            .iter()
            .filter(|mention| mention.agent_id.as_ref() == Some(&target_agent));
        if let (Some(mention), None) = (matching.next(), matching.next()) {
            return Ok(Some(mention.reference.clone()));
        }
    }
    Err(VibexError::validation(
        use_codes::TARGET_MISMATCH,
        "the user addressed more than one collaborator; pass the selectionRef of the one you are delegating to",
    ))
}

fn internal_encode_error(error: serde_json::Error) -> VibexError {
    VibexError::process(
        "vibex_use_encode_failed",
        "failed to encode a Vibex-use response",
    )
    .with_diagnostic("error", error.to_string())
}

fn execution_failed(outcome: ExecutionOutcome) -> bool {
    outcome.is_settled()
        && !matches!(
            outcome,
            ExecutionOutcome::Completed | ExecutionOutcome::ActionsOnly
        )
}

/// The reference of one catalogue entry.
///
/// It is derived from the typed selection rather than from the catalogue's
/// position, so the same target keeps the same reference across a refresh and a
/// stale reference fails loudly instead of silently selecting a neighbour.
pub fn runtime_option_ref(option: &SessionRuntimeOption) -> String {
    VibexUseRef::runtime_option(&selection_fingerprint(&option.selection)).as_uri()
}

/// The catalogue entry a runtime option reference names.
///
/// A reference is a fingerprint of a *complete* selection, so a chip that
/// carries a thinking depth or a mode names a configuration the catalogue never
/// publishes as its own entry: the depth is how an option runs, not which option
/// it is. The exact match therefore runs first, and a miss re-fingerprints each
/// option after applying the request's overrides. That way one reference form
/// serves both a bare option and one the reader tuned, and the catalogue never
/// has to enumerate depth × mode combinations.
fn resolve_runtime_option_reference<'a>(
    catalog: &'a vibex_core::SessionRuntimeOptionCatalog,
    reference: &VibexUseRef,
    target: &serde_json::Value,
) -> Option<&'a SessionRuntimeOption> {
    catalog
        .options
        .iter()
        .find(|option| runtime_option_ref(option) == reference.as_uri())
        .or_else(|| {
            catalog.options.iter().find(|option| {
                selection::select_option(option, target)
                    .ok()
                    .flatten()
                    .is_some_and(|selection| {
                        VibexUseRef::runtime_option(&selection_fingerprint(&selection)).as_uri()
                            == reference.as_uri()
                    })
            })
        })
}

pub fn selection_fingerprint(selection: &SessionRuntimeSelection) -> String {
    fingerprint_of(&[
        selection.agent_id.as_str(),
        &serde_json::to_string(&selection.auth_source).unwrap_or_default(),
        selection.model_id().unwrap_or("agent-default"),
        selection.reasoning_effort.as_deref().unwrap_or_default(),
        selection.mode_id.as_deref().unwrap_or_default(),
        &serde_json::to_string(&selection.config_values).unwrap_or_default(),
    ])
}

fn runtime_option(
    option: &SessionRuntimeOption,
    unavailable: Option<VibexUseUnavailableReason>,
) -> VibexUseRuntimeOption {
    VibexUseRuntimeOption {
        reference: VibexUseRef::parse(&runtime_option_ref(option))
            .unwrap_or_else(|| VibexUseRef::runtime_option("unknown")),
        agent_id: option.selection.agent_id.clone(),
        label: option.agent_label.clone(),
        configuration_label: if option.model_label.is_empty() {
            option.auth_source_label.clone()
        } else {
            format!("{} · {}", option.auth_source_label, option.model_label)
        },
        provider_profile_id: option.selection.provider_profile_id().cloned(),
        model_id: option.selection.model_id().map(ToString::to_string),
        reasoning_effort: option.selection.reasoning_effort.clone(),
        mode_id: option.selection.mode_id.clone(),
        reasoning_efforts: option.reasoning_efforts.clone(),
        modes: option.modes.clone(),
        features: option.features.clone(),
        config_values: option.selection.config_values.clone(),
        unavailable_reason: unavailable,
        selection: option.selection.clone(),
    }
}

fn runtime_option_unavailable(option: &SessionRuntimeOption) -> Option<VibexUseUnavailableReason> {
    match option.availability {
        vibex_core::RuntimeOptionAvailability::Available => None,
        vibex_core::RuntimeOptionAvailability::RequiresConfiguration => {
            Some(VibexUseUnavailableReason::RequiresConfiguration)
        }
        vibex_core::RuntimeOptionAvailability::TemporarilyUnavailable => {
            Some(VibexUseUnavailableReason::ModelUnavailable)
        }
    }
}

fn group_summary(
    record: &GroupPresentationRecord,
    capability: &VibexUsePresentationCapability,
) -> VibexUseGroupSummary {
    VibexUseGroupSummary {
        group_ref: VibexUseRef::group(&record.group_id),
        name: record.name.clone(),
        revision: record.presentation_revision(),
        member_session_refs: record
            .member_session_ids
            .iter()
            .map(VibexUseRef::session)
            .collect(),
        workspace_ref: VibexUseRef::workspace(&record.workspace_id),
        layout: record.layout.clone(),
        owned_by_caller: record.created_by_caller,
        presentable: capability.available && capability.supports_layout,
        presentation_reason: capability.reason.or_else(|| {
            (!capability.supports_layout).then_some(VibexUseUnavailableReason::NoPresentationClient)
        }),
        applied: matches!(
            record.state,
            GroupPresentationState::Applied | GroupPresentationState::Presented
        ),
        presented: record.state == GroupPresentationState::Presented,
        created_at_ms: record.created_at_ms,
        updated_at_ms: record.updated_at_ms,
    }
}

fn group_not_found() -> VibexError {
    VibexError::new(
        ErrorCategory::Permission,
        use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
        "group not found",
    )
}

fn group_revision_conflict() -> VibexError {
    VibexError::conflict(
        use_codes::PRESENTATION_LAYOUT_CONFLICT,
        "the group changed since it was read; read it again before updating",
    )
}

fn record_group_command(
    record: &GroupPresentationRecord,
    present: bool,
) -> GroupPresentationCommand {
    let group_id =
        SessionGroupId::parse(record.group_id.clone()).unwrap_or_else(|_| SessionGroupId::new());
    GroupPresentationCommand {
        group_id,
        operation_id: record.operation_id.clone(),
        name: record.name.clone(),
        workspace_ref: VibexUseRef::workspace(&record.workspace_id),
        member_session_refs: record
            .member_session_ids
            .iter()
            .map(VibexUseRef::session)
            .collect(),
        layout: record.layout.clone(),
        // The client compares this against the layout it is actually showing, so
        // a request written before the user rearranged the panes is deferred
        // instead of overwriting the new arrangement.
        expected_revision: record.client_revision,
        activation_policy: PresentationActivationPolicy::IfCurrentTeam,
        focus_session_ref: None,
        present,
        presentation_only: false,
    }
}

/// A command that only asks a client to show a group it already has.
///
/// Presenting must never rewrite the definition: a retry of "show me the team"
/// that re-sent the original members and layout would silently undo whatever
/// the user changed in between.
fn present_only_group_command(
    record: &GroupPresentationRecord,
    activation_policy: PresentationActivationPolicy,
    focus_session_ref: Option<VibexUseRef>,
) -> GroupPresentationCommand {
    let mut command = record_group_command(record, true);
    command.activation_policy = activation_policy;
    command.focus_session_ref = focus_session_ref;
    command.presentation_only = true;
    command
}

fn presentation_state_to_db(state: PresentationState) -> GroupPresentationState {
    match state {
        PresentationState::Created => GroupPresentationState::Created,
        PresentationState::Prepared => GroupPresentationState::Prepared,
        PresentationState::Applied => GroupPresentationState::Applied,
        PresentationState::Presented => GroupPresentationState::Presented,
        PresentationState::Deferred => GroupPresentationState::Deferred,
        PresentationState::Unavailable => GroupPresentationState::Unavailable,
    }
}

fn delegation_runtime_summary(selection: &SessionRuntimeSelection) -> DelegationRuntimeSummary {
    let (auth_kind, provider_profile_id) = match &selection.auth_source {
        vibex_core::RuntimeAuthSource::ProviderProfile {
            provider_profile_id,
        } => ("provider_profile", Some(provider_profile_id.clone())),
        vibex_core::RuntimeAuthSource::AgentAccount { .. } => ("agent_account", None),
        // A route is its own kind: the summary names what the reader chose, and
        // the member a route happened to use is not that choice.
        vibex_core::RuntimeAuthSource::ModelRoute { .. } => ("model_route", None),
    };
    DelegationRuntimeSummary {
        agent_id: selection.agent_id.clone(),
        auth_kind: auth_kind.to_string(),
        configuration_label: selection
            .model_id()
            .or(selection.mode_id.as_deref())
            .map(ToString::to_string)
            .unwrap_or_else(|| "Agent default".to_string()),
        provider_profile_id,
        model_id: selection.model_id().map(ToString::to_string),
        reasoning_effort: selection.reasoning_effort.clone(),
        mode_id: selection.mode_id.clone(),
        config_values: selection.config_values.clone(),
        catalog_revision: 0,
    }
}

fn agent_session_state_name(state: AgentSessionState) -> &'static str {
    match state {
        AgentSessionState::Initializing => "initializing",
        AgentSessionState::Running => "running",
        AgentSessionState::NeedsInput => "needs_input",
        AgentSessionState::Idle => "idle",
        AgentSessionState::Error => "error",
        AgentSessionState::Closed => "closed",
        AgentSessionState::Archived => "archived",
    }
}

fn legacy_status_name(status: AgentDelegationStatus) -> &'static str {
    match status {
        AgentDelegationStatus::Queued => "queued",
        AgentDelegationStatus::Starting => "starting",
        AgentDelegationStatus::Running => "running",
        AgentDelegationStatus::NeedsInput => "needs_input",
        AgentDelegationStatus::Completed => "completed",
        AgentDelegationStatus::Failed => "failed",
        AgentDelegationStatus::Cancelled => "cancelled",
    }
}

fn workspace_mode_name(mode: vibex_core::WorkspaceMode) -> &'static str {
    match mode {
        vibex_core::WorkspaceMode::CurrentCheckout => "current_checkout",
        vibex_core::WorkspaceMode::VibexWorktree => "vibex_worktree",
    }
}

fn timeline_item_kind_name(kind: TimelineItemKind) -> &'static str {
    use TimelineItemKind as Kind;
    match kind {
        Kind::UserMessage => "user_message",
        Kind::AgentMessageDelta => "agent_message_delta",
        Kind::AgentMessage => "agent_message",
        Kind::Reasoning => "reasoning",
        Kind::Plan => "plan",
        Kind::Goal => "goal",
        Kind::ToolCall => "tool_call",
        Kind::Command => "command",
        Kind::FileOperation => "file_operation",
        Kind::WebSearch => "web_search",
        Kind::TodoUpdate => "todo_update",
        Kind::Collaboration => "collaboration",
        Kind::ImageGeneration => "image_generation",
        Kind::GitNotice => "git_notice",
        Kind::SystemNotice => "system_notice",
        Kind::PermissionRequest => "permission_request",
        Kind::PermissionResolution => "permission_resolution",
        Kind::ElicitationRequest => "elicitation_request",
        Kind::ElicitationResolution => "elicitation_resolution",
        Kind::UiSurface => "ui_surface",
        Kind::UiSurfaceAction => "ui_surface_action",
        Kind::Retry => "retry",
        Kind::Error => "error",
    }
}

fn timeline_source_name(source: vibex_core::TimelineSource) -> &'static str {
    match source {
        vibex_core::TimelineSource::User => "user",
        vibex_core::TimelineSource::Agent => "agent",
        vibex_core::TimelineSource::System => "system",
        vibex_core::TimelineSource::Provider => "provider",
    }
}

/// Which items one read view exposes.
///
/// `timeline` is the only view that carries raw process steps, `conversation`
/// stays at the level a colleague would read, and `summary` is conclusions and
/// blocking only.
fn view_includes(view: SessionReadView, item: &TimelineItem) -> bool {
    match view {
        SessionReadView::Timeline => !matches!(
            item.kind,
            TimelineItemKind::AgentMessageDelta | TimelineItemKind::Reasoning
        ),
        SessionReadView::Conversation => matches!(
            item.kind,
            TimelineItemKind::UserMessage
                | TimelineItemKind::AgentMessage
                | TimelineItemKind::Plan
                | TimelineItemKind::Goal
                | TimelineItemKind::Collaboration
                | TimelineItemKind::SystemNotice
                | TimelineItemKind::GitNotice
                | TimelineItemKind::Error
                | TimelineItemKind::Retry
                | TimelineItemKind::PermissionRequest
                | TimelineItemKind::ElicitationRequest
                | TimelineItemKind::UiSurface
                | TimelineItemKind::UiSurfaceAction
        ),
        SessionReadView::Summary => matches!(
            item.kind,
            TimelineItemKind::UserMessage
                | TimelineItemKind::AgentMessage
                | TimelineItemKind::Collaboration
                | TimelineItemKind::Error
                | TimelineItemKind::PermissionRequest
                | TimelineItemKind::ElicitationRequest
                | TimelineItemKind::UiSurface
                | TimelineItemKind::UiSurfaceAction
        ),
    }
}

/// The bounded, already-redacted text of one timeline item.
///
/// Provider logs, credentials and private authentication paths never appear
/// here: only what the product already renders in a timeline.
fn item_text(item: &TimelineItem) -> Option<String> {
    Some(match &item.payload {
        TimelinePayload::UserMessage(payload) => payload.text.clone(),
        TimelinePayload::AgentMessage(payload) => payload.text.clone(),
        TimelinePayload::Reasoning(payload) => payload.text.clone(),
        TimelinePayload::Plan(payload) => {
            let steps: Vec<String> = payload
                .steps
                .iter()
                .map(|step| format!("- [{}] {}", plan_step_name(step.status), step.title))
                .collect();
            format!("{}\n{}", payload.title, steps.join("\n"))
        }
        TimelinePayload::ToolCall(payload) => {
            format!("{} {}", payload.tool_name, payload.summary)
        }
        TimelinePayload::Command(payload) => payload.command.clone(),
        TimelinePayload::WebSearch(payload) => payload.query.clone(),
        TimelinePayload::TodoUpdate(payload) => {
            let items: Vec<String> = payload
                .items
                .iter()
                .map(|entry| format!("- [{}] {}", plan_step_name(entry.status), entry.title))
                .collect();
            format!("{}\n{}", payload.title, items.join("\n"))
        }
        TimelinePayload::Collaboration(payload) => payload.summary.clone(),
        TimelinePayload::GitNotice(payload) => payload.summary.clone(),
        TimelinePayload::SystemNotice(payload) => payload.message.clone(),
        TimelinePayload::PermissionRequest(payload) => {
            format!("{} ({:?})", payload.title, payload.risk_category)
        }
        TimelinePayload::PermissionResolution(payload) => {
            format!("{:?}", payload.response)
        }
        TimelinePayload::ElicitationRequest(payload) => payload.message.clone(),
        TimelinePayload::ElicitationResolution(payload) => format!("{:?}", payload.action),
        TimelinePayload::UiSurface(payload) => payload.fallback_markdown.clone(),
        TimelinePayload::UiSurfaceAction(payload) => payload.summary.clone(),
        TimelinePayload::Retry(payload) => payload.reason.clone().unwrap_or_else(|| {
            format!(
                "retry attempt {}/{}",
                payload.attempt.unwrap_or(1),
                payload.max_attempts.unwrap_or(1)
            )
        }),
        TimelinePayload::Error(payload) => payload.message.clone(),
        TimelinePayload::Goal(payload) => payload
            .goal
            .as_ref()
            .map(|goal| goal.objective.clone())
            .or_else(|| payload.message.clone())
            .unwrap_or_else(|| "Goal updated".to_string()),
        TimelinePayload::FileOperation(payload) => payload.path.clone(),
        TimelinePayload::ImageGeneration(payload) => payload.summary.clone(),
        TimelinePayload::AgentMessageDelta(_) => return None,
    })
}

fn plan_step_name(status: vibex_core::PlanStepStatus) -> &'static str {
    match status {
        vibex_core::PlanStepStatus::Pending => "pending",
        vibex_core::PlanStepStatus::Running => "running",
        vibex_core::PlanStepStatus::Completed => "completed",
        vibex_core::PlanStepStatus::Failed => "failed",
    }
}

/// Parses exactly one page anchor.
///
/// The historical facade let `after` win when both cursors were supplied. A new
/// contract must not inherit that: two anchors is an ambiguous request and is
/// rejected rather than silently resolved.
fn parse_read_cursor(
    conn: &DbConnection,
    arguments: &serde_json::Value,
    session_ref: &VibexUseRef,
) -> VibexResult<SessionReadCursor> {
    // A cursor is bound to the session and view that produced it, so a caller
    // cannot carry one across sessions and quietly read the wrong range.
    if let Some(cursor) = arguments.get("cursor") {
        let mut parsed: SessionReadCursor = serde_json::from_value(cursor.clone())
            .map_err(|_| VibexError::validation(use_codes::REQUEST_INVALID, "cursor is invalid"))?;
        if &parsed.session_ref != session_ref {
            return Err(VibexError::validation(
                use_codes::CURSOR_SCOPE_MISMATCH,
                "that cursor belongs to another session",
            ));
        }
        let session_id = session_reference(session_ref)?;
        if SessionRepository::get(conn, &session_id)?.is_none() {
            return Err(VibexError::new(
                ErrorCategory::Permission,
                use_codes::NOT_FOUND_OR_NOT_AUTHORIZED,
                "session not found",
            ));
        }
        if [
            "after",
            "before",
            "latest",
            "fromSequence",
            "throughSequence",
        ]
        .iter()
        .any(|key| arguments.get(*key).is_some())
        {
            return Err(VibexError::validation(
                use_codes::READ_ANCHOR_AMBIGUOUS,
                "a cursor cannot be combined with another anchor",
            ));
        }
        if arguments.get("view").is_some() && parse_read_view(arguments)? != parsed.view {
            return Err(VibexError::validation(
                use_codes::CURSOR_SCOPE_MISMATCH,
                "cursor belongs to another read view",
            ));
        }
        read::bind_cursor(conn, arguments, &mut parsed)?;
        return Ok(parsed);
    }
    let view = parse_read_view(arguments)?;
    let after = optional_i64(arguments, "after");
    let before = optional_i64(arguments, "before");
    let latest = optional_bool(arguments, "latest", false);
    let supplied =
        usize::from(after.is_some()) + usize::from(before.is_some()) + usize::from(latest);
    if supplied > 1 {
        return Err(VibexError::validation(
            use_codes::READ_ANCHOR_AMBIGUOUS,
            "exactly one of latest, after or before may be given",
        ));
    }
    let anchor = match (latest, after, before) {
        (true, _, _) => SessionReadAnchor::Latest,
        (_, Some(sequence), _) => SessionReadAnchor::After { sequence },
        (_, _, Some(sequence)) => SessionReadAnchor::Before { sequence },
        _ => SessionReadAnchor::Latest,
    };
    let from = optional_i64(arguments, "fromSequence");
    let through = optional_i64(arguments, "throughSequence");
    let mut cursor = SessionReadCursor::new(session_ref.clone(), view, anchor);
    if from.is_some() || through.is_some() {
        if after.is_some() || before.is_some() || latest {
            return Err(VibexError::validation(
                use_codes::READ_ANCHOR_AMBIGUOUS,
                "a range cannot be combined with another anchor",
            ));
        }
        let start_sequence = from.unwrap_or(1);
        let end_sequence = through.unwrap_or(TimelineRepository::latest_sequence(
            conn,
            &session_reference(session_ref)?,
        )?);
        if start_sequence < 1 || end_sequence < start_sequence {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                "context sequence range is invalid",
            ));
        }
        cursor.range = Some(vibex_core::ExecutionResultRange {
            start_sequence,
            end_sequence,
        });
        if from.is_some() {
            cursor.anchor = SessionReadAnchor::After {
                sequence: start_sequence.saturating_sub(1),
            };
        }
    }
    read::bind_cursor(conn, arguments, &mut cursor)?;
    Ok(cursor)
}

fn parse_read_view(arguments: &serde_json::Value) -> VibexResult<SessionReadView> {
    Ok(match optional_string(arguments, "view", 32).as_deref() {
        None | Some("conversation") => SessionReadView::Conversation,
        Some("summary") => SessionReadView::Summary,
        Some("timeline") => SessionReadView::Timeline,
        Some(other) => {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("unknown read view {other}"),
            ));
        }
    })
}

fn parse_ref_list(
    arguments: &serde_json::Value,
    key: &str,
    kind: VibexUseResourceKind,
) -> VibexResult<Vec<VibexUseRef>> {
    let Some(entries) = arguments.get(key).and_then(serde_json::Value::as_array) else {
        return Ok(Vec::new());
    };
    if entries.len() > VIBEX_USE_MAX_BATCH_REFS {
        return Err(VibexError::validation(
            use_codes::REQUEST_INVALID,
            format!("at most {VIBEX_USE_MAX_BATCH_REFS} references are accepted"),
        ));
    }
    let mut refs = Vec::new();
    for entry in entries {
        let raw = entry.as_str().ok_or_else(|| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("{key} entries must be strings"),
            )
        })?;
        let reference = VibexUseRef::parse(raw).ok_or_else(|| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("{key} entry is invalid"),
            )
        })?;
        if reference.kind != kind {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("{key} entries must reference a {}", kind.as_str()),
            ));
        }
        refs.push(reference);
    }
    Ok(refs)
}

fn session_reference(reference: &VibexUseRef) -> VibexResult<VibexSessionId> {
    reference.session_id().ok_or_else(|| {
        VibexError::validation(use_codes::REQUEST_INVALID, "the reference is not a session")
    })
}

fn budget_error(capability: &VibexUseCapabilitySnapshot) -> VibexError {
    if capability.delegation_blocked_by.as_deref() == Some(use_codes::TASK_CANCELLING) {
        return VibexError::conflict(
            use_codes::TASK_CANCELLING,
            "a cancel is in progress for this task or one of its ancestors; no new work is accepted",
        );
    }
    if capability.remaining_depth == 0 {
        return VibexError::conflict(
            use_codes::DEPTH_EXCEEDED,
            "this caller may not delegate any deeper",
        )
        .with_diagnostic("maxDepth", capability.max_depth.to_string());
    }
    VibexError::conflict(
        use_codes::BUDGET_EXHAUSTED,
        "the root session has no execution slots left",
    )
    .with_diagnostic(
        "remainingExecutions",
        capability.remaining_executions.to_string(),
    )
}

fn parse_layout_intent(arguments: &serde_json::Value) -> VibexResult<SessionGroupLayoutIntent> {
    let Some(layout) = arguments.get("layout") else {
        return Ok(SessionGroupLayoutIntent::default());
    };
    let preset = match optional_string(layout, "preset", 32).as_deref() {
        None | Some("lead_and_workers") => SessionGroupLayoutPreset::LeadAndWorkers,
        Some("single") => SessionGroupLayoutPreset::Single,
        Some("columns") => SessionGroupLayoutPreset::Columns,
        Some("grid") => SessionGroupLayoutPreset::Grid,
        Some("tabs") => SessionGroupLayoutPreset::Tabs,
        Some(other) => {
            return Err(VibexError::validation(
                use_codes::REQUEST_INVALID,
                format!("unknown layout preset {other}"),
            ));
        }
    };
    let preferred_live_panes = optional_u64(layout, "preferredLivePanes").map(|value| {
        usize::try_from(value)
            .unwrap_or(1)
            .clamp(1, VIBEX_USE_MAX_LIVE_PANES)
    });
    Ok(SessionGroupLayoutIntent {
        preset,
        lead_session_ref: parse_optional_ref(
            layout,
            "leadSessionRef",
            VibexUseResourceKind::Session,
        )?,
        preferred_live_panes,
    })
}

/// The longest provider option id `vibex_decide_approval` accepts.
const VIBEX_USE_OPTION_ID_CHARS: usize = 256;

/// `optionId`, when given: a non-empty string of at most
/// [`VIBEX_USE_OPTION_ID_CHARS`] characters. A value that is present but not
/// usable is refused rather than read as "no option", which would leave the
/// runtime to pick by kind; a long one is refused rather than cut to some
/// other id.
fn optional_option_id(arguments: &serde_json::Value) -> VibexResult<Option<String>> {
    match arguments.get("optionId") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(_) => required_string(arguments, "optionId", VIBEX_USE_OPTION_ID_CHARS).map(Some),
    }
}

fn optional_string(arguments: &serde_json::Value, key: &str, limit: usize) -> Option<String> {
    vibex_core::optional_string(arguments, key, limit)
}

fn parse_send_delivery(arguments: &serde_json::Value) -> VibexResult<VibexUseSendDelivery> {
    match arguments.get("delivery") {
        None | Some(serde_json::Value::Null) => Ok(VibexUseSendDelivery::Queue),
        Some(serde_json::Value::String(raw)) => VibexUseSendDelivery::parse(raw).ok_or_else(|| {
            VibexError::validation(
                use_codes::REQUEST_INVALID,
                "delivery must be one of: queue, steer, steer_or_interrupt, interrupt_and_send",
            )
        }),
        Some(_) => Err(VibexError::validation(
            use_codes::REQUEST_INVALID,
            "delivery must be a string",
        )),
    }
}

pub(super) fn map_steer_error(error: VibexError) -> VibexError {
    match error.code.as_str() {
        "provider_steering_unsupported"
        | "acp_steering_unsupported"
        | "agent_steering_unavailable" => VibexError::capability(
            use_codes::CAPABILITY_UNAVAILABLE,
            "target session runtime does not support native mid-turn steering; \
             use delivery=steer_or_interrupt or delivery=interrupt_and_send",
        )
        .with_diagnostic("reason", error.code),
        "acp_steering_no_active_turn" => VibexError::conflict(
            use_codes::SESSION_NOT_STEERABLE,
            "target session is not actively running and cannot be steered mid-turn; \
             use delivery=queue or delivery=steer_or_interrupt instead",
        )
        .with_diagnostic("reason", error.code),
        _ => error,
    }
}

pub(super) fn is_steer_fallback_eligible(mapped: &VibexError) -> bool {
    matches!(
        mapped.code.as_str(),
        use_codes::CAPABILITY_UNAVAILABLE
            | use_codes::SESSION_NOT_STEERABLE
            | "bot_steer_requires_owner_turn"
    )
}

fn required_string(arguments: &serde_json::Value, key: &str, limit: usize) -> VibexResult<String> {
    vibex_core::required_string(arguments, key, limit)
}

fn optional_bool(arguments: &serde_json::Value, key: &str, default: bool) -> bool {
    vibex_core::optional_bool(arguments, key, default)
}

fn optional_u64(arguments: &serde_json::Value, key: &str) -> Option<u64> {
    arguments.get(key).and_then(serde_json::Value::as_u64)
}

fn optional_i64(arguments: &serde_json::Value, key: &str) -> Option<i64> {
    arguments.get(key).and_then(serde_json::Value::as_i64)
}

fn bounded_usize(arguments: &serde_json::Value, key: &str, default: usize, max: usize) -> usize {
    arguments
        .get(key)
        .and_then(serde_json::Value::as_u64)
        .map(|value| usize::try_from(value).unwrap_or(default).clamp(1, max))
        .unwrap_or(default)
}

fn cursor_offset(cursor: Option<&str>) -> usize {
    cursor
        .and_then(|cursor| cursor.strip_prefix("offset:"))
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0)
}

fn string_array(
    arguments: &serde_json::Value,
    key: &str,
    max_items: usize,
    max_chars: usize,
) -> Vec<String> {
    arguments
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(|value| value.chars().take(max_chars).collect::<String>())
                .take(max_items)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_optional_ref(
    arguments: &serde_json::Value,
    key: &str,
    kind: VibexUseResourceKind,
) -> VibexResult<Option<VibexUseRef>> {
    vibex_core::parse_optional_ref(arguments, key, kind)
}

fn parse_ref(
    arguments: &serde_json::Value,
    key: &str,
    kind: VibexUseResourceKind,
) -> VibexResult<VibexUseRef> {
    vibex_core::parse_ref(arguments, key, kind)
}

/// Fingerprint of an ordered list of intent-bearing strings.
pub fn fingerprint_of(parts: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    let digest = hasher.finalize();
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest.iter().take(16) {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

/// Fingerprint of one tool call's whole intent.
///
/// Every argument the caller sent is part of the identity. An enumerated list
/// of "fields that matter" is how a later argument silently joins a request
/// without joining its fingerprint, so the whole payload is canonicalised
/// instead; a field added tomorrow is covered without anyone remembering to
/// add it here.
///
/// The idempotency key is the one exclusion: it is already the lookup key, so
/// echoing it into the fingerprint would say nothing new.
pub fn arguments_fingerprint(arguments: &serde_json::Value) -> String {
    fingerprint_of(&[&canonical_arguments(arguments)])
}

/// A deterministic, order-independent rendering of a JSON argument object.
fn canonical_arguments(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map
                .keys()
                .filter(|key| key.as_str() != "idempotencyKey")
                .collect();
            keys.sort();
            let mut rendered = String::from("{");
            for key in keys {
                rendered.push_str(&serde_json::to_string(key).unwrap_or_default());
                rendered.push(':');
                rendered.push_str(&canonical_arguments(&map[key]));
                rendered.push(',');
            }
            rendered.push('}');
            rendered
        }
        serde_json::Value::Array(items) => {
            let mut rendered = String::from("[");
            for item in items {
                rendered.push_str(&canonical_arguments(item));
                rendered.push(',');
            }
            rendered.push(']');
            rendered
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idempotency_retry_covers_every_argument_that_changes_behaviour() {
        let base = serde_json::json!({
            "idempotencyKey": "review-1",
            "task": { "prompt": "review the storage layer", "completionPolicy": "owner_review" },
            "target": { "selectionRef": "vibex://runtime-option/a" }
        });
        let fingerprint = arguments_fingerprint(&base);
        // The key itself is the lookup key, so re-sending it alone is the same
        // request.
        let mut same = base.clone();
        same["idempotencyKey"] = serde_json::json!("review-1");
        assert_eq!(fingerprint, arguments_fingerprint(&same));
        // Every other field is intent: a change in any of them must not reuse
        // the first operation.
        let mut policy = base.clone();
        policy["task"]["completionPolicy"] = serde_json::json!("single_turn_legacy");
        assert_ne!(fingerprint, arguments_fingerprint(&policy));
        let mut criteria = base.clone();
        criteria["task"]["acceptanceCriteria"] = serde_json::json!(["list the failures"]);
        assert_ne!(fingerprint, arguments_fingerprint(&criteria));
        let mut selection = base.clone();
        selection["target"]["selectionRef"] = serde_json::json!("vibex://runtime-option/b");
        assert_ne!(fingerprint, arguments_fingerprint(&selection));
        let mut key_order_swapped = serde_json::json!({
            "target": { "selectionRef": "vibex://runtime-option/a" },
            "task": { "completionPolicy": "owner_review", "prompt": "review the storage layer" },
            "idempotencyKey": "another"
        });
        // Field order is not intent, but the key is: this one differs only by key.
        key_order_swapped["idempotencyKey"] = serde_json::json!("review-1");
        assert_eq!(fingerprint, arguments_fingerprint(&key_order_swapped));
    }

    #[test]
    fn a_fingerprint_separates_parts_and_is_stable() {
        let one = fingerprint_of(&["a", "b"]);
        assert_eq!(one, fingerprint_of(&["a", "b"]));
        // Concatenation without a separator would make these collide, which is
        // exactly the bug that would let a changed request reuse an operation.
        assert_ne!(one, fingerprint_of(&["ab"]));
        assert_ne!(one, fingerprint_of(&["a", "c"]));
    }

    #[test]
    fn a_user_mention_binds_an_unspecified_delegation_target() {
        let mention = VibexUseMention::agent(
            &AgentId::parse("claude").unwrap(),
            &VibexUseRef::runtime_option("option-claude-sonnet"),
            None,
        );
        let bound =
            bound_mention_target(std::slice::from_ref(&mention), &serde_json::json!({}), None)
                .unwrap();
        assert_eq!(bound, Some(mention.reference));
    }

    /// A tuned chip's tuning reaches the delegation target.
    ///
    /// The reference fingerprints a complete selection, so resolving a tuned
    /// chip needs the same overrides the chip holds. Without them the entry is
    /// either not found or found at the option's default depth, and the child
    /// runs differently from what the composer showed.
    #[test]
    fn a_tuned_mention_hands_its_tuning_to_the_delegation_target() {
        let mut target = serde_json::json!({ "selectionRef": "vibex://runtime-option/a" });
        let tuning = vibex_core::MentionTuning {
            reasoning_effort: Some("high".to_string()),
            mode_id: Some("build".to_string()),
            config_values: BTreeMap::from([("auto_approve".to_string(), "true".to_string())]),
        };
        apply_mention_tuning(&mut target, &tuning).unwrap();
        assert_eq!(
            target.get("reasoningEffort").and_then(|v| v.as_str()),
            Some("high")
        );
        assert_eq!(target.get("modeId").and_then(|v| v.as_str()), Some("build"));
        assert_eq!(
            target
                .get("configValues")
                .and_then(|v| v.get("auto_approve"))
                .and_then(|v| v.as_str()),
            Some("true")
        );

        // An empty tuning adds nothing, so an untuned chip's target stays the
        // exact object it always was.
        let mut bare = serde_json::json!({ "selectionRef": "vibex://runtime-option/a" });
        apply_mention_tuning(&mut bare, &vibex_core::MentionTuning::default()).unwrap();
        assert_eq!(bare.as_object().map(serde_json::Map::len), Some(1));
    }

    #[test]
    fn a_different_runtime_option_is_a_target_mismatch() {
        let mention = VibexUseMention::agent(
            &AgentId::parse("claude").unwrap(),
            &VibexUseRef::runtime_option("option-claude-sonnet"),
            None,
        );
        let other = VibexUseRef::runtime_option("option-claude-opus");
        let error = bound_mention_target(
            std::slice::from_ref(&mention),
            &serde_json::json!({ "selectionRef": other.as_uri() }),
            Some(&other.as_uri()),
        )
        .unwrap_err();
        assert_eq!(error.code, use_codes::TARGET_MISMATCH);
    }

    #[test]
    fn the_matching_mention_reference_is_accepted() {
        let mention = VibexUseMention::agent(
            &AgentId::parse("claude").unwrap(),
            &VibexUseRef::runtime_option("option-claude-sonnet"),
            None,
        );
        let reference = mention.reference.as_uri();
        let bound = bound_mention_target(
            std::slice::from_ref(&mention),
            &serde_json::json!({ "selectionRef": reference }),
            Some(&reference),
        )
        .unwrap();
        assert_eq!(bound, Some(mention.reference));
    }

    #[test]
    fn several_mentions_need_an_explicit_choice() {
        let claude = VibexUseMention::agent(
            &AgentId::parse("claude").unwrap(),
            &VibexUseRef::runtime_option("option-claude"),
            None,
        );
        let codex = VibexUseMention::agent(
            &AgentId::parse("codex").unwrap(),
            &VibexUseRef::runtime_option("option-codex"),
            None,
        );
        let mentions = [claude.clone(), codex];
        let error = bound_mention_target(&mentions, &serde_json::json!({}), None).unwrap_err();
        assert_eq!(error.code, use_codes::TARGET_MISMATCH);

        let bound =
            bound_mention_target(&mentions, &serde_json::json!({ "agentId": "claude" }), None)
                .unwrap();
        assert_eq!(bound, Some(claude.reference));
    }

    #[test]
    fn no_mention_leaves_the_target_alone() {
        assert_eq!(
            bound_mention_target(&[], &serde_json::json!({}), None).unwrap(),
            None
        );
    }

    #[test]
    fn the_same_selection_keeps_the_same_reference_across_a_catalog_refresh() {
        let selection = SessionRuntimeSelection::provider(
            AgentId::parse("codex").unwrap(),
            vibex_core::ProviderProfileId::parse("provider_local").unwrap(),
            "gpt-5",
        );
        let option = SessionRuntimeOption {
            selection: selection.clone(),
            agent_label: "Codex".to_string(),
            auth_source_label: "Local".to_string(),
            model_label: "gpt-5".to_string(),
            reasoning_efforts: Vec::new(),
            modes: Vec::new(),
            features: Vec::new(),
            availability: vibex_core::RuntimeOptionAvailability::Available,
            member_count: 1,
            auto_routes: false,
        };
        let first = runtime_option_ref(&option);
        // The reference is derived from the typed selection, not from a
        // position, so a relabelled catalogue entry still resolves.
        let relabelled = SessionRuntimeOption {
            selection,
            agent_label: "Codex (renamed)".to_string(),
            model_label: "gpt-5 latest".to_string(),
            ..option
        };
        assert_eq!(first, runtime_option_ref(&relabelled));
        assert!(
            VibexUseRef::parse(&first)
                .is_some_and(|reference| { reference.kind == VibexUseResourceKind::RuntimeOption })
        );
    }

    /// A reference the reader tuned still names the catalogue entry it came from.
    ///
    /// The reference fingerprints the whole selection, so picking `high` on an
    /// option the catalogue publishes at its default produces a reference no
    /// entry matches exactly. Without the override-aware lookup, every tuned
    /// delegation failed with "no longer offered".
    #[test]
    fn a_tuned_option_reference_resolves_against_the_entry_it_tunes() {
        let selection = SessionRuntimeSelection::provider(
            AgentId::parse("codex").unwrap(),
            vibex_core::ProviderProfileId::parse("provider_local").unwrap(),
            "gpt-5",
        );
        let option = SessionRuntimeOption {
            selection: selection.clone(),
            agent_label: "Codex".to_string(),
            auth_source_label: "Local".to_string(),
            model_label: "gpt-5".to_string(),
            reasoning_efforts: vec![
                vibex_core::SessionConfigValue {
                    value: "low".to_string(),
                    label: None,
                },
                vibex_core::SessionConfigValue {
                    value: "high".to_string(),
                    label: None,
                },
            ],
            modes: Vec::new(),
            features: Vec::new(),
            availability: vibex_core::RuntimeOptionAvailability::Available,
            member_count: 1,
            auto_routes: false,
        };
        let catalog = vibex_core::SessionRuntimeOptionCatalog {
            revision: 1,
            agents: Vec::new(),
            auth_sources: Vec::new(),
            options: vec![option],
        };
        let tuned = serde_json::json!({ "reasoningEffort": "high" });
        let mut tuned_selection = selection;
        tuned_selection.reasoning_effort = Some("high".to_string());
        let reference = VibexUseRef::runtime_option(&selection_fingerprint(&tuned_selection));
        let resolved = resolve_runtime_option_reference(&catalog, &reference, &tuned)
            .expect("a tuned reference must resolve against the entry it tunes");
        assert_eq!(resolved.selection.model_id(), Some("gpt-5"));
        assert_eq!(
            resolved.selection.reasoning_effort, None,
            "the entry stays bare"
        );

        // A depth the option does not advertise resolves to nothing instead of
        // silently picking a neighbour.
        let unknown = serde_json::json!({ "reasoningEffort": "max" });
        assert!(resolve_runtime_option_reference(&catalog, &reference, &unknown).is_none());
    }

    fn temporary_connection(label: &str) -> (DbConnection, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(format!("{label}.db"));
        let mut conn = open_database(&path).unwrap();
        apply_migrations(&mut conn).unwrap();
        (conn, directory)
    }

    #[test]
    fn an_ambiguous_read_anchor_is_rejected_instead_of_resolved() {
        let (conn, _directory) = temporary_connection("read-anchor");
        let session_ref = VibexUseRef::session(&VibexSessionId::new());
        // The historical facade let `after` win when both cursors were
        // supplied. The new contract refuses to guess which one was meant.
        let error = parse_read_cursor(
            &conn,
            &serde_json::json!({ "latest": true, "after": 4 }),
            &session_ref,
        )
        .unwrap_err();
        assert_eq!(error.code, use_codes::READ_ANCHOR_AMBIGUOUS);

        let error = parse_read_cursor(
            &conn,
            &serde_json::json!({ "after": 4, "before": 9 }),
            &session_ref,
        )
        .unwrap_err();
        assert_eq!(error.code, use_codes::READ_ANCHOR_AMBIGUOUS);

        // A cursor minted for another session is refused instead of reading the
        // wrong range.
        let other = VibexUseRef::session(&VibexSessionId::new());
        let cursor = serde_json::to_value(SessionReadCursor::new(
            other.clone(),
            SessionReadView::Conversation,
            SessionReadAnchor::Latest,
        ))
        .unwrap();
        let error = parse_read_cursor(
            &conn,
            &serde_json::json!({ "cursor": cursor }),
            &session_ref,
        )
        .unwrap_err();
        assert_eq!(error.code, use_codes::CURSOR_SCOPE_MISMATCH);
    }

    #[test]
    fn read_views_expose_different_levels_of_detail() {
        use vibex_core::{
            AgentMessageDeltaPayload, PlanPayload, PlanStepPayload, PlanStepStatus, TimelineItem,
            TimelineItemId, TimelineItemKind, TimelinePayload, TimelineRedactionState,
            TimelineSource, UserMessagePayload,
        };
        let item = |kind: TimelineItemKind, payload: TimelinePayload| TimelineItem {
            id: TimelineItemId::new(),
            session_id: VibexSessionId::new(),
            sequence: 1,
            timestamp_ms: 1,
            source: TimelineSource::Agent,
            kind,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
        };
        let user = item(
            TimelineItemKind::UserMessage,
            TimelinePayload::UserMessage(UserMessagePayload {
                mentions: Vec::new(),
                text: "Please review".to_string(),
                attachments: Vec::new(),
                delivery: UserMessageDelivery::Prompt,
                provenance: vibex_core::MessageProvenance::LegacyUnknown,
            }),
        );
        let delta = item(
            TimelineItemKind::AgentMessageDelta,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "partial".to_string(),
                chunk_index: 0,
                phase: None,
            }),
        );
        // A conversation read is what a colleague would read: no token deltas.
        assert!(view_includes(SessionReadView::Conversation, &user));
        assert!(!view_includes(SessionReadView::Conversation, &delta));
        assert!(view_includes(SessionReadView::Timeline, &user));
        assert!(!view_includes(SessionReadView::Timeline, &delta));

        let plan = item(
            TimelineItemKind::Plan,
            TimelinePayload::Plan(PlanPayload {
                title: "Plan".to_string(),
                steps: vec![PlanStepPayload {
                    title: "Check".to_string(),
                    status: PlanStepStatus::Pending,
                }],
            }),
        );
        let text = item_text(&plan).unwrap();
        assert!(text.contains("Plan"));
        assert!(text.contains("pending"));
    }

    #[test]
    fn an_item_without_text_reports_nothing_rather_than_an_empty_reply() {
        use vibex_core::{AgentMessageDeltaPayload, TimelineItemId, TimelineRedactionState};
        let item = TimelineItem {
            id: TimelineItemId::new(),
            session_id: VibexSessionId::new(),
            sequence: 1,
            timestamp_ms: 1,
            source: vibex_core::TimelineSource::Agent,
            kind: TimelineItemKind::AgentMessageDelta,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload: TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "x".to_string(),
                chunk_index: 0,
                phase: None,
            }),
        };
        assert!(item_text(&item).is_none());
    }

    #[test]
    fn bot_update_avatar_parses_and_validates_silhouettes() {
        let valid = serde_json::json!({
            "name": "Puffy Cloud",
            "bodyPath": "M 22 72 C 12 72 10 56 18 46 C 18 30 34 20 50 22 C 66 20 82 30 82 46 C 90 56 88 72 78 72 Z",
            "eyes": { "x": 50, "y": 48, "spacing": 18, "scale": 1.0 }
        });
        let (spec, validated) = VibexUseService::parse_silhouette_spec(&valid, None).unwrap();
        assert_eq!(spec.id, "puffy-cloud");
        assert_eq!(spec.name, "Puffy Cloud");
        assert!(validated.net_area > 500.0);

        // Also accepts nested body.path fallback
        let nested = serde_json::json!({
            "body": { "path": "M 20 20 L 80 20 L 80 80 L 20 80 Z" },
            "eyes": { "x": 50, "y": 45, "spacing": 16 }
        });
        let (spec2, _) =
            VibexUseService::parse_silhouette_spec(&nested, Some("Cube Buddy")).unwrap();
        assert_eq!(spec2.id, "cube-buddy");
        assert_eq!(spec2.eyes.scale, 1.0);

        // Eyes outside the body produce an actionable retry error
        let bad_eyes = serde_json::json!({
            "bodyPath": "M 30 30 L 70 30 L 70 70 L 30 70 Z",
            "eyes": { "x": 50, "y": 15, "spacing": 16 }
        });
        let err = VibexUseService::parse_silhouette_spec(&bad_eyes, None).unwrap_err();
        assert!(err.to_string().contains("silhouette validation failed"));

        // Markup in bodyPath is rejected
        let markup = serde_json::json!({
            "bodyPath": "<svg><path d='M 20 20 L 80 20 L 80 80 Z'/></svg>",
            "eyes": { "x": 50, "y": 50, "spacing": 16 }
        });
        assert!(VibexUseService::parse_silhouette_spec(&markup, None).is_err());

        // Color palette includes rose
        assert_eq!(
            VibexUseService::parse_avatar_color("rose").unwrap(),
            vibex_core::BotAvatarColor::Rose
        );
        assert!(VibexUseService::parse_avatar_color("neon-green").is_err());
    }
}
