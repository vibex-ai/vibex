use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::broadcast;
use vibex_agent::AgentManager;
use vibex_agent_acp::{AcpRuntimeClient, AcpTerminalExitStatus, AcpTerminalHost};
use vibex_core::{
    AgentAuthCallbackForwardRequest, AgentAuthCallbackForwardResponse, AgentAuthContext,
    AgentAuthContextAuthenticateRequest, AgentAuthContextAuthenticateResult,
    AgentAuthContextCancelAuthenticationRequest, AgentAuthContextId, AgentAuthContextLogoutPreview,
    AgentAuthContextLogoutRequest, AgentAuthContextMutationResult,
    AgentAuthContextRefreshModelsRequest, AgentAuthContextStatus, AgentAuthContextVerifyRequest,
    AgentAuthExecutionLocation, AgentAuthMethodEffect, AgentAuthMethodKind,
    AgentAuthModelCatalogSnapshot, AgentAuthModelCatalogStatus, AgentAuthenticateRequest,
    AgentAuthenticationCancelRequest, AgentAuthenticationCompleteRequest,
    AgentAuthenticationOperation, AgentAuthenticationOperationState, AgentLogoutRequest,
    RuntimeAuthSource, TerminalAuthActionDescriptor, VibexError, VibexResult, VibexSessionId,
    unix_timestamp_ms,
};
use vibex_db::{
    AgentAuthContextRepository, AgentAuthModelCatalogRepository,
    AgentAuthenticationOperationRepository, AgentSessionRuntimeRepository, DbConnection,
    RuntimeBindingRepository, apply_migrations, database_is_current, open_database,
};
use vibex_remote::RemoteAgentAuthContextSource;

use crate::AgentAuthCatalogService;
use crate::agent_auth_browser_bridge::{BrowserHandoffRegistry, BrowserLaunchInterceptor};
use vibex_config_switch::ProviderConfigService;

const INCOMPLETE_CATALOG_RETRY_COOLDOWN: Duration = Duration::from_secs(300);

#[derive(Debug, Default)]
struct BackgroundCatalogRefreshState {
    in_flight: bool,
    pending_rerun: bool,
}

#[derive(Debug, Default)]
struct BackgroundCatalogRefreshGate {
    state: Mutex<BackgroundCatalogRefreshState>,
}

impl BackgroundCatalogRefreshGate {
    fn try_begin(self: &Arc<Self>) -> Option<BackgroundCatalogRefreshLease> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.in_flight {
            state.pending_rerun = true;
            return None;
        }
        state.in_flight = true;
        state.pending_rerun = false;
        Some(BackgroundCatalogRefreshLease {
            gate: Arc::clone(self),
            active: true,
        })
    }
}

pub(crate) struct BackgroundCatalogRefreshLease {
    gate: Arc<BackgroundCatalogRefreshGate>,
    active: bool,
}

impl BackgroundCatalogRefreshLease {
    pub(crate) fn finish_or_take_rerun(&mut self) -> bool {
        if !self.active {
            return false;
        }
        let mut state = self
            .gate
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.pending_rerun {
            state.pending_rerun = false;
            return true;
        }
        state.in_flight = false;
        self.active = false;
        false
    }
}

impl Drop for BackgroundCatalogRefreshLease {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let mut state = self
            .gate
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.in_flight = false;
        state.pending_rerun = false;
        self.active = false;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CatalogRefreshAttemptKey {
    auth_context_id: AgentAuthContextId,
    auth_context_revision: i64,
    runtime_fingerprint: String,
}

#[derive(Debug, Default)]
struct CatalogRefreshCooldown {
    attempts: Mutex<BTreeMap<CatalogRefreshAttemptKey, Instant>>,
}

impl CatalogRefreshCooldown {
    fn is_cooling_down(&self, key: &CatalogRefreshAttemptKey) -> bool {
        self.is_cooling_down_at(key, Instant::now())
    }

    fn is_cooling_down_at(&self, key: &CatalogRefreshAttemptKey, now: Instant) -> bool {
        let attempts = self
            .attempts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        attempts.get(key).is_some_and(|recorded_at| {
            now.saturating_duration_since(*recorded_at) < INCOMPLETE_CATALOG_RETRY_COOLDOWN
        })
    }

    fn record_attempt(&self, key: CatalogRefreshAttemptKey) {
        self.record_attempt_at(key, Instant::now());
    }

    fn record_attempt_at(&self, key: CatalogRefreshAttemptKey, now: Instant) {
        let mut attempts = self
            .attempts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        attempts.retain(|existing, _| existing.auth_context_id != key.auth_context_id);
        attempts.insert(key, now);
    }

