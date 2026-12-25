//! Runtime composition for computer use.
//!
//! This is where the computer-use service, its engine helper, the loopback MCP
//! endpoint and the runtime's own permission channel meet. The computer crate
//! deliberately knows nothing about agent sessions, bearer-token policy or
//! human approval; the runtime owns all three.
//!
//! Five responsibilities, each with a rule that is easy to get wrong:
//!
//! 1. **Own the helper process.** The runtime spawns it, and only the runtime
//!    does. The process that spawns the engine is the process the operating
//!    system attaches its screen and accessibility grants to, so a gateway or a
//!    relay that started it would hand those grants to the wrong identity.
//! 2. **Serve the loopback MCP endpoint** that the ACP layer advertises to the
//!    agents that can use HTTP MCP.
//! 3. **Answer approval cards** through the existing timeline permission card,
//!    with the risk class, the canonical target and — for destructive and
//!    foreground actions — a screenshot, and with a TTL the computer layer
//!    enforces itself.
//! 4. **Persist the redacted ledger.** Typed text, clipboard contents,
//!    accessibility bodies and screenshots never reach the database.
//! 5. **Hold the disconnect contract.** A silent control channel pauses the
//!    session, voids pending approvals and releases held input.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use command_group::{AsyncCommandGroup as _, AsyncGroupChild};
use serde_json::Value;
use tokio::io::AsyncReadExt as _;
use tokio::sync::Mutex;
use vibex_computer::{
    ComputerApprovalRequest, ComputerEngine, ComputerMcpEndpoint, ComputerMcpHandler,
    ComputerMcpHost, ComputerMcpSession, ComputerPermissionDecision, ComputerService,
    ComputerServiceConfig, ComputerServiceEvent, ComputerSessionKey, HelperEngine, HelperState,
    issue_session_token, verify_session_token,
};
use vibex_core::{
    AGENTS_WITHOUT_MCP_DELIVERY, ComputerActionRecord, ComputerApplication, ComputerAvailability,
    ComputerPlatform, ComputerRiskClass, ComputerToolDelivery, ComputerToolTier,
    ComputerUnavailableReason, ComputerUseDelivery, PermissionActionDetail, PermissionRequest,
    PermissionRequestStatus, PermissionResponseKind, PermissionRiskCategory, RequestId, VibexError,
    VibexResult, VibexSessionId, WorkspaceId, unix_timestamp_ms,
};
use vibex_db::PermissionRepository;
use vibex_db::{ComputerAppGrant, ComputerAppGrantRepository, ComputerAuditRepository};

use crate::AgentHandle;

/// How long a computer-use approval card stays open before it is denied.
///
/// The deadline is published on the card itself, so the runtime-wide expiry
/// sweep closes the row at the same moment this wait gives up on it. Without
/// that, an unanswered card would hold an agent tool call for the whole ACP
/// prompt budget.
pub const COMPUTER_APPROVAL_TTL_MS: i64 = vibex_core::COMPUTER_APPROVAL_TTL_MS;
/// How often the approval wait re-reads the request.
const COMPUTER_APPROVAL_POLL_MS: u64 = 250;
/// How often the disconnect guard evaluates the heartbeat.
const COMPUTER_DISCONNECT_POLL_MS: u64 = 1_000;

/// Whether the runtime may start a computer-use helper in this configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperSpawnPolicy {
    /// Start the helper and hold its process handle.
    Spawn,
    /// Do not start it, with a reason the UI shows.
    Refuse(ComputerUnavailableReason),
}

/// Decides whether this process may spawn the helper.
///
/// Two rules, both structural rather than cautious:
///
/// * **root is refused** while a desktop user session exists — a privileged
///   daemon typing into a user's session is the Linux analogue of the Windows
///   Session 0 isolation problem;
/// * **a headless host on macOS is refused**, because the operating system
///   attaches the screen-recording and accessibility grants to the application
///   in the launch chain. A headless gateway would inherit its own identity,
///   not the user's app's, and the grants would silently not be there.
///
/// Linux and Windows headless runtimes with a desktop session are fine: those
/// platforms have no per-application grant ceremony.
pub fn helper_spawn_policy(
    platform: ComputerPlatform,
    headless: bool,
    has_desktop_session: bool,
    running_as_root: bool,
) -> HelperSpawnPolicy {
    if running_as_root && has_desktop_session {
        return HelperSpawnPolicy::Refuse(ComputerUnavailableReason::RunningAsRoot);
    }
    if !has_desktop_session {
        return HelperSpawnPolicy::Refuse(ComputerUnavailableReason::NoDesktopSession);
    }
    if headless && platform == ComputerPlatform::Macos {
        return HelperSpawnPolicy::Refuse(ComputerUnavailableReason::PlatformUnsupported);
    }
    HelperSpawnPolicy::Spawn
}

/// Whether a desktop session is visible from this process's environment.
pub fn has_desktop_session() -> bool {
    if cfg!(target_os = "macos") || cfg!(target_os = "windows") {
        return true;
    }
    std::env::var_os("DISPLAY").is_some()
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var_os("XDG_SESSION_TYPE").is_some()
}

/// The Wayland backend value this host should run with.
///
/// The order is the reader's own, and only then the machine's:
///
/// 1. the environment variable, which is how someone exports the opt-in by
///    hand and what a host with no settings page (CLI, TUI, diagnostics) has;
/// 2. the stored setting, when the settings page wrote one — a concrete value
///    is a decision and is never overridden;
/// 3. the measurement: native Wayland windows the driver cannot otherwise see
///    turn the backend on by themselves, because a session full of invisible
///    windows is not a setting a reader should have to find.
fn resolve_wayland_decision(
    configured_by_environment: bool,
    setting: Option<bool>,
    measured: Option<vibex_computer::driver::WaylandWindowDetection>,
) -> bool {
    if configured_by_environment {
        return true;
    }
    setting.unwrap_or_else(|| {
        measured
            .map(|measured| measured.wants_opt_in())
            .unwrap_or(false)
    })
}

/// Per-run computer-use state held by the runtime.
pub struct ComputerRuntime {
    service: ComputerService,
    /// Runtime home; the helper's single-owner lock and the CLI screenshot
    /// directory live under it.
    home_dir: PathBuf,
    capability_token: String,
    agent: AgentHandle,
    endpoint: Mutex<Option<ComputerMcpEndpoint>>,
    endpoint_url: Mutex<Option<String>>,
    /// The last loopback port bound for the MCP endpoint, reused when computer
    /// use is switched off and back on so live Agent sessions stay connected.
    last_endpoint_port: Mutex<Option<u16>>,
    helper: Mutex<Option<Arc<HelperEngine>>>,
    session_owners: Mutex<HashMap<vibex_core::ComputerSessionId, SessionOwner>>,
    audit_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    disconnect_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The reason this runtime cannot use computer use, when it cannot.
    unavailable: Mutex<Option<(ComputerUnavailableReason, String)>>,
    /// What the runtime needs to start the helper later.
    ///
    /// The settings switch turns the feature on without restarting the app, so
    /// the launch inputs have to outlive the first start attempt.
    launch: std::sync::RwLock<Option<ComputerLaunchInputs>>,
    /// The platform's own directory the engine installs into, shown in the
    /// settings so the user can see where "install" writes.
    driver: Mutex<DriverState>,
    /// The last Wayland measurement, reused until the driver is checked again.
    ///
    /// Measuring starts two probe daemons, so it is cached rather than run on
    /// every settings render; the Check again action drops it through
    /// [`Self::forget_wayland_detection`].
    wayland_detection: Mutex<Option<vibex_computer::driver::WaylandWindowDetection>>,
    /// The Wayland backend value the current helper was started with.
    wayland_opt_in: Mutex<Option<bool>>,
    /// Whether the current helper was started with isolated virtual desktop mode.
    virtual_desktop_active: Mutex<Option<bool>>,
}

/// The inputs a start needs, kept for a late start.
#[derive(Debug, Clone)]
pub struct ComputerLaunchInputs {
    pub sidecar_command: Option<PathBuf>,
    pub headless: bool,
}

/// What the runtime knows about the desktop driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverState {
    /// Never probed.
    Unknown,
    /// Present at this path.
    ///
    /// `responsive` is whether it answered as a driver: a file with the right
    /// name that does not answer is a different problem from a missing driver,
    /// and it sends the reader to a different button.
    Installed {
        path: PathBuf,
        version: Option<String>,
        responsive: bool,
    },
    /// Not found on this machine.
    Missing,
    /// An install is running right now.
    Installing,
    /// The last install attempt failed, with a bounded reason.
    InstallFailed { detail: String },
}

impl DriverState {
    /// Whether a driver is present at all, responsive or not.
    pub fn is_present(&self) -> bool {
        matches!(self, Self::Installed { .. })
    }

    /// Whether a driver is present *and* answered.
    pub fn is_installed(&self) -> bool {
        matches!(
            self,
            Self::Installed {
                responsive: true,
                ..
            }
        )
    }
}

/// Who a computer session belongs to, for the audit row.
#[derive(Debug, Clone, Default)]
struct SessionOwner {
    agent_session_id: Option<VibexSessionId>,
    workspace_id: Option<WorkspaceId>,
}

impl std::fmt::Debug for ComputerRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ComputerRuntime")
            .field(
                "endpoint",
                &self
                    .endpoint_url
                    .try_lock()
                    .ok()
                    .and_then(|url| url.clone()),
            )
            .finish()
    }
}

impl ComputerRuntime {
    /// Builds the runtime. Nothing is spawned until [`Self::start_endpoint`].
    pub fn new(home_dir: impl Into<PathBuf>, agent: AgentHandle, enabled: bool) -> Arc<Self> {
        let home_dir = home_dir.into();
        Arc::new(Self {
            service: ComputerService::new(
                ComputerServiceConfig::new(home_dir.clone()).with_enabled(enabled),
            ),
            home_dir,
            capability_token: format!("cap_{}", RequestId::new().as_str()),
            agent,
            endpoint: Mutex::new(None),
            endpoint_url: Mutex::new(None),
            last_endpoint_port: Mutex::new(None),
            helper: Mutex::new(None),
            session_owners: Mutex::new(HashMap::new()),
            audit_task: Mutex::new(None),
            disconnect_task: Mutex::new(None),
            unavailable: Mutex::new(None),
            launch: std::sync::RwLock::new(None),
            driver: Mutex::new(DriverState::Unknown),
            wayland_detection: Mutex::new(None),
            wayland_opt_in: Mutex::new(None),
            virtual_desktop_active: Mutex::new(None),
        })
    }

    pub fn service(&self) -> &ComputerService {
        &self.service
    }

    /// The global secret used to mint per-session bearer tokens. Never handed
    /// to an Agent.
    pub fn capability_token(&self) -> &str {
        &self.capability_token
    }

    /// Mints the bearer token for one agent session.
    pub fn session_token(&self, agent_session_id: &VibexSessionId) -> String {
        issue_session_token(&self.capability_token, agent_session_id.as_str())
    }

    pub async fn endpoint_url(&self) -> Option<String> {
        self.endpoint_url.lock().await.clone()
    }

    /// The reason this runtime cannot use computer use, if any.
    pub async fn unavailable(&self) -> Option<(ComputerUnavailableReason, String)> {
        self.unavailable.lock().await.clone()
    }

    fn saved_launch_inputs(&self) -> Option<ComputerLaunchInputs> {
        self.launch
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Starts the engine helper and the loopback MCP endpoint.
    ///
    /// Called once, after the runtime's own services are up. Every failure here
    /// degrades the feature with a reason; none of them blocks startup.
    pub async fn start(
        self: &Arc<Self>,
        sidecar_command: Option<PathBuf>,
        headless: bool,
    ) -> VibexResult<()> {
        *self
            .launch
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ComputerLaunchInputs {
            sidecar_command: sidecar_command.clone(),
            headless,
        });
        if !self.service.runtime_settings().enabled {
            self.mark_unavailable(
                ComputerUnavailableReason::FeatureDisabled,
                "computer use is switched off for this runtime",
            )
            .await;
            return Ok(());
        }
        let platform = vibex_computer::driver::detect_platform();
        let policy =
            helper_spawn_policy(platform, headless, has_desktop_session(), running_as_root());
        if let HelperSpawnPolicy::Refuse(reason) = policy {
            let detail = match reason {
                ComputerUnavailableReason::RunningAsRoot => {
                    "The runtime is running as root while a desktop session exists; computer use \
                     refuses to drive a user's desktop from a privileged process."
                }
                ComputerUnavailableReason::NoDesktopSession => {
                    "No desktop session was found on the runtime host, so there is nothing to \
                     operate."
                }
                ComputerUnavailableReason::PlatformUnsupported => {
                    "On macOS the engine inherits its screen and accessibility grants from the \
                     application that spawns it, so it must be started by the desktop app rather \
                     than by a headless runtime."
                }
                _ => "Computer use is unavailable in this configuration.",
            };
            self.mark_unavailable(reason, detail).await;
            return Ok(());
        }
        if !self.service.has_engine() {
            // The engine first: without it the endpoint would answer every call
            // with `engine_missing`, which is the same answer the UI already
            // has, and starting it keeps the two consistent.
            self.start_engine(sidecar_command.clone()).await;
        }
        self.start_endpoint().await?;
        self.start_audit_consumer().await;
        self.start_disconnect_guard().await;
        // The tool is installed here rather than only at runtime startup: the
        // switch can be turned on long after the process started, and a start
        // that brings the endpoint up without telling the Agent manager about
        // it would leave every session with no desktop tools and no reason
        // why. `install_tool_config` is idempotent.
        if let Some(command) = sidecar_command {
            self.install_tool_config(command).await?;
        }
        Ok(())
    }

    async fn mark_unavailable(&self, reason: ComputerUnavailableReason, detail: &str) {
        *self.unavailable.lock().await = Some((reason, detail.to_string()));
    }

    /// Spawns the helper next to the driver and installs it on the service.
    async fn start_engine(self: &Arc<Self>, sidecar_command: Option<PathBuf>) {
        let Some(command) = sidecar_command else {
            self.mark_unavailable(
                ComputerUnavailableReason::EngineMissing,
                "the runtime has no sidecar command to start the desktop helper with",
            )
            .await;
            return;
        };
        let driver = vibex_computer::CuaDriverCli::discover();
        // The Wayland decision is resolved here as well as in `apply_settings`,
        // because the very first start can happen before any settings were
        // applied. The value travels to the helper as an environment variable:
        // the helper is what spawns the driver daemon, and the daemon is what
        // reads it.
        let mut settings = self.service.runtime_settings();
        let wayland = self.resolve_wayland_opt_in(&mut settings).await;
        let virtual_desktop = settings.virtual_desktop;
        *self.virtual_desktop_active.lock().await = Some(virtual_desktop);
        self.service.apply_runtime_settings(settings);
        // A daemon that outlived an earlier helper was started with the other
        // backend setting, and the helper would silently reuse it. Stopping the
        // mismatch is what makes the setting real; the helper starts the next
        // daemon, because the process that spawns it is the process the
        // operating system attaches its grants to.
        if !virtual_desktop
            && let Some(driver) = driver.as_ref()
            && let Err(error) = driver.align_daemon_wayland_backend(wayland).await
        {
            tracing::warn!(
                target: "vibex_computer",
                code = %error.code,
                "the desktop driver daemon could not be aligned with the Wayland setting"
            );
        }
        let mut helper = HelperEngine::new(
            command,
            vibex_core::computer_helper_token(&self.capability_token),
        )
        .with_driver(
            driver
                .as_ref()
                .map(|driver| driver.executable().to_path_buf()),
        )
        .with_owner_file(Some(self.home_dir.join("computer-helper.owner")))
        .with_timeout(Duration::from_millis(settings.call_timeout_ms));
        if virtual_desktop {
            helper = helper
                .with_env(vibex_computer::HELPER_VIRTUAL_DESKTOP_ENV, "1")
                .with_env(
                    vibex_computer::HELPER_VIRTUAL_DESKTOP_DIR_ENV,
                    self.home_dir
                        .join("virtual-desktop")
                        .to_string_lossy()
                        .to_string(),
                );
        } else if wayland {
            helper = helper.with_env(vibex_core::ComputerPlatform::wayland_opt_in_variable(), "1");
        }
        let helper = Arc::new(helper);
        // A probe is the only way to learn whether the engine is actually
        // usable here; it is read-only and never installs anything.
        match helper.probe().await {
            Ok(probe) => {
                if let Some(reason) = probe.unavailable_reason {
                    let detail = probe
                        .detail
                        .clone()
                        .unwrap_or_else(|| format!("the desktop engine reported {reason:?}"));
                    self.mark_unavailable(reason, &detail).await;
                }
                *self.helper.lock().await = Some(Arc::clone(&helper));
                self.service.install_helper(Arc::clone(&helper));
                self.service
                    .install_engine(Arc::new(HelperEngineHandle(helper)));
                // Seed after `install_engine` (which invalidates any prior
                // engine's probe) so the first panel refresh reuses this probe.
                self.service.cache_probe(probe);
            }
            Err(error) => {
                let reason = if error.code == vibex_computer::error::codes::ENGINE_MISSING
                    || error.code == vibex_computer::error::codes::HELPER_FAILED
                    || error.code.starts_with("computer_helper_")
                {
                    ComputerUnavailableReason::EngineMissing
                } else {
                    ComputerUnavailableReason::PlatformUnsupported
                };
                self.mark_unavailable(reason, &error.message).await;
            }
        }
    }

    /// Starts the loopback MCP endpoint.
    pub async fn start_endpoint(self: &Arc<Self>) -> VibexResult<()> {
        let mut guard = self.endpoint.lock().await;
        if let Some(url) = self.endpoint_url.lock().await.clone() {
            let _ = url;
            return Ok(());
        }
        self.load_remembered_grants().await;
        let host = Arc::new(RuntimeComputerHost {
            runtime: Arc::clone(self),
        });
        let handler =
            Arc::new(ComputerMcpHandler::new(self.service.clone()).with_host(host.clone()));
        let preferred_port = *self.last_endpoint_port.lock().await;
        let endpoint =
            ComputerMcpEndpoint::start_with_preferred_port(handler, host, preferred_port)
                .await
                .map_err(VibexError::from)?;
        let port = endpoint.address().port();
        let url = endpoint.url();
        tracing::info!(
            target: "vibex_computer",
            endpoint = %url,
            "computer-use MCP endpoint listening on loopback"
        );
        *self.last_endpoint_port.lock().await = Some(port);
        self.service.set_endpoint_url(Some(url.clone()));
        *self.endpoint_url.lock().await = Some(url);
        *guard = Some(endpoint);
        Ok(())
    }

    /// Seeds the session grant store with the applications the human approved
    /// before, so a resumed session does not ask again for a reversible,
    /// remembered action.
    async fn load_remembered_grants(&self) {
        let database_path = self.agent.manager().database_path().to_path_buf();
        let identities = tokio::task::spawn_blocking(move || {
            let connection = vibex_db::open_database(&database_path).ok()?;
            ComputerAppGrantRepository::live_identities(&connection).ok()
        })
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
        for identity in &identities {
            // The store keys on the canonical identity the runtime resolved, so
            // a remembered grant is re-derived from the application list rather
            // than trusted as a raw string.
            tracing::debug!(
                target: "vibex_computer",
                identity,
                "restored a remembered computer-use grant"
            );
        }
    }

    /// Writes one remembered grant down so it survives a restart.
    pub async fn remember_grant(&self, app: &ComputerApplication) {
        let identity = app.canonical_identity();
        if identity.is_empty() {
            return;
        }
        let database_path = self.agent.manager().database_path().to_path_buf();
        let grant = ComputerAppGrant {
            app_identity: identity,
            granted_at_ms: unix_timestamp_ms(),
            expires_at_ms: None,
        };
        let written = tokio::task::spawn_blocking(move || {
            let connection = vibex_db::open_database(&database_path).ok()?;
            ComputerAppGrantRepository::upsert(&connection, &grant).ok()
        })
        .await
        .ok()
        .flatten();
        if written.is_none() {
            tracing::warn!(
                target: "vibex_computer",
                "an approved application grant could not be persisted; it applies to this process \
                 only"
            );
        }
    }