    fn clear_context(&self, auth_context_id: &AgentAuthContextId) {
        let mut attempts = self
            .attempts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        attempts.retain(|existing, _| existing.auth_context_id != *auth_context_id);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentAuthContextChanged {
    pub agent_id: vibex_core::AgentId,
    pub auth_context_id: AgentAuthContextId,
}

#[derive(Clone)]
pub struct AgentAuthContextService {
    db_path: PathBuf,
    manager: Arc<AgentManager>,
    acp_runtime: Arc<AcpRuntimeClient>,
    terminal_host: Arc<dyn AcpTerminalHost>,
    auth_catalog: Arc<AgentAuthCatalogService>,
    provider_config: ProviderConfigService,
    operation_locks: Arc<Mutex<BTreeMap<AgentAuthContextId, Arc<tokio::sync::Mutex<()>>>>>,
    background_catalog_refresh: Arc<BackgroundCatalogRefreshGate>,
    catalog_refresh_cooldown: Arc<CatalogRefreshCooldown>,
    browser_handoffs: Arc<BrowserHandoffRegistry>,
    changes: broadcast::Sender<AgentAuthContextChanged>,
}

impl AgentAuthContextService {
    pub fn new(
        db_path: PathBuf,
        manager: Arc<AgentManager>,
        acp_runtime: Arc<AcpRuntimeClient>,
        terminal_host: Arc<dyn AcpTerminalHost>,
        auth_catalog: Arc<AgentAuthCatalogService>,
        provider_config: ProviderConfigService,
    ) -> VibexResult<Self> {
        let mut conn = open_database(&db_path)?;
        apply_migrations(&mut conn)?;
        AgentAuthenticationOperationRepository::cancel_incomplete_on_startup(&conn)?;
        let (changes, _) = broadcast::channel(64);
        Ok(Self {
            db_path,
            manager,
            acp_runtime,
            terminal_host,
            auth_catalog,
            provider_config,
            operation_locks: Arc::new(Mutex::new(BTreeMap::new())),
            background_catalog_refresh: Arc::new(BackgroundCatalogRefreshGate::default()),
            catalog_refresh_cooldown: Arc::new(CatalogRefreshCooldown::default()),
            browser_handoffs: Arc::new(BrowserHandoffRegistry::new()),
            changes,
        })
    }

    fn open_connection(&self) -> VibexResult<DbConnection> {
        let mut conn = open_database(&self.db_path)?;
        if !database_is_current(&conn)? {
            apply_migrations(&mut conn)?;
        }
        Ok(conn)
    }

    pub fn ensure_default(&self, agent_id: &vibex_core::AgentId) -> VibexResult<AgentAuthContext> {
        self.acp_runtime.validate_agent_account(agent_id)?;
        let conn = self.open_connection()?;
        let existed = AgentAuthContextRepository::get_by_agent(&conn, agent_id)?.is_some();
        let context = AgentAuthContextRepository::ensure_default(&conn, agent_id)?;
        if !existed {
            self.notify_changed(&context);
        }
        Ok(context)
    }

    /// Runs zero-process Tier 0 local credential discovery for `agent_id` using
    /// the captured host shell environment snapshot.
    ///
    /// When Tier 0 confirms valid local credentials, fast-path promotes an
    /// `Unverified` context to `Authenticated` (`LocalConfigFastPath`), records
    /// structured display metadata (email, plan tier, account kind), and seeds a
    /// provisional `AgentDefaultOnly` model catalog snapshot (with
    /// `runtime_options_complete = false`) so the user can chat immediately
    /// while background model discovery backfills the full model list.
    pub fn apply_tier0_local_discovery(
        &self,
        agent_id: &vibex_core::AgentId,
        host_env: &crate::shell_env::HostShellEnvSnapshot,
    ) -> VibexResult<Option<AgentAuthContext>> {
        let Some(home) = crate::agent_local_account::resolve_user_home(host_env) else {
            return Ok(None);
        };
        self.apply_tier0_local_discovery_with_home(agent_id, &home, host_env)
    }

    pub(crate) fn apply_tier0_local_discovery_with_home(
        &self,
        agent_id: &vibex_core::AgentId,
        home: &std::path::Path,
        host_env: &crate::shell_env::HostShellEnvSnapshot,
    ) -> VibexResult<Option<AgentAuthContext>> {
        if !self.supports_agent_account(agent_id) {
            return Ok(None);
        }
        let detection =
            crate::agent_local_account::detect_local_agent_account(agent_id, home, host_env);
        let metadata = detection.to_metadata_update();
        let has_metadata = metadata.account_hint.is_some()
            || metadata.account_kind.is_some()
            || metadata.plan_label.is_some()
            || metadata.plan_tier.is_some()
            || metadata.account_email.is_some()
            || metadata.sign_in_expires_at_ms.is_some()
            || metadata.clear_sign_in_expires_at;
        if !detection.authenticated && !has_metadata {
            return Ok(None);
        }

        let current = self.ensure_default(agent_id)?;
        let conn = open_database(&self.db_path)?;
        let Some(updated) = AgentAuthContextRepository::apply_local_discovery(
            &conn,
            &current.id,
            current.revision,
            detection.authenticated,
            &metadata,
        )?
        else {
            return Ok(None);
        };

        let mut seeded_catalog = false;
        if updated.status == AgentAuthContextStatus::Authenticated {
            if current.status != AgentAuthContextStatus::Authenticated {
                self.catalog_refresh_cooldown.clear_context(&updated.id);
            }
            let existing_usable = AgentAuthModelCatalogRepository::latest_usable(
                &conn,
                &updated.id,
                updated.revision,
            )?;
            if existing_usable.is_none() {
                let fingerprint = self
                    .acp_runtime
                    .current_agent_account_catalog_fingerprint(&updated)
                    .unwrap_or_else(|_| "tier0-local-fast-path".to_string());
                let now = unix_timestamp_ms();
                let lightweight_models =
                    crate::lightweight_models::discover_lightweight_models_with_env(
                        &updated.agent_id,
                        home,
                        host_env,
                    );
                let has_lightweight = !lightweight_models.is_empty();
                let previous_at_fingerprint = AgentAuthModelCatalogRepository::get(
                    &conn,
                    &updated.id,
                    updated.revision,
                    &fingerprint,
                )?;
                let provisional = AgentAuthModelCatalogSnapshot {
                    auth_context_id: updated.id.clone(),
                    auth_context_revision: updated.revision,
                    runtime_fingerprint: fingerprint,
                    discovery_source: vibex_core::AgentModelDiscoverySource::AgentDefault,
                    status: if has_lightweight {
                        AgentAuthModelCatalogStatus::Available
                    } else {
                        AgentAuthModelCatalogStatus::AgentDefaultOnly
                    },
                    models: lightweight_models,
                    runtime_options_complete: false,
                    model_names_complete: has_lightweight,
                    default_reasoning_efforts: Vec::new(),
                    default_modes: Vec::new(),
                    default_features: Vec::new(),
                    last_success_at_ms: Some(now),
                    last_attempt_at_ms: now,
                    last_error_code: None,
                };
                let catalog_changed = previous_at_fingerprint.as_ref().is_none_or(|prev| {
                    prev.status != provisional.status || prev.models != provisional.models
                });
                if AgentAuthModelCatalogRepository::upsert(&conn, &provisional).is_ok()
                    && catalog_changed
                {
                    seeded_catalog = true;
                }
            }
        }

        if updated != current || seeded_catalog {
            self.notify_changed(&updated);
        }
        Ok(Some(updated))
    }

    pub fn supports_agent_account(&self, agent_id: &vibex_core::AgentId) -> bool {
        self.acp_runtime.supports_agent_account(agent_id)
    }

    pub(crate) fn subscribe_changes(&self) -> broadcast::Receiver<AgentAuthContextChanged> {
        self.changes.subscribe()
    }

    pub fn get(&self, auth_context_id: &AgentAuthContextId) -> VibexResult<AgentAuthContext> {
        let conn = self.open_connection()?;
        AgentAuthContextRepository::get_by_id(&conn, auth_context_id)?.ok_or_else(|| {
            VibexError::validation(
                "agent_auth_context_not_found",
                "Agent authentication context was not found",
            )
        })
    }

    pub fn list(&self) -> VibexResult<Vec<AgentAuthContext>> {
        let conn = self.open_connection()?;
        AgentAuthContextRepository::list(&conn)
    }

    /// Acquires the single-flight lease for background incomplete-catalog
    /// refreshes. If a background refresh is already running, coalesces this
    /// request into at most one follow-up pass and returns `None`.
    pub(crate) fn try_begin_background_catalog_refresh(
        &self,
    ) -> Option<BackgroundCatalogRefreshLease> {
        self.background_catalog_refresh.try_begin()
    }

    /// Refreshes authenticated account catalogs that are missing, incomplete,
    /// or keyed by a launch identity the Agent no longer has.
    ///
    /// A managed Adapter update changes the command, arguments and version, and
    /// therefore the catalog fingerprint. The old snapshot stays complete, so
    /// completeness alone would keep serving a catalog that no longer matches
    /// the launch; the fingerprint check is what makes an update re-discover.
    pub(crate) async fn refresh_incomplete_model_catalogs(&self) -> VibexResult<usize> {
        self.refresh_stale_model_catalogs(None, true).await
    }

    /// Re-discovers one Agent's account catalog after its managed installation
    /// changed. Returns how many contexts were refreshed.
    pub(crate) async fn refresh_agent_model_catalog(
        &self,
        agent_id: &vibex_core::AgentId,
    ) -> VibexResult<usize> {
        self.refresh_stale_model_catalogs(Some(agent_id), false)
            .await
    }

    async fn refresh_stale_model_catalogs(
        &self,
        agent_id: Option<&vibex_core::AgentId>,
        respect_cooldown: bool,
    ) -> VibexResult<usize> {
        let contexts = self.list()?;
        let conn = open_database(&self.db_path)?;
        let snapshots = AgentAuthModelCatalogRepository::list_current(&conn, &contexts)?;
        drop(conn);
        let mut snapshots_by_context: BTreeMap<
            AgentAuthContextId,
            Vec<AgentAuthModelCatalogSnapshot>,
        > = BTreeMap::new();
        for snapshot in snapshots {
            snapshots_by_context
                .entry(snapshot.auth_context_id.clone())
                .or_default()
                .push(snapshot);
        }
        let mut refreshed = 0;
        for context in contexts.into_iter().filter(|context| {
            context.status == AgentAuthContextStatus::Authenticated
                && agent_id.is_none_or(|agent_id| context.agent_id == *agent_id)
        }) {
            let current_fingerprint = match self
                .acp_runtime
                .current_agent_account_catalog_fingerprint(&context)
            {
                Ok(fingerprint) => fingerprint,
                Err(error) => {
                    // A catalog whose launch identity cannot be read cannot be
                    // checked. Leave the existing snapshot alone and let the
                    // normal probe/refresh path report the underlying failure.
                    tracing::warn!(
                        target: "vibex_desktop",
                        agent_id = %context.agent_id,
                        error_code = %error.code,
                        "Agent account model catalog identity could not be read"
                    );
                    continue;
                }
            };
            if catalog_snapshot_is_current(
                snapshots_by_context.get(&context.id).map(Vec::as_slice),
                &current_fingerprint,
            ) {
                self.catalog_refresh_cooldown.clear_context(&context.id);
                continue;
            }
            let attempt_key = CatalogRefreshAttemptKey {
                auth_context_id: context.id.clone(),
                auth_context_revision: context.revision,
                runtime_fingerprint: current_fingerprint,
            };
            if respect_cooldown && self.catalog_refresh_cooldown.is_cooling_down(&attempt_key) {
                continue;
            }
            let operation_lock = match self.operation_lock(&context.id) {
                Ok(lock) => lock,
                Err(error) => {
                    tracing::warn!(
                        target: "vibex_desktop",
                        agent_id = %context.agent_id,
                        error_code = %error.code,
                        "Agent account model catalog operation lock could not be opened"
                    );
                    continue;
                }
            };
            let _guard = operation_lock.lock().await;
            let current = match self.require_revision(&context.id, context.revision) {
                Ok(current) => current,
                Err(error) => {
                    tracing::warn!(
                        target: "vibex_desktop",
                        agent_id = %context.agent_id,
                        error_code = %error.code,
                        "Agent account model catalog refresh found a changed context"
                    );
                    continue;
                }
            };
            if current.status != AgentAuthContextStatus::Authenticated {
                continue;
            }
            let locked_fingerprint = match self
                .acp_runtime
                .current_agent_account_catalog_fingerprint(&current)
            {
                Ok(fingerprint) => fingerprint,
                Err(error) => {
                    tracing::warn!(
                        target: "vibex_desktop",
                        agent_id = %context.agent_id,
                        error_code = %error.code,
                        "Agent account model catalog identity could not be read under lock"
                    );
                    continue;
                }
            };
            let locked_key = CatalogRefreshAttemptKey {
                auth_context_id: current.id.clone(),
                auth_context_revision: current.revision,
                runtime_fingerprint: locked_fingerprint.clone(),
            };
            // Re-check freshness and cooldown after acquiring the per-context
            // operation lock so concurrent callers (startup bootstrap + readiness
            // reconciliation) never re-probe an already refreshed or cooling-down
            // catalog.
            let conn = open_database(&self.db_path)?;
            let locked_snapshots = AgentAuthModelCatalogRepository::list_current(
                &conn,
                std::slice::from_ref(&current),
            )?;
            if catalog_snapshot_is_current(Some(locked_snapshots.as_slice()), &locked_fingerprint) {
                self.catalog_refresh_cooldown.clear_context(&current.id);
                continue;
            }
            if respect_cooldown && self.catalog_refresh_cooldown.is_cooling_down(&locked_key) {
                continue;
            }
            // Read the last usable catalogue under the lock so a concurrent
            // install/refresh cannot make the snapshot we preserve older than
            // the one already stored.
            let previous_usable = match AgentAuthModelCatalogRepository::latest_usable(
                &conn,
                &current.id,
                current.revision,
            ) {
                Ok(previous) => previous,
                Err(error) => {
                    tracing::warn!(
                        target: "vibex_desktop",
                        agent_id = %context.agent_id,
                        error_code = %error.code,
                        "Agent account model catalog fallback could not be read"
                    );
                    None
                }
            };
            drop(conn);
            let mut snapshot = match self
                .acp_runtime
                .discover_agent_auth_model_catalog(&current)
                .await
            {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    // One unreachable Agent must not keep every other Agent on
                    // its old catalogue. Cool down this (context, revision,
                    // fingerprint) so background refreshes do not hammer it,
                    // while the last usable snapshot still serves its sessions.
                    self.catalog_refresh_cooldown.record_attempt(locked_key);
                    tracing::warn!(
                        target: "vibex_desktop",
                        agent_id = %context.agent_id,
                        error_code = %error.code,
                        "Agent account model catalog discovery failed; keeping the previous catalogue"
                    );
                    continue;
                }
            };
            preserve_usable_catalog_models(&mut snapshot, previous_usable.as_ref());
            let conn = open_database(&self.db_path)?;
            if let Err(error) = AgentAuthModelCatalogRepository::upsert(&conn, &snapshot) {
                self.catalog_refresh_cooldown.record_attempt(locked_key);
                tracing::warn!(
                    target: "vibex_desktop",
                    agent_id = %context.agent_id,
                    error_code = %error.code,
                    "Agent account model catalog refresh could not be stored"
                );
                continue;
            }
            if snapshot.runtime_fingerprint == locked_fingerprint
                && snapshot.runtime_options_complete
                && snapshot.model_names_complete
            {
                self.catalog_refresh_cooldown.clear_context(&current.id);
            } else {
                self.catalog_refresh_cooldown.record_attempt(locked_key);
            }
            self.notify_changed(&current);
            refreshed += 1;
        }
        Ok(refreshed)
    }

    pub fn authentication_operation(
        &self,
        operation_id: &vibex_core::AgentAuthenticationOperationId,
    ) -> VibexResult<AgentAuthenticationOperation> {
        self.operation(operation_id)
    }

    pub async fn forward_auth_callback(
        &self,
        request: AgentAuthCallbackForwardRequest,
    ) -> VibexResult<AgentAuthCallbackForwardResponse> {
        self.browser_handoffs.forward_callback(request).await
    }

    pub async fn list_auth_methods(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentAuthCatalog> {
        self.auth_catalog.list(agent_id, None).await
    }

    /// Re-probe the methods an Agent advertises, replacing the cached snapshot.
    ///
    /// The read above answers from the snapshot the authority already holds; this
    /// one launches the Agent's own runtime and asks it again. It is the method
    /// behind the remote gateway's `RefreshAuthMethods`, and it has to exist as an
    /// inherent method: the trait implementation below calls
    /// `self.refresh_auth_methods(agent_id).await`, which without one resolves to
    /// itself and recurses until the worker thread's stack is gone.
    pub async fn refresh_auth_methods(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentAuthCatalog> {
        self.auth_catalog.refresh(agent_id, None).await
    }

    pub async fn authenticate(
        &self,
        request: AgentAuthContextAuthenticateRequest,
    ) -> VibexResult<AgentAuthContextAuthenticateResult> {
        let operation_lock = self.operation_lock(&request.auth_context_id)?;
        let _guard = operation_lock.lock().await;
        let context =
            self.require_revision(&request.auth_context_id, request.expected_context_revision)?;
        let now = unix_timestamp_ms();
        let operation = AgentAuthenticationOperation {
            operation_id: request.operation_id.clone(),
            auth_context_id: context.id.clone(),
            expected_context_revision: context.revision,
            method_id: request.method_id.clone(),
            state: AgentAuthenticationOperationState::Queued,
            error_code: None,
            created_at_ms: now,
            updated_at_ms: now,
            browser_handoff: None,
        };
        {
            let conn = open_database(&self.db_path)?;
            AgentAuthenticationOperationRepository::insert(&conn, &operation)?;
            AgentAuthenticationOperationRepository::update_state(
                &conn,
                &request.operation_id,
                AgentAuthenticationOperationState::Queued,
                AgentAuthenticationOperationState::DiscoveringMethods,
                None,
            )?;
        }
        let catalog = match self
            .auth_catalog
            .refresh(context.agent_id.clone(), None)
            .await
        {
            Ok(catalog) => catalog,
            Err(error) => {
                self.fail_operation(
                    &request.operation_id,
                    AgentAuthenticationOperationState::DiscoveringMethods,
                    &error.code,
                )?;
                return Err(error);
            }
        };
        let method = catalog
            .methods
            .iter()
            .find(|method| method.id == request.method_id)
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_auth_method_not_advertised",
                    "Authentication method is no longer advertised by the Agent",
                )
            });
        let method = match method {
            Ok(method) if method.effect != AgentAuthMethodEffect::RequiresProviderProfile => method,
            Ok(_) => {
                let error = VibexError::validation(
                    "agent_auth_method_requires_provider_profile",
                    "This authentication method belongs to a Provider configuration",
                );
                self.fail_operation(
                    &request.operation_id,
                    AgentAuthenticationOperationState::DiscoveringMethods,
                    &error.code,
                )?;
                return Err(error);
            }
            Err(error) => {
                self.fail_operation(
                    &request.operation_id,
                    AgentAuthenticationOperationState::DiscoveringMethods,
                    &error.code,
                )?;
                return Err(error);
            }
        };
        let execution_location = match method.kind {
            AgentAuthMethodKind::Terminal => AgentAuthExecutionLocation::RemoteAttachableTerminal,
            AgentAuthMethodKind::Agent => AgentAuthExecutionLocation::HostBrowser,
            AgentAuthMethodKind::Environment => AgentAuthExecutionLocation::CompletedOnHost,
        };
        {
            let conn = open_database(&self.db_path)?;
            AgentAuthenticationOperationRepository::update_state(
                &conn,
                &request.operation_id,
                AgentAuthenticationOperationState::DiscoveringMethods,
                AgentAuthenticationOperationState::Authenticating,
                None,
            )?;
        }
        let mut browser_interceptor = if request.client_handles_browser {
            match BrowserLaunchInterceptor::start(
                request.operation_id.clone(),
                Arc::clone(&self.browser_handoffs),
            ) {
                Ok(interceptor) => Some(interceptor),
                Err(error) => {
                    self.fail_operation(
                        &request.operation_id,
                        AgentAuthenticationOperationState::Authenticating,
                        &error.code,
                    )?;
                    return Err(error);
                }
            }
        } else {
            None
        };
        let (extra_env, extra_env_unsets) = match browser_interceptor.as_ref() {
            Some(interceptor) => (
                interceptor.extra_env().to_vec(),
                interceptor.extra_env_unsets().to_vec(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        let result = match self
            .manager
            .authenticate_agent(AgentAuthenticateRequest {
                operation_id: request.operation_id.clone(),
                agent_id: context.agent_id.clone(),
                provider_profile_id: None,
                method_id: request.method_id.clone(),
                extra_env,
                extra_env_unsets,
            })
            .await
        {
            Ok(result) => result,
            Err(error) => {
                drop(browser_interceptor);
                self.fail_operation(
                    &request.operation_id,
                    AgentAuthenticationOperationState::Authenticating,
                    &error.code,
                )?;
                return Err(error);
            }
        };
        if result.terminal.is_some() {
            let conn = open_database(&self.db_path)?;
            AgentAuthenticationOperationRepository::update_state(
                &conn,
                &request.operation_id,
                AgentAuthenticationOperationState::Authenticating,
                AgentAuthenticationOperationState::AwaitingUser,
                None,
            )?;
            let terminal = result
                .terminal
                .map(|terminal| safe_terminal_descriptor(terminal, &request.method_id));
            let terminal_id = terminal
                .as_ref()
                .and_then(|terminal| terminal.terminal_id.clone())
                .ok_or_else(|| {
                    VibexError::process(
                        "agent_terminal_auth_terminal_missing",
                        "Interactive authentication terminal was not created",
                    )
                });
            let terminal_id = match terminal_id {
                Ok(terminal_id) => terminal_id,
                Err(error) => {
                    drop(browser_interceptor);
                    self.fail_operation(
                        &request.operation_id,
                        AgentAuthenticationOperationState::AwaitingUser,
                        &error.code,
                    )?;
                    return Err(error);
                }
            };
            self.spawn_terminal_authentication_monitor(
                context.clone(),
                request.operation_id.clone(),
                terminal_id,
                browser_interceptor.take(),
            );
            return Ok(AgentAuthContextAuthenticateResult {
                context,
                operation: self.operation(&request.operation_id)?,
                execution_location,
                terminal,
                model_catalog: None,
            });
        }
        drop(browser_interceptor);

        {
            let conn = open_database(&self.db_path)?;
            AgentAuthenticationOperationRepository::update_state(
                &conn,
                &request.operation_id,
                AgentAuthenticationOperationState::Authenticating,
                AgentAuthenticationOperationState::Verifying,
                None,
            )?;
        }
        let (context, model_catalog) = self
            .verify_after_credential_change(
                context,
                Some(request.method_id),
                true,
                Some((
                    request.operation_id.clone(),
                    AgentAuthenticationOperationState::Verifying,
                )),
            )
            .await?;
        Ok(AgentAuthContextAuthenticateResult {
            context,
            operation: self.operation(&request.operation_id)?,
            execution_location,
            terminal: None,
            model_catalog: Some(model_catalog),
        })
    }

    pub async fn cancel_authentication(
        &self,
        request: AgentAuthContextCancelAuthenticationRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        let operation_lock = self.operation_lock(&request.auth_context_id)?;
        let _guard = operation_lock.lock().await;
        let context =
            self.require_revision(&request.auth_context_id, request.expected_context_revision)?;
        let operation = self.operation(&request.operation_id)?;
        if operation.auth_context_id != context.id
            || operation.expected_context_revision != context.revision
            || !matches!(
                operation.state,
                AgentAuthenticationOperationState::DiscoveringMethods
                    | AgentAuthenticationOperationState::Authenticating
                    | AgentAuthenticationOperationState::AwaitingUser
                    | AgentAuthenticationOperationState::Verifying
            )
        {
            return Err(VibexError::conflict(
                "agent_authentication_operation_state_conflict",
                "Authentication operation can no longer be cancelled",
            ));
        }
        {
            let conn = open_database(&self.db_path)?;
            AgentAuthenticationOperationRepository::update_state(
                &conn,
                &operation.operation_id,
                operation.state,
                AgentAuthenticationOperationState::Cancelling,
                None,
            )?;
        }
        self.browser_handoffs
            .remove_operation(&operation.operation_id);
        let cancel_request = AgentAuthenticationCancelRequest {
            operation_id: operation.operation_id.clone(),
            agent_id: context.agent_id.clone(),
        };
        let mut cancelled = false;
        for attempt in 0..40 {
            if self
                .manager
                .cancel_agent_authentication(cancel_request.clone())
                .await?
            {
                cancelled = true;
                break;
            }
            if attempt < 39 {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        }
        let conn = open_database(&self.db_path)?;
        AgentAuthenticationOperationRepository::update_state(
            &conn,
            &operation.operation_id,
            AgentAuthenticationOperationState::Cancelling,
            AgentAuthenticationOperationState::Cancelled,
            (!cancelled).then_some("authentication_process_already_finished"),
        )?;
        Ok(AgentAuthContextMutationResult {
            affected_session_ids: self.affected_sessions(&context.id)?,
            context,
            model_catalog: None,
        })
    }

    pub async fn verify(
        &self,
        request: AgentAuthContextVerifyRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        let operation_lock = self.operation_lock(&request.auth_context_id)?;
        let _guard = operation_lock.lock().await;
        let context =
            self.require_revision(&request.auth_context_id, request.expected_context_revision)?;
        let operation = request
            .operation_id
            .as_ref()
            .map(|operation_id| self.operation(operation_id))
            .transpose()?;
        if operation.is_none() {
            self.ensure_no_active_operation(&context.id)?;
        }
        if let Some(operation) = operation.as_ref() {
            if operation.auth_context_id != context.id
                || operation.expected_context_revision != context.revision
                || operation.state != AgentAuthenticationOperationState::AwaitingUser
            {
                return Err(VibexError::conflict(
                    "agent_authentication_operation_state_conflict",
                    "Authentication operation is not waiting for verification",
                ));
            }
            let conn = open_database(&self.db_path)?;
            AgentAuthenticationOperationRepository::update_state(
                &conn,
                &operation.operation_id,
                AgentAuthenticationOperationState::AwaitingUser,
                AgentAuthenticationOperationState::Verifying,
                None,
            )?;
            let _ = self
                .manager
                .complete_agent_authentication(AgentAuthenticationCompleteRequest {
                    operation_id: operation.operation_id.clone(),
                    agent_id: context.agent_id.clone(),
                })
                .await?;
        }
        let authenticated_via_method = operation
            .as_ref()
            .map(|operation| operation.method_id.clone());
        let increments_revision =
            operation.is_some() || context.status != AgentAuthContextStatus::Unverified;
        let operation_fence = operation.as_ref().map(|operation| {
            (
                operation.operation_id.clone(),
                AgentAuthenticationOperationState::Verifying,
            )
        });
        let (context, model_catalog) = self
            .verify_after_credential_change(
                context,
                authenticated_via_method,
                increments_revision,
                operation_fence,
            )
            .await?;
        let affected_session_ids = self.affected_sessions(&context.id)?;
        Ok(AgentAuthContextMutationResult {
            context,
            model_catalog: Some(model_catalog),
            affected_session_ids,
        })
    }

    pub async fn refresh_models(
        &self,
        request: AgentAuthContextRefreshModelsRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        let operation_lock = self.operation_lock(&request.auth_context_id)?;
        let _guard = operation_lock.lock().await;
        let context =
            self.require_revision(&request.auth_context_id, request.expected_context_revision)?;
        self.ensure_no_active_operation(&context.id)?;
        if context.status != AgentAuthContextStatus::Authenticated {
            return Err(VibexError::conflict(
                "agent_authentication_required",
                "Agent account must be authenticated before refreshing models",
            ));
        }
        let mut snapshot = match self
            .acp_runtime
            .discover_agent_auth_model_catalog(&context)
            .await
        {
            Ok(snapshot) => snapshot,
            Err(error) if is_authentication_required(&error) => {
                let context = self
                    .mark_authentication_required(context, error.code.as_str())
                    .await?;
                return Err(VibexError::conflict(
                    "agent_authentication_required",
                    "Agent account authentication is no longer valid",
                )
                .with_diagnostic("contextRevision", context.revision.to_string()));
            }
            Err(error) => return Err(error),
        };
        let conn = open_database(&self.db_path)?;
        // A manual refresh must not replace a usable catalogue with an empty
        // discovery just because the Adapter answered before it was ready.
        let previous_usable =
            AgentAuthModelCatalogRepository::latest_usable(&conn, &context.id, context.revision)?;
        preserve_usable_catalog_models(&mut snapshot, previous_usable.as_ref());
        AgentAuthModelCatalogRepository::upsert(&conn, &snapshot)?;
        self.notify_changed(&context);
        let affected_session_ids = self.affected_sessions(&context.id)?;
        Ok(AgentAuthContextMutationResult {
            context,
            model_catalog: Some(snapshot),
            affected_session_ids,
        })
    }

    /// Invalidates the exact default-account revision that produced a
    /// structured authentication failure on a live turn. Replayed or late
    /// timeline events become no-ops once the binding or context has changed.
    pub async fn handle_timeline_authentication_required(
        &self,
        session_id: &VibexSessionId,
        error_code: &str,
    ) -> VibexResult<bool> {
        if !is_authentication_required_code(error_code) {
            return Ok(false);
        }
        let (auth_context_id, auth_source_revision) = {
            let conn = open_database(&self.db_path)?;
            let Some(runtime_state) =
                AgentSessionRuntimeRepository::get_runtime_state(&conn, session_id)?
            else {
                return Ok(false);
            };
            let Some(effective) = runtime_state.effective_runtime_selection else {
                return Ok(false);
            };
            let RuntimeAuthSource::AgentAccount { auth_context_id } = effective.auth_source else {
                return Ok(false);
            };
            let Some(binding_id) = runtime_state.current_binding_id else {
                return Ok(false);
            };
            let Some(binding) = RuntimeBindingRepository::get(&conn, &binding_id)? else {
                return Ok(false);
            };
            if binding.session_id != *session_id
                || binding.agent_id != effective.agent_id
                || binding.auth_source != RuntimeAuthSource::agent_account(auth_context_id.clone())
            {
                return Ok(false);
            }
            (auth_context_id, binding.auth_source_revision)
        };

        let operation_lock = self.operation_lock(&auth_context_id)?;
        let _guard = operation_lock.lock().await;
        let context = self.get(&auth_context_id)?;
        if context.status != AgentAuthContextStatus::Authenticated
            || context.revision != auth_source_revision
        {
            return Ok(false);
        }
        let conn = open_database(&self.db_path)?;
        if AgentAuthenticationOperationRepository::get_active_for_context(&conn, &auth_context_id)?
            .is_some()
        {
            return Ok(false);
        }
        drop(conn);

        self.mark_authentication_required(context, error_code)
            .await?;
        Ok(true)
    }

    pub fn logout_preview(
        &self,
        auth_context_id: &AgentAuthContextId,
    ) -> VibexResult<AgentAuthContextLogoutPreview> {
        let context = self.get(auth_context_id)?;
        Ok(AgentAuthContextLogoutPreview {
            affected_session_ids: self.affected_sessions(auth_context_id)?,
            context,
        })
    }

    pub async fn logout(
        &self,
        request: AgentAuthContextLogoutRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        let operation_lock = self.operation_lock(&request.auth_context_id)?;
        let _guard = operation_lock.lock().await;
        let context =
            self.require_revision(&request.auth_context_id, request.expected_context_revision)?;
        self.ensure_no_active_operation(&context.id)?;
        let affected_session_ids = self.affected_sessions(&context.id)?;
        if affected_session_ids.len() != request.confirmed_affected_session_count {
            return Err(VibexError::conflict(
                "agent_auth_context_in_use_changed",
                "Sessions using the Agent account changed; review logout impact again",
            ));
        }
        let auth_source = RuntimeAuthSource::agent_account(context.id.clone());
        shutdown_account_processes_before_logout(
            self.acp_runtime
                .shutdown_auth_source_processes(&auth_source),
            self.manager.logout_agent(AgentLogoutRequest {
                agent_id: context.agent_id.clone(),
                provider_profile_id: None,
            }),
        )
        .await?;
        let conn = open_database(&self.db_path)?;
        let context = AgentAuthContextRepository::compare_and_set(
            &conn,
            &context.id,
            context.revision,
            AgentAuthContextStatus::AuthenticationRequired,
            None,
            None,
            None,
            true,
        )?;
        self.notify_changed(&context);
        Ok(AgentAuthContextMutationResult {
            context,
            model_catalog: None,
            affected_session_ids,
        })
    }

    async fn verify_after_credential_change(
        &self,
        context: AgentAuthContext,
        authenticated_via_method: Option<String>,
        increment_revision: bool,
        operation: Option<(
            vibex_core::AgentAuthenticationOperationId,
            AgentAuthenticationOperationState,
        )>,
    ) -> VibexResult<(AgentAuthContext, AgentAuthModelCatalogSnapshot)> {
        let auth_source = RuntimeAuthSource::agent_account(context.id.clone());
        self.acp_runtime
            .shutdown_auth_source_processes(&auth_source)
            .await?;
        let conn = open_database(&self.db_path)?;
        let verifying = AgentAuthContextRepository::compare_and_set(
            &conn,
            &context.id,
            context.revision,
            AgentAuthContextStatus::Verifying,
            context.account_hint.as_deref(),
            authenticated_via_method.as_deref(),
            None,
            increment_revision,
        )?;
        self.notify_changed(&verifying);
        let snapshot = match self
            .acp_runtime
            .discover_agent_auth_model_catalog(&verifying)
            .await
        {
            Ok(snapshot) => snapshot,
            Err(error) => {
                let status = if is_authentication_required(&error) {
                    AgentAuthContextStatus::AuthenticationRequired
                } else {
                    AgentAuthContextStatus::Unavailable
                };
                let conn = open_database(&self.db_path)?;
                if let Ok(failed) = AgentAuthContextRepository::compare_and_set(
                    &conn,
                    &verifying.id,
                    verifying.revision,
                    status,
                    verifying.account_hint.as_deref(),
                    verifying.authenticated_via_method.as_deref(),
                    None,
                    !increment_revision,
                ) {
                    self.notify_changed(&failed);
                }
                if let Some((operation_id, expected_state)) = operation.as_ref() {
                    let _ = AgentAuthenticationOperationRepository::update_state(
                        &conn,
                        operation_id,
                        *expected_state,
                        AgentAuthenticationOperationState::Failed,
                        Some(error.code.as_str()),
                    );
                }
                return Err(error);
            }
        };
        let conn = open_database(&self.db_path)?;
        AgentAuthModelCatalogRepository::upsert(&conn, &snapshot)?;
        let authenticated = AgentAuthContextRepository::compare_and_set(
            &conn,
            &verifying.id,
            verifying.revision,
            AgentAuthContextStatus::Authenticated,
            verifying.account_hint.as_deref(),
            verifying.authenticated_via_method.as_deref(),
            Some(unix_timestamp_ms()),
            false,
        )?;
        self.notify_changed(&authenticated);
        if let Some((operation_id, expected_state)) = operation {
            AgentAuthenticationOperationRepository::update_state(
                &conn,
                &operation_id,
                expected_state,
                AgentAuthenticationOperationState::Succeeded,
                None,
            )?;
        }
        Ok((authenticated, snapshot))
    }

    async fn mark_authentication_required(
        &self,
        context: AgentAuthContext,
        _error_code: &str,
    ) -> VibexResult<AgentAuthContext> {
        let auth_source = RuntimeAuthSource::agent_account(context.id.clone());
        self.acp_runtime
            .shutdown_auth_source_processes(&auth_source)
            .await?;
        let conn = open_database(&self.db_path)?;
        let context = AgentAuthContextRepository::compare_and_set(
            &conn,
            &context.id,
            context.revision,
            AgentAuthContextStatus::AuthenticationRequired,
            context.account_hint.as_deref(),
            context.authenticated_via_method.as_deref(),
            None,
            true,
        )?;
        self.notify_changed(&context);
        Ok(context)
    }

    fn spawn_terminal_authentication_monitor(
        &self,
        context: AgentAuthContext,
        operation_id: vibex_core::AgentAuthenticationOperationId,
        terminal_id: vibex_core::TerminalId,
        browser_interceptor: Option<BrowserLaunchInterceptor>,
    ) {
        let service = self.clone();
        tokio::spawn(async move {
            let completion = wait_for_terminal_auth_with_browser_capture(
                service.terminal_host.as_ref(),
                &terminal_id,
                browser_interceptor.as_ref(),
            )
            .await;
            drop(browser_interceptor);
            let result = match completion {
                Ok(status) if terminal_auth_succeeded(&status) => service
                    .verify(AgentAuthContextVerifyRequest {
                        auth_context_id: context.id,
                        expected_context_revision: context.revision,
                        operation_id: Some(operation_id),
                    })
                    .await
                    .map(|_| ()),
                Ok(_) => {
                    service
                        .fail_terminal_authentication(
                            &context,
                            &operation_id,
                            "agent_terminal_auth_failed",
                        )
                        .await
                }
                Err(_) => {
                    service
                        .fail_terminal_authentication(
                            &context,
                            &operation_id,
                            "agent_terminal_auth_monitor_failed",
                        )
                        .await
                }
            };
            if let Err(error) = result {
                tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %error.code,
                    "Interactive Agent authentication finalization failed"
                );
            }
        });
    }

    async fn fail_terminal_authentication(
        &self,
        context: &AgentAuthContext,
        operation_id: &vibex_core::AgentAuthenticationOperationId,
        error_code: &str,
    ) -> VibexResult<()> {
        let operation_lock = self.operation_lock(&context.id)?;
        let _guard = operation_lock.lock().await;
        let operation = self.operation(operation_id)?;
        if matches!(
            operation.state,
            AgentAuthenticationOperationState::Failed
                | AgentAuthenticationOperationState::Cancelled
                | AgentAuthenticationOperationState::Succeeded
        ) {
            return Ok(());
        }
        if operation.auth_context_id != context.id
            || operation.expected_context_revision != context.revision
            || operation.state != AgentAuthenticationOperationState::AwaitingUser
        {
            return Err(VibexError::conflict(
                "agent_authentication_operation_state_conflict",
                "Interactive authentication operation changed before it completed",
            ));
        }
        let _ = self
            .manager
            .complete_agent_authentication(AgentAuthenticationCompleteRequest {
                operation_id: operation.operation_id.clone(),
                agent_id: context.agent_id.clone(),
            })
            .await?;
        let conn = open_database(&self.db_path)?;
        AgentAuthenticationOperationRepository::update_state(
            &conn,
            &operation.operation_id,
            AgentAuthenticationOperationState::AwaitingUser,
            AgentAuthenticationOperationState::Failed,
            Some(error_code),
        )?;
        if let Ok(current) = self.get(&context.id) {
            self.notify_changed(&current);
        }
        Ok(())
    }

    pub async fn wait_for_authentication_operation(
        &self,
        operation_id: &vibex_core::AgentAuthenticationOperationId,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        const MAX_POLLS: usize = 2_400;
        for _ in 0..MAX_POLLS {
            let operation = self.operation(operation_id)?;
            match operation.state {
                AgentAuthenticationOperationState::Succeeded => {
                    let context = self.get(&operation.auth_context_id)?;
                    let conn = open_database(&self.db_path)?;
                    let snapshots = AgentAuthModelCatalogRepository::list_current(
                        &conn,
                        std::slice::from_ref(&context),
                    )?;
                    let current_fingerprint = self
                        .acp_runtime
                        .current_agent_account_catalog_fingerprint(&context)
                        .ok();
                    let model_catalog = select_agent_account_catalog_snapshot(
                        &snapshots,
                        current_fingerprint.as_deref(),
                    )
                    .cloned();
                    return Ok(AgentAuthContextMutationResult {
                        affected_session_ids: self.affected_sessions(&context.id)?,
                        context,
                        model_catalog,
                    });
                }
                AgentAuthenticationOperationState::Failed => {
                    return Err(VibexError::conflict(
                        operation
                            .error_code
                            .as_deref()
                            .unwrap_or("agent_authentication_verification_failed"),
                        "Interactive Agent authentication failed",
                    ));
                }
                AgentAuthenticationOperationState::Cancelled => {
                    return Err(agent_authentication_cancelled_error());
                }
                _ => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
            }
        }
        Err(VibexError::process(
            "agent_authentication_completion_timeout",
            "Interactive Agent authentication did not reach a final state",
        ))
    }

    fn require_revision(
        &self,
        auth_context_id: &AgentAuthContextId,
        expected_revision: i64,
    ) -> VibexResult<AgentAuthContext> {
        let context = self.get(auth_context_id)?;
        if context.revision != expected_revision {
            return Err(VibexError::conflict(
                "agent_auth_context_revision_conflict",
                "Agent authentication context changed concurrently",
            ));
        }
        Ok(context)
    }

    fn affected_sessions(
        &self,
        auth_context_id: &AgentAuthContextId,
    ) -> VibexResult<Vec<vibex_core::VibexSessionId>> {
        let conn = open_database(&self.db_path)?;
        AgentAuthContextRepository::referencing_session_ids(&conn, auth_context_id)
    }

    fn operation(
        &self,
        operation_id: &vibex_core::AgentAuthenticationOperationId,
    ) -> VibexResult<AgentAuthenticationOperation> {
        let conn = open_database(&self.db_path)?;
        let mut operation = AgentAuthenticationOperationRepository::get(&conn, operation_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "agent_authentication_operation_not_found",
                    "Agent authentication operation was not found",
                )
            })?;
        operation.browser_handoff = self.browser_handoffs.latest(operation_id);
        Ok(operation)
    }

    fn ensure_no_active_operation(&self, auth_context_id: &AgentAuthContextId) -> VibexResult<()> {
        let conn = open_database(&self.db_path)?;
        if AgentAuthenticationOperationRepository::get_active_for_context(&conn, auth_context_id)?
            .is_some()
        {
            return Err(VibexError::conflict(
                "agent_authentication_operation_in_progress",
                "Agent account authentication is already in progress",
            ));
        }
        Ok(())
    }

    fn fail_operation(
        &self,
        operation_id: &vibex_core::AgentAuthenticationOperationId,
        expected_state: AgentAuthenticationOperationState,
        error_code: &str,
    ) -> VibexResult<()> {
        let conn = open_database(&self.db_path)?;
        AgentAuthenticationOperationRepository::update_state(
            &conn,
            operation_id,
            expected_state,
            AgentAuthenticationOperationState::Failed,
            Some(error_code),
        )
    }

    fn operation_lock(
        &self,
        auth_context_id: &AgentAuthContextId,
    ) -> VibexResult<Arc<tokio::sync::Mutex<()>>> {
        let mut locks = self
            .operation_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(locks
            .entry(auth_context_id.clone())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone())
    }

    fn notify_changed(&self, context: &AgentAuthContext) {
        let _ = self.changes.send(AgentAuthContextChanged {
            agent_id: context.agent_id.clone(),
            auth_context_id: context.id.clone(),
        });
    }
}

#[async_trait::async_trait]
impl RemoteAgentAuthContextSource for AgentAuthContextService {
    async fn update_agent_auth_environment(
        &self,
        request: vibex_core::AgentAuthEnvironmentUpdateRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        self.provider_config.update_agent_auth_environment(request)
    }