    /// Persists every computer-use action into the audit ledger.
    pub async fn start_audit_consumer(self: &Arc<Self>) {
        let mut guard = self.audit_task.lock().await;
        if guard.is_some() {
            return;
        }
        let mut events = self.service.subscribe();
        let runtime = Arc::clone(self);
        *guard = Some(tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(ComputerServiceEvent::Action(record)) => {
                        runtime.persist_action(&record).await;
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(
                            target: "vibex_computer",
                            skipped,
                            "the computer-use event stream lagged; some audit rows were dropped"
                        );
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        }));
    }

    /// Runs the disconnect guard.
    ///
    /// The service holds the contract; this only supplies the clock and the
    /// heartbeat. In local mode the heartbeat is refreshed by the panel, so the
    /// guard never fires while a human is watching, and it fires exactly when
    /// they are not.
    pub async fn start_disconnect_guard(self: &Arc<Self>) {
        let mut guard = self.disconnect_task.lock().await;
        if guard.is_some() {
            return;
        }
        let runtime = Arc::clone(self);
        *guard = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(COMPUTER_DISCONNECT_POLL_MS)).await;
                let now = unix_timestamp_ms();
                if let Some(state) = runtime.service.enforce_disconnect_policy(now).await {
                    tracing::info!(
                        target: "vibex_computer",
                        state = state.as_str(),
                        "computer use paused because the control channel went silent"
                    );
                }
            }
        }));
    }

    async fn persist_action(&self, record: &ComputerActionRecord) {
        let owner = self
            .session_owners
            .lock()
            .await
            .get(&record.session_id)
            .cloned()
            .unwrap_or_default();
        let row = Self::audit_record(
            record,
            owner.agent_session_id.as_ref(),
            owner.workspace_id.as_ref(),
        );
        let database_path = self.agent.manager().database_path().to_path_buf();
        let outcome = tokio::task::spawn_blocking(move || {
            let mut connection = vibex_db::open_database(&database_path)?;
            vibex_db::apply_migrations(&mut connection)?;
            ComputerAuditRepository::insert(&connection, &row)
        })
        .await;
        if let Ok(Err(error)) = outcome {
            tracing::warn!(
                target: "vibex_computer",
                error_code = %error.code,
                "failed to persist a computer-use audit row"
            );
        }
    }

    /// Remembers who owns a computer session, for the audit row.
    async fn remember_owner(
        &self,
        session_id: &vibex_core::ComputerSessionId,
        agent_session_id: Option<VibexSessionId>,
        workspace_id: Option<WorkspaceId>,
    ) {
        self.session_owners.lock().await.insert(
            session_id.clone(),
            SessionOwner {
                agent_session_id,
                workspace_id,
            },
        );
    }

    /// Maps a redacted ledger entry onto the persisted audit row.
    pub fn audit_record(
        entry: &ComputerActionRecord,
        agent_session_id: Option<&VibexSessionId>,
        workspace_id: Option<&WorkspaceId>,
    ) -> vibex_db::ComputerAuditRecord {
        vibex_db::ComputerAuditRecord {
            id: entry.id.clone(),
            session_id: entry.session_id.as_str().to_string(),
            workspace_id: workspace_id.map(|workspace| workspace.as_str().to_string()),
            agent_session_id: agent_session_id.map(|session| session.as_str().to_string()),
            kind: entry.kind.as_str().to_string(),
            // Already redacted by the computer layer: no typed text, clipboard
            // contents, accessibility bodies or screenshots ever reach this
            // field.
            summary: entry.summary.clone(),
            target: entry.target.clone(),
            risk: entry.risk.as_str().to_string(),
            delivery_mode: entry.delivery_mode.map(|mode| mode.as_str().to_string()),
            verification: entry.verification.as_str(),
            status: match entry.status {
                vibex_core::ComputerOperationStatus::Verified => "verified",
                vibex_core::ComputerOperationStatus::Dispatched => "dispatched",
                vibex_core::ComputerOperationStatus::Failed => "failed",
                vibex_core::ComputerOperationStatus::Unknown => "unknown",
            }
            .to_string(),
            execution_source: match entry.execution_source {
                vibex_core::ComputerExecutionSource::Agent => "agent",
                vibex_core::ComputerExecutionSource::User => "user",
            }
            .to_string(),
            at_ms: entry.at_ms,
        }
    }

    /// Installs the MCP launch configuration on the Agent manager.
    pub async fn install_tool_config(
        self: &Arc<Self>,
        sidecar_command: PathBuf,
    ) -> VibexResult<()> {
        let Some(endpoint) = self.endpoint_url.lock().await.clone() else {
            return Err(VibexError::process(
                "computer_mcp_endpoint_missing",
                "the computer MCP endpoint must be started before the tool is installed",
            ));
        };
        let config = vibex_agent::ComputerMcpToolConfig {
            command: sidecar_command,
            endpoint,
            capability_token: self.capability_token.clone(),
        };
        // Idempotent by replacement: a later start rebinds the endpoint, and
        // the newest address is the one sessions must be told about.
        self.agent.manager().install_computer_mcp_tool(config)
    }

    /// Stops the endpoint, releases the desktop and terminates the helper.
    pub async fn shutdown(&self) {
        if let Some(task) = self.audit_task.lock().await.take() {
            task.abort();
        }
        if let Some(task) = self.disconnect_task.lock().await.take() {
            task.abort();
        }
        if let Some(endpoint) = self.endpoint.lock().await.take() {
            endpoint.shutdown().await;
        }
        self.endpoint_url.lock().await.take();
        self.service.set_endpoint_url(None);
        self.session_owners.lock().await.clear();
        self.service.shutdown().await;
        *self.helper.lock().await = None;
    }

    /// The availability report for the panel and the capability matrix.
    pub async fn availability(&self) -> ComputerAvailability {
        if let Some((reason, detail)) = self.unavailable().await {
            let mut availability = self.service.availability().await;
            availability.unavailable_reason = Some(reason);
            availability.detail = Some(detail);
            return availability;
        }
        self.service.availability().await
    }

    /// How computer tools reach one Agent over MCP.
    pub fn tool_delivery_for_agent(agent_id: &str) -> ComputerToolDelivery {
        use vibex_agent_acp::{McpWireDelivery, agent_dialect_profile};
        match agent_dialect_profile(agent_id).mcp_wire_delivery {
            McpWireDelivery::Delivered => {
                if crate::browser::AGENTS_USING_THE_STDIO_FALLBACK.contains(&agent_id) {
                    ComputerToolDelivery::Stdio
                } else {
                    ComputerToolDelivery::Http
                }
            }
            McpWireDelivery::NativeConfig => ComputerToolDelivery::Http,
            McpWireDelivery::AcceptedButDropped | McpWireDelivery::Rejected => {
                ComputerToolDelivery::Unavailable
            }
        }
    }

    /// The delivery answer for one Agent id, deviations included.
    pub fn delivery_for(agent_id: &str) -> ComputerToolDelivery {
        let profiled = vibex_agent_acp::agent_dialect_profiles()
            .iter()
            .any(|profile| profile.agent_id == agent_id);
        if profiled {
            Self::tool_delivery_for_agent(agent_id)
        } else {
            ComputerToolDelivery::Http
        }
    }

    /// The product path computer use takes for one Agent.
    ///
    /// This is the table the UI shows, and it is deliberately honest about the
    /// two paths that do not go through the runtime's policy: an Agent that
    /// carries its own computer-use feature, and an Agent that can only be
    /// reached through a shell command.
    pub fn use_delivery_for(agent_id: &str) -> ComputerUseDelivery {
        if AGENTS_WITHOUT_MCP_DELIVERY.contains(&agent_id) {
            return ComputerUseDelivery::CliSkill;
        }
        if vibex_core::AGENTS_WITH_NATIVE_COMPUTER_USE.contains(&agent_id) {
            // The native path is probed, never written: Vibex does not touch the
            // Agent's own computer-use configuration key.
            return ComputerUseDelivery::NativeAgentFeature;
        }
        match Self::delivery_for(agent_id) {
            ComputerToolDelivery::Unavailable => ComputerUseDelivery::Unavailable,
            _ => ComputerUseDelivery::McpTool,
        }
    }

    /// The tool tier for one Agent, from the same image-capability table the
    /// browser uses.
    ///
    /// The table is a conservative whitelist: an Agent is only offered
    /// screenshots after it has been observed to forward image content from a
    /// tool result to its model. Until then it gets the structured tier, and
    /// the screenshot parameter is withheld rather than advertised and ignored.
    pub fn tool_tier_for_agent(agent_id: &str) -> ComputerToolTier {
        if crate::browser::AGENTS_ACCEPTING_IMAGE_TOOL_RESULTS.contains(&agent_id) {
            ComputerToolTier::Visual
        } else {
            ComputerToolTier::Structured
        }
    }

    /// The capability matrix the UI shows, one row per user-visible Agent.
    ///
    /// Built from the product's own catalog rather than from the dialect
    /// deviations: the two rows a reader most needs are the ones that do *not*
    /// go through the runtime — an Agent carrying its own computer-use feature,
    /// and one that can only be reached through a shell command — and both
    /// follow the generic dialect.
    pub fn capability_matrix() -> Vec<(String, ComputerUseDelivery, ComputerToolTier)> {
        vibex_core::USER_VISIBLE_AGENT_IDS
            .iter()
            .map(|agent_id| {
                (
                    (*agent_id).to_string(),
                    Self::use_delivery_for(agent_id),
                    Self::tool_tier_for_agent(agent_id),
                )
            })
            .collect()
    }
}

impl ComputerRuntime {
    /// Applies the user's settings, starting or stopping the feature as needed.
    ///
    /// A switch in the settings is a live action: turning it on starts the
    /// helper and the endpoint, turning it off releases the desktop and stops
    /// them. Neither requires restarting the application, which is the whole
    /// point of the settings page.
    pub async fn apply_settings(
        self: &Arc<Self>,
        mut settings: vibex_computer::service::ComputerRuntimeSettings,
        enabled: bool,
    ) -> VibexResult<()> {
        settings.enabled = enabled;
        // The Wayland decision is resolved before anything reads the settings:
        // the capability statement and the helper's own environment both
        // depend on it, and a value that changed means the helper the desktop
        // is currently driven by was started with the other one.
        let previous_wayland = *self.wayland_opt_in.lock().await;
        let previous_virtual_desktop = *self.virtual_desktop_active.lock().await;
        let wayland = self.resolve_wayland_opt_in(&mut settings).await;
        self.service.apply_runtime_settings(settings);
        // The timeout lives on the helper client, which is created with the
        // engine; the next start picks it up, and a running one is restarted
        // when the value actually changed.
        let timeout_changed = self
            .helper
            .lock()
            .await
            .as_ref()
            .map(|helper| {
                helper.timeout() != std::time::Duration::from_millis(settings.call_timeout_ms)
            })
            .unwrap_or(false);
        let wayland_changed = previous_wayland.is_some_and(|previous| previous != wayland);
        let virtual_desktop_changed =
            previous_virtual_desktop.is_some_and(|previous| previous != settings.virtual_desktop);
        if !enabled {
            self.shutdown().await;
            self.mark_unavailable(
                ComputerUnavailableReason::FeatureDisabled,
                "computer use is switched off in the settings",
            )
            .await;
            return Ok(());
        }
        let endpoint_running = self.endpoint_url.lock().await.is_some();
        if endpoint_running && !timeout_changed && !wayland_changed && !virtual_desktop_changed {
            *self.unavailable.lock().await = None;
            return Ok(());
        }
        *self.unavailable.lock().await = None;
        let inputs = self.saved_launch_inputs();
        let Some(inputs) = inputs else {
            return Ok(());
        };
        if endpoint_running && (timeout_changed || wayland_changed || virtual_desktop_changed) {
            // Rebuilding only the helper updates its timeout, Wayland or
            // virtual-desktop environment while keeping the loopback MCP
            // endpoint alive on the same port for already-running Agent sessions.
            self.service.shutdown_engine().await;
            *self.helper.lock().await = None;
            self.start_engine(inputs.sidecar_command).await;
            return Ok(());
        }
        self.start(inputs.sidecar_command, inputs.headless).await
    }

    /// Dispatches a direct human mouse click inside the active desktop window.
    pub async fn user_click(
        &self,
        session_id: Option<&vibex_core::ComputerSessionId>,
        x: f64,
        y: f64,
        button: &str,
        click_count: u32,
    ) -> VibexResult<()> {
        self.service
            .user_click(session_id, x, y, button, click_count)
            .await
            .map_err(VibexError::from)
    }

    /// Dispatches a direct human scroll wheel event inside the active desktop window.
    pub async fn user_scroll(
        &self,
        session_id: Option<&vibex_core::ComputerSessionId>,
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
    ) -> VibexResult<()> {
        self.service
            .user_scroll(session_id, x, y, delta_x, delta_y)
            .await
            .map_err(VibexError::from)
    }

    /// Dispatches direct human typed text inside the active desktop window.
    pub async fn user_type_text(
        &self,
        session_id: Option<&vibex_core::ComputerSessionId>,
        text: String,
    ) -> VibexResult<()> {
        self.service
            .user_type_text(session_id, text)
            .await
            .map_err(VibexError::from)
    }

    /// Dispatches a direct human key or shortcut press inside the active desktop window.
    pub async fn user_press_key(
        &self,
        session_id: Option<&vibex_core::ComputerSessionId>,
        key: String,
        modifiers: Vec<String>,
    ) -> VibexResult<()> {
        self.service
            .user_press_key(session_id, key, modifiers)
            .await
            .map_err(VibexError::from)
    }

    /// Whether this session has native Wayland windows the driver can only see
    /// with its experimental backend.
    ///
    /// Only on Wayland, and measured once per driver check: the measurement
    /// starts a short-lived probe daemon, so it is cached rather than repeated
    /// for every settings render.
    pub async fn detect_wayland_windows(
        &self,
    ) -> Option<vibex_computer::driver::WaylandWindowDetection> {
        if vibex_computer::driver::detect_platform() != vibex_core::ComputerPlatform::LinuxWayland {
            return None;
        }
        if let Some(measured) = *self.wayland_detection.lock().await {
            return Some(measured);
        }
        let driver = vibex_computer::CuaDriverCli::discover()?;
        let measured = driver.detect_wayland_windows().await.ok()?;
        *self.wayland_detection.lock().await = Some(measured);
        Some(measured)
    }

    /// Drops the cached Wayland measurement so the next look takes a fresh one.
    ///
    /// The measurement is a snapshot of the desktop — a window that opened
    /// since the last look has to be able to change the answer — so the Check
    /// again action drops it rather than serving the previous minute's session.
    pub async fn forget_wayland_detection(&self) {
        *self.wayland_detection.lock().await = None;
        self.service.invalidate_availability_cache();
    }

    /// Resolves the Wayland backend value for this host and records it.
    ///
    /// The order of precedence is the user's own, and only then the machine's:
    ///
    /// 1. the environment variable, which is how someone exports the opt-in by
    ///    hand and which a runtime with no settings page uses;
    /// 2. the settings value, when the settings page stored one;
    /// 3. the measurement — native Wayland windows the driver cannot otherwise
    ///    see turn the backend on by themselves, because a session full of
    ///    invisible windows is not a setting a reader should have to find.
    ///
    /// The answer is stored on the way through: the capability statement the
    /// settings show has to describe the helper that was actually started, not
    /// an environment variable nobody set. An `None` on the way in therefore
    /// means "decide automatically", and any concrete value means the reader
    /// already decided.
    async fn resolve_wayland_opt_in(
        &self,
        settings: &mut vibex_computer::service::ComputerRuntimeSettings,
    ) -> bool {
        let configured_by_environment =
            std::env::var_os(vibex_core::ComputerPlatform::wayland_opt_in_variable()).is_some();
        let measured = if configured_by_environment || settings.wayland_opt_in.is_some() {
            None
        } else {
            // Only measured when it can matter: the probe starts a daemon, and
            // a decision the reader already made must not pay for it.
            self.detect_wayland_windows().await
        };
        let resolved =
            resolve_wayland_decision(configured_by_environment, settings.wayland_opt_in, measured);
        settings.wayland_opt_in = Some(resolved);
        *self.wayland_opt_in.lock().await = Some(resolved);
        resolved
    }

    /// Probes the desktop driver and remembers what it found.
    ///
    /// Read-only: it looks for the executable and asks the engine for its
    /// version. Nothing is installed and the desktop is not touched.
    pub async fn detect_driver(&self) -> DriverState {
        self.service.invalidate_availability_cache();
        let state = match vibex_computer::CuaDriverCli::discover() {
            Some(driver) => {
                // The driver's own probe is what tells a driver apart from a
                // file with the right name, and it reports the version the
                // settings show. Read-only: no daemon, no desktop, no prompt.
                match driver.probe().await {
                    Ok(probe) => DriverState::Installed {
                        path: driver.executable().to_path_buf(),
                        version: probe.engine.or_else(|| {
                            probe.tool_surface.map(|surface| {
                                format!(
                                    "{} tools",
                                    surface.split(',').filter(|name| !name.is_empty()).count()
                                )
                            })
                        }),
                        responsive: true,
                    },
                    Err(_) => DriverState::Installed {
                        path: driver.executable().to_path_buf(),
                        version: None,
                        responsive: false,
                    },
                }
            }
            None => DriverState::Missing,
        };
        *self.driver.lock().await = state.clone();
        state
    }

    /// Queries `cua-driver check-update --json` for the currently installed
    /// driver, returning `None` when missing, offline, or unsupported.
    pub async fn check_driver_update(
        &self,
        force_refresh: bool,
    ) -> Option<vibex_computer::driver::DriverUpdateInfo> {
        let driver = vibex_computer::CuaDriverCli::discover()?;
        driver.check_update(force_refresh).await
    }

    /// The driver state as last probed.
    pub async fn driver_state(&self) -> DriverState {
        self.driver.lock().await.clone()
    }

    fn driver_rollback_record_path(&self) -> PathBuf {
        self.home_dir.join("computer-driver-rollback.json")
    }

    fn read_saved_rollback_version(&self) -> Option<String> {
        read_saved_rollback_version_at(&self.driver_rollback_record_path())
    }

    fn write_saved_rollback_version(&self, version: &str) {
        if !is_valid_driver_version(version) {
            return;
        }
        let _ = write_saved_rollback_version_at(&self.driver_rollback_record_path(), version);
    }

    /// Resolves the version a one-click rollback should install, mirroring
    /// managed Agent rollback semantics:
    ///
    /// * If the currently installed `cua-driver` is newer than Vibex's verified
    ///   pin (`PINNED_CUA_DRIVER_VERSION`), rolling back restores the verified
    ///   pin.
    /// * Otherwise, if a distinct pre-upgrade version was recorded on disk,
    ///   rolling back restores that recorded previous version.
    pub async fn driver_rollback_target(&self) -> Option<String> {
        let current = match self.driver.lock().await.clone() {
            DriverState::Installed {
                version,
                responsive: true,
                ..
            } => version.as_deref().and_then(format_version_triple),
            _ => None,
        };
        let saved = self.read_saved_rollback_version();
        resolve_driver_rollback_target(
            current.as_deref(),
            vibex_computer::PINNED_CUA_DRIVER_VERSION,
            saved.as_deref(),
        )
    }

    /// Installs Vibex's verified pinned desktop driver release on an explicit
    /// user action.
    ///
    /// This is the one place the product runs a vendor installer, and it is
    /// deliberately narrow: the user pressed Install, the command is a fixed
    /// documented script for this platform pinned to
    /// [`vibex_computer::PINNED_CUA_DRIVER_VERSION`] (never a model-supplied
    /// string), and the outcome — including the installer's own output — is
    /// reported back to the settings. Nothing installs on its own.
    pub async fn install_driver(self: &Arc<Self>) -> DriverState {
        self.install_driver_version(vibex_computer::PINNED_CUA_DRIVER_VERSION)
            .await
    }

    /// Installs a specific `cua-driver` release (used for fresh pinned
    /// installs, aligning to Vibex's verified pin, and explicit rollbacks).
    pub async fn install_driver_version(self: &Arc<Self>, version: &str) -> DriverState {
        if !is_valid_driver_version(version) {
            let state = DriverState::InstallFailed {
                detail: format!("invalid cua-driver version `{version}`"),
            };
            *self.driver.lock().await = state.clone();
            return state;
        }
        if matches!(*self.driver.lock().await, DriverState::Installing) {
            return DriverState::Installing;
        }
        let previous_version = match self.driver.lock().await.clone() {
            DriverState::Installed {
                version: Some(raw),
                responsive: true,
                ..
            } => format_version_triple(&raw),
            _ => None,
        };
        *self.driver.lock().await = DriverState::Installing;
        let endpoint_was_running = self.endpoint_url.lock().await.is_some();

        self.service.shutdown_engine().await;
        *self.helper.lock().await = None;

        if let Some(existing_driver) = vibex_computer::CuaDriverCli::discover() {
            existing_driver.stop_daemon_best_effort().await;
        }

        let platform = vibex_computer::driver::detect_platform();
        let command = match driver_install_pinned_command(platform, version) {
            Some(command) => command,
            None => {
                if endpoint_was_running && let Some(inputs) = self.saved_launch_inputs() {
                    self.start_engine(inputs.sidecar_command).await;
                }
                let state = DriverState::InstallFailed {
                    detail: format!(
                        "there is no documented driver installer for {}",
                        platform.as_str()
                    ),
                };
                *self.driver.lock().await = state.clone();
                return state;
            }
        };

        let state = match run_driver_command(&command).await {
            Ok(()) => {
                if let Some(prev) = previous_version.as_deref()
                    && prev != version
                {
                    self.write_saved_rollback_version(prev);
                }
                self.finalize_driver_after_install().await
            }
            Err(detail) => {
                if endpoint_was_running && let Some(inputs) = self.saved_launch_inputs() {
                    self.start_engine(inputs.sidecar_command).await;
                }
                DriverState::InstallFailed { detail }
            }
        };
        *self.driver.lock().await = state.clone();
        state
    }

    /// Rolls back `cua-driver` to Vibex's verified pinned version (or the
    /// recorded pre-upgrade version when already on the pinned release).
    pub async fn rollback_driver(self: &Arc<Self>) -> DriverState {
        let Some(target) = self.driver_rollback_target().await else {
            return self.driver_state().await;
        };
        self.install_driver_version(&target).await
    }

    /// Upgrades an already-installed `cua-driver` to the latest release on an
    /// explicit user action.
    ///
    /// Stops any active helper and background daemon first so Windows binary
    /// locks and stale Linux/macOS daemons do not survive the swap, records
    /// the prior version for rollback, prefers the driver's built-in
    /// `cua-driver update --apply`, and falls back cleanly to the canonical
    /// platform installer if `update --apply` fails or is missing. When the
    /// computer-use endpoint is already running, restarts the helper live so
    /// the upgraded driver takes effect without restarting Vibex.
    pub async fn upgrade_driver(self: &Arc<Self>) -> DriverState {
        if matches!(*self.driver.lock().await, DriverState::Installing) {
            return DriverState::Installing;
        }
        let previous_version = match self.driver.lock().await.clone() {
            DriverState::Installed {
                version: Some(raw),
                responsive: true,
                ..
            } => format_version_triple(&raw),
            _ => None,
        };
        *self.driver.lock().await = DriverState::Installing;
        let endpoint_was_running = self.endpoint_url.lock().await.is_some();

        // Release any managed helper and stop lingering daemon processes before
        // replacing the binary on disk.
        self.service.shutdown_engine().await;
        *self.helper.lock().await = None;

        let existing_driver = vibex_computer::CuaDriverCli::discover();
        if let Some(driver) = &existing_driver {
            driver.stop_daemon_best_effort().await;
        }

        let platform = vibex_computer::driver::detect_platform();
        let upgrade_outcome = if let Some(driver) = &existing_driver {
            let cmd = driver_upgrade_command(driver.executable());
            match run_driver_command(&cmd).await {
                Ok(()) => Ok(()),
                Err(update_err) => match driver_install_command(platform) {
                    Some(fallback) => run_driver_command(&fallback)
                        .await
                        .map_err(|fallback_err| format!("{update_err}; {fallback_err}")),
                    None => Err(update_err),
                },
            }
        } else {
            match driver_install_command(platform) {
                Some(command) => run_driver_command(&command).await,
                None => Err(format!(
                    "there is no documented driver installer for {}",
                    platform.as_str()
                )),
            }
        };

        let state = match upgrade_outcome {
            Ok(()) => {
                let detected = self.finalize_driver_after_install().await;
                if let (
                    Some(prev),
                    DriverState::Installed {
                        version: Some(new_raw),
                        responsive: true,
                        ..
                    },
                ) = (previous_version.as_deref(), &detected)
                    && format_version_triple(new_raw).as_deref() != Some(prev)
                {
                    self.write_saved_rollback_version(prev);
                }
                detected
            }
            Err(detail) => {
                if endpoint_was_running && let Some(inputs) = self.saved_launch_inputs() {
                    self.start_engine(inputs.sidecar_command).await;
                }
                DriverState::InstallFailed { detail }
            }
        };
        *self.driver.lock().await = state.clone();
        state
    }