    async fn list_auth_contexts(&self) -> VibexResult<Vec<AgentAuthContext>> {
        self.list()
    }

    /// Forwarded through the service the method belongs to, not through a
    /// method of the same name on `self`.
    ///
    /// `self.list_auth_methods(...)` resolves to the inherent method here, but
    /// the same shape one line down resolved to *this* implementation when the
    /// inherent `refresh_auth_methods` was missing, recursing until the worker
    /// thread's stack was gone. Naming the field makes the two impossible to
    /// confuse: there is no method to resolve, so a missing service fails to
    /// compile instead of overflowing at run time.
    async fn list_auth_methods(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentAuthCatalog> {
        self.auth_catalog.list(agent_id, None).await
    }

    async fn ensure_default_auth_context(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentAuthContext> {
        self.ensure_default(&agent_id)
    }

    async fn refresh_auth_methods(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentAuthCatalog> {
        self.auth_catalog.refresh(agent_id, None).await
    }

    async fn authenticate_context(
        &self,
        request: AgentAuthContextAuthenticateRequest,
    ) -> VibexResult<AgentAuthContextAuthenticateResult> {
        self.authenticate(request).await
    }

    async fn get_authentication_operation(
        &self,
        operation_id: vibex_core::AgentAuthenticationOperationId,
    ) -> VibexResult<AgentAuthenticationOperation> {
        self.authentication_operation(&operation_id)
    }

    async fn forward_auth_callback(
        &self,
        request: AgentAuthCallbackForwardRequest,
    ) -> VibexResult<AgentAuthCallbackForwardResponse> {
        self.browser_handoffs.forward_callback(request).await
    }

    async fn cancel_authentication(
        &self,
        request: AgentAuthContextCancelAuthenticationRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        self.cancel_authentication(request).await
    }

    async fn verify_context(
        &self,
        request: AgentAuthContextVerifyRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        self.verify(request).await
    }

    async fn refresh_models(
        &self,
        request: AgentAuthContextRefreshModelsRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        self.refresh_models(request).await
    }

    async fn logout_preview(
        &self,
        auth_context_id: AgentAuthContextId,
    ) -> VibexResult<AgentAuthContextLogoutPreview> {
        self.logout_preview(&auth_context_id)
    }

    async fn logout(
        &self,
        request: AgentAuthContextLogoutRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        self.logout(request).await
    }
}

/// Whether a stored snapshot was produced by the launch configuration that is
/// current now.
///
/// A complete snapshot under an older fingerprint is stale, not reusable: the
/// Adapter it described has been replaced, so its model list and runtime
/// options may no longer be what the Agent publishes.
fn catalog_snapshot_is_current(
    snapshots: Option<&[AgentAuthModelCatalogSnapshot]>,
    current_fingerprint: &str,
) -> bool {
    snapshots.is_some_and(|snapshots| {
        snapshots.iter().any(|snapshot| {
            snapshot.runtime_fingerprint == current_fingerprint
                && snapshot.runtime_options_complete
                && snapshot.model_names_complete
        })
    })
}

/// Picks the stored account model catalogue that best describes
/// `current_fingerprint`.
///
/// The table retains one row per `(auth_context_id, revision, runtime_fingerprint)`
/// so a launch-identity change can fall back to the last complete usable catalogue
/// while re-discovery runs. If another build (such as an older binary) later writes
/// a row under a different fingerprint with a newer `last_attempt_at_ms`, the
/// snapshot for the current launch identity must still win over that foreign row.
pub(crate) fn select_agent_account_catalog_snapshot<'a>(
    snapshots: &'a [AgentAuthModelCatalogSnapshot],
    current_fingerprint: Option<&str>,
) -> Option<&'a AgentAuthModelCatalogSnapshot> {
    let exact = current_fingerprint.and_then(|fingerprint| {
        snapshots
            .iter()
            .filter(|snapshot| snapshot.runtime_fingerprint == fingerprint)
            .max_by_key(|snapshot| snapshot.last_attempt_at_ms)
    });

    if let Some(exact) = exact
        && matches!(
            exact.status,
            AgentAuthModelCatalogStatus::Available
                | AgentAuthModelCatalogStatus::AgentDefaultOnly
                | AgentAuthModelCatalogStatus::AuthenticationRequired
        )
    {
        return Some(exact);
    }

    let usable_fallback = snapshots
        .iter()
        .filter(|snapshot| {
            matches!(
                snapshot.status,
                AgentAuthModelCatalogStatus::Available
                    | AgentAuthModelCatalogStatus::AgentDefaultOnly
            ) && snapshot.runtime_options_complete
                && snapshot.model_names_complete
        })
        .max_by_key(|snapshot| {
            (
                snapshot.status == AgentAuthModelCatalogStatus::Available,
                snapshot.last_success_at_ms.unwrap_or(0),
                snapshot.last_attempt_at_ms,
            )
        });

    usable_fallback.or(exact).or_else(|| {
        snapshots
            .iter()
            .max_by_key(|snapshot| snapshot.last_attempt_at_ms)
    })
}

/// Keeps the Models of a still-usable catalogue when a re-discovery came back
/// empty.
///
/// A managed Agent update can replace the Adapter before its first probe is
/// able to answer `session/new`. Persisting that empty answer under the new
/// fingerprint would hide every Model the reader selected, even though the
/// previous catalogue still describes them. The new snapshot keeps the new
/// launch identity and timestamps, borrows the previous Models, and stays
/// marked incomplete so the next background refresh replaces it when the
/// Adapter is ready.
fn preserve_usable_catalog_models(
    snapshot: &mut AgentAuthModelCatalogSnapshot,
    previous: Option<&AgentAuthModelCatalogSnapshot>,
) {
    let Some(previous) = previous else {
        return;
    };
    if !snapshot.models.is_empty()
        || previous.models.is_empty()
        || previous.status != vibex_core::AgentAuthModelCatalogStatus::Available
    {
        return;
    }
    snapshot.models = previous.models.clone();
    snapshot.status = vibex_core::AgentAuthModelCatalogStatus::Available;
    snapshot.default_reasoning_efforts = previous.default_reasoning_efforts.clone();
    snapshot.default_modes = previous.default_modes.clone();
    snapshot.default_features = previous.default_features.clone();
    snapshot.runtime_options_complete = false;
    snapshot.last_error_code = Some("agent_auth_model_catalog_models_preserved".to_string());
}

fn is_authentication_required(error: &VibexError) -> bool {
    is_authentication_required_code(&error.code)
}

fn is_authentication_required_code(code: &str) -> bool {
    matches!(
        code,
        "agent_authentication_required"
            | "authentication_required"
            | "provider_authentication_required"
            | "unauthorized"
    ) || code.ends_with("_authentication_required")
}

async fn shutdown_account_processes_before_logout<S, L>(shutdown: S, logout: L) -> VibexResult<()>
where
    S: std::future::Future<Output = VibexResult<usize>>,
    L: std::future::Future<Output = VibexResult<()>>,
{
    shutdown.await?;
    logout.await
}

fn terminal_auth_succeeded(status: &AcpTerminalExitStatus) -> bool {
    status.exit_code == Some(0) && status.signal.is_none()
}

/// Waits for an interactive Agent authentication terminal to exit. When a
/// remote `BrowserLaunchInterceptor` is active, polls the PTY output buffer in
/// parallel (Layer 2 / Layer 4 fallback) so OAuth sign-in URLs printed to the
/// terminal are handed off to the controlling client even if the remote Agent
/// skipped launching a browser or was blocked by Seatbelt.
///
/// When `browser_interceptor` is `None` (local logins), performs no scraping
/// and simply waits for exit.
async fn wait_for_terminal_auth_with_browser_capture(
    terminal_host: &dyn AcpTerminalHost,
    terminal_id: &vibex_core::TerminalId,
    browser_interceptor: Option<&BrowserLaunchInterceptor>,
) -> VibexResult<AcpTerminalExitStatus> {
    let Some(interceptor) = browser_interceptor else {
        return terminal_host.wait_for_exit(terminal_id).await;
    };

    const TERMINAL_OAUTH_POLL_INTERVAL: Duration = Duration::from_millis(150);
    const TERMINAL_OAUTH_OUTPUT_LIMIT: usize = 64 * 1024;

    let wait_fut = terminal_host.wait_for_exit(terminal_id);
    tokio::pin!(wait_fut);
    let mut ticker = tokio::time::interval(TERMINAL_OAUTH_POLL_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_text = String::new();

    let completion = loop {
        tokio::select! {
            status = &mut wait_fut => break status,
            _ = ticker.tick() => {
                if let Ok(output) = terminal_host
                    .output(terminal_id, TERMINAL_OAUTH_OUTPUT_LIMIT)
                    .await
                    && output.text != last_text
                {
                    interceptor.record_urls_from_text(&output.text);
                    last_text = output.text;
                }
            }
        }
    };
    if let Ok(output) = terminal_host
        .output(terminal_id, TERMINAL_OAUTH_OUTPUT_LIMIT)
        .await
        && output.text != last_text
    {
        interceptor.record_urls_from_text(&output.text);
    }
    completion
}

fn agent_authentication_cancelled_error() -> VibexError {
    VibexError::conflict(
        "agent_authentication_cancelled",
        "Agent authentication was stopped",
    )
}

fn safe_terminal_descriptor(
    terminal: TerminalAuthActionDescriptor,
    method_id: &str,
) -> TerminalAuthActionDescriptor {
    TerminalAuthActionDescriptor {
        id: method_id.to_string(),
        provider_profile_id: String::new(),
        terminal_id: terminal.terminal_id,
        title: terminal.title,
        command: String::new(),
        args: Vec::new(),
        cwd: None,
        env_keys: Vec::new(),
        env_summary: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A complete catalog is only reusable under the launch identity that
    /// produced it. A managed Agent update changes that identity without
    /// touching `runtime_options_complete`, so completeness alone used to keep
    /// the stale catalog and fail every new explicit-model session.
    #[test]
    fn a_complete_catalog_is_not_current_under_a_different_launch_fingerprint() {
        let context_id = AgentAuthContextId::new();
        let snapshot =
            |fingerprint: &str, runtime_options_complete: bool| AgentAuthModelCatalogSnapshot {
                auth_context_id: context_id.clone(),
                auth_context_revision: 1,
                runtime_fingerprint: fingerprint.to_string(),
                discovery_source: vibex_core::AgentModelDiscoverySource::SessionConfig,
                status: vibex_core::AgentAuthModelCatalogStatus::Available,
                models: Vec::new(),
                runtime_options_complete,
                model_names_complete: true,
                default_reasoning_efforts: Vec::new(),
                default_modes: Vec::new(),
                default_features: Vec::new(),
                last_success_at_ms: Some(1),
                last_attempt_at_ms: 1,
                last_error_code: None,
            };

        assert!(!catalog_snapshot_is_current(None, "sha256:new"));

        let stale = [snapshot("sha256:old", true)];
        assert!(!catalog_snapshot_is_current(Some(&stale), "sha256:new"));

        let incomplete = [snapshot("sha256:new", false)];
        assert!(!catalog_snapshot_is_current(
            Some(&incomplete),
            "sha256:new"
        ));

        let current = [snapshot("sha256:new", true)];
        assert!(catalog_snapshot_is_current(Some(&current), "sha256:new"));
    }

    #[test]
    fn select_snapshot_prefers_current_fingerprint_over_newer_foreign_snapshot() {
        let context_id = AgentAuthContextId::new();
        let make_snapshot = |fingerprint: &str,
                             status: AgentAuthModelCatalogStatus,
                             complete: bool,
                             last_attempt_at_ms: i64| {
            AgentAuthModelCatalogSnapshot {
                auth_context_id: context_id.clone(),
                auth_context_revision: 5,
                runtime_fingerprint: fingerprint.to_string(),
                discovery_source: vibex_core::AgentModelDiscoverySource::SessionConfig,
                status,
                models: Vec::new(),
                runtime_options_complete: complete,
                model_names_complete: complete,
                default_reasoning_efforts: Vec::new(),
                default_modes: Vec::new(),
                default_features: Vec::new(),
                last_success_at_ms: (status == AgentAuthModelCatalogStatus::Available)
                    .then_some(last_attempt_at_ms),
                last_attempt_at_ms,
                last_error_code: None,
            }
        };

        let current_snapshot = make_snapshot(
            "sha256:current",
            AgentAuthModelCatalogStatus::Available,
            true,
            100,
        );
        let newer_foreign_snapshot = make_snapshot(
            "sha256:older-binary",
            AgentAuthModelCatalogStatus::Available,
            true,
            200,
        );

        let snapshots = [newer_foreign_snapshot.clone(), current_snapshot.clone()];
        let selected = select_agent_account_catalog_snapshot(&snapshots, Some("sha256:current"))
            .expect("current fingerprint snapshot should be selected");
        assert_eq!(selected.runtime_fingerprint, "sha256:current");

        // When no exact snapshot exists yet (e.g. mid-upgrade before refresh),
        // fall back to the best complete usable snapshot.
        let upgrade_snapshots = [
            make_snapshot(
                "sha256:agent-default",
                AgentAuthModelCatalogStatus::AgentDefaultOnly,
                true,
                300,
            ),
            current_snapshot.clone(),
        ];
        let upgrade_fallback =
            select_agent_account_catalog_snapshot(&upgrade_snapshots, Some("sha256:upgraded"))
                .expect("usable fallback should be selected");
        assert_eq!(upgrade_fallback.runtime_fingerprint, "sha256:current");

        // If the current fingerprint failed transiently (Unavailable), fall
        // back to a complete usable snapshot so models remain selectable.
        let current_unavailable = make_snapshot(
            "sha256:current",
            AgentAuthModelCatalogStatus::Unavailable,
            false,
            400,
        );
        let unavailable_snapshots = [newer_foreign_snapshot.clone(), current_unavailable];
        let fallback_on_unavailable =
            select_agent_account_catalog_snapshot(&unavailable_snapshots, Some("sha256:current"))
                .expect("usable fallback should win over transient unavailability");
        assert_eq!(
            fallback_on_unavailable.runtime_fingerprint,
            "sha256:older-binary"
        );

        // AuthenticationRequired under the current fingerprint must surface
        // instead of being masked by an older Available snapshot.
        let current_auth_required = make_snapshot(
            "sha256:current",
            AgentAuthModelCatalogStatus::AuthenticationRequired,
            false,
            50,
        );
        let auth_required_snapshots = [newer_foreign_snapshot, current_auth_required];
        let selected_auth_required =
            select_agent_account_catalog_snapshot(&auth_required_snapshots, Some("sha256:current"))
                .expect("current authentication-required status should be preserved");
        assert_eq!(
            selected_auth_required.status,
            AgentAuthModelCatalogStatus::AuthenticationRequired
        );
        assert_eq!(selected_auth_required.runtime_fingerprint, "sha256:current");
    }

    /// An empty discovery after a launch-identity change must not erase the
    /// Models the reader can still select from the previous catalogue.
    #[test]
    fn an_empty_discovery_borrows_the_previous_models_and_remains_refreshable() {
        let context_id = AgentAuthContextId::new();
        let previous = AgentAuthModelCatalogSnapshot {
            auth_context_id: context_id.clone(),
            auth_context_revision: 1,
            runtime_fingerprint: "sha256:old".to_string(),
            discovery_source: vibex_core::AgentModelDiscoverySource::SessionConfig,
            status: vibex_core::AgentAuthModelCatalogStatus::Available,
            models: vec![vibex_core::AgentAuthModelDescriptor {
                model_id: "deepseek-flash".to_string(),
                label: "DeepSeek Flash".to_string(),
                reasoning_efforts: Vec::new(),
                modes: Vec::new(),
                features: Vec::new(),
            }],
            runtime_options_complete: true,
            model_names_complete: true,
            default_reasoning_efforts: Vec::new(),
            default_modes: Vec::new(),
            default_features: Vec::new(),
            last_success_at_ms: Some(1),
            last_attempt_at_ms: 1,
            last_error_code: None,
        };
        let mut discovered = AgentAuthModelCatalogSnapshot {
            auth_context_id: context_id,
            auth_context_revision: 1,
            runtime_fingerprint: "sha256:new".to_string(),
            discovery_source: vibex_core::AgentModelDiscoverySource::AgentDefault,
            status: vibex_core::AgentAuthModelCatalogStatus::AgentDefaultOnly,
            models: Vec::new(),
            runtime_options_complete: true,
            model_names_complete: true,
            default_reasoning_efforts: Vec::new(),
            default_modes: Vec::new(),
            default_features: Vec::new(),
            last_success_at_ms: Some(2),
            last_attempt_at_ms: 2,
            last_error_code: None,
        };

        preserve_usable_catalog_models(&mut discovered, Some(&previous));

        assert_eq!(discovered.models, previous.models);
        assert_eq!(
            discovered.status,
            vibex_core::AgentAuthModelCatalogStatus::Available
        );
        assert_eq!(discovered.runtime_fingerprint, "sha256:new");
        assert!(
            !discovered.runtime_options_complete,
            "a borrowed catalogue must stay eligible for the next refresh"
        );
        assert_eq!(
            discovered.last_error_code.as_deref(),
            Some("agent_auth_model_catalog_models_preserved")
        );
    }

    /// The remote-auth trait forwards through the service, never through a
    /// method of the same name on `self`.
    ///
    /// `self.refresh_auth_methods(agent_id)` resolved to the trait
    /// implementation itself while the inherent method was missing, and a TUI
    /// pressing "refresh methods" overflowed the desktop's worker stack. The
    /// recursion cannot be reproduced here without constructing the whole
    /// runtime, so the shape is asserted instead: every forward in this impl
    /// names the field it forwards to.
    #[test]
    fn the_remote_auth_source_forwards_through_the_service_not_through_itself() {
        let source = include_str!("agent_auth_context.rs");
        let production = source
            .split_once("\n#[cfg(test)]\nmod tests {")
            .map(|(production, _)| production)
            .expect("agent auth tests should remain inspectable");
        let impl_block = production
            .split_once("impl RemoteAgentAuthContextSource for AgentAuthContextService {")
            .map(|(_, block)| block)
            .expect("the remote source impl should be findable");
        // Only code lines are inspected: the doc comment above names the shape
        // it warns about, and matching that would fail on an explanation of the
        // bug rather than on the bug.
        let code = impl_block
            .lines()
            .filter(|line| {
                let trimmed = line.trim_start();
                !trimmed.starts_with("//") && !trimmed.starts_with("///")
            })
            .collect::<Vec<_>>()
            .join("\n");
        // Every `self.<name>(` call in the impl is a forwarding site, and a name
        // that matches a trait method is the recursion.
        for name in [
            "list_auth_methods",
            "refresh_auth_methods",
            "ensure_default_auth_context",
        ] {
            assert!(
                !code.contains(&format!("self.{name}(")),
                "the remote source calls self.{name}, which resolves to itself"
            );
        }
        assert!(
            impl_block.contains("self.auth_catalog.list("),
            "the methods read did not forward through the catalog"
        );
        assert!(
            impl_block.contains("self.auth_catalog.refresh("),
            "the re-probe did not forward through the catalog"
        );
    }

    #[tokio::test]
    async fn logout_wire_is_polled_only_after_account_process_shutdown() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let shutdown_events = events.clone();
        let logout_events = events.clone();

        shutdown_account_processes_before_logout(
            async move {
                shutdown_events.lock().unwrap().push("shutdown_complete");
                Ok(1)
            },
            async move {
                let mut events = logout_events.lock().unwrap();
                assert_eq!(events.as_slice(), &["shutdown_complete"]);
                events.push("logout_wire");
                Ok(())
            },
        )
        .await
        .unwrap();

        assert_eq!(
            events.lock().unwrap().as_slice(),
            &["shutdown_complete", "logout_wire"]
        );
    }

    #[tokio::test]
    async fn terminal_auth_monitor_scrapes_oauth_urls_only_when_remote_interceptor_is_active() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use vibex_agent_acp::{
            AcpTerminalAuthRequest, AcpTerminalCreateRequest, AcpTerminalOutput,
        };

        struct FakeTerminalHost {
            output_text: String,
            output_calls: AtomicUsize,
            exit_delay: Duration,
        }

        #[async_trait::async_trait]
        impl AcpTerminalHost for FakeTerminalHost {
            async fn create(
                &self,
                _request: AcpTerminalCreateRequest,
            ) -> VibexResult<vibex_core::TerminalId> {
                unreachable!()
            }

            async fn kill(&self, _terminal_id: &vibex_core::TerminalId) -> VibexResult<()> {
                Ok(())
            }

            async fn release(&self, _terminal_id: &vibex_core::TerminalId) -> VibexResult<()> {
                Ok(())
            }

            async fn output(
                &self,
                _terminal_id: &vibex_core::TerminalId,
                _limit: usize,
            ) -> VibexResult<AcpTerminalOutput> {
                self.output_calls.fetch_add(1, Ordering::Relaxed);
                Ok(AcpTerminalOutput {
                    text: self.output_text.clone(),
                    truncated: false,
                })
            }

            async fn wait_for_exit(
                &self,
                _terminal_id: &vibex_core::TerminalId,
            ) -> VibexResult<AcpTerminalExitStatus> {
                tokio::time::sleep(self.exit_delay).await;
                Ok(AcpTerminalExitStatus {
                    exit_code: Some(0),
                    signal: None,
                })
            }

            fn terminal_auth_descriptor(
                &self,
                _request: AcpTerminalAuthRequest,
            ) -> VibexResult<TerminalAuthActionDescriptor> {
                unreachable!()
            }
        }

        let terminal_id = vibex_core::TerminalId::new();
        let oauth_url = "https://accounts.google.com/o/oauth2/v2/auth?client_id=abc&redirect_uri=http%3A%2F%2Flocalhost%3A53333%2Foauth-callback";

        // 1. Local login (`browser_interceptor == None`): never polls terminal output.
        let local_host = FakeTerminalHost {
            output_text: format!("Open {oauth_url}"),
            output_calls: AtomicUsize::new(0),
            exit_delay: Duration::from_millis(20),
        };
        let status = wait_for_terminal_auth_with_browser_capture(&local_host, &terminal_id, None)
            .await
            .unwrap();
        assert!(terminal_auth_succeeded(&status));
        assert_eq!(local_host.output_calls.load(Ordering::Relaxed), 0);

        // 2. Remote login (`browser_interceptor == Some`): polls PTY output and records URL.
        let registry = Arc::new(BrowserHandoffRegistry::new());
        let operation_id = vibex_core::AgentAuthenticationOperationId::new();
        let interceptor =
            BrowserLaunchInterceptor::start(operation_id.clone(), Arc::clone(&registry)).unwrap();
        let remote_host = FakeTerminalHost {
            output_text: "\x1b[1mSign in at:\x1b[0m https://accounts.google.com/o/oauth2/v2/auth?\nclient_id=abc&redirect_uri=http%3A%2F%2Flocalhost%3A53333%2Foauth-callback\n"
                .to_string(),
            output_calls: AtomicUsize::new(0),
            exit_delay: Duration::from_millis(200),
        };
        let status = wait_for_terminal_auth_with_browser_capture(
            &remote_host,
            &terminal_id,
            Some(&interceptor),
        )
        .await
        .unwrap();
        assert!(terminal_auth_succeeded(&status));
        assert!(remote_host.output_calls.load(Ordering::Relaxed) >= 1);
        let handoff = registry
            .latest(&operation_id)
            .expect("remote terminal PTY output OAuth URL should be recorded");
        assert_eq!(handoff.url, oauth_url);
        assert_eq!(handoff.callback_port, Some(53333));
        drop(interceptor);
    }

    #[test]
    fn background_catalog_refresh_gate_coalesces_concurrent_triggers_and_recovers_on_drop() {
        let gate = Arc::new(BackgroundCatalogRefreshGate::default());

        let mut lease = gate
            .try_begin()
            .expect("first caller should acquire single-flight lease");
        // Multiple concurrent triggers while in flight must all be denied and
        // coalesce into at most a single follow-up rerun.
        assert!(gate.try_begin().is_none());
        assert!(gate.try_begin().is_none());
        assert!(gate.try_begin().is_none());

        assert!(
            lease.finish_or_take_rerun(),
            "coalesced triggers should schedule one rerun"
        );
        assert!(
            gate.try_begin().is_none(),
            "gate must stay occupied while rerun is executing"
        );
        // The second try_begin above requested another rerun; consume it, then
        // complete with no pending triggers left.
        assert!(lease.finish_or_take_rerun());
        assert!(!lease.finish_or_take_rerun());

        // Gate is now free again; dropping a lease early must also release it.
        let early_drop_lease = gate
            .try_begin()
            .expect("gate should be free after completion");
        assert!(gate.try_begin().is_none());
        drop(early_drop_lease);

        let mut recovered = gate
            .try_begin()
            .expect("dropping a lease early must release the gate");
        assert!(!recovered.finish_or_take_rerun());
    }

    #[test]
    fn catalog_refresh_cooldown_skips_unchanged_key_and_retries_on_change_or_expiry() {
        let cooldown = CatalogRefreshCooldown::default();
        let context_id = AgentAuthContextId::new();
        let other_context_id = AgentAuthContextId::new();
        let t0 = Instant::now();

        let key_v1 = CatalogRefreshAttemptKey {
            auth_context_id: context_id.clone(),
            auth_context_revision: 1,
            runtime_fingerprint: "fp-v1".to_string(),
        };
        assert!(!cooldown.is_cooling_down_at(&key_v1, t0));

        cooldown.record_attempt_at(key_v1.clone(), t0);
        assert!(cooldown.is_cooling_down_at(&key_v1, t0 + Duration::from_secs(1)));
        assert!(cooldown.is_cooling_down_at(
            &key_v1,
            t0 + INCOMPLETE_CATALOG_RETRY_COOLDOWN - Duration::from_secs(1),
        ));
        assert!(
            !cooldown.is_cooling_down_at(&key_v1, t0 + INCOMPLETE_CATALOG_RETRY_COOLDOWN),
            "cooldown should expire after INCOMPLETE_CATALOG_RETRY_COOLDOWN"
        );

        // Changing fingerprint or auth revision immediately bypasses cooldown.
        let key_v2_fp = CatalogRefreshAttemptKey {
            auth_context_id: context_id.clone(),
            auth_context_revision: 1,
            runtime_fingerprint: "fp-v2".to_string(),
        };
        let key_v2_rev = CatalogRefreshAttemptKey {
            auth_context_id: context_id.clone(),
            auth_context_revision: 2,
            runtime_fingerprint: "fp-v1".to_string(),
        };
        assert!(!cooldown.is_cooling_down_at(&key_v2_fp, t0 + Duration::from_secs(1)));
        assert!(!cooldown.is_cooling_down_at(&key_v2_rev, t0 + Duration::from_secs(1)));

        // Recording a newer key for the same context replaces the older entry
        // without affecting other contexts.
        let other_key = CatalogRefreshAttemptKey {
            auth_context_id: other_context_id,
            auth_context_revision: 1,
            runtime_fingerprint: "fp-other".to_string(),
        };
        cooldown.record_attempt_at(other_key.clone(), t0);
        cooldown.record_attempt_at(key_v2_fp.clone(), t0 + Duration::from_secs(5));
        assert!(!cooldown.is_cooling_down_at(&key_v1, t0 + Duration::from_secs(6)));
        assert!(cooldown.is_cooling_down_at(&key_v2_fp, t0 + Duration::from_secs(6)));
        assert!(cooldown.is_cooling_down_at(&other_key, t0 + Duration::from_secs(6)));

        // Clearing context removes only that context's cooldown.
        cooldown.clear_context(&context_id);
        assert!(!cooldown.is_cooling_down_at(&key_v2_fp, t0 + Duration::from_secs(6)));
        assert!(cooldown.is_cooling_down_at(&other_key, t0 + Duration::from_secs(6)));
    }

    #[test]
    fn tier0_local_discovery_recovers_unavailable_opencode_context_and_seeds_models() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("vibex.db");
        let mut conn = open_database(&db_path).expect("open db");
        apply_migrations(&mut conn).expect("migrations");
        drop(conn);

        let provider_config = ProviderConfigService::new(&db_path);
        let acp_runtime = Arc::new(AcpRuntimeClient::new(provider_config.clone()));
        let manager = Arc::new(AgentManager::new(&db_path).expect("manager"));
        let auth_catalog = Arc::new(AgentAuthCatalogService::new(
            manager.clone(),
            provider_config.clone(),
        ));
        let service = AgentAuthContextService::new(
            db_path.clone(),
            manager,
            acp_runtime,
            Arc::new(vibex_agent_acp::DisabledAcpTerminalHost),
            auth_catalog,
            provider_config,
        )
        .expect("auth context service");

        let opencode = vibex_core::AgentId::parse("opencode").expect("opencode");
        let initial = service.ensure_default(&opencode).expect("ensure default");
        let conn = open_database(&db_path).expect("open db");
        let unavailable = AgentAuthContextRepository::compare_and_set(
            &conn,
            &initial.id,
            initial.revision,
            AgentAuthContextStatus::Unavailable,
            None,
            None,
            None,
            true,
        )
        .expect("mark unavailable");
        drop(conn);

        let home = dir.path().join("home");
        let data_dir = home.join(".local").join("share").join("opencode");
        let config_dir = home.join(".config").join("opencode");
        std::fs::create_dir_all(&data_dir).expect("create opencode data dir");
        std::fs::create_dir_all(&config_dir).expect("create opencode config dir");
        std::fs::write(
            data_dir.join("auth.json"),
            r#"{"bai":{"type":"api","key":"sk-test-local"}}"#,
        )
        .expect("write auth.json");
        std::fs::write(
            config_dir.join("opencode.json"),
            r#"{
                "model": "bai/deepseek-v4.1-flash",
                "provider": {
                    "bai": {
                        "models": {
                            "deepseek-v4.1-flash": {}
                        }
                    }
                }
            }"#,
        )
        .expect("write opencode.json");

        let host_env = crate::shell_env::HostShellEnvSnapshot {
            source: vibex_core::ShellEnvSource::LoginShell,
            search_paths: Vec::new(),
            vars: BTreeMap::new(),
        };
        let mut changes = service.subscribe_changes();
        let recovered = service
            .apply_tier0_local_discovery_with_home(&opencode, &home, &host_env)
            .expect("tier0 discovery")
            .expect("opencode context should recover");

        assert_eq!(recovered.status, AgentAuthContextStatus::Authenticated);
        assert_eq!(recovered.revision, unavailable.revision);
        assert_eq!(
            recovered.verification_source,
            Some(vibex_core::AgentAuthVerificationSource::LocalConfigFastPath)
        );
        assert_eq!(recovered.plan_label.as_deref(), Some("OpenCode (bai)"));

        let conn = open_database(&db_path).expect("open db");
        let snapshots =
            AgentAuthModelCatalogRepository::list_current(&conn, std::slice::from_ref(&recovered))
                .expect("query catalog");
        let catalog = select_agent_account_catalog_snapshot(&snapshots, None)
            .expect("provisional lightweight catalog should be seeded");
        assert_eq!(catalog.status, AgentAuthModelCatalogStatus::Available);
        assert!(
            catalog
                .models
                .iter()
                .any(|model| model.model_id == "bai/deepseek-v4.1-flash")
        );
        let event = changes
            .try_recv()
            .expect("recovery must broadcast context change");
        assert_eq!(event.agent_id, opencode);
        assert_eq!(event.auth_context_id, recovered.id);
    }