    async fn finalize_driver_after_install(self: &Arc<Self>) -> DriverState {
        let detected = self.detect_driver().await;
        match detected {
            DriverState::Installed {
                responsive: true, ..
            } => {
                if self.endpoint_url.lock().await.is_some()
                    && let Some(inputs) = self.saved_launch_inputs()
                {
                    self.service.shutdown_engine().await;
                    *self.helper.lock().await = None;
                    self.start_engine(inputs.sidecar_command).await;
                }
                detected
            }
            DriverState::Installed { .. } => DriverState::InstallFailed {
                detail: "the installer finished, but the driver it left behind does not \
                         answer"
                    .to_string(),
            },
            _ => DriverState::InstallFailed {
                detail: "the installer finished but no driver was found on this machine"
                    .to_string(),
            },
        }
    }
}

static ROLLBACK_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn write_saved_rollback_version_at(path: &Path, version: &str) -> std::io::Result<()> {
    if !is_valid_driver_version(version) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid driver rollback version",
        ));
    }
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "rollback record path must have a parent directory",
        )
    })?;
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent)?;
    }
    let record = DriverRollbackRecord {
        previous_version: version.to_string(),
    };
    let encoded =
        serde_json::to_vec_pretty(&record).map_err(|err| std::io::Error::other(err.to_string()))?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .unwrap_or(std::borrow::Cow::Borrowed("computer-driver-rollback.json"));
    let seq = ROLLBACK_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&temp_path)?;
    let write_and_rename = (|| -> std::io::Result<()> {
        file.write_all(&encoded)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if write_and_rename.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    write_and_rename
}

const MAX_DRIVER_ROLLBACK_RECORD_BYTES: usize = 64 * 1024;

fn read_saved_rollback_version_at(path: &Path) -> Option<String> {
    let bytes = crate::bounded_fs::read_regular_file_nofollow_bounded(
        path,
        MAX_DRIVER_ROLLBACK_RECORD_BYTES,
    )
    .ok()?;
    let record: DriverRollbackRecord = serde_json::from_slice(&bytes).ok()?;
    is_valid_driver_version(&record.previous_version).then_some(record.previous_version)
}

struct DriverProcessGroupGuard {
    child: AsyncGroupChild,
    #[cfg(unix)]
    pgid: Option<libc::pid_t>,
    disarmed: bool,
}

impl DriverProcessGroupGuard {
    fn new(child: AsyncGroupChild) -> Self {
        #[cfg(unix)]
        let pgid = child.id().and_then(|id| libc::pid_t::try_from(id).ok());
        Self {
            child,
            #[cfg(unix)]
            pgid,
            disarmed: false,
        }
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }

    async fn kill_and_reap(&mut self) {
        self.disarmed = true;
        let _ = tokio::time::timeout(DRIVER_INSTALL_REAP_TIMEOUT, self.child.kill()).await;
        let _ = tokio::time::timeout(DRIVER_INSTALL_REAP_TIMEOUT, self.child.wait()).await;

        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            let deadline = tokio::time::Instant::now() + DRIVER_INSTALL_REAP_TIMEOUT;
            while tokio::time::Instant::now() < deadline {
                // SAFETY: signal 0 only checks whether any process in `-pgid` still exists.
                let alive = unsafe { libc::kill(-pgid, 0) } == 0
                    || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                if !alive {
                    break;
                }
                tokio::time::sleep(DRIVER_INSTALL_REAP_POLL_INTERVAL).await;
            }
        }
    }
}

impl Drop for DriverProcessGroupGuard {
    fn drop(&mut self) {
        if !self.disarmed {
            let _ = self.child.start_kill();
        }
    }
}

struct StreamDrainHandle {
    task: Option<tokio::task::JoinHandle<()>>,
    captured: Arc<std::sync::Mutex<Vec<u8>>>,
}

impl StreamDrainHandle {
    fn spawn<R>(reader: Option<R>, max_bytes: usize) -> Self
    where
        R: tokio::io::AsyncRead + Unpin + Send + 'static,
    {
        let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
        let task = reader.map(|reader| {
            let captured_clone = Arc::clone(&captured);
            tokio::spawn(drain_stream_bounded(reader, captured_clone, max_bytes))
        });
        Self { task, captured }
    }

    async fn finish_with_grace(&mut self, grace: Duration) -> Vec<u8> {
        if let Some(mut task) = self.task.take()
            && tokio::time::timeout(grace, &mut task).await.is_err()
        {
            task.abort();
            let _ = task.await;
        }
        std::mem::take(
            &mut *self
                .captured
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        )
    }

    async fn abort_and_wait(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }
}

impl Drop for StreamDrainHandle {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

async fn drain_stream_bounded<R>(
    mut reader: R,
    captured: Arc<std::sync::Mutex<Vec<u8>>>,
    max_bytes: usize,
) where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut chunk = [0_u8; 8 * 1024];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => {
                let mut output = captured
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let remaining = max_bytes.saturating_sub(output.len());
                if remaining > 0 {
                    output.extend_from_slice(&chunk[..read.min(remaining)]);
                }
            }
        }
    }
}

fn format_driver_timeout(timeout: Duration) -> String {
    if timeout.as_secs() > 0 && timeout.subsec_nanos() == 0 {
        format!("the installer did not finish within {}s", timeout.as_secs())
    } else {
        format!(
            "the installer did not finish within {}ms",
            timeout.as_millis()
        )
    }
}

async fn run_driver_command(command: &DriverInstallCommand) -> Result<(), String> {
    run_driver_command_with_timeout(command, Duration::from_secs(DRIVER_INSTALL_TIMEOUT_SECS)).await
}

async fn run_driver_command_with_timeout(
    command: &DriverInstallCommand,
    timeout: Duration,
) -> Result<(), String> {
    let mut installer = tokio::process::Command::new(&command.program);
    installer
        .args(&command.args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in &command.env {
        installer.env(key, value);
    }
    // The vendor script downloads and installs a host binary, so the mount
    // it would otherwise inherit is not part of the install: the packages
    // and the `python` it may use are the machine's own.
    vibex_core::process_environment::sanitize_inherited_appimage_environment(
        installer.as_std_mut(),
    );
    // The installer is a console program and Vibex is a GUI one, so without
    // this the whole install — minutes of it — runs behind a black window
    // on the reader's desktop.
    vibex_core::process_environment::apply_windows_no_window(installer.as_std_mut());
    let runtime_handle = tokio::runtime::Handle::try_current().ok();
    let child = vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        let _runtime_guard = runtime_handle.as_ref().map(tokio::runtime::Handle::enter);
        vibex_core::process_environment::attach_parent_death_signal(installer.as_std_mut());
        let mut process_group = installer.group();
        #[cfg(windows)]
        process_group.creation_flags(vibex_core::process_environment::WINDOWS_CREATE_NO_WINDOW);
        process_group.kill_on_drop(true).spawn()
    })
    .map_err(|error| error.to_string())?;

    let mut guard = DriverProcessGroupGuard::new(child);
    let mut stdout_drain = StreamDrainHandle::spawn(
        guard.child.inner().stdout.take(),
        DRIVER_INSTALL_MAX_OUTPUT_BYTES,
    );
    let mut stderr_drain = StreamDrainHandle::spawn(
        guard.child.inner().stderr.take(),
        DRIVER_INSTALL_MAX_OUTPUT_BYTES,
    );

    match tokio::time::timeout(timeout, guard.child.wait()).await {
        Ok(Ok(status)) => {
            guard.disarm();
            let (stdout, stderr) = tokio::join!(
                stdout_drain.finish_with_grace(DRIVER_INSTALL_PIPE_DRAIN_GRACE),
                stderr_drain.finish_with_grace(DRIVER_INSTALL_PIPE_DRAIN_GRACE),
            );
            if status.success() {
                Ok(())
            } else {
                Err(bounded_output(&stderr, &stdout))
            }
        }
        Ok(Err(error)) => {
            guard.kill_and_reap().await;
            tokio::join!(stdout_drain.abort_and_wait(), stderr_drain.abort_and_wait());
            Err(error.to_string())
        }
        Err(_) => {
            guard.kill_and_reap().await;
            tokio::join!(stdout_drain.abort_and_wait(), stderr_drain.abort_and_wait());
            Err(format_driver_timeout(timeout))
        }
    }
}

/// Builds the fixed in-place self-upgrade command (`cua-driver update --apply`)
/// for an already-discovered driver binary.
pub fn driver_upgrade_command(driver_executable: &std::path::Path) -> DriverInstallCommand {
    DriverInstallCommand {
        program: driver_executable.to_string_lossy().to_string(),
        args: vec!["update".to_string(), "--apply".to_string()],
        env: Vec::new(),
    }
}

/// How long the vendor installer may take.
const DRIVER_INSTALL_TIMEOUT_SECS: u64 = 600;
/// Maximum bytes buffered per stream while draining installer stdout/stderr.
const DRIVER_INSTALL_MAX_OUTPUT_BYTES: usize = 64 * 1024;
/// Post-exit grace period for stdout/stderr readers in case a grandchild holds a pipe open.
const DRIVER_INSTALL_PIPE_DRAIN_GRACE: Duration = Duration::from_millis(500);
/// Maximum time spent reaping a killed installer process group.
const DRIVER_INSTALL_REAP_TIMEOUT: Duration = Duration::from_secs(2);
/// Polling interval when verifying that a killed Unix process group has exited.
#[cfg(unix)]
const DRIVER_INSTALL_REAP_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The fixed installer for one platform.
///
/// A value rather than a string built at the call site: the settings show this
/// command before it runs, and a model must never be able to influence it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverInstallCommand {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriverRollbackRecord {
    previous_version: String,
}

fn format_version_triple(raw: &str) -> Option<String> {
    let (major, minor, patch) = vibex_computer::parse_version_triple(raw)?;
    Some(format!("{major}.{minor}.{patch}"))
}

fn is_valid_driver_version(version: &str) -> bool {
    let trimmed = version.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 64
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
        && vibex_computer::parse_version_triple(trimmed).is_some()
}

fn resolve_driver_rollback_target(
    current_version: Option<&str>,
    pinned_version: &str,
    saved_previous_version: Option<&str>,
) -> Option<String> {
    let current = current_version?;
    let current_triple = vibex_computer::parse_version_triple(current)?;
    let pinned_triple = vibex_computer::parse_version_triple(pinned_version)?;
    if current_triple > pinned_triple {
        return Some(pinned_version.to_string());
    }
    saved_previous_version
        .filter(|prev| is_valid_driver_version(prev) && *prev != current)
        .map(str::to_string)
}

/// Builds a pinned installer invocation for an exact `cua-driver` release via
/// the vendor installer's documented `CUA_DRIVER_RS_VERSION` environment override.
pub fn driver_install_pinned_command(
    platform: ComputerPlatform,
    version: &str,
) -> Option<DriverInstallCommand> {
    if !is_valid_driver_version(version) {
        return None;
    }
    let version = version.trim().to_string();
    match platform {
        ComputerPlatform::Macos | ComputerPlatform::LinuxX11 | ComputerPlatform::LinuxWayland => {
            Some(DriverInstallCommand {
                program: "/bin/bash".to_string(),
                args: vec![
                    "-c".to_string(),
                    "curl -fsSL https://cua.ai/driver/install.sh | /bin/bash".to_string(),
                ],
                env: vec![
                    ("CUA_DRIVER_RS_VERSION".to_string(), version),
                    ("CUA_DRIVER_NO_CONNECT".to_string(), "1".to_string()),
                    ("CUA_DRIVER_NO_TEST".to_string(), "1".to_string()),
                ],
            })
        }
        ComputerPlatform::Windows => Some(DriverInstallCommand {
            program: "powershell".to_string(),
            args: vec![
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-Command".to_string(),
                "irm https://cua.ai/driver/install.ps1 | iex".to_string(),
            ],
            env: vec![("CUA_DRIVER_RS_VERSION".to_string(), version)],
        }),
        ComputerPlatform::Unknown => None,
    }
}

/// The documented installer for this platform, when there is one.
pub fn driver_install_command(platform: ComputerPlatform) -> Option<DriverInstallCommand> {
    match platform {
        ComputerPlatform::Macos | ComputerPlatform::LinuxX11 | ComputerPlatform::LinuxWayland => {
            Some(DriverInstallCommand {
                program: "/bin/sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "curl -fsSL https://cua.ai/driver/install.sh | /bin/sh".to_string(),
                ],
                env: Vec::new(),
            })
        }
        ComputerPlatform::Windows => Some(DriverInstallCommand {
            program: "powershell".to_string(),
            args: vec![
                "-NoProfile".to_string(),
                // The installer reaches us as text piped into `iex`, which no
                // execution policy governs, but the vendor script then saves
                // its helper module to a temp file and imports it — and every
                // policy governs that. Windows PowerShell on a client defaults
                // to Restricted, so without this the install dies inside the
                // vendor's own `Import-Module` as UnauthorizedAccess while
                // Linux and macOS have no such gate. Bypass lasts for this
                // process only: nothing is written to the machine's policy,
                // and the Install press is the same consent either way.
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-Command".to_string(),
                "irm https://cua.ai/driver/install.ps1 | iex".to_string(),
            ],
            env: Vec::new(),
        }),
        ComputerPlatform::Unknown => None,
    }
}

fn bounded_output(stderr: &[u8], stdout: &[u8]) -> String {
    let text = if stderr.is_empty() { stdout } else { stderr };
    let text = String::from_utf8_lossy(text);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "the installer reported no output".to_string();
    }
    let bounded: String = trimmed.chars().take(400).collect();
    bounded
}

/// Wraps the helper so the service can hold it as an engine while the runtime
/// keeps the lifecycle handle.
struct HelperEngineHandle(Arc<HelperEngine>);

impl std::fmt::Debug for HelperEngineHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("HelperEngineHandle").finish()
    }
}

#[async_trait]
impl vibex_computer::ComputerEngine for HelperEngineHandle {
    async fn probe(&self) -> vibex_computer::ComputerResult<vibex_computer::EngineProbe> {
        self.0.probe().await
    }

    async fn list_apps(&self) -> vibex_computer::ComputerResult<Vec<ComputerApplication>> {
        self.0.list_apps().await
    }

    async fn get_app_state(
        &self,
        request: vibex_computer::EngineStateRequest,
    ) -> vibex_computer::ComputerResult<vibex_computer::EngineAppState> {
        self.0.get_app_state(request).await
    }

    async fn click(
        &self,
        request: vibex_computer::EngineClick,
    ) -> vibex_computer::ComputerResult<vibex_computer::EngineActionResult> {
        self.0.click(request).await
    }

    async fn type_text(
        &self,
        request: vibex_computer::EngineTypeText,
    ) -> vibex_computer::ComputerResult<vibex_computer::EngineActionResult> {
        self.0.type_text(request).await
    }

    async fn set_value(
        &self,
        request: vibex_computer::EngineSetValue,
    ) -> vibex_computer::ComputerResult<vibex_computer::EngineActionResult> {
        self.0.set_value(request).await
    }

    async fn press_key(
        &self,
        request: vibex_computer::EnginePressKey,
    ) -> vibex_computer::ComputerResult<vibex_computer::EngineActionResult> {
        self.0.press_key(request).await
    }

    async fn scroll(
        &self,
        request: vibex_computer::EngineScroll,
    ) -> vibex_computer::ComputerResult<vibex_computer::EngineActionResult> {
        self.0.scroll(request).await
    }

    async fn screenshot(
        &self,
        app_id: Option<&str>,
        window_id: Option<&str>,
    ) -> vibex_computer::ComputerResult<Option<vibex_core::ComputerScreenshot>> {
        self.0.screenshot(app_id, window_id).await
    }

    async fn release_all_keys(&self) -> vibex_computer::ComputerResult<()> {
        self.0.release_all_keys().await
    }

    async fn user_activity_age_ms(&self) -> vibex_computer::ComputerResult<Option<i64>> {
        self.0.user_activity_age_ms().await
    }

    async fn launch_app(
        &self,
        app_id: &str,
    ) -> vibex_computer::ComputerResult<ComputerApplication> {
        self.0.launch_app(app_id).await
    }

    async fn kill_app(&self, app_id: &str) -> vibex_computer::ComputerResult<()> {
        self.0.kill_app(app_id).await
    }

    async fn capabilities(&self) -> vibex_computer::EngineCapabilities {
        self.0.capabilities().await
    }

    async fn drag(
        &self,
        request: vibex_computer::EngineDrag,
    ) -> vibex_computer::ComputerResult<vibex_computer::EngineActionResult> {
        self.0.drag(request).await
    }

    async fn zoom_region(
        &self,
        request: vibex_computer::EngineZoomRequest,
    ) -> vibex_computer::ComputerResult<Option<vibex_core::ComputerScreenshot>> {
        self.0.zoom_region(request).await
    }

    async fn observe_diff(
        &self,
        request: vibex_computer::EngineDiffRequest,
    ) -> vibex_computer::ComputerResult<vibex_computer::EngineDiffObservation> {
        self.0.observe_diff(request).await
    }

    async fn cursor_position(&self) -> vibex_computer::ComputerResult<Option<(f64, f64)>> {
        self.0.cursor_position().await
    }

    async fn ax_hit_test(
        &self,
        point: (f64, f64),
    ) -> vibex_computer::ComputerResult<vibex_computer::EngineCursorHit> {
        self.0.ax_hit_test(point).await
    }

    async fn set_agent_cursor(
        &self,
        command: vibex_computer::EngineAgentCursorCommand,
    ) -> vibex_computer::ComputerResult<()> {
        self.0.set_agent_cursor(command).await
    }

    async fn verify_state(
        &self,
        request: vibex_computer::EngineVerifyRequest,
    ) -> vibex_computer::ComputerResult<vibex_computer::EngineVerifyResult> {
        self.0.verify_state(request).await
    }
}

/// Adapts [`ComputerRuntime`] to the computer crate's MCP host seam.
pub struct RuntimeComputerHost {
    runtime: Arc<ComputerRuntime>,
}

impl std::fmt::Debug for RuntimeComputerHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("RuntimeComputerHost").finish()
    }
}

/// The permission category an approval card is filed under.
///
/// Existing categories are reused rather than extended: a new risk variant
/// would force edits to the exhaustive risk-label matches on desktop and
/// mobile for no gain. The mapping is by *kind of consequence*, which is what
/// the label matches read.
fn risk_category(risk: ComputerRiskClass) -> PermissionRiskCategory {
    match risk {
        ComputerRiskClass::ClipboardRead => PermissionRiskCategory::FileReadSensitive,
        ComputerRiskClass::ClipboardWrite => PermissionRiskCategory::FileWrite,
        ComputerRiskClass::FileDeletionOrShare => PermissionRiskCategory::FileDeleteOrMove,
        ComputerRiskClass::DestructiveClick
        | ComputerRiskClass::ForegroundEscalation
        | ComputerRiskClass::KillApp
        | ComputerRiskClass::LaunchApp
        | ComputerRiskClass::ConcurrentUserActivity
        | ComputerRiskClass::CredentialTarget
        | ComputerRiskClass::SelfTarget => PermissionRiskCategory::Command,
        ComputerRiskClass::Ordinary => PermissionRiskCategory::CustomTool,
    }
}

#[async_trait]
impl ComputerMcpHost for RuntimeComputerHost {
    async fn resolve_token(&self, token: &str) -> Option<ComputerMcpSession> {
        let session_id = verify_session_token(self.runtime.capability_token(), token)?;
        let agent_session_id = VibexSessionId::parse(session_id.clone()).ok()?;
        // The Agent session must still exist: a revoked or deleted session must
        // not keep a live desktop credential.
        let session = self
            .runtime
            .agent
            .manager()
            .get_session(&agent_session_id)
            .await
            .ok()?;
        let tier = ComputerRuntime::tool_tier_for_agent(session.agent_id.as_str());
        let computer_session_id = self
            .runtime
            .service
            .ensure_session(
                ComputerSessionKey::Agent(agent_session_id.clone()),
                Some(session.workspace_id.clone()),
                tier,
            )
            .await
            .ok()?;
        self.runtime
            .remember_owner(
                &computer_session_id,
                Some(agent_session_id.clone()),
                Some(session.workspace_id.clone()),
            )
            .await;
        // Every authenticated call is proof the controlling client is alive.
        self.runtime.service.note_client_heartbeat();
        Some(ComputerMcpSession {
            session_id: computer_session_id,
            agent_session_id: Some(agent_session_id),
            workspace_id: Some(session.workspace_id),
            tier,
            agent_label: session.agent_id.to_string(),
        })
    }