    #[test]
    fn operation_lock_recovers_from_poisoned_operation_locks_mutex() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("vibex.db");
        let mut conn = open_database(&db_path).expect("open db");
        apply_migrations(&mut conn).expect("migrations");
        drop(conn);

        let provider_config = ProviderConfigService::new(&db_path);
        let acp_runtime = Arc::new(AcpRuntimeClient::new(provider_config.clone()));
        let manager = Arc::new(AgentManager::new(&db_path).expect("manager"));
        let auth_catalog = Arc::new(AgentAuthCatalogService::new(
            manager.clone(),
            provider_config.clone(),
        ));
        let service = AgentAuthContextService::new(
            db_path,
            manager,
            acp_runtime,
            Arc::new(vibex_agent_acp::DisabledAcpTerminalHost),
            auth_catalog,
            provider_config,
        )
        .expect("auth context service");

        let _ = std::thread::spawn({
            let locks = Arc::clone(&service.operation_locks);
            move || {
                let _guard = locks.lock().unwrap();
                panic!("intentional operation_locks poison");
            }
        })
        .join();
        assert!(service.operation_locks.is_poisoned());

        let context_id = AgentAuthContextId::new();
        let first = service
            .operation_lock(&context_id)
            .expect("operation_lock must recover from poisoned mutex");
        let second = service
            .operation_lock(&context_id)
            .expect("subsequent operation_lock must reuse entry");
        assert!(Arc::ptr_eq(&first, &second));
    }
}