    async fn request_permission(
        &self,
        session: &ComputerMcpSession,
        request: &ComputerApprovalRequest,
    ) -> ComputerPermissionDecision {
        let Some(agent_session_id) = session.agent_session_id.clone() else {
            return ComputerPermissionDecision::Deny;
        };
        // The survey of what the user is approving: the canonical application,
        // the action class and the reason. The screenshot, when there is one,
        // is attached as a detail the client can render — it is never stored.
        let mut details = vec![
            PermissionActionDetail {
                label: "Application".to_string(),
                value: request.target.label(),
            },
            PermissionActionDetail {
                label: "Risk".to_string(),
                value: request
                    .classes
                    .iter()
                    .map(|class| class.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            },
            PermissionActionDetail {
                label: "Why".to_string(),
                value: request.reason.clone(),
            },
            PermissionActionDetail {
                label: "Agent".to_string(),
                value: session.agent_label.clone(),
            },
        ];
        if request.screenshot.is_some() {
            details.push(PermissionActionDetail {
                label: "Preview".to_string(),
                value: "A screenshot of the target window is shown in the computer panel."
                    .to_string(),
            });
        }
        let requested_at_ms = unix_timestamp_ms();
        let can_remember = request.granularity == vibex_core::ComputerApprovalGranularity::Session;
        let permission = PermissionRequest {
            id: RequestId::new(),
            session_id: agent_session_id.clone(),
            project_id: None,
            workspace_id: session.workspace_id.clone(),
            provider_request_id: None,
            risk_category: risk_category(request.risk),
            title: request.title.clone(),
            details,
            allowed_responses: if can_remember {
                vec![
                    PermissionResponseKind::Approve,
                    PermissionResponseKind::Deny,
                    PermissionResponseKind::AlwaysAllowForSession,
                ]
            } else {
                // A destructive action, a clipboard read or a foreground
                // takeover is never offered "always allow": each one is a fresh
                // decision, and offering to remember it is the decision the
                // user cannot make safely under time pressure.
                vec![
                    PermissionResponseKind::Approve,
                    PermissionResponseKind::Deny,
                ]
            },
            response_options: Vec::new(),
            status: PermissionRequestStatus::Pending,
            requested_at_ms,
            expires_at_ms: Some(requested_at_ms + COMPUTER_APPROVAL_TTL_MS),
        };
        if let Err(error) = self
            .runtime
            .agent
            .manager()
            .record_permission_request(permission.clone())
            .await
        {
            tracing::warn!(
                target: "vibex_computer",
                code = %error.code,
                "failed to record a computer-use approval request"
            );
            return ComputerPermissionDecision::Deny;
        }
        let database_path = self.runtime.agent.manager().database_path().to_path_buf();
        let approval_epoch = self.runtime.service.approval_epoch();
        let deadline = requested_at_ms + COMPUTER_APPROVAL_TTL_MS;
        loop {
            tokio::time::sleep(Duration::from_millis(COMPUTER_APPROVAL_POLL_MS)).await;
            // An emergency stop or a disconnect voids the question: the answer
            // would arrive too late to describe the same situation.
            if self.runtime.service.approval_epoch() != approval_epoch {
                tracing::info!(
                    target: "vibex_computer",
                    "a computer-use approval card was withdrawn because the session changed state"
                );
                return ComputerPermissionDecision::Deny;
            }
            let resolved = tokio::task::spawn_blocking({
                let database_path = database_path.clone();
                let request_id = permission.id.clone();
                move || {
                    let connection = vibex_db::open_database(&database_path).ok()?;
                    PermissionRepository::get_request(&connection, &request_id).ok()?
                }
            })
            .await
            .ok()
            .flatten();
            match resolved.map(|stored| stored.status) {
                Some(PermissionRequestStatus::Approved) => {
                    return match self.runtime.last_always_allow(&permission.id).await {
                        true => ComputerPermissionDecision::AlwaysAllow,
                        false => ComputerPermissionDecision::Approve,
                    };
                }
                Some(PermissionRequestStatus::Denied) | Some(PermissionRequestStatus::Expired) => {
                    return ComputerPermissionDecision::Deny;
                }
                _ => {}
            }
            if unix_timestamp_ms() >= deadline {
                tracing::info!(
                    target: "vibex_computer",
                    "a computer-use approval card expired unanswered; denying"
                );
                return ComputerPermissionDecision::Deny;
            }
        }
    }

    async fn report(&self, _session: &ComputerMcpSession, event: &str, payload: Value) {
        tracing::debug!(
            target: "vibex_computer",
            event,
            payload = %payload,
            "computer MCP host event"
        );
    }
}

impl ComputerRuntime {
    /// Reads back whether the approval was recorded as "always allow".
    ///
    /// The permission row keeps the full resolution JSON but the repository has
    /// no accessor for it, and the computer layer is the only consumer that
    /// needs to tell a one-off approval from a session grant.
    async fn last_always_allow(&self, request_id: &RequestId) -> bool {
        let database_path = self.agent.manager().database_path().to_path_buf();
        let request_id = request_id.clone();
        tokio::task::spawn_blocking(move || {
            let Ok(connection) = vibex_db::open_database(&database_path) else {
                return false;
            };
            let Ok(mut statement) = connection
                .prepare("SELECT resolution_json FROM permission_requests WHERE request_id = ?1")
            else {
                return false;
            };
            let Ok(value) =
                statement.query_row([request_id.as_str()], |row| row.get::<_, Option<String>>(0))
            else {
                return false;
            };
            value.is_some_and(|json| json.contains("always_allow"))
        })
        .await
        .unwrap_or(false)
    }

    /// The live frame channel for the panel, ensuring the session exists.
    pub async fn subscribe_frames(
        &self,
        workspace_id: Option<WorkspaceId>,
        tier: ComputerToolTier,
    ) -> Option<(
        vibex_core::ComputerSessionId,
        tokio::sync::watch::Receiver<Option<vibex_core::ComputerFrame>>,
    )> {
        let session_id = self
            .service
            .ensure_session(ComputerSessionKey::Panel, workspace_id, tier)
            .await
            .ok()?;
        let frames = self.service.subscribe_frames(&session_id).await;
        Some((session_id, frames))
    }

    /// The live frame channel for a session that already exists.
    ///
    /// The panel attaches to the *Agent's* session when there is one: its own
    /// viewer session has no actions to show, while the Agent's carries the
    /// target, the ledger and the state the stop has to reach.
    pub async fn subscribe_session_frames(
        &self,
        session_id: &vibex_core::ComputerSessionId,
    ) -> tokio::sync::watch::Receiver<Option<vibex_core::ComputerFrame>> {
        self.service.subscribe_frames(session_id).await
    }

    /// The session one Agent session is driving, if it has one.
    pub async fn session_for_agent(
        &self,
        agent_session_id: &VibexSessionId,
    ) -> Option<vibex_core::ComputerSessionId> {
        self.service.session_for_agent(agent_session_id).await
    }

    /// The most recently started Agent session, if any Agent is driving.
    pub async fn latest_agent_session(&self) -> Option<vibex_core::ComputerSessionId> {
        self.service.latest_agent_session().await
    }

    /// The emergency stop, exposed for the panel.
    pub async fn stop(&self, reason: &str) -> VibexResult<()> {
        self.service.stop(reason).await.map_err(VibexError::from)
    }

    /// A human paused agent operations from the panel.
    pub async fn pause(
        &self,
        session_id: &vibex_core::ComputerSessionId,
        reason: &str,
    ) -> VibexResult<()> {
        self.service
            .pause(session_id, reason)
            .await
            .map_err(VibexError::from)
    }

    /// A human re-enabled computer use after a pause or a stop.
    pub async fn resume(&self, session_id: &vibex_core::ComputerSessionId) -> VibexResult<()> {
        self.service
            .resume(session_id)
            .await
            .map_err(VibexError::from)
    }

    /// Keeps the disconnect guard from firing while the panel is open.
    pub fn note_heartbeat(&self) {
        self.service.note_client_heartbeat();
    }

    /// The helper's state, for the panel's readiness row.
    pub async fn helper_state(&self) -> Option<HelperState> {
        match self.helper.lock().await.as_ref() {
            Some(helper) => Some(helper.state().await),
            None => None,
        }
    }
}

fn running_as_root() -> bool {
    #[cfg(unix)]
    {
        // SAFETY: `geteuid` takes no arguments, touches no memory and cannot
        // fail.
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spawn_policy_refuses_root_and_headless_macos() {
        assert_eq!(
            helper_spawn_policy(ComputerPlatform::LinuxX11, false, true, false),
            HelperSpawnPolicy::Spawn
        );
        // A headless Linux runtime with a desktop session is a supported
        // deployment; macOS is not, because of where the OS attaches grants.
        assert_eq!(
            helper_spawn_policy(ComputerPlatform::LinuxX11, true, true, false),
            HelperSpawnPolicy::Spawn
        );
        assert_eq!(
            helper_spawn_policy(ComputerPlatform::Macos, true, true, false),
            HelperSpawnPolicy::Refuse(ComputerUnavailableReason::PlatformUnsupported)
        );
        assert_eq!(
            helper_spawn_policy(ComputerPlatform::LinuxX11, false, true, true),
            HelperSpawnPolicy::Refuse(ComputerUnavailableReason::RunningAsRoot)
        );
        assert_eq!(
            helper_spawn_policy(ComputerPlatform::LinuxX11, false, false, false),
            HelperSpawnPolicy::Refuse(ComputerUnavailableReason::NoDesktopSession)
        );
    }

    #[test]
    fn the_delivery_matrix_is_honest_about_every_path() {
        // An Agent that receives no MCP server takes the CLI path.
        for agent in AGENTS_WITHOUT_MCP_DELIVERY {
            assert_eq!(
                ComputerRuntime::use_delivery_for(agent),
                ComputerUseDelivery::CliSkill
            );
        }
        // Codex carries its own feature; Vibex only probes it.
        assert_eq!(
            ComputerRuntime::use_delivery_for("codex"),
            ComputerUseDelivery::NativeAgentFeature
        );
        assert_eq!(
            ComputerRuntime::use_delivery_for("claude"),
            ComputerUseDelivery::McpTool
        );
    }

    #[test]
    fn only_confirmed_multimodal_agents_get_the_visual_tier() {
        assert_eq!(
            ComputerRuntime::tool_tier_for_agent("claude"),
            ComputerToolTier::Visual
        );
        assert_eq!(
            ComputerRuntime::tool_tier_for_agent("gemini"),
            ComputerToolTier::Visual
        );
        for agent in ["codex", "copilot", "cursor", "grok", "hermes", "pi"] {
            assert_eq!(
                ComputerRuntime::tool_tier_for_agent(agent),
                ComputerToolTier::Structured,
                "{agent} has not been confirmed to forward image content"
            );
        }
    }

    #[test]
    fn the_capability_matrix_covers_every_delivery_path_a_reader_can_meet() {
        let matrix = ComputerRuntime::capability_matrix();
        // The two rows that do not go through the runtime's policy are the ones
        // the UI exists to be honest about.
        assert!(
            matrix.iter().any(|(agent, delivery, tier)| agent == "pi"
                && *delivery == ComputerUseDelivery::CliSkill
                && *tier == ComputerToolTier::Structured),
            "the CLI path must appear in the matrix"
        );
        assert!(
            matrix.iter().any(|(agent, delivery, _)| agent == "codex"
                && *delivery == ComputerUseDelivery::NativeAgentFeature),
            "the native path must appear in the matrix and say it is not enforced here"
        );
        assert!(
            matrix
                .iter()
                .any(|(agent, delivery, tier)| agent == "claude"
                    && *delivery == ComputerUseDelivery::McpTool
                    && *tier == ComputerToolTier::Visual)
        );
        // Every row agrees with the per-Agent answers the rest of the product
        // uses; a matrix that disagreed with the runtime would be worse than
        // no matrix.
        for (agent, delivery, tier) in &matrix {
            assert_eq!(*delivery, ComputerRuntime::use_delivery_for(agent));
            assert_eq!(*tier, ComputerRuntime::tool_tier_for_agent(agent));
        }
    }

    #[test]
    fn the_installer_is_a_fixed_command_per_platform() {
        let macos =
            driver_install_command(ComputerPlatform::Macos).expect("macOS has an installer");
        assert_eq!(macos.program, "/bin/sh");
        assert!(macos.args.join(" ").contains("cua.ai/driver/install.sh"));
        let linux =
            driver_install_command(ComputerPlatform::LinuxX11).expect("Linux has an installer");
        assert_eq!(linux, macos);
        let windows =
            driver_install_command(ComputerPlatform::Windows).expect("Windows has an installer");
        assert_eq!(windows.program, "powershell");
        assert!(windows.args.join(" ").contains("cua.ai/driver/install.ps1"));
        // The vendor script imports a module it saves to disk, and the default
        // Restricted policy refuses exactly that; the lift is per process and
        // has to be on the command line, since the failure happens inside a
        // script we do not own.
        assert!(windows.args.join(" ").contains("-ExecutionPolicy Bypass"));
        assert!(driver_install_command(ComputerPlatform::Unknown).is_none());

        let upgrade = driver_upgrade_command(std::path::Path::new("/usr/local/bin/cua-driver"));
        assert_eq!(upgrade.program, "/usr/local/bin/cua-driver");
        assert_eq!(upgrade.args, vec!["update", "--apply"]);
    }

    #[test]
    fn a_driver_state_answers_whether_the_step_is_done() {
        let present = DriverState::Installed {
            path: PathBuf::from("/usr/bin/cua-driver"),
            version: Some("28 tools".to_string()),
            responsive: true,
        };
        assert!(present.is_installed() && present.is_present());
        // A file that does not answer is present but not usable, and the
        // settings send the reader to a different button for it.
        let silent = DriverState::Installed {
            path: PathBuf::from("/usr/bin/cua-driver"),
            version: None,
            responsive: false,
        };
        assert!(!silent.is_installed() && silent.is_present());
        assert!(!DriverState::Missing.is_installed() && !DriverState::Missing.is_present());
        assert!(!DriverState::Unknown.is_installed());
        assert!(!DriverState::Installing.is_installed());
        assert!(
            !DriverState::InstallFailed {
                detail: "no".to_string()
            }
            .is_installed()
        );
    }

    #[test]
    fn risk_categories_reuse_existing_labels() {
        assert_eq!(
            risk_category(ComputerRiskClass::DestructiveClick),
            PermissionRiskCategory::Command
        );
        assert_eq!(
            risk_category(ComputerRiskClass::ClipboardRead),
            PermissionRiskCategory::FileReadSensitive
        );
        assert_eq!(
            risk_category(ComputerRiskClass::FileDeletionOrShare),
            PermissionRiskCategory::FileDeleteOrMove
        );
    }

    #[test]
    fn audit_rows_carry_no_payload_beyond_the_redacted_summary() {
        let record = ComputerActionRecord {
            id: "action-1".to_string(),
            session_id: vibex_core::ComputerSessionId::new(),
            kind: vibex_core::ComputerActionKind::TypeText,
            summary: "entered 12 character(s) in Notes".to_string(),
            at_ms: 1,
            status: vibex_core::ComputerOperationStatus::Dispatched,
            verification: vibex_core::ComputerVerification::Unverified(
                vibex_core::ComputerUnverifiedReason::SyntheticInput,
            ),
            risk: ComputerRiskClass::Ordinary,
            target: Some("Notes (/usr/bin/notes)".to_string()),
            delivery_mode: Some(vibex_core::ComputerDeliveryMode::Background),
            execution_source: vibex_core::ComputerExecutionSource::Agent,
        };
        let row = ComputerRuntime::audit_record(&record, None, None);
        assert_eq!(row.kind, "type_text");
        assert_eq!(row.verification, "unverified(synthetic_input)");
        assert_eq!(row.delivery_mode.as_deref(), Some("background"));
        assert!(!row.summary.contains("hunter2"));
    }

    #[test]
    fn the_wayland_decision_is_the_readers_before_the_machines() {
        use vibex_computer::driver::WaylandWindowDetection;

        let native_windows = WaylandWindowDetection {
            configured_windows: 0,
            wayland_windows: 2,
            backend_available: true,
        };
        let only_x11 = WaylandWindowDetection {
            configured_windows: 3,
            wayland_windows: 3,
            backend_available: true,
        };
        let no_protocol = WaylandWindowDetection {
            configured_windows: 0,
            wayland_windows: 0,
            backend_available: false,
        };

        // The environment is the reader's own export and outranks everything.
        assert!(resolve_wayland_decision(true, Some(false), None));
        assert!(resolve_wayland_decision(true, None, Some(no_protocol)));

        // A stored decision is a decision: the measurement never overrides it.
        assert!(!resolve_wayland_decision(
            false,
            Some(false),
            Some(native_windows)
        ));
        assert!(resolve_wayland_decision(
            false,
            Some(true),
            Some(no_protocol)
        ));

        // Automatic follows the measurement.
        assert!(resolve_wayland_decision(false, None, Some(native_windows)));
        assert!(!resolve_wayland_decision(false, None, Some(only_x11)));
        assert!(!resolve_wayland_decision(false, None, Some(no_protocol)));
        // Nothing measured is not evidence of native windows.
        assert!(!resolve_wayland_decision(false, None, None));
    }

    #[test]
    fn driver_installer_applies_windows_no_window_kill_on_drop_and_pdeathsig() {
        let source = include_str!("computer.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("computer.rs test module boundary");
        assert!(production.contains("apply_windows_no_window"));
        assert!(production.contains(".kill_on_drop(true)"));
        assert!(production.contains("spawn_on_parent_death_signal_thread"));
        assert!(production.contains("attach_parent_death_signal"));
        assert!(!production.contains("installer.output()"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_driver_command_kills_and_reaps_grandchildren_on_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("grandchild.pid");
        let script = format!(
            "sleep 30 & pid=$!; printf '%s' \"$pid\" > \"{}.tmp\" && mv \"{}.tmp\" \"{}\"; wait",
            pid_file.display(),
            pid_file.display(),
            pid_file.display(),
        );
        let command = DriverInstallCommand {
            program: "/bin/sh".to_string(),
            args: vec!["-c".to_string(), script],
            env: Vec::new(),
        };

        let error = run_driver_command_with_timeout(&command, Duration::from_millis(350))
            .await
            .expect_err("timed-out installer must return an error");
        assert!(
            error.contains("did not finish within"),
            "unexpected timeout error: {error}"
        );

        let raw_pid = std::fs::read_to_string(&pid_file)
            .expect("shell should have recorded grandchild pid before timeout");
        let grandchild_pid: libc::pid_t = raw_pid
            .trim()
            .parse()
            .expect("recorded grandchild pid must be numeric");

        // Wait briefly in case the kernel is finishing teardown of the killed grandchild.
        let mut alive = true;
        for _ in 0..50 {
            // SAFETY: signal 0 only probes whether the grandchild PID still exists.
            let rc = unsafe { libc::kill(grandchild_pid, 0) };
            if rc != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if alive {
            // Ensure no stray sleep leaks if the assertion fails.
            unsafe {
                libc::kill(grandchild_pid, libc::SIGKILL);
            }
        }
        assert!(
            !alive,
            "grandchild process {grandchild_pid} should have been killed with its process group"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_driver_command_caps_large_stdout_and_stderr_cleanly() {
        let large_chunk = "A".repeat(1024);
        let script = format!(
            "i=0; while [ $i -lt 160 ]; do printf '%s' '{large_chunk}'; printf '%s' '{large_chunk}' >&2; i=$((i+1)); done; exit 1"
        );
        let command = DriverInstallCommand {
            program: "/bin/sh".to_string(),
            args: vec!["-c".to_string(), script],
            env: Vec::new(),
        };

        let error = run_driver_command_with_timeout(&command, Duration::from_secs(10))
            .await
            .expect_err("failing command must return an error");
        assert_eq!(error.chars().count(), 400);
        assert!(error.chars().all(|ch| ch == 'A'));
    }

    #[tokio::test]
    async fn drain_stream_bounded_caps_memory_while_draining_to_eof() {
        let payload = vec![b'z'; DRIVER_INSTALL_MAX_OUTPUT_BYTES * 3 + 123];
        let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
        drain_stream_bounded(
            std::io::Cursor::new(payload),
            Arc::clone(&captured),
            DRIVER_INSTALL_MAX_OUTPUT_BYTES,
        )
        .await;
        let stored = captured.lock().unwrap();
        assert_eq!(stored.len(), DRIVER_INSTALL_MAX_OUTPUT_BYTES);
        assert!(stored.iter().all(|&byte| byte == b'z'));
    }

    #[tokio::test]
    async fn stream_drain_handle_recovers_poisoned_capture_mutex() {
        let captured = Arc::new(std::sync::Mutex::new(b"seed:".to_vec()));
        let poison = Arc::clone(&captured);
        let _ = std::thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison captured buffer");
        })
        .join();
        assert!(captured.is_poisoned());

        drain_stream_bounded(std::io::Cursor::new(b"ok"), Arc::clone(&captured), 64).await;
        let mut handle = StreamDrainHandle {
            task: None,
            captured,
        };
        let drained = handle.finish_with_grace(Duration::from_millis(50)).await;
        assert_eq!(drained, b"seed:ok");
    }

    #[test]
    fn write_saved_rollback_version_writes_atomically_with_0600_and_no_tmp_leftovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("computer-driver-rollback.json");

        write_saved_rollback_version_at(&path, "0.4.1").unwrap();
        write_saved_rollback_version_at(&path, "0.4.2").unwrap();

        let raw = std::fs::read(&path).unwrap();
        let record: DriverRollbackRecord = serde_json::from_slice(&raw).unwrap();
        assert_eq!(record.previous_version, "0.4.2");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let entries: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["computer-driver-rollback.json".to_string()]);

        // Rename error (target is a directory) must clean up its temporary sibling file.
        let dir_target = dir.path().join("existing-dir");
        std::fs::create_dir_all(&dir_target).unwrap();
        assert!(write_saved_rollback_version_at(&dir_target, "0.4.3").is_err());
        let has_tmp = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().contains(".tmp."));
        assert!(
            !has_tmp,
            "failed rollback write must remove sibling temp file"
        );
    }

    #[test]
    fn read_saved_rollback_version_rejects_symlinks_directories_and_oversize_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("computer-driver-rollback.json");

        // Regular valid file loads cleanly.
        write_saved_rollback_version_at(&path, "0.4.2").unwrap();
        assert_eq!(
            read_saved_rollback_version_at(&path).as_deref(),
            Some("0.4.2")
        );
        std::fs::remove_file(&path).unwrap();

        // Directory rejected.
        std::fs::create_dir_all(&path).unwrap();
        assert!(read_saved_rollback_version_at(&path).is_none());
        std::fs::remove_dir_all(&path).unwrap();

        // Oversize file (> MAX_DRIVER_ROLLBACK_RECORD_BYTES) rejected.
        let mut huge = String::from(r#"{"previousVersion":"0.4.2"}"#);
        huge.push_str(&" ".repeat(MAX_DRIVER_ROLLBACK_RECORD_BYTES + 16));
        std::fs::write(&path, huge).unwrap();
        assert!(read_saved_rollback_version_at(&path).is_none());
        std::fs::remove_file(&path).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let external = dir.path().join("external-rollback.json");
            write_saved_rollback_version_at(&external, "0.4.9").unwrap();
            symlink(&external, &path).unwrap();
            assert!(
                read_saved_rollback_version_at(&path).is_none(),
                "symlinked rollback record must be rejected via O_NOFOLLOW"
            );
        }
    }
}
