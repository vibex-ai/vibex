//! Shared desktop composition root used by the native GPUI shell.

mod acp_terminal;
mod agent_auth_browser_bridge;
mod agent_auth_context;
mod agent_daemons;
mod agent_install;
mod agent_limit_notices;
pub mod agent_local_account;
mod agent_quota;
mod agent_self_check;
mod agent_update;
mod archive;
mod auth_catalog;
mod bot;
pub mod bot_live;
mod bot_live_agent;
mod bounded_fs;
mod browser;
mod catalog;
pub mod cloud_assistant;
pub mod composer;
mod composer_drafts;
mod compute;
mod computer;
mod data;
mod events;
mod first_start;
mod fixture;
mod forge;
pub mod forge_ci;
pub mod forge_policy_file;
pub mod forge_review;
mod forge_watcher;
pub mod forge_webhook;
pub mod forge_workflow;
pub mod helper_ai;
mod home_lock;
mod home_owner;
mod im_channel;
mod lan_pairing;
mod lightweight_models;
mod management;
pub mod mcp_app_bridge;
mod media;
mod native_config_watch;
pub mod network_proxy;
mod office;
mod operator;
mod pdf;
pub mod peer_pool;
mod phone;
pub mod plugin_connectors;
pub mod plugin_mcp_proxy;
mod rc_import;
mod relay;
mod relay_pacer;
mod remote_connectivity;
mod session_terminal;
pub mod shell_env;
mod sidebar_organization;
pub mod storage;
mod terminal_observation;
mod timeline_display_settings;
pub mod ui_sandbox;
mod usage;
mod vibex_use;
pub mod webhook_http;
mod workbench;
mod worktree;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use async_trait::async_trait;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use vibex_agent::{
    AgentManager, MessageSubmissionCoordinator, MessageSubmissionCoordinatorConfig,
    RuntimeLifecycleConfig, RuntimeLifecycleService, RuntimeObservability, RuntimeSelectionService,
    RuntimeSelectionServiceConfig, RuntimeSwitchCoordinator, RuntimeSwitchCoordinatorConfig,
    manager_message_dispatcher, start_delegation_broker,
};
use vibex_agent_acp::{
    AcpAgentProvider, AcpRuntimeClient, AcpRuntimeLifecycleBackend, AcpRuntimeSwitchBridge,
    AgentRuntimeProbeService,
};
use vibex_app_update::{AppUpdateConfig, AppUpdateService, UpdateChannel};
use vibex_config_switch::{ProviderConfigService, ProviderProfileChangeListener};
use vibex_core::{
    AgentAuthCatalog, AgentAuthContext, AgentAuthContextAuthenticateRequest,
    AgentAuthContextAuthenticateResult, AgentAuthContextCancelAuthenticationRequest,
    AgentAuthContextId, AgentAuthContextLogoutPreview, AgentAuthContextLogoutRequest,
    AgentAuthContextMutationResult, AgentAuthContextRefreshModelsRequest,
    AgentAuthContextVerifyRequest, AgentAuthenticateRequest, AgentAuthenticateResult,
    AgentAuthenticationCancelRequest, AgentId, AgentLogoutRequest, AgentRuntimeKind, AgentSession,
    AgentSessionTurnTokenUsage, AgentTimelineDisplaySettings, AgentTokenUsage,
    FetchTimelineRequest, McpAppBridgeRequest, McpAppBridgeResponse, OpenWorkspaceRequest,
    ProjectId, ProjectRecord, ProviderProfileId, TerminalCreateRequest, TerminalId,
    TerminalSession, TerminalSwitchShellRequest, TimelinePage, TimelinePayload, VibexError,
    VibexResult, VibexSessionId, WorkspaceId, WorkspaceMode, WorkspaceRecord, unix_timestamp_ms,
};
use vibex_db::{
    DbConnectionPool, PooledDbConnection, TerminalSessionRepository, WorkspaceRepository,
    default_database_path,
};
#[cfg(test)]
use vibex_db::{apply_migrations, open_database};
use vibex_desktop_model::DesktopPollingPolicy;
use vibex_diagnostics::{DiagnosticBundleService, DiagnosticBundleServiceConfig};
use vibex_model_catalog::CatalogCache;
use vibex_model_gateway::{GatewayLimits as ModelGatewayLimits, ModelGatewayService};
use vibex_remote::{
    RemoteAgentRuntimeProbeSource, RemoteAgentUsageSource, RemoteDispatcher, RemoteGateway,
    RemoteGatewayConfig, RemoteGatewayDeploymentMode, RemoteGatewayPeerLimits,
    RemoteGatewayTlsIdentity, RemoteGatewayTlsPolicy, RemoteMcpAppBridgeSource, RemoteRouter,
    RemoteServiceConfig, RemoteWorkbenchRuntime, RemoteWorktreeLifecycleSource,
    RemoteWorktreeSnapshotSource, build_router_with_dispatcher,
};
use vibex_terminal::TerminalManager;

use acp_terminal::DesktopAcpTerminalHost;

pub use agent_auth_context::AgentAuthContextService;
pub use archive::ArchiveRuntime;
use archive::ArchiveSource;
pub use bot::BotHandle;
pub use bot_live::BotLiveCoPilotRuntime;
pub use browser::BrowserRuntime;
pub use cloud_assistant::{CloudAssistantCallbacks, CloudAssistantConnector, CloudAssistantHandle};
pub use computer::{
    ComputerRuntime, DriverInstallCommand, DriverState, HelperSpawnPolicy, driver_install_command,
    driver_install_pinned_command, driver_upgrade_command,
};
pub use data::DataRuntime;
use data::DataSource;
pub use forge::{ForgeHandle, PreReviewTriageItem, PreReviewTriageReport};
pub use forge_watcher::{
    RepoWatcherTickReport, StewardIngestReport, ingest_steward_events, poll_steward_repos_once,
};
pub use forge_webhook::{
    ForgeWebhookOutcome, ForgeWebhookProvider, ForgeWebhookRequest, ForgeWebhookSecrets,
    ForgeWebhookStatus, handle_forge_webhook, hmac_sha256_hex,
};
pub use media::MediaRuntime;
use media::MediaSource;
pub use office::OfficeRuntime;
use office::OfficeSource;
pub use pdf::PdfRuntime;
use pdf::PdfSource;
pub use peer_pool::{
    NoopPeerRuntimePool, PeerBotEventSubscription, PeerEventSubscription, PeerFuture,
    PeerLiveEvent, PeerPoolHandle, PeerPumpCallbacks, PeerRuntimeClient, PeerRuntimePool,
};
pub use vibex_computer::{ComputerSessionKey, service::ComputerRuntimeSettings};
pub use vibex_remote::InboundPhoneFrame;
pub use webhook_http::{
    WebhookServerConfig, WebhookServerHandle, build_webhook_router, spawn_webhook_server,
};

pub use agent_install::{AgentInstallService, AgentNodeRuntimeOptions, AgentUvRuntimeOptions};
pub use agent_limit_notices::AgentLimitNoticeTracker;
pub use agent_quota::AgentSubscriptionQuotaService;
pub use agent_update::AgentUpdateMonitor;
pub use auth_catalog::AgentAuthCatalogService;
pub use catalog::{
    ProviderModelRuntimeOptionKey, ProviderModelRuntimeOptionProbeResult,
    RuntimeComposerPreferences, RuntimeOptionCatalogService, RuntimeOptionProbeResult,
    RuntimeOptionSnapshotSummary,
};
pub use composer::{
    COMPOSER_AGENT_REFERENCE_KEY, COMPOSER_DELEGATE_NOW_KEY, COMPOSER_SELECTION_REFERENCE_KEY,
    COMPOSER_SESSION_REFERENCE_KEY, COMPOSER_SESSION_SIDE_CHAT_PARENT_ID_KEY,
    COMPOSER_SESSION_SIDE_CHAT_PARENT_TITLE_KEY, ComposerCommandSource, discover_composer_commands,
};
pub use composer_drafts::ComposerDraftsBridge;
pub use compute::{
    ComputeJobSummary, ComputeRuntime, ComputeWorkerSummary, job_states as compute_job_states,
};
pub use events::{
    AuthoritativeRefetch, DesktopEvent, DesktopEventReceiver, DesktopEventReceiverClosed,
    DesktopEventStream, ProviderConfigChangePhase, ProviderConfigChangedEvent,
};
pub use fixture::FixtureDesktopRuntime;
pub use home_lock::{DESKTOP_RUNTIME_LOCK_FILE, DesktopHomeLock, home_lock_is_free};
pub use home_owner::{
    HomeControlEndpoint, HomeLocalGatewayRecord, HomeOwnerControlConfig, HomeOwnerControlHandle,
    HomeOwnerControlHooks, HomeOwnerGatewayPublisher, HomeOwnerInspection, HomeOwnerKind,
    HomeOwnerRecord, HomeRuntimeActivity, HomeSupervisorInfo, HomeYieldOutcome, LegacyServerState,
    LocalAttachBootstrapMaterial, RUNTIME_CONTROL_SCHEMA_VERSION, RUNTIME_OWNER_FILE,
    RUNTIME_OWNER_SCHEMA_VERSION, inspect_home_owner, prepare_local_attach_bootstrap,
    read_home_owner, read_live_home_owner, read_verified_legacy_server,
    request_ensure_local_gateway, request_home_yield, terminate_verified_legacy_server,
    wait_for_home_lock_free, wait_for_successor_owner,
};
pub use lan_pairing::{
    LAN_PAIRING_SERVICE_TYPE, LanDiscoveredColleague, LanPairingAdvertiser,
    MdnsLanPairingAdvertiser, MdnsZeroConfigLanPairingAdvertiser, ZeroConfigLanPairingAdvertiser,
    discover_lan_colleagues,
};

const TIMELINE_COMPACTION_STARTUP_DELAY: std::time::Duration = std::time::Duration::from_secs(15);
const TIMELINE_COMPACTION_MIN_PACING_DELAY: std::time::Duration =
    std::time::Duration::from_millis(150);
const TIMELINE_COMPACTION_ACTIVE_PACING_DELAY: std::time::Duration =
    std::time::Duration::from_millis(250);
const TIMELINE_COMPACTION_MAX_PACING_DELAY: std::time::Duration = std::time::Duration::from_secs(2);
const MODEL_CATALOG_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const MODEL_CATALOG_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
const MAX_MODEL_CATALOG_REDIRECTS: usize = 5;

static MODEL_CATALOG_HTTP_CLIENT_CACHE: std::sync::OnceLock<Mutex<Option<(u64, reqwest::Client)>>> =
    std::sync::OnceLock::new();

fn is_local_or_private_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || a == 0
        || ip.is_broadcast()
        || ip.is_multicast()
        || (a == 100 && (64..=127).contains(&b))
}

fn is_local_or_private_ipv6(ip: std::net::Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_local_or_private_ipv4(v4);
    }
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
}

fn is_local_or_private_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => {
            let host = domain.trim_end_matches('.').to_ascii_lowercase();
            host == "localhost"
                || host.ends_with(".localhost")
                || host.ends_with(".local")
                || host == "internal"
                || host.ends_with(".internal")
                || matches!(host.as_str(), "metadata.goog" | "instance-data")
        }
        Some(url::Host::Ipv4(ip)) => is_local_or_private_ipv4(ip),
        Some(url::Host::Ipv6(ip)) => is_local_or_private_ipv6(ip),
        None => false,
    }
}

fn model_catalog_redirect_allowed(
    previous: &[url::Url],
    target: &url::Url,
) -> Result<(), &'static str> {
    // `previous` includes the initial request URL, so `previous.len()` equals
    // the 1-based redirect hop count (1..=MAX_MODEL_CATALOG_REDIRECTS are allowed).
    if previous.len() > MAX_MODEL_CATALOG_REDIRECTS {
        return Err("too many model catalogue redirects");
    }
    if !matches!(target.scheme(), "http" | "https") || target.host().is_none() {
        return Err("unsupported model catalogue redirect scheme");
    }
    if previous.is_empty() {
        return Err("missing model catalogue redirect origin");
    }
    if previous.iter().any(|url| url.scheme() == "https") && target.scheme() == "http" {
        return Err("HTTPS-to-HTTP model catalogue redirect blocked");
    }
    if previous.iter().any(|url| !is_local_or_private_host(url)) && is_local_or_private_host(target)
    {
        return Err("cross-network model catalogue redirect to local or private host blocked");
    }
    Ok(())
}

fn model_catalog_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match model_catalog_redirect_allowed(attempt.previous(), attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    })
}

fn model_catalog_http_client() -> VibexResult<reqwest::Client> {
    let current_revision = crate::network_proxy::revision();
    let cache = MODEL_CATALOG_HTTP_CLIENT_CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached_revision, client)) = guard.as_ref()
            && *cached_revision == current_revision
        {
            return Ok(client.clone());
        }
    }

    let builder =
        crate::network_proxy::async_client_builder().unwrap_or_else(|_| reqwest::Client::builder());
    let client = builder
        .connect_timeout(MODEL_CATALOG_CONNECT_TIMEOUT)
        .timeout(MODEL_CATALOG_REQUEST_TIMEOUT)
        .redirect(model_catalog_redirect_policy())
        .build()
        .map_err(|error| {
            VibexError::capability(
                "model_catalog_client_failed",
                "failed to build the catalogue request",
            )
            .with_diagnostic("error", error.to_string())
        })?;

    if crate::network_proxy::revision() == current_revision {
        let mut guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some((current_revision, client.clone()));
    }
    Ok(client)
}
pub use management::{
    BackupProgress, ExternalOpenUrl, ManagementMutationGuard, ProviderManagementFacade,
    validate_external_open_url,
};
pub use mcp_app_bridge::{
    HttpMcpAppTransport, McpAppBridgeConfig, McpAppBridgeService, RegisteredMcpAppServer,
};
pub use operator::{
    MAX_OPERATOR_WAIT_MS, OperatorRuntimeController, RuntimeOperatorPort,
    apply_operator_env_overrides,
};
pub use phone::{PhoneRuntime, PhoneStepSummary};
pub use rc_import::{
    RC_IMPORT_DIRECTORY, RcImportApply, RcImportPromptDecision, RcImportSource, RcImportStage,
    apply_pending_rc_import, discard_pending_rc_import, rc_import_pending,
    rc_import_prompt_answered, rc_import_source, rc_import_source_home,
    record_rc_import_prompt_decision, stage_rc_import,
};
pub use relay::{
    RelayClientConnectionState, RelayClientRuntime, RelayClientSettings, RelayClientSettingsUpdate,
    RelayClientStatus,
};
pub use remote_connectivity::{
    DIRECT_LOOPBACK_BIND_ADDR, DIRECT_LOOPBACK_TARGET, DirectProbeInfo, DirectProbeProxyPolicy,
    DirectPublicationProbe, DirectSettings, HttpDirectPublicationProbe, HttpRelayPublicationProbe,
    LocalClientsSnapshot, MAX_DIRECT_CANDIDATES, ProcessOutput, ProcessRunner,
    REMOTE_ACCESS_SETTINGS_FILE, REMOTE_CONNECTIVITY_SCHEMA_VERSION, RelayPublicationFeatures,
    RelayPublicationInfo, RelayPublicationProbe, RelaySettings, RemoteConnectivityController,
    RemoteConnectivityLoad, RemoteConnectivityMethod, RemoteConnectivitySettingsV1,
    RemoteConnectivitySnapshot, RemoteConnectivityStore, RemoteMethodSnapshot, RemoteMethodState,
    RemoteRecoveryAction, RemoteRouteOwnership, RemoteTransitionKind, RemoteTransitionRecord,
    TAILSCALE_DEFAULT_PORT, TAILSCALE_FALLBACK_PORTS, TailscaleCli, TailscaleInspection,
    TailscalePublication, TailscaleRoute, TailscaleSettings, TokioProcessRunner,
    WebPkiDirectPublicationProbe, normalize_https_origin, parse_tailscale_inspection,
};
pub use sidebar_organization::{
    SessionGroupPresentationBridge, SessionGroupPresentationRequest, SidebarOrganizationBridge,
    SidebarOrganizationRequest, materialize_data_image_attachments,
    materialize_sidebar_mutation_data_image_attachments,
};
pub use storage::{StorageCleanupKind, StorageCleanupReport, StorageUsage};
pub use timeline_display_settings::TimelineDisplaySettingsBridge;
pub use usage::AgentUsageService;
pub use vibex_use::{
    LOCAL_AUTHORITY, PluginAgentToolRuntime, VibexUseService, fingerprint_of, runtime_option_ref,
    selection_fingerprint,
};
pub use worktree::{WorktreeCoordinator, WorktreeCreateContext};

pub const STABLE_DESKTOP_APP_ID: &str = "dev.vibex.desktop";
pub const PREVIEW_APP_ID: &str = "dev.vibex.desktop.preview";
pub const PREVIEW_HOME_DIRECTORY: &str = "desktop-preview";
pub const RC_APP_ID: &str = "dev.vibex.desktop.rc";
pub const RC_HOME_DIRECTORY: &str = "desktop-rc";
pub const RELEASE_STABLE_HOME_DIRECTORY: &str = "desktop-stable";
pub const HEADLESS_APP_ID: &str = "dev.vibex.server";
pub const NATIVE_TERMINAL_RING_CAPACITY: usize = 2_000;
pub const NATIVE_TERMINAL_RAW_CAPACITY_BYTES: usize = 10 * 1024 * 1024;
pub const DESKTOP_UI_STATE_FILE: &str = "desktop-ui-state.json";

fn startup_stage<T>(
    stage: &'static str,
    operation: impl FnOnce() -> VibexResult<T>,
) -> VibexResult<T> {
    let started = Instant::now();
    eprintln!("vibex-startup: stage-begin stage={stage}");
    let outcome = operation();
    log_startup_stage_end(stage, started, outcome.as_ref().err());
    outcome
}

async fn startup_stage_async<T>(
    stage: &'static str,
    operation: impl Future<Output = VibexResult<T>>,
) -> VibexResult<T> {
    let started = Instant::now();
    eprintln!("vibex-startup: stage-begin stage={stage}");
    let outcome = operation.await;
    log_startup_stage_end(stage, started, outcome.as_ref().err());
    outcome
}

fn log_startup_stage_end(stage: &str, started: Instant, error: Option<&VibexError>) {
    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    match error {
        Some(error) => eprintln!(
            "vibex-startup: stage-end stage={stage} result=failed error_code={} duration_ms={duration_ms}",
            error.code
        ),
        None => eprintln!(
            "vibex-startup: stage-end stage={stage} result=success duration_ms={duration_ms}"
        ),
    }
}

#[derive(Debug, Clone)]
enum ProviderProfileMutationEvent {
    Saved(ProviderProfileId),
    Deleted(ProviderProfileId),
    AgentRuntimeChanged(vibex_core::AgentId),
}

struct DesktopProviderProfileChangeListener {
    sender: mpsc::UnboundedSender<ProviderProfileMutationEvent>,
}

impl ProviderProfileChangeListener for DesktopProviderProfileChangeListener {
    fn on_provider_profile_saved(
        &self,
        provider_profile_id: &ProviderProfileId,
        _profile_updated_at_ms: i64,
    ) {
        let _ = self.sender.send(ProviderProfileMutationEvent::Saved(
            provider_profile_id.clone(),
        ));
    }

    fn on_provider_profile_deleted(&self, provider_profile_id: &ProviderProfileId) {
        let _ = self.sender.send(ProviderProfileMutationEvent::Deleted(
            provider_profile_id.clone(),
        ));
    }

    fn on_agent_config_updated(&self, agent_id: &vibex_core::AgentId) {
        let _ = self
            .sender
            .send(ProviderProfileMutationEvent::AgentRuntimeChanged(
                agent_id.clone(),
            ));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopRuntimeMode {
    Stable,
    Preview,
    ReleaseCandidate,
    ReleaseStable,
    Headless,
}

#[derive(Debug, Clone)]
pub struct DesktopRuntimeConfig {
    pub mode: DesktopRuntimeMode,
    pub application_id: String,
    pub home_dir: PathBuf,
    pub database_path: PathBuf,
    pub event_capacity: usize,
    pub install_managed_adapters: bool,
    pub agent_node_runtime: AgentNodeRuntimeOptions,
    pub agent_uv_runtime: AgentUvRuntimeOptions,
    pub acquire_home_lock: bool,
    pub remote_gateway: RemoteGatewayConfig,
    /// Directories a paired client may browse before it proposes a workspace
    /// root. Defaults to the runtime home — the only path the documented
    /// container deployment persists — and is widened through
    /// `VIBEX_WORKSPACE_ROOTS` for deployments that mount repositories
    /// elsewhere.
    pub workspace_browse_roots: Vec<PathBuf>,
    /// Executable used for the session-scoped delegation MCP sidecar. `None`
    /// keeps isolated/test runtimes from exposing a subprocess entry point.
    pub delegation_sidecar_command: Option<PathBuf>,
    /// Whether the computer-use feature may start at all. Defaults to **off**:
    /// an Agent driving the user's real desktop is opt-in, and a deployment
    /// that never asked for it must not get it by upgrading.
    pub computer_use_enabled: bool,
}

impl DesktopRuntimeConfig {
    /// Construct the production headless runtime from the documented
    /// `VIBEX_*` environment contract.  The default is a loopback listener;
    /// binding a cloud/public address requires an explicit deployment mode and
    /// TLS policy, so an accidental container environment never creates an
    /// unauthenticated Internet service.
    pub fn headless_from_environment() -> VibexResult<Self> {
        let home_dir = std::env::var_os("VIBEX_HOME")
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .or_else(|| {
                std::env::var_os("VIBEX_DB_PATH")
                    .and_then(|path| PathBuf::from(path).parent().map(Path::to_path_buf))
            })
            .or_else(|| {
                default_database_path()
                    .ok()
                    .and_then(|path| path.parent().map(Path::to_path_buf))
            })
            .unwrap_or_else(|| PathBuf::from("/data"));
        let database_path = std::env::var_os("VIBEX_DB_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join("vibex.db"));
        let bind_addr =
            environment_string("VIBEX_BIND_ADDR").unwrap_or_else(|| "127.0.0.1:8765".to_string());
        let deployment_mode = parse_deployment_mode(
            &environment_string("VIBEX_DEPLOYMENT_MODE").unwrap_or_else(|| "loopback".to_string()),
        )?;
        let tls_policy =
            parse_tls_policy(&environment_string("VIBEX_TLS_MODE").unwrap_or_else(|| {
                if deployment_mode == RemoteGatewayDeploymentMode::Loopback {
                    "loopback_http".to_string()
                } else {
                    "trusted_https_proxy".to_string()
                }
            }))?;
        let public_host = environment_string("VIBEX_PUBLIC_HOST");
        let allowed_hosts = environment_list("VIBEX_ALLOWED_HOSTS")
            .or_else(|| public_host.clone().map(|host| vec![host]))
            .unwrap_or_else(|| {
                vec![
                    "localhost".to_string(),
                    "127.0.0.1".to_string(),
                    "::1".to_string(),
                ]
            });
        let allowed_origins = environment_list("VIBEX_ALLOWED_ORIGINS")
            .or_else(|| {
                public_host
                    .as_deref()
                    .map(|host| vec![format!("https://{host}")])
            })
            .unwrap_or_else(|| {
                vec![
                    "http://localhost".to_string(),
                    "http://127.0.0.1".to_string(),
                    "http://[::1]".to_string(),
                ]
            });
        let mut remote_gateway = RemoteGatewayConfig::default();
        remote_gateway.server_kind = vibex_core::RemoteServerKind::Headless;
        remote_gateway.service = RemoteServiceConfig {
            enabled: environment_bool("VIBEX_GATEWAY_ENABLED").unwrap_or(true),
            bind_addr,
            service_name: environment_string("VIBEX_SERVICE_NAME")
                .unwrap_or_else(|| default_device_display_name("Vibex Headless Runtime")),
            server_version: env!("CARGO_PKG_VERSION").to_string(),
        };
        remote_gateway.deployment_mode = deployment_mode;
        remote_gateway.tls_policy = tls_policy;
        remote_gateway.allowed_hosts = allowed_hosts;
        remote_gateway.allowed_origins = allowed_origins;
        // On unless the deployment says otherwise: a paired phone's live panel
        // is expected to work over whatever route exists, and an operator who
        // pays for the Relay bandwidth is the one who would turn it off.
        remote_gateway.relay_live_preview_enabled =
            environment_bool("VIBEX_RELAY_LIVE_PREVIEW").unwrap_or(true);
        remote_gateway.trust_forwarded_headers = environment_bool("VIBEX_TRUST_FORWARDED_HEADERS")
            .unwrap_or(matches!(
                tls_policy,
                RemoteGatewayTlsPolicy::TrustedHttpsProxy
            ));
        remote_gateway.max_connections =
            environment_usize("VIBEX_MAX_CONNECTIONS").unwrap_or(remote_gateway.max_connections);
        remote_gateway.max_in_flight_rpcs_per_connection =
            environment_usize("VIBEX_MAX_IN_FLIGHT_RPCS")
                .unwrap_or(remote_gateway.max_in_flight_rpcs_per_connection);
        remote_gateway.outbound_queue_capacity = environment_usize("VIBEX_OUTBOUND_QUEUE_CAPACITY")
            .unwrap_or(remote_gateway.outbound_queue_capacity);
        remote_gateway.peer_limits = RemoteGatewayPeerLimits {
            unauthenticated_requests_per_window: environment_u32(
                "VIBEX_UNAUTHENTICATED_REQUESTS_PER_WINDOW",
            )
            .unwrap_or(
                remote_gateway
                    .peer_limits
                    .unauthenticated_requests_per_window,
            ),
            auth_failures_per_window: environment_u32("VIBEX_AUTH_FAILURES_PER_WINDOW")
                .unwrap_or(remote_gateway.peer_limits.auth_failures_per_window),
            window_ms: environment_u64("VIBEX_RATE_LIMIT_WINDOW_MS")
                .unwrap_or(remote_gateway.peer_limits.window_ms),
            max_tracked_peers: environment_usize("VIBEX_MAX_TRACKED_PEERS")
                .unwrap_or(remote_gateway.peer_limits.max_tracked_peers),
        };
        if tls_policy == RemoteGatewayTlsPolicy::ServerCertificate {
            let cert = required_environment_path("VIBEX_TLS_CERT_FILE")?;
            let key = required_environment_path("VIBEX_TLS_KEY_FILE")?;
            remote_gateway.tls_identity =
                Some(RemoteGatewayTlsIdentity::from_pem_files(cert, key)?);
        }
        if let Some(host) = public_host
            && deployment_mode != RemoteGatewayDeploymentMode::Loopback
        {
            remote_gateway.pairing_routes.direct_candidates.push(
                vibex_core::RemotePairingCandidate {
                    transport: vibex_core::RemotePairingTransport::Direct,
                    url: format!(
                        "{}://{host}",
                        if tls_policy.requires_https() {
                            "https"
                        } else {
                            "http"
                        }
                    ),
                    relay_room_id: None,
                    relay_pc_peer_id: None,
                    relay_pc_public_key: None,
                },
            );
        }
        let workspace_browse_roots = parse_workspace_browse_roots(&home_dir)?;
        let mut operator_env_probe = vibex_core::OperatorConfig::default();
        apply_operator_env_overrides(&mut operator_env_probe)?;
        Ok(Self {
            mode: DesktopRuntimeMode::Headless,
            application_id: environment_string("VIBEX_APPLICATION_ID")
                .unwrap_or_else(|| HEADLESS_APP_ID.to_string()),
            home_dir,
            database_path,
            event_capacity: environment_usize("VIBEX_EVENT_CAPACITY").unwrap_or(512),
            install_managed_adapters: environment_bool("VIBEX_INSTALL_MANAGED_ADAPTERS")
                .unwrap_or(true),
            agent_node_runtime: AgentNodeRuntimeOptions::from_environment(),
            agent_uv_runtime: AgentUvRuntimeOptions::from_environment(),
            acquire_home_lock: environment_bool("VIBEX_ACQUIRE_HOME_LOCK").unwrap_or(true),
            remote_gateway,
            workspace_browse_roots,
            delegation_sidecar_command: std::env::var_os("VIBEX_DELEGATION_SIDECAR_COMMAND")
                .map(PathBuf::from),
            // Off unless the deployment asks for it. This is the one feature in
            // the product that can act on a user's real desktop with their real
            // accounts, so it is opt-in in every mode, including headless.
            computer_use_enabled: environment_bool("VIBEX_COMPUTER_USE").unwrap_or(false),
        })
    }

    pub fn stable_default() -> VibexResult<Self> {
        let database_path = default_database_path()?;
        let home_dir = database_path
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| {
                VibexError::storage(
                    "desktop_runtime_home_parent_missing",
                    "desktop database path has no runtime home parent",
                )
            })?;
        let workspace_browse_roots = vec![home_dir.clone()];
        Ok(Self {
            mode: DesktopRuntimeMode::Stable,
            application_id: STABLE_DESKTOP_APP_ID.to_string(),
            home_dir,
            database_path,
            event_capacity: 512,
            install_managed_adapters: true,
            agent_node_runtime: AgentNodeRuntimeOptions::from_environment(),
            agent_uv_runtime: AgentUvRuntimeOptions::from_environment(),
            acquire_home_lock: true,
            remote_gateway: Self::desktop_gateway(),
            workspace_browse_roots,
            delegation_sidecar_command: None,
            computer_use_enabled: false,
        })
    }

    /// A gateway config for a desktop-hosted embedded runtime. Paired clients
    /// see "desktop", which is what lets an operator tell this runtime apart
    /// from a headless `vibex-server` over the same wire contract.
    ///
    /// The published service name defaults to this machine's device name, so a
    /// client renders "dev" instead of a bare address; an operator rename is
    /// stored by the runtime and overrides it.
    fn desktop_gateway() -> RemoteGatewayConfig {
        RemoteGatewayConfig {
            server_kind: vibex_core::RemoteServerKind::Desktop,
            service: RemoteServiceConfig {
                service_name: default_device_display_name("Vibex Desktop"),
                ..RemoteServiceConfig::default()
            },
            ..RemoteGatewayConfig::default()
        }
    }

    pub fn isolated_preview(base_home: impl AsRef<Path>) -> Self {
        let home_dir = base_home.as_ref().join(PREVIEW_HOME_DIRECTORY);
        let workspace_browse_roots = vec![home_dir.clone()];
        Self {
            mode: DesktopRuntimeMode::Preview,
            application_id: PREVIEW_APP_ID.to_string(),
            database_path: home_dir.join("vibex.db"),
            home_dir,
            event_capacity: 512,
            install_managed_adapters: true,
            agent_node_runtime: AgentNodeRuntimeOptions::from_environment(),
            agent_uv_runtime: AgentUvRuntimeOptions::from_environment(),
            acquire_home_lock: true,
            remote_gateway: Self::desktop_gateway(),
            workspace_browse_roots,
            delegation_sidecar_command: None,
            computer_use_enabled: false,
        }
    }

    pub fn preview_default() -> VibexResult<Self> {
        let stable = Self::stable_default()?;
        Ok(Self::isolated_preview(stable.home_dir))
    }

    /// RC is opt-in and always receives a distinct app id and home.  There is
    /// intentionally no helper that silently promotes it to the stable home.
    pub fn isolated_release_candidate(base_home: impl AsRef<Path>) -> Self {
        let home_dir = base_home.as_ref().join(RC_HOME_DIRECTORY);
        let workspace_browse_roots = vec![home_dir.clone()];
        Self {
            mode: DesktopRuntimeMode::ReleaseCandidate,
            application_id: RC_APP_ID.to_string(),
            database_path: home_dir.join("vibex.db"),
            home_dir,
            event_capacity: 512,
            install_managed_adapters: true,
            agent_node_runtime: AgentNodeRuntimeOptions::from_environment(),
            agent_uv_runtime: AgentUvRuntimeOptions::from_environment(),
            acquire_home_lock: true,
            remote_gateway: Self::desktop_gateway(),
            workspace_browse_roots,
            delegation_sidecar_command: None,
            computer_use_enabled: false,
        }
    }

    pub fn release_candidate_default() -> VibexResult<Self> {
        let stable = Self::stable_default()?;
        Ok(Self::isolated_release_candidate(stable.home_dir))
    }

    /// Stable GPUI owns the stable app id. Its home remains distinct from
    /// preview and RC homes so published-artifact rollback cannot race another
    /// channel over the same data.
    pub fn isolated_release_stable(base_home: impl AsRef<Path>) -> Self {
        let home_dir = base_home.as_ref().join(RELEASE_STABLE_HOME_DIRECTORY);
        let workspace_browse_roots = vec![home_dir.clone()];
        Self {
            mode: DesktopRuntimeMode::ReleaseStable,
            application_id: STABLE_DESKTOP_APP_ID.to_string(),
            database_path: home_dir.join("vibex.db"),
            home_dir,
            event_capacity: 512,
            install_managed_adapters: true,
            agent_node_runtime: AgentNodeRuntimeOptions::from_environment(),
            agent_uv_runtime: AgentUvRuntimeOptions::from_environment(),
            acquire_home_lock: true,
            remote_gateway: Self::desktop_gateway(),
            workspace_browse_roots,
            delegation_sidecar_command: None,
            computer_use_enabled: false,
        }
    }

    pub fn release_stable_default() -> VibexResult<Self> {
        let stable = Self::stable_default()?;
        Ok(Self::isolated_release_stable(stable.home_dir))
    }

    pub fn isolated_test(home_dir: impl Into<PathBuf>) -> Self {
        let home_dir = home_dir.into();
        let workspace_browse_roots = vec![home_dir.clone()];
        Self {
            mode: DesktopRuntimeMode::Preview,
            application_id: "dev.vibex.desktop.test".to_string(),
            database_path: home_dir.join("vibex.db"),
            home_dir,
            event_capacity: 32,
            install_managed_adapters: false,
            agent_node_runtime: AgentNodeRuntimeOptions::default(),
            agent_uv_runtime: AgentUvRuntimeOptions::default(),
            acquire_home_lock: true,
            remote_gateway: Self::desktop_gateway(),
            workspace_browse_roots,
            delegation_sidecar_command: None,
            computer_use_enabled: false,
        }
    }

    pub(crate) fn is_isolated_test(&self) -> bool {
        self.application_id == "dev.vibex.desktop.test"
    }

    pub fn validate(&self) -> VibexResult<()> {
        if self.application_id.trim().is_empty() || self.event_capacity == 0 {
            return Err(VibexError::validation(
                "desktop_runtime_config_invalid",
                "desktop runtime application id and event capacity must be valid",
            ));
        }
        if self.home_dir.as_os_str().is_empty()
            || self
                .home_dir
                .components()
                .chain(self.database_path.components())
                .any(|component| component == Component::ParentDir)
        {
            return Err(VibexError::validation(
                "desktop_runtime_path_traversal",
                "desktop runtime paths must not contain parent traversal components",
            ));
        }
        if !self.database_path.starts_with(&self.home_dir) {
            return Err(VibexError::validation(
                "desktop_runtime_database_outside_home",
                "desktop runtime database must be contained by its selected home",
            ));
        }
        if self.workspace_browse_roots.is_empty()
            || self.workspace_browse_roots.iter().any(|root| {
                !root.is_absolute()
                    || root
                        .components()
                        .any(|component| component == Component::ParentDir)
            })
        {
            return Err(VibexError::validation(
                "desktop_runtime_browse_root_invalid",
                "workspace browse roots must be absolute paths without parent traversal",
            ));
        }
        match self.mode {
            DesktopRuntimeMode::Preview
                if self.application_id == PREVIEW_APP_ID
                    && !self.home_dir.ends_with(PREVIEW_HOME_DIRECTORY) =>
            {
                return Err(VibexError::validation(
                    "desktop_runtime_preview_identity_mismatch",
                    "Preview must use its isolated application home",
                ));
            }
            DesktopRuntimeMode::ReleaseCandidate
                if self.application_id == RC_APP_ID
                    && !self.home_dir.ends_with(RC_HOME_DIRECTORY) =>
            {
                return Err(VibexError::validation(
                    "desktop_runtime_rc_identity_mismatch",
                    "RC must use its isolated application home",
                ));
            }
            DesktopRuntimeMode::ReleaseStable
                if self.application_id == STABLE_DESKTOP_APP_ID
                    && !self.home_dir.ends_with(RELEASE_STABLE_HOME_DIRECTORY) =>
            {
                return Err(VibexError::validation(
                    "desktop_runtime_release_stable_identity_mismatch",
                    "stable must use the transferred isolated home",
                ));
            }
            _ => {}
        }
        self.remote_gateway.validate()?;
        Ok(())
    }
}

fn environment_string(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// The machine's own device name, used as the default runtime and client name.
///
/// A runtime that publishes "dev" is far easier to pick out of a host list than
/// one that publishes its address, so the device name is the default and an
/// operator rename overrides it. A machine that cannot report one falls back to
/// `fallback` rather than failing.
pub fn default_device_display_name(fallback: &str) -> String {
    sysinfo::System::host_name()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .and_then(|name| vibex_core::normalize_remote_display_name(&name))
        .unwrap_or_else(|| fallback.to_string())
}

#[cfg(test)]
mod device_name_tests {
    use super::*;

    /// The default is the machine's own name, and it is always a usable label:
    /// a host that reports nothing still gets the caller's fallback.
    #[test]
    fn the_default_device_name_is_bounded_and_never_empty() {
        let name = default_device_display_name("Vibex Desktop");
        assert!(!name.trim().is_empty());
        assert!(vibex_core::normalize_remote_display_name(&name).is_some());
        assert_eq!(default_device_display_name("Vibex Desktop"), name);
    }
}
fn environment_list(name: &str) -> Option<Vec<String>> {
    let values = environment_string(name)?
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    (!values.is_empty()).then_some(values)
}

fn environment_bool(name: &str) -> Option<bool> {
    match environment_string(name)?.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn environment_u32(name: &str) -> Option<u32> {
    environment_string(name)?.parse().ok()
}

fn environment_u64(name: &str) -> Option<u64> {
    environment_string(name)?.parse().ok()
}

fn environment_usize(name: &str) -> Option<usize> {
    environment_string(name)?.parse().ok()
}

fn required_environment_path(name: &str) -> VibexResult<PathBuf> {
    environment_string(name).map(PathBuf::from).ok_or_else(|| {
        VibexError::validation(
            "headless_tls_file_missing",
            format!("{name} must be set when server TLS is enabled"),
        )
    })
}

/// Directories a paired client may browse before it proposes a workspace root.
///
/// Defaults to the runtime home — the only path the documented container
/// deployment persists — and is widened with `VIBEX_WORKSPACE_ROOTS`. Entries
/// must be absolute: a daemon's working directory is not a stable base for a
/// deployment contract, and a relative root would silently move with it.
fn parse_workspace_browse_roots(home_dir: &Path) -> VibexResult<Vec<PathBuf>> {
    configured_browse_roots(environment_list("VIBEX_WORKSPACE_ROOTS"), home_dir)
}

/// Validates the configured entries and keeps them in declaration order.
fn configured_browse_roots(
    configured: Option<Vec<String>>,
    home_dir: &Path,
) -> VibexResult<Vec<PathBuf>> {
    let Some(configured) = configured else {
        return Ok(vec![home_dir.to_path_buf()]);
    };
    let mut roots: Vec<PathBuf> = Vec::with_capacity(configured.len());
    for value in configured {
        let root = PathBuf::from(&value);
        if !root.is_absolute()
            || root
                .components()
                .any(|component| component == Component::ParentDir)
        {
            return Err(VibexError::validation(
                "workspace_browse_root_invalid",
                "VIBEX_WORKSPACE_ROOTS entries must be absolute paths without parent traversal",
            )
            .with_diagnostic("entry", value));
        }
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    Ok(roots)
}

fn parse_deployment_mode(value: &str) -> VibexResult<RemoteGatewayDeploymentMode> {
    match value.trim().to_ascii_lowercase().as_str() {
        "loopback" => Ok(RemoteGatewayDeploymentMode::Loopback),
        "lan" => Ok(RemoteGatewayDeploymentMode::Lan),
        "public" | "cloud" => Ok(RemoteGatewayDeploymentMode::Public),
        _ => Err(VibexError::validation(
            "headless_deployment_mode_invalid",
            "VIBEX_DEPLOYMENT_MODE must be loopback, lan, or public",
        )),
    }
}

fn parse_tls_policy(value: &str) -> VibexResult<RemoteGatewayTlsPolicy> {
    match value.trim().to_ascii_lowercase().as_str() {
        "loopback" | "loopback_http" | "http" => Ok(RemoteGatewayTlsPolicy::LoopbackHttp),
        "proxy" | "trusted_https_proxy" | "https_proxy" => {
            Ok(RemoteGatewayTlsPolicy::TrustedHttpsProxy)
        }
        "pinned" | "pinned_certificate" => Ok(RemoteGatewayTlsPolicy::PinnedCertificate),
        "server" | "server_certificate" | "https" => Ok(RemoteGatewayTlsPolicy::ServerCertificate),
        _ => Err(VibexError::validation(
            "headless_tls_mode_invalid",
            "VIBEX_TLS_MODE must be loopback_http, trusted_https_proxy, pinned_certificate, or server_certificate",
        )),
    }
}

#[derive(Clone)]
pub struct AgentHandle {
    manager: Arc<AgentManager>,
    runtime_selection: Arc<RuntimeSelectionService>,
    runtime_lifecycle: Arc<RuntimeLifecycleService>,
    message_submission: Arc<MessageSubmissionCoordinator>,
    runtime_catalog: Arc<RuntimeOptionCatalogService>,
    auth_catalog: Arc<AgentAuthCatalogService>,
    auth_contexts: Arc<AgentAuthContextService>,
    install_service: Arc<AgentInstallService>,
    update_monitor: Arc<std::sync::OnceLock<std::sync::Weak<AgentUpdateMonitor>>>,
}

impl AgentHandle {
    pub(crate) fn install_service(&self) -> &Arc<AgentInstallService> {
        &self.install_service
    }

    fn notify_update_monitor(&self, agent_id: &vibex_core::AgentId) {
        if let Some(monitor) = self.update_monitor.get().and_then(std::sync::Weak::upgrade) {
            monitor.reconcile_agent(agent_id);
        }
    }
    pub fn manager(&self) -> Arc<AgentManager> {
        self.manager.clone()
    }

    pub fn runtime_selection(&self) -> Arc<RuntimeSelectionService> {
        self.runtime_selection.clone()
    }

    pub fn runtime_lifecycle(&self) -> Arc<RuntimeLifecycleService> {
        self.runtime_lifecycle.clone()
    }

    pub fn message_submission(&self) -> Arc<MessageSubmissionCoordinator> {
        self.message_submission.clone()
    }

    /// Rewrites the latest user message of a session using the core contract.
    ///
    /// The coordinator speaks the agent crate's request type, but backend
    /// adapters only see `vibex-core`, so the translation stays here.
    pub async fn replace_user_message(
        &self,
        payload: vibex_core::ReplaceUserMessagePayload,
    ) -> VibexResult<Vec<vibex_core::TimelineItem>> {
        self.message_submission
            .replace_user_message(vibex_agent::ReplaceUserMessageRequest {
                user_sequence: payload.user_sequence,
                expected_end_sequence: payload.expected_end_sequence,
                message: payload.message,
            })
            .await
    }

    pub fn runtime_catalog(&self) -> Arc<RuntimeOptionCatalogService> {
        self.runtime_catalog.clone()
    }

    pub fn auth_contexts(&self) -> Arc<AgentAuthContextService> {
        self.auth_contexts.clone()
    }

    pub fn ensure_default_auth_context(
        &self,
        agent_id: &vibex_core::AgentId,
    ) -> VibexResult<AgentAuthContext> {
        self.auth_contexts.ensure_default(agent_id)
    }

    pub fn list_auth_contexts(&self) -> VibexResult<Vec<AgentAuthContext>> {
        self.auth_contexts.list()
    }

    pub async fn authenticate_context(
        &self,
        request: AgentAuthContextAuthenticateRequest,
    ) -> VibexResult<AgentAuthContextAuthenticateResult> {
        self.auth_contexts.authenticate(request).await
    }

    pub fn authentication_operation(
        &self,
        operation_id: &vibex_core::AgentAuthenticationOperationId,
    ) -> VibexResult<vibex_core::AgentAuthenticationOperation> {
        self.auth_contexts.authentication_operation(operation_id)
    }

    pub async fn forward_agent_auth_callback(
        &self,
        request: vibex_core::AgentAuthCallbackForwardRequest,
    ) -> VibexResult<vibex_core::AgentAuthCallbackForwardResponse> {
        self.auth_contexts.forward_auth_callback(request).await
    }

    pub async fn cancel_context_authentication(
        &self,
        request: AgentAuthContextCancelAuthenticationRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        self.auth_contexts.cancel_authentication(request).await
    }

    pub async fn verify_auth_context(
        &self,
        request: AgentAuthContextVerifyRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        self.auth_contexts.verify(request).await
    }

    pub async fn refresh_auth_context_models(
        &self,
        request: AgentAuthContextRefreshModelsRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        self.auth_contexts.refresh_models(request).await
    }

    pub fn preview_auth_context_logout(
        &self,
        auth_context_id: &AgentAuthContextId,
    ) -> VibexResult<AgentAuthContextLogoutPreview> {
        self.auth_contexts.logout_preview(auth_context_id)
    }

    pub async fn logout_auth_context(
        &self,
        request: AgentAuthContextLogoutRequest,
    ) -> VibexResult<AgentAuthContextMutationResult> {
        self.auth_contexts.logout(request).await
    }

    pub async fn list_auth_methods(
        &self,
        agent_id: vibex_core::AgentId,
        provider_profile_id: Option<ProviderProfileId>,
    ) -> VibexResult<AgentAuthCatalog> {
        self.auth_catalog.list(agent_id, provider_profile_id).await
    }

    pub async fn refresh_auth_methods(
        &self,
        agent_id: vibex_core::AgentId,
        provider_profile_id: Option<ProviderProfileId>,
    ) -> VibexResult<AgentAuthCatalog> {
        self.auth_catalog
            .refresh(agent_id, provider_profile_id)
            .await
    }

    pub fn delete_auth_catalog(&self, agent_id: &vibex_core::AgentId) -> VibexResult<()> {
        self.auth_catalog.delete_agent(agent_id)
    }

    pub async fn install_managed_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState> {
        let progress = self
            .install_service
            .begin_install_progress(agent_id.clone());
        let state = self
            .install_service
            .install_with_progress(agent_id.clone(), progress.reporter())
            .await?;
        progress.reporter().set_stage(
            vibex_core::AgentManagedInstallStage::ProbingRuntime,
            vibex_core::AgentManagedInstallActivity::ProbingRuntime,
        );
        self.refresh_agent_model_catalog(&agent_id).await;
        self.notify_update_monitor(&agent_id);
        Ok(state)
    }

    /// Installs the Adapter version Vibex verified for this Agent, replacing a
    /// newer installation when that is what is present.
    pub async fn rollback_managed_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState> {
        let progress = self
            .install_service
            .begin_install_progress(agent_id.clone());
        let state = self
            .install_service
            .rollback_with_progress(agent_id.clone(), progress.reporter())
            .await?;
        progress.reporter().set_stage(
            vibex_core::AgentManagedInstallStage::ProbingRuntime,
            vibex_core::AgentManagedInstallActivity::ProbingRuntime,
        );
        self.refresh_agent_model_catalog(&agent_id).await;
        self.notify_update_monitor(&agent_id);
        Ok(state)
    }

    /// A managed installation changes the launch identity the Agent-account
    /// model catalog is keyed by. Re-discover it here so the next new session
    /// does not have to fail once before the catalog catches up.
    pub(crate) async fn refresh_agent_model_catalog(&self, agent_id: &vibex_core::AgentId) {
        if !cfg!(test) {
            let host_env = shell_env::host_shell_env_snapshot();
            let _ = self
                .auth_contexts
                .apply_tier0_local_discovery(agent_id, &host_env);
        }
        if let Err(error) = self
            .auth_contexts
            .refresh_agent_model_catalog(agent_id)
            .await
        {
            tracing::warn!(
                target: "vibex_desktop",
                agent_id = %agent_id,
                error_code = %error.code,
                "Agent account model catalog could not be refreshed after the managed installation changed"
            );
        }
    }

    pub async fn check_managed_agent_update(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState> {
        let state = self.install_service.check_update(agent_id.clone()).await?;
        self.notify_update_monitor(&agent_id);
        Ok(state)
    }

    pub async fn uninstall_managed_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState> {
        let state = self.install_service.uninstall(agent_id.clone()).await?;
        self.notify_update_monitor(&agent_id);
        Ok(state)
    }

    pub async fn authenticate(
        &self,
        request: AgentAuthenticateRequest,
    ) -> VibexResult<AgentAuthenticateResult> {
        self.manager.authenticate_agent(request).await
    }

    pub async fn cancel_authentication(
        &self,
        request: AgentAuthenticationCancelRequest,
    ) -> VibexResult<bool> {
        self.manager.cancel_agent_authentication(request).await
    }

    pub async fn logout(&self, request: AgentLogoutRequest) -> VibexResult<()> {
        self.manager.logout_agent(request).await
    }

    pub async fn list_sessions(&self, include_archived: bool) -> VibexResult<Vec<AgentSession>> {
        self.manager.list_sessions(include_archived).await
    }

    pub async fn fetch_timeline(&self, request: FetchTimelineRequest) -> VibexResult<TimelinePage> {
        self.manager.fetch_timeline(request).await
    }

    pub async fn fetch_timeline_item(
        &self,
        request: vibex_core::FetchTimelineItemRequest,
    ) -> VibexResult<vibex_core::TimelineItem> {
        self.manager.fetch_timeline_item(request).await
    }

    pub async fn fetch_turn_index(
        &self,
        request: vibex_core::FetchTurnIndexRequest,
    ) -> VibexResult<vibex_core::TimelineTurnIndex> {
        self.manager.fetch_turn_index(request).await
    }
}

#[derive(Clone)]
pub struct ProviderHandle {
    service: ProviderConfigService,
    runtime_probe: AgentRuntimeProbeService,
    mutation_guard: ManagementMutationGuard,
}

impl ProviderHandle {
    pub fn service(&self) -> ProviderConfigService {
        self.service.clone()
    }

    pub fn runtime_probe_service(&self) -> AgentRuntimeProbeService {
        self.runtime_probe.clone()
    }
}

#[async_trait]
impl RemoteAgentRuntimeProbeSource for ProviderHandle {
    async fn start_runtime_probe(
        &self,
        request: vibex_core::AgentRuntimeProbeStartRequest,
    ) -> VibexResult<vibex_core::AgentRuntimeProbeRecord> {
        self.management().start_agent_runtime_probe(request)
    }

    async fn get_runtime_probe(
        &self,
        probe_id: vibex_core::AgentRuntimeProbeId,
    ) -> VibexResult<Option<vibex_core::AgentRuntimeProbeRecord>> {
        self.management().get_agent_runtime_probe(&probe_id)
    }

    async fn list_runtime_probes(
        &self,
        request: vibex_core::AgentRuntimeProbeListRequest,
    ) -> VibexResult<Vec<vibex_core::AgentRuntimeProbeRecord>> {
        self.management().list_agent_runtime_probes(request)
    }

    async fn cancel_runtime_probe(
        &self,
        request: vibex_core::AgentRuntimeProbeCancelRequest,
    ) -> VibexResult<vibex_core::AgentRuntimeProbeRecord> {
        self.management().cancel_agent_runtime_probe(request)
    }
}

#[derive(Clone)]
pub struct WorkspaceHandle {
    db_path: PathBuf,
    db_pool: DbConnectionPool,
    home_dir: PathBuf,
    /// Announces the sessions a workspace or project deletion removes, since
    /// the deletion soft-deletes them behind the manager's back.
    agent_manager: Arc<AgentManager>,
    /// Records the workspace-list change in the paired clients' catalogue.
    remote_gateway: RemoteGateway,
}

impl WorkspaceHandle {
    pub fn database_path(&self) -> &Path {
        &self.db_path
    }

    pub fn list(&self) -> VibexResult<Vec<(ProjectRecord, WorkspaceRecord)>> {
        let connection = self.db_pool.open()?;
        let bot_home_workspace_ids: std::collections::HashSet<WorkspaceId> =
            vibex_db::BotRepository::list(&connection, true)
                .unwrap_or_default()
                .into_iter()
                .map(|bot| bot.home_workspace_id)
                .collect();
        let workspaces = WorkspaceRepository::list(&connection)?;
        Ok(workspaces
            .into_iter()
            .filter(|(_, workspace)| {
                !bot_home_workspace_ids.contains(&workspace.id)
                    && !vibex_core::is_bot_home_root_path(
                        &workspace.root_path,
                        Some(&self.home_dir),
                    )
            })
            .collect())
    }

    pub fn open(
        &self,
        request: &OpenWorkspaceRequest,
    ) -> VibexResult<(ProjectRecord, WorkspaceRecord)> {
        let connection = self.db_pool.open_migrated()?;
        WorkspaceRepository::ensure(
            &connection,
            &request.root_path,
            request.mode.unwrap_or(WorkspaceMode::CurrentCheckout),
        )
    }

    pub fn get(&self, workspace_id: &WorkspaceId) -> VibexResult<(ProjectRecord, WorkspaceRecord)> {
        let connection = self.db_pool.open()?;
        WorkspaceRepository::get(&connection, workspace_id)?
            .ok_or_else(|| VibexError::validation("workspace_not_found", "workspace was not found"))
    }

    pub fn delete_workspace(&self, workspace_id: &WorkspaceId) -> VibexResult<()> {
        let mut connection = self.db_pool.open()?;
        let removed = WorkspaceRepository::delete_workspace(&mut connection, workspace_id)?;
        // The sessions went with the workspace; every session list (this
        // shell's, and each paired client's catalogue) has to drop them.
        self.agent_manager.announce_sessions_removed(removed);
        let _ = self.remote_gateway.publish_workspaces_changed();
        Ok(())
    }

    pub fn rename_project(&self, project_id: &ProjectId, name: &str) -> VibexResult<ProjectRecord> {
        let mut connection = self.db_pool.open()?;
        let project = WorkspaceRepository::rename_project(&mut connection, project_id, name)?;
        // A rename from this shell reaches paired clients the way a remote
        // `RenameProject` does: as a workspace-list change in their catalogue.
        let _ = self.remote_gateway.publish_workspaces_changed();
        Ok(project)
    }

    pub fn delete_project(&self, project_id: &ProjectId) -> VibexResult<()> {
        let mut connection = self.db_pool.open()?;
        let removed = WorkspaceRepository::delete_project(&mut connection, project_id)?;
        self.agent_manager.announce_sessions_removed(removed);
        let _ = self.remote_gateway.publish_workspaces_changed();
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct PluginLifecycleHookDispatcher {
    home_dir: PathBuf,
    db_path: PathBuf,
    vibex_use: Arc<VibexUseService>,
}

impl PluginLifecycleHookDispatcher {
    pub(crate) fn new(
        home_dir: PathBuf,
        db_path: PathBuf,
        vibex_use: Arc<VibexUseService>,
    ) -> Self {
        Self {
            home_dir,
            db_path,
            vibex_use,
        }
    }

    pub(crate) fn dispatch_background(&self, event_name: &'static str, payload: serde_json::Value) {
        if self.vibex_use.plugin_tool_runtime().is_none() {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let home_dir = self.home_dir.clone();
        let db_path = self.db_path.clone();
        let vibex_use = Arc::clone(&self.vibex_use);
        handle.spawn(async move {
            let _ = plugin_connectors::dispatch_runtime_plugin_hooks(
                &home_dir, &db_path, &vibex_use, event_name, payload,
            )
            .await;
        });
    }
}

#[derive(Clone)]
pub struct FileHandle {
    db_path: PathBuf,
    pub(crate) db_pool: DbConnectionPool,
    mention_cache: Arc<workbench::MentionFileIndexCache>,
    pub(crate) collaborator_cache: Arc<composer::CollaboratorCache>,
    pub(crate) plugin_hooks: Option<PluginLifecycleHookDispatcher>,
}

impl FileHandle {
    #[cfg(test)]
    pub(crate) fn new(db_path: PathBuf) -> Self {
        Self::with_pool(DbConnectionPool::new(db_path))
    }

    pub(crate) fn with_pool(db_pool: DbConnectionPool) -> Self {
        let db_path = db_pool.db_path().to_path_buf();
        Self {
            db_path,
            db_pool,
            mention_cache: Arc::new(workbench::MentionFileIndexCache::default()),
            collaborator_cache: Arc::new(composer::CollaboratorCache::default()),
            plugin_hooks: None,
        }
    }

    pub(crate) fn with_plugin_hooks(mut self, dispatcher: PluginLifecycleHookDispatcher) -> Self {
        self.plugin_hooks = Some(dispatcher);
        self
    }

    pub fn database_path(&self) -> &Path {
        &self.db_path
    }
}

#[derive(Clone)]
pub struct GitHandle {
    db_path: PathBuf,
    pub(crate) db_pool: DbConnectionPool,
    mutation_claims: Arc<Mutex<std::collections::BTreeSet<String>>>,
    worktrees: Arc<WorktreeCoordinator>,
    pub(crate) plugin_hooks: Option<PluginLifecycleHookDispatcher>,
}

impl GitHandle {
    pub(crate) fn with_plugin_hooks(mut self, dispatcher: PluginLifecycleHookDispatcher) -> Self {
        self.plugin_hooks = Some(dispatcher);
        self
    }

    pub fn database_path(&self) -> &Path {
        &self.db_path
    }
}

/// Assembles the Config Center read bundle from the authority's own handles.
///
/// This mirrors what the desktop Config Center computes locally, but produces
/// the raw inputs in one place so a paired client fetches them in a single
/// round trip instead of two dozen. Both the local backend adapter and the
/// gateway source call it, so a local and a remote authority return byte-equal
/// bundles.
pub async fn assemble_management_snapshot(
    management: &ManagementHandle,
    default_scope: vibex_core::ProviderProfileDefaultScope,
    refresh_agent_versions: bool,
) -> VibexResult<vibex_core::RemoteProviderManagementSnapshot> {
    let provider = management.providers().management();

    // Config Center refresh is the explicit, bounded slow path for installed
    // versioned Agent CLIs. Ordinary Agent catalog reads remain process-free.
    if refresh_agent_versions {
        provider.refresh_detected_agent_versions()?;
    }

    let agents = provider
        .list_agents_cached(vibex_core::AgentListRequest {
            include_disabled: true,
        })?
        .agents
        .into_iter()
        .filter(vibex_core::AgentSnapshotEntry::is_user_visible)
        .collect::<Vec<_>>();

    let mut catalog = provider.list_agent_catalog()?;
    catalog
        .agents
        .retain(vibex_core::AgentDefinition::is_user_visible);

    let profiles = provider.list_profiles()?;
    // The global Providers page reads these two lists: one Profile per shared
    // Provider, and every Agent binding that references it.
    //
    // This is one read of the whole table, not one read per Agent. The same
    // rows are then grouped in memory for the per-Agent details below, so the
    // bundle costs one binding query instead of one per configured Agent.
    // The list the Config Center draws, not the raw table: the store also holds the
    // per-kind local defaults, the per-Agent `ACP` launch configs and the gateway's
    // own Profile. They have to exist, but they are not Suppliers anyone added and
    // drawing them made the page look like it contained entries nobody created.
    //
    // The gateway reads its upstreams separately and still sees the whole table.
    let model_provider_profiles = provider.list_visible_model_provider_profiles()?;
    let agent_model_provider_bindings = provider.list_all_agent_model_provider_bindings()?;
    // Routes and their bindings are read once for the whole bundle, like the
    // Provider lists above: the Agent page renders every route its Agent may
    // use, and one query is cheaper than one per Agent.
    let model_routes = provider.list_model_routes()?;
    let agent_model_route_bindings = provider.list_all_agent_model_route_bindings()?;
    let agent_model_source_defaults = provider.list_agent_model_source_defaults()?;
    let native_import_preview = provider
        .preview_native_import(vibex_core::ProviderNativeImportPreviewRequest {
            sources: vec![
                vibex_core::ProviderNativeImportSource::Codex,
                vibex_core::ProviderNativeImportSource::Claude,
                vibex_core::ProviderNativeImportSource::CcSwitch,
            ],
        })
        .ok();

    let mut acp_configs = Vec::new();
    for profile in profiles
        .iter()
        .filter(|profile| profile.kind == vibex_core::ProviderKind::Acp)
    {
        if let Ok(config) = provider.get_acp_profile_config(profile.id.clone()) {
            acp_configs.push(vibex_core::RemoteAcpProfileConfigEntry {
                provider_profile_id: profile.id.clone(),
                config,
            });
        }
    }

    let mut agent_details = Vec::new();
    for agent in agents.iter().filter(|agent| agent.added) {
        let response = provider.list_agent_model_provider_profiles(
            vibex_core::AgentModelProviderProfileListRequest {
                agent_id: agent.id.clone(),
                include_disabled: true,
            },
        )?;
        let scoped_default = provider.get_agent_model_provider_default(
            vibex_core::AgentModelProviderDefaultRequest {
                scope: default_scope.clone(),
                agent_id: agent.id.clone(),
            },
        )?;
        let runtime_profiles = provider.list_agent_runtime_profiles(&agent.id)?;
        // The bundle already read every binding once; grouping here keeps the
        // Agent's own list in the same shape the filtered lookup returned.
        let bindings = agent_model_provider_bindings
            .iter()
            .filter(|binding| binding.agent_id == agent.id)
            .cloned()
            .collect::<Vec<_>>();

        let mut projections = Vec::new();
        for runtime_profile in &runtime_profiles {
            let runtime_bindings = bindings
                .iter()
                .filter(|binding| binding.runtime_profile_id == runtime_profile.id)
                .collect::<Vec<_>>();
            if runtime_bindings.is_empty() {
                if let Ok(capability) = provider.agent_provider_projection_capability(
                    vibex_core::AgentProviderProjectionCapabilityRequest {
                        runtime_profile_id: runtime_profile.id.clone(),
                        binding_id: None,
                    },
                ) {
                    projections.push(vibex_core::RemoteAgentProjectionEntry {
                        runtime_profile_id: runtime_profile.id.clone(),
                        binding_id: None,
                        capability,
                        preview: None,
                    });
                }
                continue;
            }
            for binding in runtime_bindings {
                let Ok(capability) = provider.agent_provider_projection_capability(
                    vibex_core::AgentProviderProjectionCapabilityRequest {
                        runtime_profile_id: runtime_profile.id.clone(),
                        binding_id: Some(binding.id.clone()),
                    },
                ) else {
                    continue;
                };
                let preview = provider
                    .preview_agent_provider_projection(
                        vibex_core::AgentProviderProjectionPreviewRequest {
                            binding_id: binding.id.clone(),
                            workspace_key: projection_workspace_key(&default_scope),
                        },
                    )
                    .ok();
                projections.push(vibex_core::RemoteAgentProjectionEntry {
                    runtime_profile_id: runtime_profile.id.clone(),
                    binding_id: Some(binding.id.clone()),
                    capability,
                    preview,
                });
            }
        }

        agent_details.push(vibex_core::RemoteManagementAgentDetail {
            agent_id: agent.id.clone(),
            profiles: response.profiles,
            default_profile_id: scoped_default.provider_profile_id.clone(),
            runtime_profiles,
            bindings,
            projections,
        });
    }

    let mcp_servers = provider.list_mcp_servers()?;
    let skills = provider.list_skills()?;
    let prompts = provider.list_prompts()?;
    let hooks = provider.list_hooks()?;
    let health_summaries = provider.list_health_summaries()?;
    let capability_summaries = provider.list_capability_summaries()?;
    let usage_summaries = provider.list_usage_summaries(vibex_core::ProviderUsageListRequest {
        provider_profile_ids: None,
        include_empty: true,
    })?;
    let native_exports =
        provider.list_native_exports(vibex_core::ProviderNativeExportListRequest {
            provider_profile_id: None,
            limit: Some(50),
        })?;

    let scheduled = management
        .scheduled()
        .list(vibex_core::ScheduledTaskListRequest {
            workspace_id: None,
            status: None,
            include_deleted: false,
            limit: Some(100),
        })?;
    let scheduled_runs =
        management
            .scheduled()
            .list_runs(vibex_core::ScheduledTaskRunListRequest {
                task_id: None,
                session_id: None,
                status: None,
                limit: Some(100),
            })?;
    let scheduled_attention =
        management
            .scheduled()
            .list_attention(vibex_core::ScheduledTaskAttentionListRequest {
                workspace_id: None,
                limit: Some(100),
            })?;
    let scheduled_audit =
        management
            .scheduled()
            .list_audit(vibex_core::ScheduledTaskAuditListRequest {
                workspace_id: None,
                status: None,
                limit: Some(100),
            })?;

    let automation_graphs =
        management
            .automation()
            .list(vibex_core::AutomationGraphListRequest {
                workspace_id: None,
                status: None,
                include_deleted: false,
                limit: Some(100),
            })?;
    let selected_graph_id = automation_graphs.first().map(|graph| graph.id.clone());
    let automation_runs =
        management
            .automation()
            .list_runs(vibex_core::AutomationRunListRequest {
                graph_id: selected_graph_id,
                status: None,
                limit: Some(100),
            })?;
    let automation_steps =
        management
            .automation()
            .list_steps(vibex_core::AutomationRunStepListRequest {
                run_id: None,
                node_id: None,
                status: None,
                limit: Some(500),
            })?;

    Ok(vibex_core::RemoteProviderManagementSnapshot {
        agents,
        catalog,
        profiles,
        model_provider_profiles,
        agent_model_provider_bindings,
        model_routes,
        agent_model_route_bindings,
        agent_model_source_defaults,
        native_import_preview,
        acp_configs,
        agent_details,
        mcp_servers,
        skills,
        prompts,
        hooks,
        health_summaries,
        capability_summaries,
        usage_summaries,
        native_exports,
        scheduled,
        scheduled_runs,
        scheduled_attention,
        scheduled_audit,
        automation_graphs,
        automation_runs,
        automation_steps,
        model_gateway: assemble_gateway_snapshot(management).ok(),
    })
}

/// Reads the gateway surface for the Config Center bundle.
///
/// A gateway that cannot be read is reported as absent rather than failing the
/// whole Config Center: every other section still has to open.
fn assemble_gateway_snapshot(
    management: &ManagementHandle,
) -> VibexResult<vibex_core::GatewaySnapshot> {
    let service = management.model_gateway();
    let provider = management.providers().service();
    let settings = service.settings().map_err(vibex_core::VibexError::from)?;
    let runtime_state = service.runtime_state();
    let profiles = provider.list_model_provider_profiles()?;
    let catalog = provider.gateway_model_catalog().unwrap_or_default();
    let account_states = management
        .providers()
        .service()
        .gateway_account_states()
        .unwrap_or_default();
    let now = vibex_core::unix_timestamp_ms();

    // The upstream set is read from the enabled groups, not from the settings:
    // the gateway owns no Provider list. This is a diagnostic view of who the
    // groups name, so a reader can see whose Keys are backing the routes.
    let route_members = provider.gateway_route_members().unwrap_or_default();
    let mut upstreams = Vec::new();
    for upstream_id in &route_members {
        let Some(profile) = profiles.iter().find(|profile| &profile.id == upstream_id) else {
            continue;
        };
        let keys = profile
            .credentials
            .iter()
            .map(|credential| {
                let state = account_states
                    .iter()
                    .find(|state| {
                        &state.model_provider_profile_id == upstream_id
                            && state.credential_id == credential.id
                    })
                    .map(|state| state.visibility_at(now))
                    .unwrap_or(vibex_core::GatewayKeyState::Ready);
                vibex_core::GatewayKeySummary {
                    credential_id: credential.id.clone(),
                    display_name: credential.display_label(),
                    masked_hint: credential.masked_hint.clone(),
                    state,
                    used_tokens: 0,
                    limits: settings.policy.account_limits.get(&credential.id).copied(),
                    models: credential.models.clone(),
                    proxy_url: credential.proxy_url.clone(),
                }
            })
            .collect::<Vec<_>>();
        upstreams.push(vibex_core::GatewayUpstreamSummary {
            model_provider_profile_id: upstream_id.clone(),
            display_name: profile.display_name.clone(),
            model_count: profile
                .configured_models
                .iter()
                .filter(|model| model.enabled)
                .count(),
            keys,
        });
    }

    let mut models = Vec::new();
    for model in catalog {
        // A group model has no single Provider: the group chooses one per
        // request, and naming one here would misreport what answers.
        models.push(vibex_core::GatewayModelSummary {
            model_provider_profile_id: vibex_core::ModelProviderProfileId::new(),
            provider_name: model.display_name.clone(),
            model_id: model.model.clone(),
            display_id: model.display_id(),
            wire_protocol_id: String::new(),
            route_id: model.route_id.clone(),
            source_count: model.source_count,
            model_count: model.model_count,
        });
    }

    Ok(vibex_core::GatewaySnapshot {
        settings,
        runtime: runtime_state,
        upstreams,
        models,
    })
}

#[cfg(test)]
mod management_snapshot_tests {
    use super::*;

    /// The Config Center depends on detected Agent versions being refreshed
    /// before capability state is read, and that ordering now lives here rather
    /// than in the desktop loader.
    #[test]
    fn snapshot_refreshes_versioned_agents_before_loading_capabilities() {
        let source = include_str!("lib.rs");
        let body = source
            .split_once("pub async fn assemble_management_snapshot(")
            .and_then(|(_, tail)| tail.split_once("\nfn projection_workspace_key("))
            .map(|(body, _)| body)
            .expect("management snapshot assembly should remain inspectable");
        let refresh = body
            .find("provider.refresh_detected_agent_versions()?")
            .expect("assembly must refresh detected Agent versions");
        let agent_list = body
            .find("let agents = provider")
            .expect("assembly must load Agent snapshots");
        assert!(
            refresh < agent_list,
            "versioned Agent identity must be refreshed before capability state is loaded"
        );
    }

    /// The bundle has to assemble against a home that has no Providers yet.
    ///
    /// This is the regression guard rather than a source check: the assembly
    /// used to ask for bindings with neither an Agent nor a Provider, and that
    /// request is refused, so the whole Config Center came back as an error and
    /// the desktop fell back to default snapshots — a gateway stuck on
    /// "starting" and an empty Providers list.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn management_snapshot_assembles_on_a_home_with_no_providers() {
        let directory = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_test(directory.path());
        let runtime = DesktopRuntime::start(config).await.unwrap();

        let snapshot = assemble_management_snapshot(
            &runtime.management(),
            vibex_core::ProviderProfileDefaultScope {
                kind: vibex_core::ProviderDefaultScopeKind::Global,
                project_id: None,
                workspace_id: None,
            },
            false,
        )
        .await
        .expect("the Config Center bundle must assemble without any Providers");

        // An empty home is the honest start now that the local default
        // placeholders are gone. The point is not that something exists but
        // that an empty answer is reported as empty: the unfiltered binding
        // read used to fail the whole bundle even here.
        assert!(
            snapshot.model_provider_profiles.is_empty(),
            "a home with no Providers must report none, not a placeholder"
        );
        // An absent gateway would make the desktop fall back to a default
        // snapshot, which is what disguised the failure as "starting".
        let gateway = snapshot
            .model_gateway
            .expect("the bundle must report the gateway, not leave it absent");
        assert!(
            gateway.runtime.status != vibex_core::ModelGatewayStatus::Starting,
            "a gateway that never started must report a terminal state, not Starting"
        );

        runtime.shutdown().await.unwrap();
    }

    /// Regression test for issue #34: adding a custom ACP Agent must not cause
    /// the subsequent Config Center snapshot refresh to fail with
    /// `agent_not_found`, and the custom Agent must stay visible in both the
    /// management bundle and the runtime option catalog.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn management_snapshot_and_runtime_catalog_include_custom_acp_agent() {
        let directory = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_test(directory.path());
        let runtime = DesktopRuntime::start(config).await.unwrap();
        let agent_id = vibex_core::AgentId::parse("code-duck").unwrap();

        runtime
            .management()
            .providers()
            .management()
            .create_custom_agent(vibex_core::CustomAgentCreateRequest {
                agent_id: agent_id.clone(),
                label: "Code Duck".to_string(),
                description: Some("Mistral Vibe ACP".to_string()),
                command: vibex_core::AgentCommandConfig {
                    command: "vibe-acp".to_string(),
                    args: Vec::new(),
                },
                env: Default::default(),
            })
            .expect("custom ACP Agent creation must succeed");

        let snapshot = assemble_management_snapshot(
            &runtime.management(),
            vibex_core::ProviderProfileDefaultScope {
                kind: vibex_core::ProviderDefaultScopeKind::Global,
                project_id: None,
                workspace_id: None,
            },
            false,
        )
        .await
        .expect("Config Center snapshot must assemble with a custom ACP Agent");

        assert!(
            snapshot.agents.iter().any(|agent| {
                agent.id == agent_id && agent.source_kind == vibex_core::AgentSourceKind::Custom
            }),
            "management snapshot agents must include the custom ACP Agent"
        );
        assert!(
            snapshot.catalog.agents.iter().any(|agent| {
                agent.id == agent_id && agent.source_kind == vibex_core::AgentSourceKind::Custom
            }),
            "management snapshot catalog must include the custom ACP Agent"
        );
        assert!(
            snapshot
                .agent_details
                .iter()
                .any(|detail| detail.agent_id == agent_id),
            "management snapshot agent_details must include the custom ACP Agent"
        );

        let runtime_catalog = runtime
            .agent
            .runtime_catalog()
            .list()
            .await
            .expect("runtime option catalog must list with a custom ACP Agent");
        assert!(
            runtime_catalog
                .agents
                .iter()
                .any(|agent| agent.agent_id == agent_id),
            "runtime option catalog must retain the custom ACP Agent"
        );

        runtime.shutdown().await.unwrap();
    }
}

fn projection_workspace_key(scope: &vibex_core::ProviderProfileDefaultScope) -> String {
    scope
        .workspace_id
        .as_ref()
        .map(|workspace_id| workspace_id.as_str().to_string())
        .or_else(|| {
            scope
                .project_id
                .as_ref()
                .map(|project_id| project_id.as_str().to_string())
        })
        .unwrap_or_else(|| "management-global".to_string())
}

/// Serves the Config Center read bundle to the gateway.
///
/// The dispatcher is built before the runtime that owns the management handles,
/// so the handle slot is filled once the runtime exists.
pub type ManagementHandleCell = Arc<std::sync::OnceLock<ManagementHandle>>;
pub type DesktopRuntimeWeakCell = Arc<std::sync::OnceLock<Weak<DesktopRuntime>>>;

pub struct ManagementSnapshotSource {
    management: ManagementHandleCell,
    runtime: DesktopRuntimeWeakCell,
}

impl ManagementSnapshotSource {
    pub fn new() -> (Self, ManagementHandleCell, DesktopRuntimeWeakCell) {
        let cell = Arc::new(std::sync::OnceLock::new());
        let runtime_cell = Arc::new(std::sync::OnceLock::new());
        (
            Self {
                management: cell.clone(),
                runtime: runtime_cell.clone(),
            },
            cell,
            runtime_cell,
        )
    }

    fn open_db(&self, fallback_path: &Path) -> VibexResult<PooledDbConnection> {
        if let Some(runtime) = self.runtime.get().and_then(Weak::upgrade) {
            runtime.db_pool.open_migrated()
        } else {
            DbConnectionPool::with_capacity(fallback_path, 0, 0).open_migrated()
        }
    }
}

fn load_desktop_speech_state(runtime: &DesktopRuntime) -> vibex_desktop_model::SpeechUiState {
    let path = runtime.ui_state_path();
    let mut speech = if path.exists() {
        vibex_desktop_model::UiStateStore::new(path)
            .load_read_only()
            .map(|loaded| loaded.state.speech)
            .unwrap_or_default()
    } else {
        vibex_desktop_model::SpeechUiState::default()
    };
    speech.normalize();
    speech
}

fn resolve_desktop_speech_status(runtime: &DesktopRuntime) -> vibex_core::DesktopSpeechStatus {
    let speech = load_desktop_speech_state(runtime);
    if !speech.enabled || speech.stt_source == vibex_desktop_model::SpeechSttSource::Off {
        return vibex_core::DesktopSpeechStatus {
            available: false,
            source: "off".to_string(),
            model_ready: false,
        };
    }
    match speech.stt_source {
        vibex_desktop_model::SpeechSttSource::Off => vibex_core::DesktopSpeechStatus {
            available: false,
            source: "off".to_string(),
            model_ready: false,
        },
        vibex_desktop_model::SpeechSttSource::Builtin => {
            let model_id = if speech.builtin_model_id.trim().is_empty() {
                vibex_desktop_model::DEFAULT_SPEECH_BUILTIN_MODEL_ID
            } else {
                speech.builtin_model_id.trim()
            };
            let model_ready = runtime.speech().is_builtin_model_ready(model_id);
            vibex_core::DesktopSpeechStatus {
                available: true,
                source: "builtin".to_string(),
                model_ready,
            }
        }
        vibex_desktop_model::SpeechSttSource::LocalLoopback => {
            let ready = vibex_realtime::validate_loopback_base_url(&speech.local_base_url).is_ok();
            vibex_core::DesktopSpeechStatus {
                available: ready,
                source: "local_loopback".to_string(),
                model_ready: ready,
            }
        }
        vibex_desktop_model::SpeechSttSource::Provider => {
            let ready = runtime.resolve_speech_transcription_source(&speech).is_ok();
            vibex_core::DesktopSpeechStatus {
                available: ready,
                source: "provider".to_string(),
                model_ready: ready,
            }
        }
    }
}

/// Decodes an in-memory RIFF/WAVE PCM16LE buffer (mono or stereo) into
/// canonical 16 kHz mono PCM16 samples for [`vibex_speech::SpeechService`].
fn decode_pcm16_wav_to_16k(wav: &[u8]) -> Option<Vec<i16>> {
    if wav.len() < 44 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12usize;
    let mut audio_format: Option<u16> = None;
    let mut channels: Option<u16> = None;
    let mut sample_rate: Option<u32> = None;
    let mut bits_per_sample: Option<u16> = None;
    let mut pcm_bytes: Option<&[u8]> = None;

    while offset + 8 <= wav.len() {
        let chunk_id = &wav[offset..offset + 4];
        let chunk_len = u32::from_le_bytes([
            wav[offset + 4],
            wav[offset + 5],
            wav[offset + 6],
            wav[offset + 7],
        ]) as usize;
        let data_start = offset + 8;
        let data_end = data_start.saturating_add(chunk_len).min(wav.len());
        if chunk_id == b"fmt " && data_end.saturating_sub(data_start) >= 16 {
            let f = &wav[data_start..data_end];
            audio_format = Some(u16::from_le_bytes([f[0], f[1]]));
            channels = Some(u16::from_le_bytes([f[2], f[3]]));
            sample_rate = Some(u32::from_le_bytes([f[4], f[5], f[6], f[7]]));
            bits_per_sample = Some(u16::from_le_bytes([f[14], f[15]]));
        } else if chunk_id == b"data" {
            pcm_bytes = Some(&wav[data_start..data_end]);
            break;
        }
        let padded = chunk_len.saturating_add(chunk_len & 1);
        offset = data_start.saturating_add(padded);
    }

    let (1, Some(ch @ (1 | 2)), Some(hz), Some(16), Some(raw)) = (
        audio_format?,
        channels,
        sample_rate,
        bits_per_sample,
        pcm_bytes,
    ) else {
        return None;
    };
    if hz == 0 || raw.len() < 2 {
        return None;
    }

    let mono: Vec<i16> = if ch == 1 {
        raw.as_chunks::<2>()
            .0
            .iter()
            .map(|&pair| i16::from_le_bytes(pair))
            .collect()
    } else {
        raw.as_chunks::<4>()
            .0
            .iter()
            .map(|&quad| {
                let l = i32::from(i16::from_le_bytes([quad[0], quad[1]]));
                let r = i32::from(i16::from_le_bytes([quad[2], quad[3]]));
                ((l + r) / 2) as i16
            })
            .collect()
    };

    if mono.is_empty() {
        return None;
    }
    Some(vibex_realtime::resample_pcm16_mono(
        &mono,
        hz,
        vibex_realtime::CAPTURE_SAMPLE_RATE_HZ,
    ))
}

#[async_trait]
impl vibex_remote::RemoteManagementSnapshotSource for ManagementSnapshotSource {
    async fn management_snapshot(
        &self,
        default_scope: vibex_core::ProviderProfileDefaultScope,
        refresh_agent_versions: bool,
    ) -> VibexResult<vibex_core::RemoteProviderManagementSnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        assemble_management_snapshot(management, default_scope, refresh_agent_versions).await
    }

    async fn model_capability_suggestion(
        &self,
        request: vibex_core::ModelCapabilitySuggestionRequest,
    ) -> VibexResult<Option<vibex_core::GatewayCapabilitySuggestion>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        Ok(management
            .model_catalog()
            .suggest(
                &request.provider_id,
                &request.model_id,
                vibex_core::unix_timestamp_ms(),
            )
            .map(|suggestion| vibex_core::GatewayCapabilitySuggestion {
                approximate: suggestion.source.is_approximate(),
                fields: suggestion
                    .fields()
                    .into_iter()
                    .map(|(field, value)| vibex_core::GatewayCapabilityField {
                        field: field.to_string(),
                        value,
                    })
                    .collect(),
            }))
    }

    async fn catalog_offered_models(
        &self,
        request: vibex_core::CatalogOfferedModelsRequest,
    ) -> VibexResult<Vec<vibex_core::CatalogOfferedModel>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let models = management
            .model_catalog()
            .offered_models(&request.provider_id, vibex_core::unix_timestamp_ms());
        let prefix = request
            .only
            .as_deref()
            .map(str::trim)
            .filter(|only| !only.is_empty());
        Ok(models
            .into_iter()
            .filter(|model| prefix.is_none_or(|prefix| model.id.starts_with(prefix)))
            .map(|model| vibex_core::CatalogOfferedModel {
                id: model.id,
                display_name: model.display_name,
                context_tokens: model.context_tokens,
                output_tokens: model.output_tokens,
                reasoning: model.reasoning,
                image_input: model.image_input,
                pdf_input: model.pdf_input,
                temperature: model.temperature,
            })
            .collect())
    }

    async fn model_canonical_ids(
        &self,
        request: vibex_core::ModelCanonicalIdsRequest,
    ) -> VibexResult<Vec<vibex_core::ModelCanonicalId>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let state = management
            .model_catalog()
            .load(vibex_core::unix_timestamp_ms());
        let catalog = state.catalog();
        Ok(request
            .models
            .into_iter()
            .map(|lookup| vibex_core::ModelCanonicalId {
                canonical_model_id: catalog.and_then(|catalog| {
                    catalog.canonical_model_id(&lookup.provider_id, &lookup.model_id)
                }),
                provider_id: lookup.provider_id,
                model_id: lookup.model_id,
            })
            .collect())
    }

    async fn model_gateway_snapshot(&self) -> VibexResult<vibex_core::GatewaySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        assemble_gateway_snapshot(management)
    }

    async fn update_model_gateway_settings(
        &self,
        request: vibex_core::GatewaySettingsUpdateRequest,
    ) -> VibexResult<vibex_core::GatewaySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let service = management.model_gateway();
        let provider = management.providers().service();
        {
            let connection = self.open_db(service.database_path())?;
            let current = vibex_db::ModelGatewaySettingsRepository::get_or_create(&connection)?;
            // A Key command names a Provider and a Key; both have to be real and
            // still named by an enabled group before anything is written. The
            // group list is the gateway's only upstream set.
            let profiles = provider.list_model_provider_profiles()?;
            let route_members = provider.gateway_route_members().unwrap_or_default();
            for update in &request.account_updates {
                update.validate()?;
                if !route_members.contains(&update.model_provider_profile_id) {
                    return Err(VibexError::validation(
                        "model_gateway_account_upstream_unknown",
                        "the account update names a Provider that no enabled route group uses",
                    ));
                }
                let profile = profiles
                    .iter()
                    .find(|profile| profile.id == update.model_provider_profile_id)
                    .ok_or_else(|| {
                        VibexError::validation(
                            "model_gateway_account_provider_unknown",
                            "the account update names a Provider that does not exist",
                        )
                    })?;
                if !profile
                    .credentials
                    .iter()
                    .any(|credential| credential.id == update.credential_id)
                {
                    return Err(VibexError::validation(
                        "model_gateway_account_key_unknown",
                        "the account update names a Key that this Provider does not have",
                    ));
                }
            }
            let mut policy = current.policy.clone();
            policy.token_limit = request.token_limit;
            policy.account_limits = request.account_limits;
            policy.translate = request.translate;
            if let Some(user_agent_mode) = request.user_agent_mode {
                policy.user_agent_mode = user_agent_mode;
            }
            policy.error_rate_warn_percent = request.error_rate_warn_percent;
            policy.latency_warn_ms = request.latency_warn_ms;
            policy.default_connect_timeout_ms = request.default_connect_timeout_ms;
            policy.default_request_timeout_ms = request.default_request_timeout_ms;
            policy.default_stream_idle_timeout_ms = request.default_stream_idle_timeout_ms;
            policy.cooldown_overrides_ms = request.cooldown_overrides_ms.clone();
            for update in &request.account_updates {
                match update.preferred {
                    Some(true) => {
                        policy.preferred_keys.insert(
                            update.model_provider_profile_id.clone(),
                            update.credential_id.clone(),
                        );
                    }
                    Some(false)
                        if policy.preferred_keys.get(&update.model_provider_profile_id)
                            == Some(&update.credential_id) =>
                    {
                        policy
                            .preferred_keys
                            .remove(&update.model_provider_profile_id);
                    }
                    // The guard covers clearing this Key's preference; a
                    // different Key's preference is left alone.
                    Some(false) | None => {}
                }
            }
            policy.validate()?;
            let mut next = current.clone();
            next.display_name = request.display_name;
            next.policy = policy;
            next.revision = request.expected_revision.saturating_add(1);
            vibex_db::ModelGatewaySettingsRepository::update(
                &connection,
                &next,
                request.expected_revision,
            )?;
            // Enabled/disabled is per-Key durable state rather than policy, so it
            // is written beside the settings that carried the command.
            let now = vibex_core::unix_timestamp_ms();
            for update in &request.account_updates {
                if update.enabled.is_some() {
                    vibex_db::ModelProviderAccountStateRepository::apply_update(
                        &connection,
                        update,
                        now,
                    )?;
                }
            }
        }
        service.invalidate_snapshot();
        // Enabling or disabling must reach the listener now, not on the next
        // runtime start: the switch is the user's control over a live service.
        if let Err(error) = service.apply_policy().await {
            tracing::warn!(
                target: "vibex_model_gateway",
                error_code = %error.code(),
                "the gateway policy changed but the listener did not follow"
            );
        }
        match service.base_url() {
            Some(base_url) => {
                let catalog = provider
                    .gateway_model_catalog()
                    .map(|catalog| {
                        catalog
                            .into_iter()
                            .map(|model| model.display_id())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                provider.refresh_gateway_profiles(&base_url, &catalog)?;
            }
            None => {
                // A stopped listener cannot serve its hidden Profiles. Removing
                // them is what actually returns every bound Agent to its direct
                // Provider; the durable gateway-Agent choice stays in the DB.
                provider.deactivate_gateway_profiles()?;
            }
        }
        assemble_gateway_snapshot(management)
    }

    async fn add_model_provider_credential(
        &self,
        request: vibex_core::AddModelProviderCredentialRequest,
    ) -> VibexResult<vibex_core::ModelProviderProfile> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let profile = management
            .providers()
            .service()
            .add_model_provider_credential(request)?;
        management.model_gateway().invalidate_snapshot();
        Ok(profile)
    }

    async fn remove_model_provider_credential(
        &self,
        request: vibex_core::RemoveModelProviderCredentialRequest,
    ) -> VibexResult<vibex_core::ModelProviderProfile> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let profile = management
            .providers()
            .service()
            .remove_model_provider_credential(request)?;
        management.model_gateway().invalidate_snapshot();
        Ok(profile)
    }

    async fn set_model_gateway_enabled(
        &self,
        enabled: bool,
    ) -> VibexResult<vibex_core::GatewaySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let service = management.model_gateway();
        let provider = management.providers().service();
        {
            let connection = self.open_db(service.database_path())?;
            let current = vibex_db::ModelGatewaySettingsRepository::get_or_create(&connection)?;
            let mut next = current.clone();
            next.policy.enabled = enabled;
            next.revision = current.revision.saturating_add(1);
            next.policy.validate()?;
            vibex_db::ModelGatewaySettingsRepository::update(&connection, &next, current.revision)?;
        }
        service.invalidate_snapshot();
        let _ = service.apply_policy().await;
        match service.base_url() {
            Some(base_url) => {
                let catalog = provider
                    .gateway_model_catalog()
                    .map(|catalog| {
                        catalog
                            .into_iter()
                            .map(|model| model.display_id())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                provider.refresh_gateway_profiles(&base_url, &catalog)?;
            }
            None => {
                // A stopped listener cannot serve its hidden Profiles. Removing
                // them is what actually returns every bound Agent to its direct
                // Provider; the durable gateway-Agent choice stays in the DB.
                provider.deactivate_gateway_profiles()?;
            }
        }
        assemble_gateway_snapshot(management)
    }

    async fn set_model_gateway_agent(
        &self,
        _request: vibex_core::GatewayAgentUpdateRequest,
    ) -> VibexResult<vibex_core::GatewaySnapshot> {
        // An Agent reaches the gateway by binding a route group, so there is no
        // per-Agent gateway switch to set. This entry point survives only so an
        // older client gets a refusal it can read instead of an unknown-variant
        // decode failure.
        Err(VibexError::validation(
            "model_gateway_agent_scope_removed",
            "bind a route group to the Agent instead of switching the gateway per Agent",
        ))
    }

    async fn answer_model_gateway_failover(
        &self,
        prompt_id: vibex_core::RequestId,
        answer: vibex_core::GatewayFailoverAnswer,
    ) -> VibexResult<bool> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        Ok(management
            .model_gateway()
            .answer_failover(&prompt_id, answer))
    }

    async fn model_gateway_requests(
        &self,
        query: vibex_core::GatewayRequestQuery,
    ) -> VibexResult<Vec<vibex_core::GatewayRequestSummary>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let logs = management
            .model_gateway()
            .request_history(&query)
            .map_err(VibexError::from)?;
        let profiles = management
            .providers()
            .service()
            .list_model_provider_profiles()?;
        Ok(logs
            .into_iter()
            .map(|log| vibex_core::GatewayRequestSummary::from_log(log, &profiles))
            .collect())
    }

    async fn clear_model_gateway_requests(&self) -> VibexResult<usize> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .model_gateway()
            .clear_requests()
            .map_err(VibexError::from)
    }

    async fn operator_status(&self) -> VibexResult<vibex_core::OperatorStatusSnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.operator().status()
    }

    async fn update_operator_config(
        &self,
        config: vibex_core::OperatorConfig,
    ) -> VibexResult<vibex_core::OperatorStatusSnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.operator().update_config(config).await
    }

    async fn list_operator_principals(&self) -> VibexResult<Vec<vibex_core::OperatorPrincipal>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.operator().list_principals()
    }

    async fn issue_operator_token(
        &self,
        request: vibex_core::OperatorIssueTokenRequest,
    ) -> VibexResult<vibex_core::OperatorIssuedToken> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.operator().issue_token(&request)
    }

    async fn rotate_operator_token(
        &self,
        request: vibex_core::OperatorRotateTokenRequest,
    ) -> VibexResult<vibex_core::OperatorIssuedToken> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.operator().rotate_token(&request)
    }

    async fn update_operator_principal(
        &self,
        request: vibex_core::OperatorUpdatePrincipalRequest,
    ) -> VibexResult<vibex_core::OperatorPrincipal> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.operator().update_principal(&request)
    }

    async fn revoke_operator_principal(
        &self,
        principal_id: vibex_core::OperatorPrincipalId,
    ) -> VibexResult<vibex_core::OperatorPrincipal> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.operator().revoke_principal(&principal_id)
    }

    async fn delete_operator_principal(
        &self,
        principal_id: vibex_core::OperatorPrincipalId,
    ) -> VibexResult<vibex_core::OperatorPrincipal> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.operator().delete_principal(&principal_id)
    }

    async fn reveal_operator_token_secret(
        &self,
        principal_id: vibex_core::OperatorPrincipalId,
    ) -> VibexResult<vibex_core::OperatorTokenSecret> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.operator().reveal_token_secret(&principal_id)
    }

    async fn list_operator_audit(
        &self,
        request: vibex_core::OperatorAuditListRequest,
    ) -> VibexResult<Vec<vibex_core::OperatorAuditRecord>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.operator().list_audit(&request)
    }

    async fn delete_model_provider_profile(
        &self,
        profile_id: vibex_core::ModelProviderProfileId,
    ) -> VibexResult<bool> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .providers()
            .management()
            .delete_model_provider_profile(&profile_id)?;
        management.refresh_gateway_catalog()?;
        Ok(true)
    }

    async fn model_gateway_inflight(&self) -> VibexResult<Vec<vibex_core::GatewayInflight>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        Ok(management.model_gateway().inflight_requests())
    }

    async fn list_model_routes(&self) -> VibexResult<Vec<vibex_core::ModelRoute>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.providers().service().list_model_routes()
    }

    async fn list_all_agent_model_route_bindings(
        &self,
    ) -> VibexResult<Vec<vibex_core::AgentModelRouteBinding>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .providers()
            .service()
            .list_all_agent_model_route_bindings()
    }

    async fn create_model_route(
        &self,
        route: vibex_core::ModelRoute,
    ) -> VibexResult<vibex_core::ModelRoute> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let created = management.providers().service().create_model_route(route)?;
        management.refresh_gateway_catalog()?;
        Ok(created)
    }

    async fn update_model_route(
        &self,
        request: vibex_core::ModelRouteUpdateRequest,
    ) -> VibexResult<vibex_core::ModelRoute> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let updated = management
            .providers()
            .service()
            .update_model_route(request.route, request.expected_revision)?;
        management.refresh_gateway_catalog()?;
        Ok(updated)
    }

    async fn delete_model_route(
        &self,
        request: vibex_core::ModelRouteDeleteRequest,
    ) -> VibexResult<bool> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let deleted = management
            .providers()
            .service()
            .delete_model_route(&request.model_route_id)?;
        management.refresh_gateway_catalog()?;
        Ok(deleted)
    }

    async fn bind_agent_model_route(
        &self,
        request: vibex_core::AgentModelRouteBindRequest,
    ) -> VibexResult<vibex_core::AgentModelRouteBinding> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let binding = management.providers().service().bind_model_route(
            &request.agent_id,
            &request.model_route_id,
            request.make_default,
        )?;
        management.refresh_gateway_catalog()?;
        Ok(binding)
    }

    async fn unbind_agent_model_route(
        &self,
        request: vibex_core::AgentModelRouteUnbindRequest,
    ) -> VibexResult<bool> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let removed = management
            .providers()
            .service()
            .unbind_model_route(&request.agent_id, &request.model_route_id)?;
        management.refresh_gateway_catalog()?;
        Ok(removed)
    }

    async fn set_agent_default_model_route(
        &self,
        request: vibex_core::AgentModelRouteDefaultRequest,
    ) -> VibexResult<()> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .providers()
            .service()
            .set_agent_default_model_route(&request.agent_id, &request.model_route_id)
    }

    async fn model_catalog_status(&self) -> VibexResult<vibex_core::ModelCatalogStatus> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        Ok(management.model_catalog_status())
    }

    async fn refresh_model_catalog(&self) -> VibexResult<vibex_core::ModelCatalogStatus> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.refresh_model_catalog().await
    }

    async fn test_model_provider_proxy(
        &self,
        request: vibex_core::ModelProviderProxyTestRequest,
    ) -> VibexResult<vibex_core::ModelProviderTestResult> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let service = management.providers().management();
        tokio::task::spawn_blocking(move || service.test_model_provider_proxy(request))
            .await
            .map_err(|error| {
                VibexError::process(
                    "provider_probe_task_failed",
                    format!("the provider proxy probe task did not complete: {error}"),
                )
            })?
    }

    async fn probe_model_provider_endpoints(
        &self,
        request: vibex_core::ModelProviderEndpointProbeRequest,
    ) -> VibexResult<vibex_core::ModelProviderEndpointProbeResponse> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let service = management.providers().management();
        tokio::task::spawn_blocking(move || service.probe_model_provider_endpoints(request))
            .await
            .map_err(|error| {
                VibexError::process(
                    "provider_probe_task_failed",
                    format!("the provider endpoint probe task did not complete: {error}"),
                )
            })?
    }

    async fn get_agent_model_provider_profile_detail(
        &self,
        request: vibex_core::AgentModelProviderProfileDetailRequest,
    ) -> VibexResult<vibex_core::ProviderProfile> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .providers()
            .management()
            .get_profile(&request.provider_profile_id)?
            .ok_or_else(|| {
                VibexError::validation(
                    "provider_profile_not_found",
                    "the provider profile was not found",
                )
            })
    }

    async fn helper_complete(
        &self,
        request: vibex_core::HelperCompletionRequest,
    ) -> VibexResult<vibex_core::HelperCompletion> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let gateway = management.model_gateway();
        let providers = management.providers().service();
        helper_ai::complete(&gateway, &providers, request).await
    }

    async fn speech_status(&self) -> VibexResult<vibex_core::DesktopSpeechStatus> {
        let Some(runtime) = self.runtime.get().and_then(Weak::upgrade) else {
            return Ok(vibex_core::DesktopSpeechStatus {
                available: false,
                source: "off".to_string(),
                model_ready: false,
            });
        };
        Ok(resolve_desktop_speech_status(&runtime))
    }

    async fn prepare_speech(&self) -> VibexResult<bool> {
        let Some(runtime) = self.runtime.get().and_then(Weak::upgrade) else {
            return Ok(false);
        };
        let speech = load_desktop_speech_state(&runtime);
        if !speech.enabled || speech.stt_source == vibex_desktop_model::SpeechSttSource::Off {
            return Ok(false);
        }
        match speech.stt_source {
            vibex_desktop_model::SpeechSttSource::Off => Ok(false),
            vibex_desktop_model::SpeechSttSource::Builtin => {
                let model_id = if speech.builtin_model_id.trim().is_empty() {
                    vibex_desktop_model::DEFAULT_SPEECH_BUILTIN_MODEL_ID.to_string()
                } else {
                    speech.builtin_model_id.trim().to_string()
                };
                let service = runtime.speech();
                if !service.is_builtin_model_ready(&model_id) {
                    return Ok(false);
                }
                let acceleration = speech.acceleration;
                let idle_unload_secs = speech.idle_unload_secs;
                tokio::spawn(async move {
                    service
                        .prepare_model_if_installed(&model_id, acceleration, idle_unload_secs)
                        .await;
                });
                Ok(true)
            }
            vibex_desktop_model::SpeechSttSource::LocalLoopback => {
                Ok(vibex_realtime::validate_loopback_base_url(&speech.local_base_url).is_ok())
            }
            vibex_desktop_model::SpeechSttSource::Provider => {
                Ok(runtime.resolve_speech_transcription_source(&speech).is_ok())
            }
        }
    }

    async fn transcribe_audio(
        &self,
        request: vibex_core::TranscribeAudioRequest,
    ) -> VibexResult<vibex_core::TranscribeAudioResponse> {
        use base64::Engine as _;

        const MAX_REMOTE_SPEECH_WAV_BYTES: usize = 25 * 1024 * 1024;
        if request.wav_base64.len() > MAX_REMOTE_SPEECH_WAV_BYTES * 4 / 3 + 16 {
            return Err(VibexError::validation(
                "speech_audio_too_large",
                "dictation audio exceeds the 25 MiB remote transcription ceiling",
            ));
        }
        let wav = base64::engine::general_purpose::STANDARD
            .decode(request.wav_base64.trim())
            .map_err(|_| {
                VibexError::validation("speech_audio_invalid", "dictation WAV base64 is invalid")
            })?;
        if wav.is_empty() || wav.len() > MAX_REMOTE_SPEECH_WAV_BYTES {
            return Err(VibexError::validation(
                "speech_audio_invalid",
                "dictation WAV payload is empty or exceeds size bounds",
            ));
        }
        let request_language = {
            let trimmed = request.language.trim();
            (!trimmed.is_empty() && trimmed != "auto").then(|| trimmed.to_string())
        };
        let explicit_provider_override = request
            .provider_profile_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
            || request
                .model
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());

        if !explicit_provider_override {
            let runtime = self.runtime.get().and_then(Weak::upgrade).ok_or_else(|| {
                VibexError::process(
                    "desktop_runtime_unavailable",
                    "the desktop runtime is not installed yet",
                )
            })?;
            let speech = load_desktop_speech_state(&runtime);
            let Some(source) = runtime.resolve_speech_transcription_source(&speech)? else {
                return Err(VibexError::validation(
                    "speech_not_enabled",
                    "speech recognition is not enabled in desktop Settings > Speech",
                ));
            };
            let text = match source {
                vibex_speech::SpeechTranscriptionSource::Builtin {
                    model_id,
                    acceleration,
                    idle_unload_secs,
                    language,
                } => {
                    let resolved_id = if model_id.trim().is_empty() {
                        vibex_desktop_model::DEFAULT_SPEECH_BUILTIN_MODEL_ID.to_string()
                    } else {
                        model_id.trim().to_string()
                    };
                    let service = runtime.speech();
                    if !service.is_builtin_model_ready(&resolved_id) {
                        let _ = service.start_model_download(resolved_id).await;
                        return Err(VibexError::validation(
                            "speech_model_downloading",
                            "offline speech model is downloading on desktop; try again once installation finishes",
                        ));
                    }
                    let pcm_16k = decode_pcm16_wav_to_16k(&wav).ok_or_else(|| {
                        VibexError::validation(
                            "speech_audio_invalid",
                            "dictation WAV payload must be 16-bit PCM RIFF/WAVE audio",
                        )
                    })?;
                    let effective_source = vibex_speech::SpeechTranscriptionSource::Builtin {
                        model_id: resolved_id,
                        acceleration,
                        idle_unload_secs,
                        language: language.or(request_language),
                    };
                    service
                        .transcribe_pcm_16k(&pcm_16k, &effective_source)
                        .await
                        .map_err(|err| {
                            VibexError::process("speech_transcribe_failed", err.to_string())
                        })?
                }
                vibex_speech::SpeechTranscriptionSource::HttpEndpoint(mut endpoint) => {
                    if endpoint.language.is_none() {
                        endpoint.language = request_language;
                    }
                    vibex_realtime::transcribe_wav(&endpoint, &wav)
                        .await
                        .map_err(|err| {
                            VibexError::process("speech_transcribe_failed", err.to_string())
                        })?
                }
            };
            return Ok(vibex_core::TranscribeAudioResponse { text });
        }

        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let providers = management.providers().service();
        let (base_url, bearer_token) = if let Some(pid) = request
            .provider_profile_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Ok(resolved) = crate::bot_live::resolve_provider_http_endpoint(&providers, pid)
        {
            resolved
        } else {
            let profiles = providers.list_model_provider_profiles()?;
            let mut picked = None;
            for profile in profiles {
                if profile.status != vibex_core::ModelProviderProfileStatus::Enabled {
                    continue;
                }
                if let Ok((url, secret)) =
                    crate::bot_live::resolve_provider_http_endpoint(&providers, profile.id.as_str())
                    && secret.as_deref().is_some_and(|s| !s.trim().is_empty())
                {
                    picked = Some((url, secret));
                    break;
                }
            }
            picked.ok_or_else(|| {
                VibexError::validation(
                    "speech_provider_not_configured",
                    "no enabled Provider Profile with an HTTP endpoint and API key is configured on the remote runtime",
                )
            })?
        };
        let model = request
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or("whisper-1")
            .to_string();
        let endpoint = vibex_realtime::ComposedSttEndpoint {
            base_url,
            model,
            language: request_language,
            bearer_token,
            local_loopback_only: false,
            timeout: std::time::Duration::from_secs(30),
        };
        let text = vibex_realtime::transcribe_wav(&endpoint, &wav)
            .await
            .map_err(|err| VibexError::process("speech_transcribe_failed", err.to_string()))?;
        Ok(vibex_core::TranscribeAudioResponse { text })
    }

    async fn relay_status(&self) -> VibexResult<vibex_core::RelayStatusSummary> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let status = management.relay().get_status().await;
        let state = match status.state {
            RelayClientConnectionState::Disabled => vibex_core::RelayConnectionState::Disabled,
            RelayClientConnectionState::Disconnected => {
                vibex_core::RelayConnectionState::Disconnected
            }
            RelayClientConnectionState::Connecting => vibex_core::RelayConnectionState::Connecting,
            RelayClientConnectionState::Connected => vibex_core::RelayConnectionState::Connected,
            RelayClientConnectionState::Retrying => vibex_core::RelayConnectionState::Retrying,
            RelayClientConnectionState::Degraded => vibex_core::RelayConnectionState::Degraded,
            RelayClientConnectionState::Error => vibex_core::RelayConnectionState::Error,
        };
        Ok(vibex_core::RelayStatusSummary {
            state,
            room_id: status.room_id,
            pc_peer_id: status.pc_peer_id,
            pc_public_key: status.pc_public_key,
            reconnect_attempt: status.reconnect_attempt,
            next_retry_at_ms: status.next_retry_at_ms,
            last_error: status.last_error,
        })
    }

    async fn list_im_channels(&self) -> VibexResult<Vec<vibex_core::ImChannelSummary>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.im_channels().list_channels().await
    }

    async fn create_im_channel(
        &self,
        draft: vibex_core::ImChannelDraft,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.im_channels().create_channel(draft).await
    }

    async fn set_im_channel_enabled(
        &self,
        request: vibex_core::ImChannelEnabledRequest,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .im_channels()
            .set_channel_enabled(&request.channel_id, request.enabled)
            .await
    }

    async fn set_im_channel_bot_token(
        &self,
        request: vibex_core::ImChannelSecretUpdateRequest,
    ) -> VibexResult<()> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .im_channels()
            .set_bot_token(&request.channel_id, &request.bot_token)
            .await
    }

    async fn set_im_channel_app_secret(
        &self,
        request: vibex_core::ImChannelAppSecretUpdateRequest,
    ) -> VibexResult<()> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .im_channels()
            .set_app_secret(&request.channel_id, &request.app_secret)
            .await
    }

    async fn delete_im_channel(&self, channel_id: vibex_core::ImChannelId) -> VibexResult<()> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.im_channels().delete_channel(&channel_id).await
    }

    async fn set_im_channel_default_session(
        &self,
        request: vibex_core::ImChannelDefaultSessionUpdate,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .im_channels()
            .set_default_session(&request.channel_id, request.default_session)
            .await
    }

    async fn set_im_channel_event_filter(
        &self,
        request: vibex_core::ImChannelEventFilterUpdate,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .im_channels()
            .set_event_filter(&request.channel_id, request.event_filter)
            .await
    }

    async fn set_im_channel_locale(
        &self,
        request: vibex_core::ImChannelLocaleUpdate,
    ) -> VibexResult<vibex_core::ImChannelSummary> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .im_channels()
            .set_channel_locale(&request.channel_id, request.locale)
            .await
    }

    async fn test_im_channel(
        &self,
        channel_id: vibex_core::ImChannelId,
    ) -> VibexResult<vibex_core::ImChannelTestReport> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.im_channels().test_channel(&channel_id).await
    }

    async fn create_im_pairing_code(
        &self,
        request: vibex_core::ImPairingRequest,
    ) -> VibexResult<vibex_core::ImPairingCodeInfo> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.im_channels().create_pairing_code(request).await
    }

    async fn list_im_principals(
        &self,
        channel_id: vibex_core::ImChannelId,
    ) -> VibexResult<Vec<vibex_core::ImPrincipalSummary>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.im_channels().list_principals(&channel_id).await
    }

    async fn revoke_im_principal(
        &self,
        principal_id: vibex_core::ImPrincipalId,
    ) -> VibexResult<()> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .im_channels()
            .revoke_principal(&principal_id)
            .await
    }

    async fn list_im_bindings(
        &self,
        channel_id: vibex_core::ImChannelId,
    ) -> VibexResult<Vec<vibex_core::ImBindingSummary>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.im_channels().list_bindings(&channel_id).await
    }

    async fn revoke_im_binding(&self, binding_id: vibex_core::ImBindingId) -> VibexResult<()> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.im_channels().revoke_binding(&binding_id).await
    }

    async fn list_compute_workers(
        &self,
        refresh_statuses: bool,
    ) -> VibexResult<Vec<vibex_core::ComputeWorkerSummary>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let compute = management.compute();
        if refresh_statuses {
            compute.refresh_worker_statuses().await
        } else {
            tokio::task::spawn_blocking(move || compute.list_workers())
                .await
                .map_err(|_| {
                    VibexError::storage(
                        "compute_workers_task_failed",
                        "listing compute workers was interrupted",
                    )
                })?
        }
    }

    async fn list_compute_jobs(
        &self,
        limit: usize,
    ) -> VibexResult<Vec<vibex_core::ComputeJobSummary>> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.compute().list_jobs(limit.clamp(1, 200)).await
    }

    async fn set_compute_worker_enabled(
        &self,
        device_id: String,
        enabled: bool,
    ) -> VibexResult<()> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let compute = management.compute();
        tokio::task::spawn_blocking(move || compute.set_worker_enabled(&device_id, enabled))
            .await
            .map_err(|_| {
                VibexError::storage(
                    "compute_worker_toggle_interrupted",
                    "updating the compute worker was interrupted",
                )
            })?
    }

    async fn cancel_compute_job(
        &self,
        job_id: String,
        reason: String,
    ) -> VibexResult<vibex_core::ComputeJobSummary> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management
            .compute()
            .cancel(&job_id, &reason, std::time::Duration::from_secs(65))
            .await
    }

    async fn create_compute_worker_pairing_code(
        &self,
        ttl_ms: Option<u32>,
    ) -> VibexResult<vibex_core::ComputeWorkerPairingCodeResponse> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let remote = management.remote();
        let pairing =
            tokio::task::spawn_blocking(move || remote.create_compute_worker_pairing_code(ttl_ms))
                .await
                .map_err(|_| {
                    VibexError::storage(
                        "compute_pairing_interrupted",
                        "minting the compute worker pairing code was interrupted",
                    )
                })??;
        let snapshot = management.remote_connectivity().snapshot().await;
        let pair_command_origin = [
            RemoteConnectivityMethod::TailscaleServe,
            RemoteConnectivityMethod::Direct,
        ]
        .into_iter()
        .filter_map(|method| snapshot.method(method))
        .find(|method| method.state == RemoteMethodState::Online)
        .and_then(|method| method.origin.clone());
        Ok(vibex_core::ComputeWorkerPairingCodeResponse {
            pairing,
            pair_command_origin,
        })
    }

    async fn storage_usage(&self) -> VibexResult<vibex_core::StorageUsage> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let home_dir = management.home_dir().to_path_buf();
        tokio::task::spawn_blocking(move || storage::storage_usage(&home_dir))
            .await
            .map_err(|_| {
                VibexError::storage(
                    "desktop_storage_usage_interrupted",
                    "runtime storage inspection was interrupted",
                )
            })?
    }

    async fn clear_storage(
        &self,
        kind: vibex_core::StorageCleanupKind,
    ) -> VibexResult<vibex_core::StorageCleanupReport> {
        let runtime = self.runtime.get().and_then(Weak::upgrade).ok_or_else(|| {
            VibexError::process(
                "desktop_runtime_unavailable",
                "the runtime is no longer active",
            )
        })?;
        runtime.clear_storage(kind).await
    }

    async fn get_network_proxy(&self) -> VibexResult<vibex_core::RuntimeNetworkProxyConfig> {
        let _ = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        Ok(network_proxy::to_wire(&network_proxy::current_settings()))
    }

    async fn set_network_proxy(
        &self,
        config: vibex_core::RuntimeNetworkProxyConfig,
    ) -> VibexResult<vibex_core::RuntimeNetworkProxyConfig> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let home_dir = management.home_dir().to_path_buf();
        let settings = network_proxy::from_wire(&config);
        let applied = tokio::task::spawn_blocking(move || {
            network_proxy::configure_persisted(&home_dir, &settings)
        })
        .await
        .map_err(|_| {
            VibexError::storage(
                "network_proxy_interrupted",
                "updating runtime network proxy was interrupted",
            )
        })?
        .map_err(|message| VibexError::validation("network_proxy_invalid", message))?;
        Ok(network_proxy::to_wire(&applied))
    }

    async fn test_network_proxy(
        &self,
        config: vibex_core::RuntimeNetworkProxyConfig,
    ) -> VibexResult<vibex_core::RuntimeNetworkProxyTestResult> {
        let _ = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let settings = network_proxy::from_wire(&config);
        let elapsed = network_proxy::test_connection(&settings)
            .await
            .map_err(|message| VibexError::provider("network_proxy_test_failed", message))?;
        let latency_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        Ok(vibex_core::RuntimeNetworkProxyTestResult { latency_ms })
    }

    async fn agent_update_snapshot(&self) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        Ok(management.agent_updates().snapshot())
    }

    async fn agent_update_settings(&self) -> VibexResult<vibex_core::AgentUpdateSettings> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        Ok(management.agent_updates().settings())
    }

    async fn set_agent_update_settings(
        &self,
        settings: vibex_core::AgentUpdateSettings,
    ) -> VibexResult<vibex_core::AgentUpdateSettings> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let monitor = management.agent_updates();
        monitor.set_settings(settings);
        Ok(monitor.settings())
    }

    async fn check_all_agent_updates(
        &self,
        reason: vibex_core::AgentUpdateCheckReason,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.agent_updates().check_all(reason).await
    }

    async fn update_all_agents(&self) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.agent_updates().update_all().await
    }

    async fn update_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.agent_updates().update_agent(agent_id).await
    }

    async fn rollback_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        management.agent_updates().rollback_agent(agent_id).await
    }

    async fn skip_agent_version(
        &self,
        agent_id: vibex_core::AgentId,
        version: String,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        Ok(management.agent_updates().skip_version(&agent_id, version))
    }

    async fn cancel_pending_agent_update(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        Ok(management.agent_updates().cancel_pending(&agent_id))
    }

    async fn dismiss_completed_agent_updates(
        &self,
    ) -> VibexResult<vibex_core::AgentUpdateSummarySnapshot> {
        let management = self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })?;
        let monitor = management.agent_updates();
        monitor.dismiss_completed();
        Ok(monitor.snapshot())
    }
}

/// Serves diagnostic export and database backup to the gateway.
///
/// Like the Config Center read bundle, these handles only exist once the
/// runtime is built, so the slot is filled after construction.
pub struct RecoverySource {
    management: Arc<std::sync::OnceLock<ManagementHandle>>,
}

impl RecoverySource {
    pub fn new() -> (Self, Arc<std::sync::OnceLock<ManagementHandle>>) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (
            Self {
                management: cell.clone(),
            },
            cell,
        )
    }

    fn management(&self) -> VibexResult<&ManagementHandle> {
        self.management.get().ok_or_else(|| {
            VibexError::process(
                "desktop_management_handle_unavailable",
                "the runtime management handle is not installed yet",
            )
        })
    }
}

#[async_trait]
impl vibex_remote::RemoteRecoverySource for RecoverySource {
    async fn export_diagnostics(
        &self,
        payload: vibex_core::DiagnosticExportPayload,
    ) -> VibexResult<vibex_core::DiagnosticExportOutcome> {
        self.management()?.export_diagnostics(payload)
    }

    async fn backup_create(
        &self,
        payload: vibex_core::BackupCreatePayload,
    ) -> VibexResult<vibex_core::BackupCreateOutcome> {
        self.management()?.backup_create(payload)
    }

    async fn backup_inspect(
        &self,
        payload: vibex_core::BackupInspectPayload,
    ) -> VibexResult<vibex_core::BackupInspectOutcome> {
        self.management()?.backup_inspect(payload)
    }

    async fn backup_restore(
        &self,
        payload: vibex_core::BackupRestorePayload,
    ) -> VibexResult<vibex_core::BackupRestoreOutcome> {
        self.management()?.backup_restore(payload)
    }
}

/// Serves LAN pairing windows to the gateway.
///
/// A window needs more than the gateway: the Direct route must be probed for
/// mobile-compatible TLS and the advertisement must go up over mDNS, and both
/// of those belong to the connectivity controller. The dispatcher is built
/// before the controller, so the slot is filled once the runtime exists. A
/// runtime that never fills it — a headless service that cannot advertise
/// itself — answers the device operations with a capability error instead of
/// opening a window nobody would ever see.
pub struct LanPairingSource {
    connectivity: Arc<std::sync::OnceLock<RemoteConnectivityController>>,
}

impl LanPairingSource {
    pub fn new() -> (Self, Arc<std::sync::OnceLock<RemoteConnectivityController>>) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (
            Self {
                connectivity: cell.clone(),
            },
            cell,
        )
    }

    fn connectivity(&self) -> VibexResult<&RemoteConnectivityController> {
        self.connectivity.get().ok_or_else(|| {
            VibexError::capability(
                "remote_lan_pairing_unavailable",
                "this runtime cannot advertise itself for local-network pairing",
            )
        })
    }
}

#[async_trait]
impl vibex_remote::RemoteLanPairingSource for LanPairingSource {
    async fn start_lan_pairing_window(
        &self,
        permission_level: vibex_core::RemoteDevicePermissionLevel,
        ttl_ms: u32,
    ) -> VibexResult<vibex_core::RemoteLanPairingWindowSnapshot> {
        self.connectivity()?
            .start_lan_pairing_window(permission_level, ttl_ms)
            .await
    }

    async fn start_zero_config_lan_pairing(
        &self,
        permission_level: vibex_core::RemoteDevicePermissionLevel,
        ttl_ms: u32,
    ) -> VibexResult<vibex_core::RemoteLanPairingWindowSnapshot> {
        self.connectivity()?
            .start_zero_config_lan_pairing(permission_level, ttl_ms)
            .await
    }

    fn supports_zero_config_lan_pairing(&self) -> bool {
        // The controller is the same one the Remote Access page drives, and it
        // always owns the zero-config coordinator. A runtime that never got as
        // far as installing the controller answers `false` through the missing
        // source rather than through this, so there is nothing to check here.
        self.connectivity.get().is_some()
    }

    async fn lan_pairing_window(
        &self,
    ) -> VibexResult<Option<vibex_core::RemoteLanPairingWindowSnapshot>> {
        // Whichever bootstrap opened the window, this is where it is reported:
        // a client opens one at a time, and the controller owns the rule about
        // which one that is.
        self.connectivity()?.active_lan_pairing_window()
    }

    async fn decide_lan_pairing_request(
        &self,
        request_id: &vibex_core::RequestId,
        approve: bool,
    ) -> VibexResult<vibex_core::RemoteLanPairingWindowSnapshot> {
        self.connectivity()?
            .decide_active_lan_pairing(request_id, approve)
    }

    async fn cancel_lan_pairing_window(&self) -> VibexResult<()> {
        match self.connectivity() {
            Ok(connectivity) => connectivity.cancel_active_lan_pairing().await,
            // No controller means no advertisement was ever started, which is
            // the state the caller asked for.
            Err(_) => Ok(()),
        }
    }
}

/// The publishing methods behind pairing, served read-only.
///
/// The controller already owns this state for the Remote Access page; this
/// source is the same snapshot projected onto the wire vocabulary so a client
/// that cannot reach that page can still say which route is missing or broken.
/// It never performs one of the recovery actions it names: those move a
/// Tailscale Serve config, bind a port, or enroll a relay, and they stay on the
/// machine whose operator can see what they change.
pub struct PairingRouteSource {
    connectivity: Arc<std::sync::OnceLock<RemoteConnectivityController>>,
}

impl PairingRouteSource {
    pub fn new() -> (Self, Arc<std::sync::OnceLock<RemoteConnectivityController>>) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (
            Self {
                connectivity: cell.clone(),
            },
            cell,
        )
    }
}

/// Maps one publishing method onto the wire vocabulary.
///
/// The three names are the same three the Remote Access page uses, so an
/// operator reads one word for one thing on both surfaces.
#[async_trait]
impl vibex_remote::RemotePairingRouteSource for PairingRouteSource {
    async fn pairing_publications(
        &self,
    ) -> VibexResult<Vec<vibex_core::RemotePairingPublicationSummary>> {
        let Some(connectivity) = self.connectivity.get() else {
            // No controller is a runtime that never got as far as publishing
            // anything. That is not a failure of the read: an empty answer is
            // the fact the client needs, and it is the one that explains why
            // nothing can be paired.
            return Ok(Vec::new());
        };
        Ok(connectivity.pairing_publications().await)
    }

    async fn remote_connectivity_snapshot(
        &self,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        let connectivity = self.connectivity.get().ok_or_else(|| {
            VibexError::capability(
                "remote_connectivity_unavailable",
                "remote connectivity controller is not initialized on this runtime",
            )
        })?;
        Ok(connectivity.snapshot().await)
    }

    async fn enable_remote_connectivity_method(
        &self,
        request: vibex_core::RemoteConnectivityEnableRequest,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        let connectivity = self.connectivity.get().ok_or_else(|| {
            VibexError::capability(
                "remote_connectivity_unavailable",
                "remote connectivity controller is not initialized on this runtime",
            )
        })?;
        match request.method {
            vibex_core::RemoteConnectivityMethod::TailscaleServe => {
                connectivity.enable_tailscale(request.https_port).await
            }
            vibex_core::RemoteConnectivityMethod::Direct => {
                let origin = request.origin.ok_or_else(|| {
                    VibexError::validation(
                        "remote_direct_origin_missing",
                        "Direct HTTPS requires an origin URL",
                    )
                })?;
                connectivity.enable_direct(origin).await
            }
            vibex_core::RemoteConnectivityMethod::SelfHostedRelay => {
                let origin = request
                    .origin
                    .unwrap_or_else(|| vibex_core::REMOTE_OFFICIAL_RELAY_ORIGIN.to_string());
                connectivity.enable_relay(origin).await
            }
        }
    }

    async fn disable_remote_connectivity_method(
        &self,
        method: vibex_core::RemoteConnectivityMethod,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        let connectivity = self.connectivity.get().ok_or_else(|| {
            VibexError::capability(
                "remote_connectivity_unavailable",
                "remote connectivity controller is not initialized on this runtime",
            )
        })?;
        connectivity.disable_method(method).await
    }

    async fn repair_remote_connectivity_method(
        &self,
        method: vibex_core::RemoteConnectivityMethod,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        let connectivity = self.connectivity.get().ok_or_else(|| {
            VibexError::capability(
                "remote_connectivity_unavailable",
                "remote connectivity controller is not initialized on this runtime",
            )
        })?;
        connectivity.repair_method(method).await
    }

    async fn disable_all_remote_connectivity(
        &self,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        let connectivity = self.connectivity.get().ok_or_else(|| {
            VibexError::capability(
                "remote_connectivity_unavailable",
                "remote connectivity controller is not initialized on this runtime",
            )
        })?;
        connectivity.disable_all().await
    }

    async fn set_local_clients_enabled(
        &self,
        enabled: bool,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        let connectivity = self.connectivity.get().ok_or_else(|| {
            VibexError::capability(
                "remote_connectivity_unavailable",
                "remote connectivity controller is not initialized on this runtime",
            )
        })?;
        connectivity.set_local_clients_enabled(enabled).await
    }

    async fn probe_relay_info(
        &self,
        origin: String,
    ) -> VibexResult<vibex_core::RelayPublicationInfo> {
        let connectivity = self.connectivity.get().ok_or_else(|| {
            VibexError::capability(
                "remote_connectivity_unavailable",
                "remote connectivity controller is not initialized on this runtime",
            )
        })?;
        connectivity.probe_relay_info(&origin).await
    }

    async fn record_claimed_pairing_entry(
        &self,
        request: vibex_core::RemoteConnectivityClaimedEntryRequest,
    ) -> VibexResult<vibex_core::RemoteConnectivitySnapshot> {
        let connectivity = self.connectivity.get().ok_or_else(|| {
            VibexError::capability(
                "remote_connectivity_unavailable",
                "remote connectivity controller is not initialized on this runtime",
            )
        })?;
        connectivity
            .record_claimed_pairing_entry(&request.offer_id, request.method)
            .await
    }
}

fn browser_input_from_payload(
    payload: &vibex_core::BrowserInputPayload,
) -> vibex_browser::BrowserInput {
    use vibex_browser::BrowserInput;
    use vibex_core::BrowserInputPayload;
    match payload {
        BrowserInputPayload::MouseMove { x, y, buttons } => BrowserInput::MouseMove {
            x: *x,
            y: *y,
            buttons: *buttons,
        },
        BrowserInputPayload::MouseDown {
            x,
            y,
            button,
            click_count,
            modifiers,
        } => BrowserInput::MouseDown {
            x: *x,
            y: *y,
            button: button.clone(),
            click_count: *click_count,
            modifiers: *modifiers,
        },
        BrowserInputPayload::MouseUp {
            x,
            y,
            button,
            click_count,
            modifiers,
        } => BrowserInput::MouseUp {
            x: *x,
            y: *y,
            button: button.clone(),
            click_count: *click_count,
            modifiers: *modifiers,
        },
        BrowserInputPayload::Wheel {
            x,
            y,
            delta_x,
            delta_y,
        } => BrowserInput::Wheel {
            x: *x,
            y: *y,
            delta_x: *delta_x,
            delta_y: *delta_y,
        },
        BrowserInputPayload::Key {
            event_type,
            key,
            code,
            text,
            modifiers,
            windows_key_code,
        } => BrowserInput::Key {
            event_type: event_type.clone(),
            key: key.clone(),
            code: code.clone(),
            text: text.clone(),
            modifiers: *modifiers,
            windows_key_code: *windows_key_code,
        },
        BrowserInputPayload::InsertText { text } => BrowserInput::InsertText { text: text.clone() },
    }
}

fn map_computer_driver_state(
    state: crate::computer::DriverState,
) -> vibex_core::ComputerDriverState {
    match state {
        crate::computer::DriverState::Unknown => vibex_core::ComputerDriverState::Unknown,
        crate::computer::DriverState::Installed {
            path,
            version,
            responsive,
        } => vibex_core::ComputerDriverState::Installed {
            path: path.to_string_lossy().to_string(),
            version,
            responsive,
        },
        crate::computer::DriverState::Missing => vibex_core::ComputerDriverState::Missing,
        crate::computer::DriverState::Installing => vibex_core::ComputerDriverState::Installing,
        crate::computer::DriverState::InstallFailed { detail } => {
            vibex_core::ComputerDriverState::InstallFailed { detail }
        }
    }
}

fn encode_remote_rpc_value<T: serde::Serialize>(value: T) -> VibexResult<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| {
        VibexError::validation(
            "remote_rpc_payload_encode_failed",
            "failed to encode remote RPC response payload",
        )
    })
}

/// Authority-backed embedded-browser RPC + binary screencast frame source.
pub struct BrowserSource {
    browser: Arc<std::sync::OnceLock<Arc<BrowserRuntime>>>,
}

impl BrowserSource {
    pub fn new() -> (Self, Arc<std::sync::OnceLock<Arc<BrowserRuntime>>>) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (
            Self {
                browser: cell.clone(),
            },
            cell,
        )
    }

    fn runtime(&self) -> VibexResult<Arc<BrowserRuntime>> {
        self.browser.get().cloned().ok_or_else(|| {
            VibexError::capability(
                "remote_browser_unavailable",
                "embedded browser runtime is not initialized on this service",
            )
        })
    }
}

#[async_trait]
impl vibex_remote::RemoteBrowserSource for BrowserSource {
    async fn execute(
        &self,
        action: vibex_core::RemoteBrowserAction,
    ) -> VibexResult<serde_json::Value> {
        use vibex_core::RemoteBrowserAction;
        let runtime = self.runtime()?;
        let service = runtime.service().clone();
        match action {
            RemoteBrowserAction::Availability => {
                encode_remote_rpc_value(service.availability().await)
            }
            RemoteBrowserAction::ListSessions => encode_remote_rpc_value(service.sessions().await),
            RemoteBrowserAction::SessionSnapshot { session_id } => {
                encode_remote_rpc_value(service.session_snapshot(&session_id).await?)
            }
            RemoteBrowserAction::Ledger { session_id } => {
                encode_remote_rpc_value(service.ledger(&session_id).await)
            }
            RemoteBrowserAction::ActiveAgentControlSessions => {
                encode_remote_rpc_value(service.active_agent_control_sessions().await)
            }
            RemoteBrowserAction::EnsureSession { request } => {
                let key = match (&request.agent_session_id, &request.workspace_id) {
                    (Some(agent_session_id), _) => {
                        vibex_browser::BrowserSessionKey::Agent(agent_session_id.clone())
                    }
                    (None, Some(workspace_id)) => {
                        vibex_browser::BrowserSessionKey::Workspace(workspace_id.clone())
                    }
                    (None, None) => vibex_browser::BrowserSessionKey::Anonymous,
                };
                encode_remote_rpc_value(service.ensure_session(key, request.workspace_id).await?)
            }
            RemoteBrowserAction::CreateTab { request } => {
                let tab_id = service
                    .create_tab(
                        &request.session_id,
                        request.url.as_deref(),
                        vibex_core::BrowserTabOwner::User,
                    )
                    .await?;
                let snapshot = service.session_snapshot(&request.session_id).await?;
                let tab = snapshot
                    .session
                    .tabs
                    .into_iter()
                    .find(|tab| tab.tab_id == tab_id)
                    .ok_or_else(|| {
                        VibexError::process(
                            "browser_tab_missing",
                            "the browser tab vanished immediately after it was created",
                        )
                    })?;
                encode_remote_rpc_value(tab)
            }
            RemoteBrowserAction::CloseTab { tab_id } => {
                service.close_tab(&tab_id).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::SelectTab { request } => {
                service
                    .select_tab(&request.session_id, &request.tab_id)
                    .await?;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::Navigate { tab_id, url } => {
                service.navigate(&tab_id, &url).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::Reload {
                tab_id,
                ignore_cache,
            } => {
                service.reload(&tab_id, ignore_cache).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::GoBack { tab_id } => {
                service.go_back(&tab_id).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::GoForward { tab_id } => {
                service.go_forward(&tab_id).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::SetViewport { request } => {
                service
                    .set_viewport(
                        &request.tab_id,
                        request.width,
                        request.height,
                        request.device_scale_factor,
                    )
                    .await?;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::SendInput { request } => {
                let input = browser_input_from_payload(&request.input);
                service.dispatch_input(&request.tab_id, input).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::ResolveDialog { request } => {
                service
                    .handle_dialog(
                        &request.tab_id,
                        request.accept,
                        request.prompt_text.as_deref(),
                    )
                    .await?;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::StopScreencast { tab_id } => {
                service.stop_screencast(&tab_id).await;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::Favicon { tab_id } => {
                encode_remote_rpc_value(service.favicon(&tab_id).await?)
            }
            RemoteBrowserAction::SelectionText { tab_id } => {
                encode_remote_rpc_value(service.selection_text(&tab_id).await?)
            }
            RemoteBrowserAction::SelectMenuAt { tab_id, x, y } => {
                encode_remote_rpc_value(service.select_menu_at(&tab_id, x, y).await?)
            }
            RemoteBrowserAction::ChooseSelectOption {
                tab_id,
                index,
                value,
            } => {
                service.choose_select_option(&tab_id, index, &value).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::ElementSourceAt { tab_id, x, y } => {
                encode_remote_rpc_value(service.element_source_at(&tab_id, x, y).await?)
            }
            RemoteBrowserAction::HighlightSource { tab_id, path, line } => {
                encode_remote_rpc_value(service.highlight_source(&tab_id, &path, line).await?)
            }
            RemoteBrowserAction::FindInPage {
                tab_id,
                query,
                forward,
            } => encode_remote_rpc_value(service.find_in_page(&tab_id, &query, forward).await?),
            RemoteBrowserAction::ClearFindInPage { tab_id } => {
                service.clear_find_in_page(&tab_id).await;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::CursorAt { tab_id, x, y } => {
                encode_remote_rpc_value(service.cursor_at(&tab_id, x, y).await?)
            }
            RemoteBrowserAction::SetDownloadsEnabled { enabled } => {
                service.set_downloads_enabled(enabled).await;
                Ok(serde_json::Value::Null)
            }
            RemoteBrowserAction::BrowserProfileSources => {
                encode_remote_rpc_value(runtime.browser_profile_sources().await?)
            }
            RemoteBrowserAction::ImportBrowserLoginState { request } => {
                encode_remote_rpc_value(runtime.import_browser_login_state(request).await?)
            }
            RemoteBrowserAction::ClearBrowserData => {
                encode_remote_rpc_value(runtime.clear_browser_data().await?)
            }
            RemoteBrowserAction::ResumeAgentOperations { session_id } => {
                service.resume_agent_operations(&session_id).await;
                Ok(serde_json::Value::Null)
            }
        }
    }

    async fn subscribe_frames(
        &self,
        tab_id: vibex_core::BrowserTabId,
        quality: vibex_core::BrowserCaptureQuality,
    ) -> VibexResult<tokio::sync::mpsc::Receiver<(vibex_core::BrowserFrame, u64)>> {
        let runtime = self.runtime()?;
        let mut sub = runtime.service().subscribe_frames(&tab_id, quality).await?;
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tx.closed() => break,
                    maybe = sub.next() => {
                        let Some(frame) = maybe else {
                            break;
                        };
                        let dropped = sub.dropped_frames();
                        if tx.send((frame, dropped)).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok(rx)
    }
}

struct RemotePhoneViewerGuard {
    viewers: Arc<std::sync::Mutex<HashMap<String, usize>>>,
    phone: Arc<PhoneRuntime>,
    device_id: String,
}

impl Drop for RemotePhoneViewerGuard {
    fn drop(&mut self) {
        let should_stop = {
            let mut guard = self
                .viewers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(count) = guard.get_mut(&self.device_id) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    guard.remove(&self.device_id);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if should_stop && let Ok(handle) = tokio::runtime::Handle::try_current() {
            let phone = Arc::clone(&self.phone);
            let device_id = self.device_id.clone();
            handle.spawn(async move {
                let _ = phone.stream_stop(&device_id).await;
            });
        }
    }
}

pub type PhoneSourceCell = Arc<std::sync::OnceLock<(Arc<PhoneRuntime>, Weak<DesktopRuntime>)>>;

/// Authority-backed phone-control RPC + live downlink screen frame source.
pub struct PhoneSource {
    phone: PhoneSourceCell,
    remote_stream_viewers: Arc<std::sync::Mutex<HashMap<String, usize>>>,
}

impl PhoneSource {
    pub fn new() -> (Self, PhoneSourceCell) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (
            Self {
                phone: cell.clone(),
                remote_stream_viewers: Arc::new(std::sync::Mutex::new(HashMap::new())),
            },
            cell,
        )
    }

    fn parts(&self) -> VibexResult<(Arc<PhoneRuntime>, Option<Arc<DesktopRuntime>>)> {
        let (phone, runtime_weak) = self.phone.get().ok_or_else(|| {
            VibexError::capability(
                "phone_control_unavailable",
                "phone control runtime is not initialized on this service",
            )
        })?;
        Ok((Arc::clone(phone), runtime_weak.upgrade()))
    }
}

#[async_trait]
impl vibex_remote::RemotePhoneSource for PhoneSource {
    async fn execute(
        &self,
        action: vibex_core::RemotePhoneAction,
    ) -> VibexResult<serde_json::Value> {
        use vibex_core::RemotePhoneAction;
        let (phone, runtime_opt) = self.parts()?;
        match action {
            RemotePhoneAction::ListDevices => encode_remote_rpc_value(phone.device_summaries()),
            RemotePhoneAction::SetDeviceAllowed { device_id, allowed } => {
                phone.set_device_allowed(&device_id, allowed)?;
                Ok(serde_json::Value::Null)
            }
            RemotePhoneAction::ListActiveLeases => encode_remote_rpc_value(phone.active_leases()),
            RemotePhoneAction::DeviceStatus { device_id } => {
                encode_remote_rpc_value(phone.device_status(&device_id).await?)
            }
            RemotePhoneAction::UserAct {
                device_id,
                action_kind,
                params,
            } => {
                let _ = phone.user_act(&device_id, action_kind, params).await?;
                Ok(serde_json::Value::Null)
            }
            RemotePhoneAction::HandoffDevice {
                device_id,
                direction,
                reason,
            } => {
                encode_remote_rpc_value(phone.handoff_device(&device_id, direction, &reason).await?)
            }
            RemotePhoneAction::ReleaseDevice {
                device_id,
                close_display,
            } => {
                phone.release_device(&device_id, close_display).await?;
                Ok(serde_json::Value::Null)
            }
            RemotePhoneAction::StopDeviceControl { device_id } => {
                phone.stop_device_control(&device_id).await?;
                Ok(serde_json::Value::Null)
            }
            RemotePhoneAction::StreamStart { device_id, request } => {
                encode_remote_rpc_value(phone.stream_start(&device_id, request).await?)
            }
            RemotePhoneAction::StreamStop { device_id } => {
                encode_remote_rpc_value(phone.stream_stop(&device_id).await?)
            }
            RemotePhoneAction::SetRelayLivePreview { allowed } => {
                if let Some(rt) = runtime_opt {
                    rt.set_relay_live_preview(allowed);
                }
                Ok(serde_json::Value::Null)
            }
            RemotePhoneAction::RelayServerAllowsLivePreview => {
                let allowed = runtime_opt
                    .map(|rt| rt.relay_server_allows_live_preview())
                    .unwrap_or(true);
                encode_remote_rpc_value(allowed)
            }
        }
    }

    async fn subscribe_frames(
        &self,
        device_id: String,
    ) -> VibexResult<tokio::sync::mpsc::Receiver<vibex_core::PhoneLiveFrame>> {
        let (phone, _) = self.parts()?;
        {
            let mut guard = self
                .remote_stream_viewers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard.entry(device_id.clone()).or_insert(0) += 1;
        }
        let guard = RemotePhoneViewerGuard {
            viewers: Arc::clone(&self.remote_stream_viewers),
            phone: Arc::clone(&phone),
            device_id: device_id.clone(),
        };
        let mut inbound = phone.subscribe_frames();
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        tokio::spawn(async move {
            let _viewer_guard = guard;
            loop {
                tokio::select! {
                    _ = tx.closed() => break,
                    received = inbound.recv() => {
                        match received {
                            Ok(frame) if frame.device_id.as_str() == device_id => {
                                let live = vibex_core::PhoneLiveFrame {
                                    device_id: device_id.clone(),
                                    stream_id: frame.stream_id,
                                    sequence: frame.sequence,
                                    mime_type: "image/jpeg".to_string(),
                                    bytes: frame.jpeg,
                                    received_at_ms: frame.received_at_ms,
                                };
                                if tx.send(live).await.is_err() {
                                    break;
                                }
                            }
                            Ok(_) => {}
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
        });
        Ok(rx)
    }
}

/// Authority-backed computer-use RPC + binary desktop frame source.
pub struct ComputerSource {
    computer: Arc<std::sync::OnceLock<Arc<ComputerRuntime>>>,
}

impl ComputerSource {
    pub fn new() -> (Self, Arc<std::sync::OnceLock<Arc<ComputerRuntime>>>) {
        let cell = Arc::new(std::sync::OnceLock::new());
        (
            Self {
                computer: cell.clone(),
            },
            cell,
        )
    }

    fn runtime(&self) -> VibexResult<Arc<ComputerRuntime>> {
        self.computer.get().cloned().ok_or_else(|| {
            VibexError::capability(
                "computer_use_unavailable",
                "computer use runtime is not initialized on this service",
            )
        })
    }
}

#[async_trait]
impl vibex_remote::RemoteComputerSource for ComputerSource {
    async fn execute(
        &self,
        action: vibex_core::RemoteComputerAction,
    ) -> VibexResult<serde_json::Value> {
        use vibex_core::RemoteComputerAction;
        let runtime = self.runtime()?;
        match action {
            RemoteComputerAction::Availability => {
                encode_remote_rpc_value(runtime.availability().await)
            }
            RemoteComputerAction::DriverState => {
                encode_remote_rpc_value(map_computer_driver_state(runtime.driver_state().await))
            }
            RemoteComputerAction::DetectDriver => {
                encode_remote_rpc_value(map_computer_driver_state(runtime.detect_driver().await))
            }
            RemoteComputerAction::CheckDriverUpdate => {
                let latest = runtime
                    .check_driver_update(true)
                    .await
                    .and_then(|info| info.latest_version);
                encode_remote_rpc_value(latest)
            }
            RemoteComputerAction::DriverRollbackTarget => {
                encode_remote_rpc_value(runtime.driver_rollback_target().await)
            }
            RemoteComputerAction::InstallDriver => {
                encode_remote_rpc_value(map_computer_driver_state(runtime.install_driver().await))
            }
            RemoteComputerAction::UpgradeDriver => {
                encode_remote_rpc_value(map_computer_driver_state(runtime.upgrade_driver().await))
            }
            RemoteComputerAction::RollbackDriver => {
                encode_remote_rpc_value(map_computer_driver_state(runtime.rollback_driver().await))
            }
            RemoteComputerAction::ApplySettings { settings } => {
                let converted = vibex_computer::service::ComputerRuntimeSettings {
                    enabled: settings.enabled,
                    approval_policy: settings.approval_policy,
                    allow_self_target: settings.allow_self_target,
                    call_timeout_ms: settings.call_timeout_ms,
                    wayland_opt_in: settings.wayland_opt_in,
                    virtual_desktop: settings.virtual_desktop,
                };
                runtime.apply_settings(converted, settings.enabled).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteComputerAction::ActiveSession => {
                let session_id = runtime
                    .service()
                    .ensure_session(
                        vibex_computer::ComputerSessionKey::Panel,
                        None,
                        vibex_core::ComputerToolTier::Visual,
                    )
                    .await
                    .ok();
                let session = match session_id {
                    Some(id) => runtime.service().session(&id).await,
                    None => None,
                };
                encode_remote_rpc_value(session)
            }
            RemoteComputerAction::SessionForAgent { agent_session_id } => {
                encode_remote_rpc_value(runtime.session_for_agent(&agent_session_id).await)
            }
            RemoteComputerAction::LatestAgentSession => {
                encode_remote_rpc_value(runtime.latest_agent_session().await)
            }
            RemoteComputerAction::ActiveAgentControlSessions => {
                encode_remote_rpc_value(runtime.service().active_agent_control_sessions().await)
            }
            RemoteComputerAction::SessionSnapshot { session_id } => {
                encode_remote_rpc_value(runtime.service().session(&session_id).await)
            }
            RemoteComputerAction::Ledger { session_id } => {
                encode_remote_rpc_value(runtime.service().ledger(&session_id).await)
            }
            RemoteComputerAction::Stop { reason } => {
                runtime.stop(&reason).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteComputerAction::Pause { session_id, reason } => {
                runtime.pause(&session_id, &reason).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteComputerAction::Resume { session_id } => {
                runtime.resume(&session_id).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteComputerAction::Heartbeat => {
                runtime.note_heartbeat();
                Ok(serde_json::Value::Null)
            }
            RemoteComputerAction::UserClick {
                x,
                y,
                button,
                click_count,
            } => {
                runtime.user_click(None, x, y, &button, click_count).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteComputerAction::UserScroll {
                x,
                y,
                delta_x,
                delta_y,
            } => {
                runtime.user_scroll(None, x, y, delta_x, delta_y).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteComputerAction::UserTypeText { text } => {
                runtime.user_type_text(None, text).await?;
                Ok(serde_json::Value::Null)
            }
            RemoteComputerAction::UserPressKey { key, modifiers } => {
                runtime.user_press_key(None, key, modifiers).await?;
                Ok(serde_json::Value::Null)
            }
        }
    }

    async fn subscribe_frames(
        &self,
        session_id: Option<vibex_core::ComputerSessionId>,
    ) -> VibexResult<tokio::sync::mpsc::Receiver<vibex_core::ComputerFrame>> {
        let runtime = self.runtime()?;
        let mut frames = match session_id {
            Some(id) => runtime.subscribe_session_frames(&id).await,
            None => {
                let (_, rx) = runtime
                    .subscribe_frames(None, vibex_core::ComputerToolTier::Visual)
                    .await
                    .ok_or_else(|| {
                        VibexError::capability(
                            "computer_use_unavailable",
                            "computer use frame stream could not be started",
                        )
                    })?;
                rx
            }
        };
        let (tx, rx) = tokio::sync::mpsc::channel(2);
        tokio::spawn(async move {
            let initial = frames.borrow_and_update().clone();
            if let Some(initial) = initial
                && tx.send(initial).await.is_err()
            {
                return;
            }
            loop {
                tokio::select! {
                    _ = tx.closed() => break,
                    changed = frames.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        let next_frame = frames.borrow_and_update().clone();
                        if let Some(frame) = next_frame
                            && tx.send(frame).await.is_err()
                        {
                            break;
                        }
                    }
                }
            }
        });
        Ok(rx)
    }
}

/// Serves managed-Agent installation to the gateway.
pub struct AgentInstallSource {
    agent: AgentHandle,
}

impl AgentInstallSource {
    pub fn new(agent: AgentHandle) -> Self {
        Self { agent }
    }
}

#[async_trait]
impl vibex_remote::RemoteAgentInstallSource for AgentInstallSource {
    async fn install_managed_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState> {
        self.agent.install_managed_agent(agent_id).await
    }

    async fn rollback_managed_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState> {
        self.agent.rollback_managed_agent(agent_id).await
    }

    async fn check_managed_agent_update(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState> {
        self.agent.check_managed_agent_update(agent_id).await
    }

    async fn uninstall_managed_agent(
        &self,
        agent_id: vibex_core::AgentId,
    ) -> VibexResult<vibex_core::AgentManagedInstallState> {
        self.agent.uninstall_managed_agent(agent_id).await
    }

    async fn delete_agent_auth_catalog(&self, agent_id: vibex_core::AgentId) -> VibexResult<()> {
        self.agent.delete_auth_catalog(&agent_id)
    }
}

/// Adapts the authority's automation handle to the gateway's source trait.
pub struct AutomationSource {
    handle: AutomationHandle,
}

impl AutomationSource {
    pub fn new(handle: AutomationHandle) -> Self {
        Self { handle }
    }
}

#[async_trait]
impl vibex_remote::RemoteAutomationSource for AutomationSource {
    async fn list_graphs(
        &self,
        request: vibex_core::AutomationGraphListRequest,
    ) -> VibexResult<Vec<vibex_core::AutomationGraph>> {
        self.handle.list(request)
    }

    async fn create_graph(
        &self,
        request: vibex_core::AutomationGraphCreateRequest,
    ) -> VibexResult<vibex_core::AutomationGraph> {
        self.handle.create(request)
    }

    async fn update_graph(
        &self,
        request: vibex_core::AutomationGraphUpdateRequest,
    ) -> VibexResult<vibex_core::AutomationGraph> {
        self.handle.update(request)
    }

    async fn replace_definition(
        &self,
        request: vibex_core::AutomationGraphDefinitionUpdateRequest,
    ) -> VibexResult<vibex_core::AutomationGraph> {
        self.handle.replace_definition(request)
    }

    async fn set_status(
        &self,
        graph_id: &vibex_core::AutomationGraphId,
        status: vibex_core::AutomationGraphStatus,
    ) -> VibexResult<vibex_core::AutomationGraph> {
        if status == vibex_core::AutomationGraphStatus::Paused {
            self.handle.pause(graph_id)
        } else {
            self.handle.resume(graph_id)
        }
    }

    async fn archive_graph(
        &self,
        graph_id: &vibex_core::AutomationGraphId,
    ) -> VibexResult<vibex_core::AutomationGraph> {
        self.handle.archive(graph_id)
    }

    async fn list_runs(
        &self,
        request: vibex_core::AutomationRunListRequest,
    ) -> VibexResult<Vec<vibex_core::AutomationRun>> {
        self.handle.list_runs(request)
    }

    async fn list_steps(
        &self,
        request: vibex_core::AutomationRunStepListRequest,
    ) -> VibexResult<Vec<vibex_core::AutomationRunStep>> {
        self.handle.list_steps(request)
    }

    async fn start_run(
        &self,
        request: vibex_core::AutomationRunStartRequest,
    ) -> VibexResult<vibex_core::AutomationRun> {
        self.handle.start_run(request).await
    }

    async fn resume_run(
        &self,
        request: vibex_core::AutomationRunResumeRequest,
    ) -> VibexResult<vibex_core::AutomationRun> {
        self.handle.resume_run(request).await
    }

    async fn cancel_run(
        &self,
        request: vibex_core::AutomationRunCancelRequest,
    ) -> VibexResult<vibex_core::AutomationRun> {
        self.handle.cancel_run(request)
    }
}

/// Adapts the authority's scheduled-task handle to the gateway's source trait.
///
/// `vibex-remote` sits below this crate, so the runtime installs the source
/// instead of the gateway reaching into the handle itself.
pub struct ScheduledTaskSource {
    handle: ScheduledHandle,
}

impl ScheduledTaskSource {
    pub fn new(handle: ScheduledHandle) -> Self {
        Self { handle }
    }
}

#[async_trait]
impl vibex_remote::RemoteScheduledTaskSource for ScheduledTaskSource {
    async fn list(
        &self,
        request: vibex_core::ScheduledTaskListRequest,
    ) -> VibexResult<Vec<vibex_core::ScheduledTask>> {
        self.handle.list(request)
    }

    async fn create(
        &self,
        request: vibex_core::ScheduledTaskCreateRequest,
    ) -> VibexResult<vibex_core::ScheduledTask> {
        self.handle.create(request)
    }

    async fn update(
        &self,
        request: vibex_core::ScheduledTaskUpdateRequest,
    ) -> VibexResult<vibex_core::ScheduledTask> {
        self.handle.update(request)
    }

    async fn set_status(
        &self,
        task_id: &vibex_core::ScheduledTaskId,
        paused: bool,
    ) -> VibexResult<vibex_core::ScheduledTask> {
        if paused {
            self.handle.pause(task_id)
        } else {
            self.handle.resume(task_id)
        }
    }

    async fn delete(&self, task_id: &vibex_core::ScheduledTaskId) -> VibexResult<()> {
        self.handle.delete(task_id).map(|_| ())
    }

    async fn list_runs(
        &self,
        request: vibex_core::ScheduledTaskRunListRequest,
    ) -> VibexResult<Vec<vibex_core::ScheduledTaskRun>> {
        self.handle.list_runs(request)
    }

    async fn list_attention(
        &self,
        request: vibex_core::ScheduledTaskAttentionListRequest,
    ) -> VibexResult<Vec<vibex_core::ScheduledTaskAttentionSummary>> {
        self.handle.list_attention(request)
    }

    async fn list_audit(
        &self,
        request: vibex_core::ScheduledTaskAuditListRequest,
    ) -> VibexResult<Vec<vibex_core::ScheduledTaskAuditRecord>> {
        self.handle.list_audit(request)
    }

    async fn claim_due(
        &self,
        task_id: &vibex_core::ScheduledTaskId,
        now_ms: i64,
    ) -> VibexResult<Option<vibex_core::ScheduledTaskRun>> {
        self.handle.claim_due(task_id, now_ms)
    }
}

#[async_trait]
impl RemoteWorktreeSnapshotSource for GitHandle {
    async fn worktree_eligibility(
        &self,
        workspace_id: WorkspaceId,
    ) -> VibexResult<vibex_core::GitProjectEligibility> {
        self.project_git_eligibility(&workspace_id)
    }

    async fn worktree_snapshot(
        &self,
        workspace_id: WorkspaceId,
    ) -> VibexResult<vibex_core::GitWorktreeLifecycleSnapshot> {
        self.worktree_snapshot(&workspace_id)
    }

    async fn worktree_rename_branch(
        &self,
        workspace_id: WorkspaceId,
        new_branch: &str,
    ) -> VibexResult<()> {
        self.worktree_rename_branch(&workspace_id, new_branch)
    }
}

#[async_trait]
impl RemoteWorktreeLifecycleSource for GitHandle {
    async fn create_worktree(
        &self,
        request: vibex_core::GitWorktreeCreateRequest,
        expected_revision: Option<String>,
        request_id: vibex_core::RequestId,
        idempotency_key: Option<String>,
    ) -> VibexResult<vibex_core::GitWorktreeCreateResult> {
        if let Some(expected_revision) = expected_revision.as_deref() {
            let eligibility = self.project_git_eligibility(&request.workspace_id)?;
            if eligibility.revision != expected_revision {
                return Err(vibex_core::VibexError::conflict(
                    "worktree_eligibility_stale",
                    "project Git eligibility changed before worktree creation",
                ));
            }
        }
        let context = WorktreeCreateContext::new(request_id, idempotency_key);
        self.worktree_create_with_context(&request, context)
    }

    async fn set_readiness(
        &self,
        request: vibex_core::GitWorktreeReadinessRequest,
    ) -> VibexResult<vibex_core::GitWorktreeReadinessRecord> {
        self.worktree_set_readiness(&request)
    }

    async fn merge_plan(
        &self,
        request: vibex_core::GitWorktreeMergeRequest,
    ) -> VibexResult<vibex_core::GitWorktreeMergePlan> {
        self.worktree_merge_plan(&request)
    }

    async fn merge(
        &self,
        request: vibex_core::GitWorktreeMergeRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord> {
        self.worktree_merge(&request)
    }

    async fn resolve_conflict(
        &self,
        request: vibex_core::GitWorktreeConflictResolveRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord> {
        self.worktree_resolve_conflict(&request)
    }

    async fn stage_conflicts(
        &self,
        request: vibex_core::GitWorktreeConflictStageRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord> {
        self.worktree_stage_conflicts(&request)
    }

    async fn bind_assistance_session(
        &self,
        request: vibex_core::GitWorktreeAssistanceSessionRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord> {
        self.worktree_bind_assistance_session(&request)
    }

    async fn continue_merge(
        &self,
        request: vibex_core::GitWorktreeOperationRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord> {
        self.worktree_continue_merge(&request)
    }

    async fn abort_merge(
        &self,
        request: vibex_core::GitWorktreeOperationRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord> {
        self.worktree_abort_merge(&request)
    }

    async fn archive_preflight(
        &self,
        request: vibex_core::GitWorktreeArchiveRequest,
    ) -> VibexResult<vibex_core::GitWorktreeDestructivePreflight> {
        self.worktree_archive_preflight(&request)
    }

    async fn archive(
        &self,
        request: vibex_core::GitWorktreeArchiveRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord> {
        self.worktree_archive(&request)
    }

    async fn restore_preflight(
        &self,
        request: vibex_core::GitWorktreeRestoreRequest,
    ) -> VibexResult<vibex_core::GitWorktreeDestructivePreflight> {
        self.worktree_restore_preflight(&request)
    }

    async fn restore(
        &self,
        request: vibex_core::GitWorktreeRestoreRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord> {
        self.worktree_restore(&request)
    }

    async fn discard_preflight(
        &self,
        request: vibex_core::GitWorktreeDiscardRequest,
    ) -> VibexResult<vibex_core::GitWorktreeDestructivePreflight> {
        self.worktree_discard_preflight(&request)
    }

    async fn discard(
        &self,
        request: vibex_core::GitWorktreeDiscardRequest,
    ) -> VibexResult<vibex_core::GitWorktreeOperationRecord> {
        self.worktree_discard(&request)
    }
}

#[derive(Clone)]
pub struct TerminalHandle {
    db_path: PathBuf,
    db_pool: DbConnectionPool,
    manager: TerminalManager,
    lifecycle: Arc<Mutex<()>>,
    /// What the runtime can see of a terminal-mode Agent, keyed by terminal.
    ///
    /// Shared rather than owned because the byte tap runs on the PTY reader
    /// thread: it has to reach the same observation set the sweep uses.
    observations: Arc<Mutex<terminal_observation::TerminalObservations>>,
}

impl TerminalHandle {
    pub fn database_path(&self) -> &Path {
        &self.db_path
    }

    pub fn manager(&self) -> TerminalManager {
        self.manager.clone()
    }

    fn lock_lifecycle(&self) -> VibexResult<std::sync::MutexGuard<'_, ()>> {
        self.lifecycle.lock().map_err(|_| {
            VibexError::process(
                "desktop_terminal_lifecycle_lock_failed",
                "desktop terminal lifecycle is unavailable",
            )
        })
    }
}

#[derive(Clone)]
pub struct ScheduledHandle {
    db_path: PathBuf,
    pub(crate) db_pool: DbConnectionPool,
    mutation_guard: ManagementMutationGuard,
}

impl ScheduledHandle {
    pub fn database_path(&self) -> &Path {
        &self.db_path
    }
}

#[derive(Clone)]
pub struct AutomationHandle {
    db_path: PathBuf,
    manager: Arc<AgentManager>,
    tokio_handle: tokio::runtime::Handle,
    mutation_guard: ManagementMutationGuard,
}

impl AutomationHandle {
    pub fn database_path(&self) -> &Path {
        &self.db_path
    }
}

#[derive(Clone)]
pub struct DiagnosticsHandle {
    service: DiagnosticBundleService,
    mutation_guard: ManagementMutationGuard,
}

impl DiagnosticsHandle {
    pub fn service(&self) -> DiagnosticBundleService {
        self.service.clone()
    }
}

#[derive(Clone)]
pub struct BackupHandle {
    db_path: PathBuf,
    mutation_guard: ManagementMutationGuard,
}

impl BackupHandle {
    pub fn database_path(&self) -> &Path {
        &self.db_path
    }
}

#[derive(Clone)]
pub struct RemoteHandle {
    pub(crate) db_pool: DbConnectionPool,
    config: RemoteServiceConfig,
    router: RemoteRouter,
    dispatcher: RemoteDispatcher,
    gateway: RemoteGateway,
    connectivity: RemoteConnectivityController,
    mutation_guard: ManagementMutationGuard,
}

/// Typed management composition passed to desktop shells.
///
/// Keeping this aggregate at the runtime boundary makes it difficult for a
/// view to accidentally open SQLite, mutate native config, or bypass the
/// existing service implementations.  Each returned handle is cheap to clone
/// and retains the runtime's ownership/lifecycle semantics.
#[derive(Clone)]
pub struct ManagementHandle {
    home_dir: PathBuf,
    agent_updates: Arc<AgentUpdateMonitor>,
    providers: ProviderHandle,
    model_gateway: Arc<ModelGatewayService>,
    model_catalog: Arc<CatalogCache>,
    im_channels: Arc<vibex_im_channel::ImChannelService>,
    operator: Arc<OperatorRuntimeController>,
    compute: Arc<ComputeRuntime>,
    scheduled: ScheduledHandle,
    automation: AutomationHandle,
    diagnostics: DiagnosticsHandle,
    backup: BackupHandle,
    remote: RemoteHandle,
    relay: RelayClientRuntime,
}

impl ManagementHandle {
    pub fn home_dir(&self) -> &Path {
        &self.home_dir
    }

    pub fn agent_updates(&self) -> Arc<AgentUpdateMonitor> {
        Arc::clone(&self.agent_updates)
    }

    /// The local model gateway service.
    pub fn model_gateway(&self) -> Arc<ModelGatewayService> {
        Arc::clone(&self.model_gateway)
    }

    pub fn compute(&self) -> Arc<ComputeRuntime> {
        Arc::clone(&self.compute)
    }

    pub fn refresh_gateway_catalog(&self) -> VibexResult<()> {
        let provider = self.providers.service();
        self.model_gateway.invalidate_snapshot();
        match self.model_gateway.base_url() {
            Some(base_url) => {
                let catalog: Vec<String> = provider
                    .gateway_model_catalog()?
                    .into_iter()
                    .map(|model| model.display_id())
                    .collect();
                provider.refresh_gateway_profiles(&base_url, &catalog)
            }
            None => provider.deactivate_gateway_profiles(),
        }
        .map(|_| ())
    }

    /// The advisory model catalogue.
    pub fn model_catalog(&self) -> Arc<CatalogCache> {
        Arc::clone(&self.model_catalog)
    }

    pub fn im_channels(&self) -> Arc<vibex_im_channel::ImChannelService> {
        Arc::clone(&self.im_channels)
    }

    pub fn operator(&self) -> Arc<OperatorRuntimeController> {
        Arc::clone(&self.operator)
    }

    pub fn model_catalog_status(&self) -> vibex_core::ModelCatalogStatus {
        self.model_catalog.status(vibex_core::unix_timestamp_ms())
    }

    /// Refreshes the advisory catalogue with the same timeout the bootstrap
    /// refresh uses. A failure is reported to the caller that asked; the
    /// editor's suggestions stay on the previous document.
    pub async fn refresh_model_catalog(&self) -> VibexResult<vibex_core::ModelCatalogStatus> {
        let client = model_catalog_http_client()?;
        self.model_catalog
            .refresh(&client, vibex_core::unix_timestamp_ms())
            .await
            .map_err(|error| {
                VibexError::capability(
                    "model_catalog_refresh_failed",
                    format!("the model catalogue could not be refreshed: {error}"),
                )
            })?;
        Ok(self.model_catalog_status())
    }

    pub fn diagnostics_destination(&self) -> PathBuf {
        self.home_dir.join("diagnostics.json")
    }

    /// Writes a redacted diagnostic bundle and reports where it landed.
    ///
    /// The export aborts rather than write a bundle that fails the redaction
    /// sentinel gate, so a successful call is always redaction-verified.
    pub fn export_diagnostics(
        &self,
        payload: vibex_core::DiagnosticExportPayload,
    ) -> VibexResult<vibex_core::DiagnosticExportOutcome> {
        let destination = self.diagnostics_destination();
        self.diagnostics
            .export_to_path(payload.request.unwrap_or_default(), destination.as_path())?;
        Ok(vibex_core::DiagnosticExportOutcome {
            destination: destination.display().to_string(),
            redaction_verified: true,
        })
    }

    pub fn backup_create(
        &self,
        payload: vibex_core::BackupCreatePayload,
    ) -> VibexResult<vibex_core::BackupCreateOutcome> {
        let destination = self.resolve_backup_path(
            payload.destination,
            vibex_core::unix_timestamp_ms().to_string(),
        );
        let result = self.backup.create(destination)?;
        Ok(vibex_core::BackupCreateOutcome {
            backup_dir: result.backup_dir.display().to_string(),
        })
    }

    pub fn backup_inspect(
        &self,
        payload: vibex_core::BackupInspectPayload,
    ) -> VibexResult<vibex_core::BackupInspectOutcome> {
        let backup_dir = self.resolve_backup_path(payload.backup_dir, "manual");
        let inspection = self.backup.inspect(backup_dir.as_path())?;
        Ok(vibex_core::BackupInspectOutcome {
            backup_dir: inspection.backup_dir.display().to_string(),
            database_schema_version: inspection.database_schema_version,
            migration_compatibility: match inspection.migration_compatibility {
                vibex_backup::MigrationCompatibility::Ready => {
                    vibex_core::BackupMigrationCompatibility::Ready
                }
                vibex_backup::MigrationCompatibility::MigrationRequired => {
                    vibex_core::BackupMigrationCompatibility::MigrationRequired
                }
                vibex_backup::MigrationCompatibility::UnsupportedNewerSchema => {
                    vibex_core::BackupMigrationCompatibility::UnsupportedNewerSchema
                }
                vibex_backup::MigrationCompatibility::Invalid => {
                    vibex_core::BackupMigrationCompatibility::Invalid
                }
            },
        })
    }

    pub fn backup_restore(
        &self,
        payload: vibex_core::BackupRestorePayload,
    ) -> VibexResult<vibex_core::BackupRestoreOutcome> {
        let backup_dir = self.resolve_backup_path(payload.backup_dir, "manual");
        let target_db_path = payload
            .target_db_path
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                self.backup
                    .database_path()
                    .with_file_name("management-restored.db")
            });
        let result = self.backup.restore(backup_dir, target_db_path)?;
        Ok(vibex_core::BackupRestoreOutcome {
            target_db_path: result.target_db_path.display().to_string(),
            status: match result.status {
                vibex_backup::BackupRestoreStatus::Restored => {
                    vibex_core::BackupRestoreOutcomeStatus::Restored
                }
                vibex_backup::BackupRestoreStatus::RestoredMigrated => {
                    vibex_core::BackupRestoreOutcomeStatus::RestoredMigrated
                }
            },
        })
    }

    /// Resolves a caller-supplied recovery path, falling back to the
    /// authority's own home-directory layout.
    fn resolve_backup_path(
        &self,
        explicit: Option<String>,
        default_suffix: impl AsRef<str>,
    ) -> PathBuf {
        match explicit {
            Some(path) if !path.trim().is_empty() => PathBuf::from(path),
            _ => self.backup_destination(default_suffix),
        }
    }

    pub fn backup_destination(&self, suffix: impl AsRef<str>) -> PathBuf {
        let safe_suffix: String = suffix
            .as_ref()
            .chars()
            .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
            .take(64)
            .collect();
        let safe_suffix = if safe_suffix.is_empty() {
            "latest"
        } else {
            safe_suffix.as_str()
        };
        self.home_dir.join(format!("backup-{safe_suffix}"))
    }

    /// Stages an import of this machine's RC home into the active home.
    ///
    /// The active home is still serving its own database, so the import is
    /// validated and staged here and applied by the next runtime start. A
    /// failure changes nothing: the target keeps its data.
    pub fn rc_import(
        &self,
        payload: vibex_core::RcImportPayload,
    ) -> VibexResult<vibex_core::RcImportOutcome> {
        let source_home = match payload.source_home {
            Some(path) if !path.trim().is_empty() => PathBuf::from(path),
            _ => match self.home_dir.parent() {
                Some(base_home) => rc_import::rc_import_source_home(base_home),
                None => {
                    return Err(VibexError::validation(
                        "rc_import_base_home_missing",
                        "the active home has no parent directory to resolve RC data from",
                    )
                    .with_diagnostic("homeDir", self.home_dir.display().to_string()));
                }
            },
        };
        let staged = rc_import::stage_rc_import(&source_home, &self.home_dir)?;
        Ok(vibex_core::RcImportOutcome {
            source_home: staged.source_home.display().to_string(),
            source_schema_version: staged.source_schema_version,
            target_schema_version: staged.target_schema_version,
            restart_required: true,
        })
    }

    pub fn providers(&self) -> ProviderHandle {
        self.providers.clone()
    }

    pub fn scheduled(&self) -> ScheduledHandle {
        self.scheduled.clone()
    }

    pub fn automation(&self) -> AutomationHandle {
        self.automation.clone()
    }

    pub fn diagnostics(&self) -> DiagnosticsHandle {
        self.diagnostics.clone()
    }

    pub fn backup(&self) -> BackupHandle {
        self.backup.clone()
    }

    pub fn remote(&self) -> RemoteHandle {
        self.remote.clone()
    }

    pub fn remote_connectivity(&self) -> RemoteConnectivityController {
        self.remote.connectivity()
    }

    pub fn relay(&self) -> RelayClientRuntime {
        self.relay.clone()
    }
}

impl RemoteHandle {
    pub fn config(&self) -> &RemoteServiceConfig {
        &self.config
    }

    pub fn router(&self) -> RemoteRouter {
        self.router.clone()
    }

    pub fn dispatcher(&self) -> RemoteDispatcher {
        self.dispatcher.clone()
    }

    pub fn gateway(&self) -> RemoteGateway {
        self.gateway.clone()
    }

    pub fn connectivity(&self) -> RemoteConnectivityController {
        self.connectivity.clone()
    }
}

#[async_trait]
pub trait DesktopRuntimeFacade: Send + Sync {
    fn subscribe(&self) -> DesktopEventReceiver;
    async fn list_sessions(&self, include_archived: bool) -> Result<Vec<AgentSession>, VibexError>;
    async fn fetch_timeline(
        &self,
        request: FetchTimelineRequest,
    ) -> Result<TimelinePage, VibexError>;
    async fn shutdown(&self) -> Result<(), VibexError>;
}

/// Composite [`vibex_remote::RemoteBotService`] routing Live Co-Pilot Remote v2
/// actions to [`BotLiveCoPilotRuntime`] and all standard Bot RPCs to [`BotHandle`].
struct DesktopRemoteBotService {
    bots: BotHandle,
    bot_live: Arc<std::sync::OnceLock<Arc<BotLiveCoPilotRuntime>>>,
}

#[async_trait::async_trait]
impl vibex_remote::RemoteBotService for DesktopRemoteBotService {
    async fn execute_bot_action(
        &self,
        action: vibex_core::RemoteBotAction,
        sender_label: String,
    ) -> VibexResult<serde_json::Value> {
        use vibex_core::RemoteBotAction;
        match action {
            RemoteBotAction::LiveCoPilotProbeCapabilities
            | RemoteBotAction::LiveCoPilotGetSnapshot
            | RemoteBotAction::LiveCoPilotStart(_)
            | RemoteBotAction::LiveCoPilotStop { .. }
            | RemoteBotAction::LiveCoPilotSendText { .. }
            | RemoteBotAction::LiveCoPilotSetMode { .. }
            | RemoteBotAction::LiveCoPilotSetCaptureScope { .. }
            | RemoteBotAction::LiveCoPilotSetMuted { .. }
            | RemoteBotAction::LiveCoPilotPause
            | RemoteBotAction::LiveCoPilotResume
            | RemoteBotAction::LiveCoPilotHardStop { .. }
            | RemoteBotAction::LiveCoPilotResolveConfirm { .. }
            | RemoteBotAction::LiveCoPilotSetConfirmHover { .. }
            | RemoteBotAction::LiveCoPilotIngestPointerClick { .. }
            | RemoteBotAction::LiveCoPilotIngestCircleRegion { .. }
            | RemoteBotAction::LiveCoPilotReplayDemo
            | RemoteBotAction::LiveCoPilotSaveDemo { .. }
            | RemoteBotAction::LiveCoPilotClearDemo => {
                let live = self.bot_live.get().ok_or_else(|| {
                    VibexError::capability(
                        vibex_core::bot_live_codes::NOT_ACTIVE,
                        "Bot SayGo runtime is still starting",
                    )
                })?;
                live.execute_remote_action(action).await
            }
            other => self.bots.execute_remote_action(other, sender_label).await,
        }
    }

    fn is_bot_session(&self, session_id: &VibexSessionId) -> VibexResult<bool> {
        Ok(self.bots.get_bot_session_link(session_id)?.is_some())
    }

    async fn steer_bot_message(
        &self,
        request: vibex_core::SteerAgentMessageRequest,
        sender_label: String,
    ) -> VibexResult<vibex_core::SteerAgentMessageResult> {
        self.bots
            .steer_bot_message(request, &sender_label, "remote_chat")
            .await
    }
}

/// Background governance event emitted after a periodic plugin advisory and
/// auto-update patrol discovers newly quarantined plugins, applies safe
/// automatic updates, or finds pending manual updates.
#[derive(Debug, Clone, Default)]
pub struct PluginGovernancePollEvent {
    pub newly_quarantined: Vec<vibex_core::PluginAdvisory>,
    pub applied_updates: Vec<vibex_core::InstalledPlugin>,
    pub pending_candidates: Vec<vibex_core::PluginUpdateCandidate>,
}

pub struct DesktopRuntime {
    config: DesktopRuntimeConfig,
    db_pool: DbConnectionPool,
    app_update: AppUpdateService,
    agent_updates: Arc<AgentUpdateMonitor>,
    agent: AgentHandle,
    bots: BotHandle,
    bot_live: Arc<BotLiveCoPilotRuntime>,
    speech: Arc<vibex_speech::SpeechService>,
    forge: ForgeHandle,
    peer_pool: PeerPoolHandle,
    cloud_assistants: CloudAssistantHandle,
    /// Computer-use service, its engine helper and its loopback MCP endpoint.
    /// The helper owns the OS grants, so this runtime is the only thing that
    /// may start it.
    computer: Arc<ComputerRuntime>,
    /// Embedded-browser service plus its loopback MCP endpoint. The browser
    /// process, the CDP connection and the audit ledger all belong to the
    /// runtime; clients only subscribe.
    browser: Arc<BrowserRuntime>,
    /// Android virtual-screen phone control runtime over `RemoteGateway`.
    phone: Arc<PhoneRuntime>,
    /// Native Office document engine plus its built-in loopback MCP endpoint.
    office: Arc<OfficeRuntime>,
    pdf: Arc<PdfRuntime>,
    data: Arc<DataRuntime>,
    archive: Arc<ArchiveRuntime>,
    media: Arc<MediaRuntime>,
    /// Compute-worker jobs (`vibex_remote_exec`) over `RemoteGateway`.
    compute: Arc<ComputeRuntime>,
    /// The local model gateway. It owns one loopback listener and the
    /// request-level routing state Agents never see; the durable Provider
    /// configuration stays in the Provider service.
    model_gateway: Arc<ModelGatewayService>,
    /// The advisory model catalogue. Its absence only means "no suggestions".
    model_catalog: Arc<CatalogCache>,
    im_channels: Arc<vibex_im_channel::ImChannelService>,
    operator: Arc<OperatorRuntimeController>,
    providers: ProviderHandle,
    workspace: WorkspaceHandle,
    files: FileHandle,
    git: GitHandle,
    terminals: TerminalHandle,
    scheduled: ScheduledHandle,
    automation: AutomationHandle,
    diagnostics: DiagnosticsHandle,
    backup: BackupHandle,
    remote: RemoteHandle,
    relay: RelayClientRuntime,
    usage: AgentUsageService,
    agent_quota: AgentSubscriptionQuotaService,
    sidebar_organization: Arc<SidebarOrganizationBridge>,
    session_group_presentation: Arc<SessionGroupPresentationBridge>,
    vibex_use: Arc<VibexUseService>,
    timeline_display_settings: Arc<TimelineDisplaySettingsBridge>,
    composer_drafts: Arc<ComposerDraftsBridge>,
    mcp_app_bridge: Arc<McpAppBridgeService>,
    plugin_mcp_proxy: Mutex<Option<plugin_mcp_proxy::PluginMcpProxyHandle>>,
    polling: DesktopPollingPolicy,
    events: broadcast::Sender<DesktopEvent>,
    plugin_governance_events: broadcast::Sender<PluginGovernancePollEvent>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    home_lock: Mutex<Option<DesktopHomeLock>>,
    shutting_down: AtomicBool,
}

/// Where the embedded browser keeps its isolated profile.
///
/// The profile lives under the runtime's data directory, never inside the
/// user's workspace: a browser profile is runtime state, not a project
/// artifact, and writing it into the workspace would show up in `git status`.
/// Where the computer-use helper keeps its single-owner lock and where the CLI
/// writes screenshots. Runtime state, never inside a workspace.
fn computer_home_dir(config: &DesktopRuntimeConfig) -> PathBuf {
    config.home_dir.join("computer-use")
}

fn browser_home_dir(config: &DesktopRuntimeConfig) -> PathBuf {
    config.home_dir.clone()
}

/// How long [`DesktopRuntime::start_with_home_lock_retry`] waits for a previous
/// owner of the same home to release its exclusive lock.
const HOME_LOCK_RETRY_ATTEMPTS: u32 = 8;
const HOME_LOCK_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

/// Chooses where this runtime stores provider secrets.
///
/// Desktop shells keep the OS keychain.  A headless server has no usable
/// keychain — inside a container the keyutils syscalls behind the Linux keychain
/// backend are rejected by the default seccomp profile — so it stores provider
/// secrets in `<home>/provider-secrets.json` (owner-only) instead.
/// `VIBEX_PROVIDER_SECRET_STORE=keychain|file` overrides the choice.
fn provider_secret_store_config(
    config: &DesktopRuntimeConfig,
) -> vibex_config_switch::secrets::ProviderSecretStoreConfig {
    use vibex_config_switch::secrets::ProviderSecretStoreConfig;

    match environment_string("VIBEX_PROVIDER_SECRET_STORE").as_deref() {
        Some("keychain") | Some("os_keychain") => ProviderSecretStoreConfig::os_keychain(),
        Some("file") | Some("host_file") => {
            ProviderSecretStoreConfig::host_file(config.home_dir.clone())
        }
        _ if config.mode == DesktopRuntimeMode::Headless => {
            ProviderSecretStoreConfig::host_file(config.home_dir.clone())
        }
        _ => ProviderSecretStoreConfig::os_keychain(),
    }
}

impl DesktopRuntime {
    pub async fn start(config: DesktopRuntimeConfig) -> VibexResult<Arc<Self>> {
        let runtime_started = Instant::now();
        eprintln!("vibex-startup: stage-begin stage=desktop_runtime_start");
        let result = Self::start_inner(config).await;
        log_startup_stage_end(
            "desktop_runtime_start",
            runtime_started,
            result.as_ref().err(),
        );
        result
    }

    /// Starts the runtime, briefly retrying while another owner releases the
    /// home lock.
    ///
    /// One home is handed between runtime instances over the life of a desktop
    /// shell: a paired authority replaces the embedded runtime, and a restarted
    /// shell process takes the home over from the process that is exiting.  The
    /// previous owner drops `<home>/.vibex-runtime.lock` asynchronously, so the
    /// immediate re-acquisition can lose that race even though nothing is
    /// wrong.  A genuine second owner still surfaces
    /// `desktop_runtime_home_locked` after the retry budget is spent.
    pub async fn start_with_home_lock_retry(
        config: DesktopRuntimeConfig,
    ) -> VibexResult<Arc<Self>> {
        Self::start_with_home_lock_retry_for(
            config,
            HOME_LOCK_RETRY_ATTEMPTS,
            HOME_LOCK_RETRY_DELAY,
        )
        .await
    }

    async fn start_with_home_lock_retry_for(
        config: DesktopRuntimeConfig,
        attempts: u32,
        delay: std::time::Duration,
    ) -> VibexResult<Arc<Self>> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match Self::start_inner(config.clone()).await {
                Ok(runtime) => return Ok(runtime),
                Err(error) => {
                    if error.code != "desktop_runtime_home_locked" || attempt >= attempts {
                        return Err(error);
                    }
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }

    async fn start_inner(config: DesktopRuntimeConfig) -> VibexResult<Arc<Self>> {
        startup_stage("runtime_config_validate", || config.validate())?;
        // A runtime started by a deployment inherits the reader's proxy through
        // its environment: the desktop's own preference is applied to the
        // process that launches this one, and SSH forwards nothing, so the
        // launcher writes it into this process's env file instead. Applying it
        // before the first outbound client exists is what makes a managed Agent
        // install on a remote host take the same route a local one does.
        match network_proxy::initialize_from_environment() {
            Ok(Some(_)) => {}
            Ok(None) => match network_proxy::initialize_from_persisted(&config.home_dir) {
                Ok(_) => {}
                Err(error) => eprintln!("vibex-network-proxy: ignored persisted route: {error}"),
            },
            Err(error) => eprintln!("vibex-network-proxy: ignored forwarded route: {error}"),
        }
        if !config.is_isolated_test() {
            shell_env::ensure_host_shell_search_paths_captured_async(false);
            vibex_config_switch::secrets::configure_provider_secret_store(
                provider_secret_store_config(&config),
            );
        }
        let home_lock = startup_stage("runtime_home_prepare", || {
            std::fs::create_dir_all(&config.home_dir).map_err(|error| {
                VibexError::storage(
                    "desktop_runtime_home_create_failed",
                    "failed to create desktop runtime home",
                )
                .with_diagnostic("errorKind", format!("{:?}", error.kind()))
            })?;
            if config.acquire_home_lock {
                Ok(Some(DesktopHomeLock::acquire(
                    &config.home_dir,
                    &config.application_id,
                )?))
            } else {
                Ok(None)
            }
        })?;
        // A staged RC import replaces this home's database and the artifacts
        // beside it, so it is applied exactly here: after the home lock proves
        // no other runtime owns the home, and before any subsystem opens the
        // database. A failure has already restored the previous data, so the
        // runtime still boots with what the user had.
        match rc_import::apply_pending_rc_import(&config.home_dir) {
            Ok(Some(applied)) => eprintln!(
                "vibex-rc-import: applied source_home={} schema={} rollback={}",
                applied.source_home,
                applied.applied_schema_version,
                applied.rollback_directory.display()
            ),
            Ok(None) => {}
            Err(error) => eprintln!("vibex-rc-import: apply-failed code={}", error.code),
        }
        let observability = Arc::new(RuntimeObservability::new());
        let (provider_change_sender, provider_change_receiver) = mpsc::unbounded_channel();
        let provider_change_listener = Arc::new(DesktopProviderProfileChangeListener {
            sender: provider_change_sender,
        });
        let terminals = TerminalManager::with_raw_observation_capacity(
            NATIVE_TERMINAL_RING_CAPACITY,
            NATIVE_TERMINAL_RAW_CAPACITY_BYTES,
        );
        let terminal_host = Arc::new(DesktopAcpTerminalHost::new(terminals.clone()));
        let (manager, provider_config_service, acp_runtime) =
            startup_stage("agent_service_initialize", || {
                build_agent_manager(
                    &config,
                    observability.clone(),
                    provider_change_listener,
                    terminal_host.clone(),
                )
            })?;
        let runtime_probe = acp_runtime.runtime_probe_service();
        // One observation set for the whole runtime: the launcher's byte tap and
        // the sweep below must watch the same terminals.
        let terminal_observations =
            Arc::new(Mutex::new(terminal_observation::TerminalObservations::new()));
        // Built before the launcher because a terminal session has to be able
        // to start the native CLI inside a Vibex-managed installation, not only
        // one the reader put on `PATH` themselves. The service is independent of
        // the Agent runtime; it only needs the database path and the runtime
        // options, both of which exist by now.
        let db_path = manager.database_path().to_path_buf();
        let db_pool = manager.database_pool().clone();
        reconcile_legacy_side_chats_from_ui_state(
            &db_pool,
            &config.home_dir.join(DESKTOP_UI_STATE_FILE),
        );
        let install_service = Arc::new(AgentInstallService::new_with_runtime_options(
            db_path.clone(),
            config.home_dir.join("acp-agents"),
            provider_config_service.clone(),
            config.agent_node_runtime.clone(),
            config.agent_uv_runtime.clone(),
        )?);
        manager.install_session_terminal_launcher(
            &session_terminal::TerminalManagerSessionLauncher::shared(
                terminals.clone(),
                Arc::clone(&terminal_observations),
                install_service.clone(),
            ),
        )?;
        let manager = Arc::new(manager);
        let team_budget = vibex_use::load_budget_policy(&config.home_dir, &db_pool)?;
        let usage = AgentUsageService::new(db_path.clone())?;
        let agent_quota =
            AgentSubscriptionQuotaService::with_managed_installs(install_service.clone())
                .with_acp_runtime(acp_runtime.clone());
        let (usage_sender, usage_receiver) = mpsc::unbounded_channel();
        manager.install_usage_telemetry_sender(usage_sender)?;
        let runtime_switch_bridge = Arc::new(AcpRuntimeSwitchBridge::new(
            &db_path,
            acp_runtime.clone(),
            manager.clone(),
        )?);
        let runtime_switch_coordinator = RuntimeSwitchCoordinator::new_with_observability(
            &db_path,
            runtime_switch_bridge.clone(),
            runtime_switch_bridge.clone(),
            RuntimeSwitchCoordinatorConfig::default(),
            observability.clone(),
        )?;
        let runtime_lifecycle = Arc::new(RuntimeLifecycleService::new(
            Arc::new(
                AcpRuntimeLifecycleBackend::new(runtime_switch_bridge.clone()).with_limits(
                    std::time::Duration::from_millis(team_budget.idle_worker_retention_ms),
                    team_budget.warm_worker_limit,
                    AcpRuntimeLifecycleBackend::DEFAULT_PROCESS_IDLE_TIMEOUT,
                    usize::try_from(team_budget.root_execution_limit).unwrap_or(8),
                )?,
            ),
            RuntimeLifecycleConfig::default(),
        )?);
        manager.install_runtime_lifecycle(&runtime_lifecycle)?;
        runtime_switch_bridge.install_runtime_lifecycle(&runtime_lifecycle)?;
        let runtime_selection = Arc::new(RuntimeSelectionService::new(
            runtime_switch_coordinator,
            runtime_switch_bridge,
            RuntimeSelectionServiceConfig::default(),
        )?);
        manager.install_runtime_selection_service(&runtime_selection)?;
        // A materialization that finds a binding whose authentication source
        // revision moved hands the session to the runtime selection service,
        // which drives the durable switch that replaces the binding.
        runtime_lifecycle.install_runtime_selection_service(&runtime_selection)?;
        let message_submission = Arc::new(MessageSubmissionCoordinator::new_with_observability(
            &db_path,
            runtime_selection.clone(),
            manager_message_dispatcher(&manager),
            MessageSubmissionCoordinatorConfig::default(),
            observability.clone(),
        )?);
        message_submission.install_runtime_lifecycle(runtime_lifecycle.clone())?;
        manager.install_message_submission_coordinator(&message_submission)?;
        let auth_catalog = Arc::new(AgentAuthCatalogService::new(
            manager.clone(),
            provider_config_service.clone(),
        ));
        let auth_contexts = Arc::new(AgentAuthContextService::new(
            db_path.clone(),
            manager.clone(),
            acp_runtime.clone(),
            terminal_host,
            auth_catalog.clone(),
            provider_config_service.clone(),
        )?);
        let runtime_catalog = Arc::new(
            RuntimeOptionCatalogService::with_live_runtime(
                manager.clone(),
                provider_config_service.clone(),
                acp_runtime.clone(),
            )
            .with_auth_context_service(auth_contexts.clone())
            // The catalogue is published in the order the Desktop lists Agents
            // in, which is the shell's own UI state rather than anything the
            // runtime holds: a compact client should draw the list the reader
            // arranged, not the order the Agent definitions were added in.
            .with_ui_state_path(config.home_dir.join(DESKTOP_UI_STATE_FILE)),
        );
        let git = GitHandle {
            db_path: db_path.clone(),
            db_pool: db_pool.clone(),
            mutation_claims: Arc::new(Mutex::new(std::collections::BTreeSet::new())),
            worktrees: Arc::new(WorktreeCoordinator::with_pool(db_pool.clone())),
            plugin_hooks: None,
        };
        let providers = ProviderHandle {
            service: provider_config_service.clone(),
            runtime_probe,
            mutation_guard: ManagementMutationGuard::default(),
        };
        let remote_config = config.remote_gateway.service.clone();
        let remote_dispatcher = RemoteDispatcher::with_agent_runtime_lifecycle_and_workbench(
            remote_config.clone(),
            manager.clone(),
            runtime_selection.clone(),
            runtime_lifecycle.clone(),
            message_submission.clone(),
            RemoteWorkbenchRuntime::with_pool(db_pool.clone(), terminals.clone())
                .with_browse_roots(config.workspace_browse_roots.clone())
                .with_worktree_snapshot_source(Arc::new(git.clone()))
                .with_worktree_lifecycle_source(Arc::new(git.clone())),
        );
        let management_snapshot_cell;
        let management_runtime_cell;
        let recovery_cell;
        let lan_pairing_cell;
        let pairing_route_cell;
        let browser_source_cell;
        let phone_source_cell;
        let computer_source_cell;
        let office_source_cell;
        let pdf_source_cell;
        let data_source_cell;
        let archive_source_cell;
        let media_source_cell;
        let sidebar_organization = SidebarOrganizationBridge::with_paths_and_pool(
            config.home_dir.join(DESKTOP_UI_STATE_FILE),
            db_pool.clone(),
        );
        let timeline_display_settings = TimelineDisplaySettingsBridge::new();
        let composer_drafts = ComposerDraftsBridge::new();
        // The presentation bridge is separate from the sidebar organization
        // bridge: one answers "what does the tree look like", the other "may I
        // show this team split across panes, and what did the client actually
        // render". They have different lifetimes and different authorities.
        let session_group_presentation = SessionGroupPresentationBridge::new();
        // Vibex-use is composed as soon as every handle it orchestrates exists:
        // the Agent tools, the composer's collaborator list and the product's
        // own intents all go through this one service.
        let vibex_use = VibexUseService::new(
            db_path.clone(),
            LOCAL_AUTHORITY,
            manager.clone(),
            runtime_catalog.clone(),
            session_group_presentation.clone(),
            sidebar_organization.clone(),
            1,
        );
        vibex_use.set_home_dir(config.home_dir.clone());
        manager.install_vibex_use_host(
            &(vibex_use.clone() as Arc<dyn vibex_core::VibexUseToolHost>),
        )?;
        let bots = BotHandle::new(
            config.home_dir.clone(),
            db_path.clone(),
            manager.clone(),
            runtime_selection.clone(),
            runtime_catalog.clone(),
            config.remote_gateway.service.service_name.clone(),
            config.mode == DesktopRuntimeMode::Headless,
        );
        bots.set_isolated_test(config.is_isolated_test());
        let forge = ForgeHandle::new(db_path.clone());
        let peer_pool = PeerPoolHandle::new(db_path.clone());
        let cloud_assistants =
            CloudAssistantHandle::new(config.home_dir.clone(), db_path.clone(), manager.clone());
        cloud_assistants.attach_vibex_use(&vibex_use);
        if let Err(error) = cloud_assistants.sync_plugin_connectors() {
            tracing::warn!(
                target: "vibex_cloud_assistant",
                error_code = %error.code,
                "Initial plugin Cloud Assistant connector sync failed: {}",
                error.message
            );
        }
        bots.attach_forge(forge.clone());
        bots.attach_peer_pool(peer_pool.clone());
        bots.attach_cloud_assistants(cloud_assistants.clone());
        if !config.is_isolated_test() {
            cloud_assistants.start_background_sync();
        }
        let plugin_hook_dispatcher = PluginLifecycleHookDispatcher::new(
            config.home_dir.clone(),
            db_path.clone(),
            Arc::clone(&vibex_use),
        );
        let git = git.with_plugin_hooks(plugin_hook_dispatcher.clone());
        vibex_use.attach_git(git.clone());
        vibex_use.attach_bots(bots.clone());
        vibex_use.attach_forge(forge.clone());
        vibex_use.attach_peer_pool(peer_pool.clone());
        let files =
            FileHandle::with_pool(db_pool.clone()).with_plugin_hooks(plugin_hook_dispatcher);
        let mcp_app_bridge = Arc::new(McpAppBridgeService::new(manager.clone()));
        let agent_update_monitor_cell =
            Arc::new(std::sync::OnceLock::<std::sync::Weak<AgentUpdateMonitor>>::new());
        let bot_live_remote_cell =
            Arc::new(std::sync::OnceLock::<Arc<BotLiveCoPilotRuntime>>::new());
        let plugin_change_cell = Arc::new(std::sync::OnceLock::<(
            broadcast::Sender<DesktopEvent>,
            RemoteGateway,
        )>::new());
        {
            let sink = Arc::clone(&plugin_change_cell);
            let cloud_assistants_for_plugins = cloud_assistants.clone();
            vibex_use.attach_plugin_change_observer(Arc::new(move |event| {
                let _ = cloud_assistants_for_plugins.sync_plugin_connectors();
                if let Some((events, gateway)) = sink.get() {
                    let _ = events.send(DesktopEvent::PluginsChanged(event.clone()));
                    let _ = gateway.publish_plugin_invalidation(&event);
                }
            }));
        }
        struct DesktopRemotePluginChangeObserver {
            sink: Arc<std::sync::OnceLock<(broadcast::Sender<DesktopEvent>, RemoteGateway)>>,
            cloud_assistants: CloudAssistantHandle,
        }
        impl vibex_remote::RemotePluginChangeObserver for DesktopRemotePluginChangeObserver {
            fn on_plugin_changed(&self, event: vibex_core::RemotePluginChangedEvent) {
                let _ = self.cloud_assistants.sync_plugin_connectors();
                if let Some((events, gateway)) = self.sink.get() {
                    let _ = events.send(DesktopEvent::PluginsChanged(event.clone()));
                    let _ = gateway.publish_plugin_invalidation(&event);
                }
            }
        }
        let automation_handle = AutomationHandle {
            db_path: db_path.clone(),
            manager: manager.clone(),
            tokio_handle: tokio::runtime::Handle::current(),
            mutation_guard: ManagementMutationGuard::default(),
        };
        let remote_dispatcher = remote_dispatcher
            // The same service the desktop writes through, listeners and all.
            // Without this a paired client's Provider write lands in the
            // database but publishes no `ProviderConfigChanged`, so this
            // machine's Agent pages keep showing the catalogue they had.
            .with_provider_config_service(provider_config_service.clone())
            .with_runtime_option_catalog_source(runtime_catalog.clone())
            .with_agent_auth_context_source(auth_contexts.clone())
            .with_scheduled_task_source(Arc::new(ScheduledTaskSource::new(ScheduledHandle {
                db_path: db_path.clone(),
                db_pool: db_pool.clone(),
                mutation_guard: ManagementMutationGuard::default(),
            })))
            .with_agent_install_source(Arc::new(AgentInstallSource::new(AgentHandle {
                manager: manager.clone(),
                runtime_selection: runtime_selection.clone(),
                runtime_lifecycle: runtime_lifecycle.clone(),
                message_submission: message_submission.clone(),
                runtime_catalog: runtime_catalog.clone(),
                auth_catalog: auth_catalog.clone(),
                auth_contexts: auth_contexts.clone(),
                install_service: install_service.clone(),
                update_monitor: agent_update_monitor_cell.clone(),
            })))
            .with_management_snapshot_source({
                let (source, cell, runtime_cell) = ManagementSnapshotSource::new();
                management_snapshot_cell = cell;
                management_runtime_cell = runtime_cell;
                Arc::new(source)
            })
            .with_composer_command_source(Arc::new(ComposerCommandSource::new(
                AgentHandle {
                    manager: manager.clone(),
                    runtime_selection: runtime_selection.clone(),
                    runtime_lifecycle: runtime_lifecycle.clone(),
                    message_submission: message_submission.clone(),
                    runtime_catalog: runtime_catalog.clone(),
                    auth_catalog: auth_catalog.clone(),
                    auth_contexts: auth_contexts.clone(),
                    install_service: install_service.clone(),
                    update_monitor: agent_update_monitor_cell.clone(),
                },
                files.clone(),
                providers.clone(),
                Some(vibex_use.clone()),
            )))
            .with_recovery_source({
                let (source, cell) = RecoverySource::new();
                recovery_cell = cell;
                Arc::new(source)
            })
            .with_lan_pairing_source({
                let (source, cell) = LanPairingSource::new();
                lan_pairing_cell = cell;
                Arc::new(source)
            })
            .with_pairing_route_source({
                let (source, cell) = PairingRouteSource::new();
                pairing_route_cell = cell;
                Arc::new(source)
            })
            .with_browser_source({
                let (source, cell) = BrowserSource::new();
                browser_source_cell = cell;
                Arc::new(source)
            })
            .with_phone_source({
                let (source, cell) = PhoneSource::new();
                phone_source_cell = cell;
                Arc::new(source)
            })
            .with_computer_source({
                let (source, cell) = ComputerSource::new();
                computer_source_cell = cell;
                Arc::new(source)
            })
            .with_office_source({
                let (source, cell) = OfficeSource::new();
                office_source_cell = cell;
                Arc::new(source)
            })
            .with_pdf_source({
                let (source, cell) = PdfSource::new();
                pdf_source_cell = cell;
                Arc::new(source)
            })
            .with_data_source({
                let (source, cell) = DataSource::new();
                data_source_cell = cell;
                Arc::new(source)
            })
            .with_archive_source({
                let (source, cell) = ArchiveSource::new();
                archive_source_cell = cell;
                Arc::new(source)
            })
            .with_media_source({
                let (source, cell) = MediaSource::new();
                media_source_cell = cell;
                Arc::new(source)
            })
            .with_automation_source(Arc::new(AutomationSource::new(automation_handle.clone())))
            .with_agent_runtime_probe_source(Arc::new(providers.clone()))
            .with_agent_usage_source(Arc::new(AgentUsageSource {
                usage: usage.clone(),
                agent_quota: agent_quota.clone(),
                lifecycle: runtime_lifecycle.clone(),
            }))
            .with_mcp_app_bridge_source(Arc::new(McpAppBridgeSource {
                bridge: mcp_app_bridge.clone(),
            }))
            .with_sidebar_organization_source(sidebar_organization.clone())
            .with_team_service(vibex_use.clone())
            .with_bot_service(Arc::new(DesktopRemoteBotService {
                bots: bots.clone(),
                bot_live: Arc::clone(&bot_live_remote_cell),
            }))
            .with_forge_service(Arc::new(forge.clone()))
            .with_plugin_home_dir(config.home_dir.clone())
            .with_plugin_change_observer(Arc::new(DesktopRemotePluginChangeObserver {
                sink: Arc::clone(&plugin_change_cell),
                cloud_assistants: cloud_assistants.clone(),
            }))
            .with_timeline_display_settings_source(timeline_display_settings.clone())
            .with_composer_draft_source(composer_drafts.clone());
        // The broker is started here, after the service it forwards to. A
        // session that is offered the tools is therefore always a session the
        // service can already answer for.
        let delegation_broker_task =
            if let Some(command) = config.delegation_sidecar_command.clone() {
                match start_delegation_broker(
                    manager.clone(),
                    command,
                    vibex_use.authority().to_string(),
                    vibex_use.activation_revision(),
                )
                .await
                {
                    Ok((tool_config, task)) => match manager.install_delegation_tool(tool_config) {
                        Ok(()) => Some(task),
                        Err(error) => {
                            task.abort();
                            tracing::warn!(
                                target: "vibex_desktop",
                                error_code = %error.code,
                                "Agent delegation sidecar is unavailable"
                            );
                            None
                        }
                    },
                    Err(error) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %error.code,
                            "Agent delegation sidecar is unavailable"
                        );
                        None
                    }
                }
            } else {
                None
            };
        let remote_gateway = RemoteGateway::with_pool(
            config.remote_gateway.clone(),
            remote_dispatcher.clone(),
            db_pool.clone(),
            config.home_dir.join("relay/desktop-identity.json"),
        );
        let relay = RelayClientRuntime::with_remote_gateway(
            remote_dispatcher.clone(),
            remote_gateway.clone(),
        )?;
        let connectivity = RemoteConnectivityController::new(
            &config.home_dir,
            remote_gateway.clone(),
            relay.clone(),
        )?;
        let remote = RemoteHandle {
            db_pool: db_pool.clone(),
            config: remote_config,
            router: build_router_with_dispatcher(remote_dispatcher.clone()),
            dispatcher: remote_dispatcher.clone(),
            gateway: remote_gateway,
            connectivity,
            mutation_guard: ManagementMutationGuard::default(),
        };
        let app_update_config = AppUpdateConfig::for_current_build(
            env!("CARGO_PKG_VERSION"),
            default_update_channel_for_mode(config.mode, env!("CARGO_PKG_VERSION")),
            &config.home_dir,
        )
        .map_err(|error| VibexError::validation(error.code, error.message))?;
        let app_update = AppUpdateService::new(app_update_config.clone()).unwrap_or_else(|error| {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = error.code,
                "App update service initialization failed"
            );
            AppUpdateService::unavailable(app_update_config, error)
        });
        let (events, _) = broadcast::channel(config.event_capacity);
        let (plugin_governance_events, _) = broadcast::channel(16);
        let _ = plugin_change_cell.set((events.clone(), remote.gateway.clone()));
        // The gateway's event sink outlives this scope, so it gets its own
        // handle rather than borrowing the one moved into the runtime.
        let gateway_events = events.clone();
        let im_channels = Arc::new(vibex_im_channel::ImChannelService::with_pool(
            vibex_im_channel::ImChannelServiceConfig {
                db_path: db_path.clone(),
                home_dir: config.home_dir.clone(),
                agent: Arc::new(im_channel::AgentManagerImPort::new(
                    manager.clone(),
                    runtime_selection.clone(),
                    runtime_catalog.clone(),
                    bots.clone(),
                    forge.clone(),
                )),
                telegram_api_base: None,
                lark_api_base: None,
                locale: std::env::var("VIBEX_IM_DEFAULT_LOCALE").ok(),
            },
            db_pool.clone(),
        )?);
        let agent = AgentHandle {
            manager: manager.clone(),
            runtime_selection,
            runtime_lifecycle,
            message_submission,
            runtime_catalog,
            auth_catalog,
            auth_contexts,
            install_service,
            update_monitor: agent_update_monitor_cell.clone(),
        };
        let agent_updates = Arc::new(AgentUpdateMonitor::new(
            config.home_dir.clone(),
            agent.clone(),
        ));
        let _ = agent_update_monitor_cell.set(Arc::downgrade(&agent_updates));
        // The embedded browser is assembled here, before the runtime handle
        // exists, because the runtime struct owns it. The endpoint and the MCP
        // tool installation happen after the struct is built, so a failure in
        // either degrades the browser only and never blocks startup.
        let browser = BrowserRuntime::new(browser_home_dir(&config), agent.clone());
        // Computer use is assembled the same way and degrades the same way: a
        // missing engine, a missing desktop session or a refused platform
        // leaves the rest of the runtime untouched.
        let computer = ComputerRuntime::new(
            computer_home_dir(&config),
            agent.clone(),
            config.computer_use_enabled,
        );
        let phone = PhoneRuntime::new(
            config.home_dir.clone(),
            agent.clone(),
            remote.gateway.clone(),
        );
        let office = OfficeRuntime::new(config.home_dir.clone(), db_pool.clone(), agent.clone());
        let pdf = PdfRuntime::new(db_pool.clone());
        let data = DataRuntime::new(db_pool.clone());
        let archive = ArchiveRuntime::new(db_pool.clone());
        let media = MediaRuntime::new(db_pool.clone());
        // Compute-worker jobs ride the same reverse device RPCs. Jobs a
        // previous run left unfinished are settled as lost (the worker wipes
        // them on its own); a ledger failure only disables the tools.
        let compute = ComputeRuntime::new(
            config.home_dir.clone(),
            agent.manager(),
            remote.gateway.clone(),
        );
        if let Err(error) = compute.start() {
            tracing::warn!(target: "vibex_compute", code = %error.code, "compute job ledger recovery failed");
        }
        vibex_use.attach_compute(compute.clone());
        // The gateway reads the same Provider configuration the Config Center
        // writes, so it is assembled beside them. Its listener starts after the
        // runtime exists, and a bind failure degrades to direct Provider use
        // rather than blocking startup.
        let model_catalog = Arc::new(CatalogCache::for_home(&config.home_dir));
        let model_gateway = ModelGatewayService::new(
            db_path.clone(),
            provider_config_service.clone(),
            ModelGatewayLimits::default(),
        );
        model_gateway.attach_plugin_home(config.home_dir.clone());
        forge.attach_ai_completer(Arc::new(crate::forge_review::RuntimeForgeAiCompleter::new(
            db_path.clone(),
            model_gateway.clone(),
            Arc::new(provider_config_service.clone()),
        )));
        let workspace_handle = WorkspaceHandle {
            db_path: db_path.clone(),
            db_pool: db_pool.clone(),
            home_dir: config.home_dir.clone(),
            agent_manager: manager.clone(),
            remote_gateway: remote.gateway.clone(),
        };
        let scheduled_handle = ScheduledHandle {
            db_path: db_path.clone(),
            db_pool: db_pool.clone(),
            mutation_guard: ManagementMutationGuard::default(),
        };
        let operator = OperatorRuntimeController::new(
            config.home_dir.clone(),
            db_path.clone(),
            manager.clone(),
            RuntimeOperatorPort::new(
                db_path.clone(),
                manager.clone(),
                agent.runtime_selection.clone(),
                agent.runtime_lifecycle.clone(),
                agent.message_submission.clone(),
                agent.runtime_catalog.clone(),
                vibex_use.clone(),
                usage.clone(),
                workspace_handle.clone(),
                files.clone(),
                git.clone(),
                scheduled_handle.clone(),
                automation_handle.clone(),
                sidebar_organization.clone(),
            ),
        )?;
        let speech = vibex_speech::SpeechService::new(&config.home_dir);
        let bot_live = BotLiveCoPilotRuntime::new(
            db_path.clone(),
            bots.clone(),
            computer.clone(),
            model_gateway.clone(),
            providers.clone(),
            speech.clone(),
        );
        let _ = bot_live_remote_cell.set(Arc::clone(&bot_live));
        let runtime = Arc::new(Self {
            config,
            db_pool: db_pool.clone(),
            app_update,
            agent_updates,
            agent,
            bots,
            bot_live,
            speech,
            forge,
            peer_pool,
            cloud_assistants,
            providers,
            workspace: workspace_handle,
            files,
            git,
            terminals: TerminalHandle {
                db_path: db_path.clone(),
                db_pool: db_pool.clone(),
                manager: terminals,
                lifecycle: Arc::new(Mutex::new(())),
                observations: terminal_observations,
            },
            scheduled: scheduled_handle,
            automation: automation_handle,
            diagnostics: DiagnosticsHandle {
                service: DiagnosticBundleService::with_pool(
                    DiagnosticBundleServiceConfig::new(db_path.clone())
                        .with_runtime_observability(observability),
                    db_pool.clone(),
                ),
                mutation_guard: ManagementMutationGuard::default(),
            },
            backup: BackupHandle {
                db_path: db_path.clone(),
                mutation_guard: ManagementMutationGuard::default(),
            },
            remote,
            relay,
            usage,
            agent_quota,
            sidebar_organization,
            session_group_presentation,
            vibex_use,
            timeline_display_settings,
            composer_drafts,
            mcp_app_bridge,
            plugin_mcp_proxy: Mutex::new(None),
            polling: DesktopPollingPolicy::default(),
            browser: browser.clone(),
            computer: computer.clone(),
            phone: phone.clone(),
            office: office.clone(),
            pdf: pdf.clone(),
            data: data.clone(),
            archive: archive.clone(),
            media: media.clone(),
            compute,
            model_gateway: model_gateway.clone(),
            model_catalog: Arc::clone(&model_catalog),
            im_channels: Arc::clone(&im_channels),
            operator: Arc::clone(&operator),
            events,
            plugin_governance_events,
            tasks: Mutex::new(Vec::new()),
            home_lock: Mutex::new(home_lock),
            shutting_down: AtomicBool::new(false),
        });
        runtime
            .agent_quota
            .attach_event_publishers(runtime.events.clone(), runtime.remote.gateway.clone());
        {
            let mut bot_tasks = runtime.bots.start_background_tasks();
            if let Some(acp_quota_task) = runtime.agent_quota.spawn_acp_quota_listener() {
                bot_tasks.push(acp_quota_task);
            }
            // The ACP runtime records a mode the Agent switched to on its own
            // as the session's mode; republish the selection so every client
            // shows it.
            // Remote clients refetch the runtime selection on a `runtime`
            // invalidation. The selection is read from SQLite, so the read
            // runs on a blocking thread.
            let mut agent_mode_changes = acp_runtime.subscribe_agent_mode_changes();
            let mode_runtime_selection = runtime.agent.runtime_selection();
            let mode_gateway = runtime.remote.gateway.clone();
            bot_tasks.push(tokio::spawn(async move {
                loop {
                    let session_id = match agent_mode_changes.recv().await {
                        Ok(session_id) => Some(session_id),
                        // Some changes were missed: remote clients refetch all
                        // the same, and local ones on their next selection read.
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    };
                    if let Some(session_id) = session_id {
                        let runtime_selection = Arc::clone(&mode_runtime_selection);
                        let published = tokio::task::spawn_blocking(move || {
                            runtime_selection.publish_selection(&session_id)
                        })
                        .await;
                        if let Ok(Err(error)) = published {
                            tracing::warn!(
                                target: "vibex_desktop",
                                error_code = %error.code,
                                "failed to publish the mode the Agent switched to"
                            );
                        }
                    }
                    if let Err(error) = mode_gateway.publish_runtime_invalidation() {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %error.code,
                            "Remote runtime selection invalidation failed"
                        );
                    }
                }
            }));
            let mut bot_events_rx = runtime.bots.subscribe_events();
            let remote_gateway = runtime.remote.gateway.clone();
            bot_tasks.push(tokio::spawn(async move {
                loop {
                    match bot_events_rx.recv().await {
                        Ok(event) => {
                            let _ = remote_gateway.publish_bot_event(&event);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }));
            let mut live_events_rx = runtime.bot_live.subscribe_events();
            let live_remote_gateway = runtime.remote.gateway.clone();
            bot_tasks.push(tokio::spawn(async move {
                loop {
                    match live_events_rx.recv().await {
                        Ok(event) => {
                            let _ = live_remote_gateway.publish_bot_event(
                                &vibex_core::BotEvent::LiveCoPilotEvent {
                                    event: Box::new(event),
                                },
                            );
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            }));
            if let Ok(mut guard) = runtime.tasks.lock() {
                guard.extend(bot_tasks);
            }
        }
        runtime.operator.attach_runtime(Arc::downgrade(&runtime));
        // IM channels connect after the runtime owns its Agent manager. A
        // channel that cannot connect degrades to a status row; it never blocks
        // the desktop from starting.
        startup_stage_async("im_channels_start", async {
            if let Err(error) = runtime.im_channels.start().await {
                tracing::warn!(
                    target: "vibex_im",
                    error_code = %error.code,
                    "IM channel service could not start; the rest of the runtime is unaffected"
                );
            }
            Ok(())
        })
        .await?;
        startup_stage_async("operator_access_start", async {
            if let Err(error) = runtime.operator.start().await {
                if matches!(runtime.config.mode, DesktopRuntimeMode::Headless) {
                    return Err(error);
                }
                tracing::warn!(
                    target: "vibex_operator",
                    error_code = %error.code,
                    "Operator Access listener could not start; desktop runtime continues degraded"
                );
            }
            Ok(())
        })
        .await?;
        // The endpoint is bound synchronously: a session created before it is
        // listening would otherwise be offered no browser tools at all, and the
        // race would look like a capability gap rather than a startup ordering
        // bug. Only a bind failure degrades, and it degrades loudly.
        startup_stage_async("browser_mcp_endpoint_start", async {
            let command = runtime.config.delegation_sidecar_command.clone();
            match runtime.browser.start_endpoint().await {
                Ok(_) => {
                    runtime.browser.start_audit_consumer().await;
                    if let Some(command) = command {
                        let runtime = Arc::clone(&runtime);
                        tokio::spawn(async move {
                            if let Err(error) = runtime.browser.install_tool_config(command).await {
                                tracing::warn!(
                                    target: "vibex_browser",
                                    error_code = %error.code,
                                    "the browser MCP tool could not be installed; browser tools \
                                     will not reach Agents"
                                );
                            }
                        });
                    }
                }
                Err(error) => tracing::warn!(
                    target: "vibex_browser",
                    error_code = %error.code,
                    "the browser MCP endpoint could not be started; browser tools will not reach \
                     Agents"
                ),
            }
            Ok(())
        })
        .await?;
        startup_stage_async("office_mcp_endpoint_start", async {
            let command = runtime.config.delegation_sidecar_command.clone();
            if let Err(error) = runtime.office.start(command).await {
                tracing::warn!(
                    target: "vibex_office",
                    error_code = %error.code,
                    "the Office MCP endpoint could not be started; Office tools will not reach Agents"
                );
            }
            Ok(())
        })
        .await?;
        // The gateway is bound after the runtime exists so a bind failure can
        // be reported through the same handle the Config Center reads. Route
        // groups cannot be served when it fails, and the UI says so rather
        // than pretending the gateway is running.
        // The gateway announces each request as it begins, answers, and ends;
        // this is what lets a client draw a request while it is still running.
        // The sink forwards onto the runtime's own bus so there is one event
        // stream, not two.
        {
            runtime.model_gateway.set_event_sink(Arc::new(
                move |event: vibex_core::GatewayEvent| {
                    let _ = gateway_events.send(DesktopEvent::ModelGateway(event));
                },
            ));
        }
        startup_stage_async("model_gateway_start", async {
            let service = Arc::clone(&runtime.model_gateway);
            match service.start().await {
                Ok(state) => {
                    let provider = runtime.providers.service();
                    match state.base_url() {
                        Some(base_url) => {
                            let catalog = provider
                                .gateway_model_catalog()
                                .map(|catalog| {
                                    catalog
                                        .into_iter()
                                        .map(|model| model.display_id())
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_default();
                            if let Err(error) =
                                provider.refresh_gateway_profiles(&base_url, &catalog)
                            {
                                tracing::warn!(
                                    target: "vibex_model_gateway",
                                    error_code = %error.code,
                                    "gateway Profiles could not be refreshed after the listener started"
                                );
                            }
                        }
                        None => {
                            // The listener did not bind (a taken port, for
                            // example): a Profile pointing at a listener that
                            // never bound is worse than no Profile at all.
                            if let Err(error) = provider.deactivate_gateway_profiles() {
                                tracing::warn!(
                                    target: "vibex_model_gateway",
                                    error_code = %error.code,
                                    "the gateway Profiles could not be removed after a failed start"
                                );
                            }
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        target: "vibex_model_gateway",
                        error_code = %error.code(),
                        "the model gateway could not start; Agents go back to their direct Provider"
                    );
                    if let Err(error) = runtime.providers.service().deactivate_gateway_profiles() {
                        tracing::warn!(
                            target: "vibex_model_gateway",
                            error_code = %error.code,
                            "the gateway Profiles could not be removed after the listener failed"
                        );
                    }
                }
            }
            Ok(())
        })
        .await?;
        // The catalogue is advisory, so it is refreshed off the startup path and
        // its failure is never reported to the user: no suggestions is a valid
        // state that the editor already renders as "nothing to show".
        {
            let catalog = Arc::clone(&runtime.model_catalog);
            let tasks = Arc::clone(&runtime);
            tokio::spawn(async move {
                let now = vibex_core::unix_timestamp_ms();
                if matches!(
                    catalog.status(now).availability,
                    vibex_core::ModelCatalogAvailability::Fresh
                ) {
                    return;
                }
                let client = match model_catalog_http_client() {
                    Ok(client) => client,
                    Err(error) => {
                        tracing::debug!(
                            target: "vibex_model_catalog",
                            error_code = %error.code,
                            %error,
                            "the model catalogue HTTP client could not be initialized; suggestions stay unavailable"
                        );
                        return;
                    }
                };
                if let Err(error) = catalog.refresh(&client, now).await {
                    tracing::debug!(
                        target: "vibex_model_catalog",
                        %error,
                        "the model catalogue could not be refreshed; suggestions stay unavailable"
                    );
                }
                drop(tasks);
            });
        }
        // The dev-server detector is fed by the runtime's own PTY streams, not
        // by whatever the UI happens to be showing: the terminal that printed
        // the URL may be on another tab, and a paired client is not on this
        // machine at all. An origin only joins the allow-list once its port
        // answers.
        runtime
            .terminals
            .manager
            .set_output_observer(browser::terminal_output_observer(
                runtime.browser.service().clone(),
            ));
        runtime.browser.service().start_background_tasks().await;
        // The computer endpoint is started after the browser one so that a
        // failure in either degrades only that feature. `headless` is passed
        // through because where the OS attaches its grants depends on it.
        startup_stage_async("computer_use_start", async {
            let command = runtime.config.delegation_sidecar_command.clone();
            let headless = matches!(runtime.config.mode, DesktopRuntimeMode::Headless);
            if let Err(error) = runtime.computer.start(command, headless).await {
                tracing::warn!(
                    target: "vibex_computer",
                    error_code = %error.code,
                    "computer use could not be started; desktop tools will not reach Agents"
                );
                return Ok(());
            }
            if runtime.computer.service().endpoint_url().is_some() {
                runtime.computer.start_audit_consumer().await;
                runtime.computer.start_disconnect_guard().await;
                if let Some(command) = runtime.config.delegation_sidecar_command.clone() {
                    let runtime = Arc::clone(&runtime);
                    tokio::spawn(async move {
                        if let Err(error) = runtime.computer.install_tool_config(command).await {
                            tracing::warn!(
                                target: "vibex_computer",
                                error_code = %error.code,
                                "the computer MCP tool could not be installed; desktop tools will \
                                 not reach Agents"
                            );
                        }
                    });
                }
            }
            Ok(())
        })
        .await?;
        if let Some(task) = delegation_broker_task {
            runtime
                .tasks
                .lock()
                .map_err(|_| {
                    VibexError::process(
                        "desktop_runtime_task_lock_failed",
                        "desktop runtime task ownership is unavailable",
                    )
                })?
                .push(task);
        }
        let _ = management_snapshot_cell.set(runtime.management());
        let _ = management_runtime_cell.set(Arc::downgrade(&runtime));
        let _ = recovery_cell.set(runtime.management());
        let _ = lan_pairing_cell.set(runtime.remote_connectivity());
        let _ = pairing_route_cell.set(runtime.remote_connectivity());
        let _ = browser_source_cell.set(Arc::clone(&runtime.browser));
        let _ = phone_source_cell.set((Arc::clone(&runtime.phone), Arc::downgrade(&runtime)));
        let _ = computer_source_cell.set(Arc::clone(&runtime.computer));
        let _ = office_source_cell.set(Arc::clone(&runtime.office));
        let _ = pdf_source_cell.set(Arc::clone(&runtime.pdf));
        let _ = data_source_cell.set(Arc::clone(&runtime.data));
        let _ = archive_source_cell.set(Arc::clone(&runtime.archive));
        let _ = media_source_cell.set(Arc::clone(&runtime.media));
        startup_stage("phone_lease_consumer_start", || {
            runtime.spawn_phone_lease_consumer()
        })?;
        startup_stage("timeline_compaction_spawn", || {
            runtime.spawn_timeline_compaction()
        })?;
        startup_stage("usage_consumer_start", || {
            runtime.spawn_usage_consumer(usage_receiver)
        })?;
        startup_stage("provider_config_consumer_start", || {
            runtime.spawn_provider_config_consumer(provider_change_receiver)
        })?;
        startup_stage("compute_change_consumer_start", || {
            runtime.spawn_compute_change_consumer()
        })?;
        startup_stage("agent_update_consumer_start", || {
            runtime.spawn_agent_update_consumer()
        })?;
        startup_stage("agent_auth_context_consumer_start", || {
            runtime.spawn_agent_auth_context_consumer()
        })?;
        startup_stage("app_update_consumer_start", || {
            runtime.spawn_app_update_consumer()
        })?;
        runtime.activate().await?;
        startup_stage("startup_reconciliation_spawn", || {
            runtime.spawn_startup_reconciliation()
        })?;
        startup_stage("scheduled_task_runner_spawn", || {
            runtime.spawn_scheduled_task_runner()
        })?;
        // A terminal-mode session that survived the restart has a row but no
        // process. Rebuilding it is a startup stage of its own so a failing
        // Agent is reported against its own session rather than failing the
        // runtime.
        startup_stage("session_terminal_restore", || {
            let restored = runtime.restore_session_terminals()?;
            for session in restored {
                runtime.agent.manager().announce_created_session(&session);
            }
            Ok(())
        })?;
        startup_stage("terminal_observation_spawn", || {
            runtime.spawn_terminal_observation_sweep()
        })?;
        startup_stage("agent_daemon_sweep_spawn", || {
            runtime.spawn_agent_daemon_sweep()
        })?;
        startup_stage("agent_quota_refresh_spawn", || {
            runtime.spawn_agent_quota_refresh_loop()
        })?;
        startup_stage("builtin_plugin_dev_skill", || {
            let svc = vibex_config_switch::PluginConfigService::new(
                &runtime.config.home_dir,
                runtime.providers.service().database_path(),
            );
            if let Err(error) = svc.ensure_builtin_plugin_dev_skill() {
                tracing::warn!(
                    target: "vibex_plugins",
                    code = %error.code,
                    message = %error.message,
                    "failed to seed built-in vibex-plugin-dev skill"
                );
            }
            match svc.reconcile_installed_compatibility() {
                Ok(report)
                    if !report.marked_incompatible.is_empty()
                        || !report.recovered_compatible.is_empty() =>
                {
                    tracing::info!(
                        target: "vibex_plugins",
                        checked = report.checked_count,
                        marked_incompatible = report.marked_incompatible.len(),
                        recovered_compatible = report.recovered_compatible.len(),
                        "reconciled installed plugin compatibility on startup"
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(
                        target: "vibex_plugins",
                        code = %error.code,
                        message = %error.message,
                        "startup plugin compatibility reconciliation failed"
                    );
                }
            }
            runtime.im_channels.attach_plugin_transport(
                plugin_connectors::RuntimePluginImTransport::new(
                    runtime.config.home_dir.clone(),
                    runtime.providers.service().database_path().to_path_buf(),
                    Arc::clone(&runtime.vibex_use),
                ),
            );
            Ok(())
        })?;
        match plugin_mcp_proxy::spawn_plugin_mcp_auth_proxy(
            runtime.config.home_dir.clone(),
            runtime.providers.service().database_path().to_path_buf(),
        )
        .await
        {
            Ok(handle) => {
                runtime
                    .agent
                    .manager()
                    .set_plugin_mcp_proxy(handle.config());
                if let Ok(mut guard) = runtime.plugin_mcp_proxy.lock() {
                    *guard = Some(handle);
                }
            }
            Err(error) => {
                tracing::warn!(
                    target: "vibex_plugins",
                    code = %error.code,
                    message = %error.message,
                    "failed to start plugin MCP loopback auth proxy"
                );
            }
        }
        startup_stage("plugin_governance_refresh_spawn", || {
            runtime.spawn_plugin_governance_loop()
        })?;
        startup_stage("plugin_lifecycle_hooks_spawn", || {
            runtime.spawn_plugin_lifecycle_hook_listener()
        })?;
        startup_stage("native_config_watch_spawn", || {
            runtime.spawn_native_config_watch()
        })?;
        startup_stage("prepared_sessions_sweep", || {
            if !cfg!(test) && !runtime.config.is_isolated_test() {
                let ledger =
                    vibex_agent_acp::prepared_sessions::PreparedSessionLedger::beside_database(
                        runtime.providers.service().database_path(),
                    );
                let swept = ledger.sweep_stale_default();
                if swept > 0 {
                    tracing::info!(swept, "swept stale hidden ACP probe sessions on startup");
                }
            }
            Ok(())
        })?;
        let bootstrap_started = Instant::now();
        eprintln!("vibex-startup: stage-begin stage=managed_agent_bootstrap_spawn");
        let bootstrap = (|| {
            runtime.spawn_agent_bootstrap()?;
            Ok(())
        })();
        log_startup_stage_end(
            "managed_agent_bootstrap_spawn",
            bootstrap_started,
            bootstrap.as_ref().err(),
        );
        bootstrap?;
        Ok(runtime)
    }

    async fn activate(self: &Arc<Self>) -> VibexResult<()> {
        let activate_started = Instant::now();
        eprintln!("vibex-startup: stage-begin stage=runtime_activate");
        let result = self.activate_inner().await;
        log_startup_stage_end("runtime_activate", activate_started, result.as_ref().err());
        result
    }

    async fn activate_inner(self: &Arc<Self>) -> VibexResult<()> {
        if let Err(error) = startup_stage("worktree_reconcile", || {
            self.git.reconcile_worktrees_on_startup()
        }) {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = %error.code,
                "managed worktree startup reconciliation failed"
            );
        }
        startup_stage("runtime_lifecycle_start", || {
            self.agent
                .runtime_lifecycle
                .start(&tokio::runtime::Handle::current())
        })?;
        startup_stage("user_input_expiry_start", || {
            self.agent.manager.start_user_input_expiry(
                &tokio::runtime::Handle::current(),
                vibex_agent::DEFAULT_USER_INPUT_EXPIRY_INTERVAL,
            )
        })?;
        if let Err(error) = startup_stage("runtime_probe_reconcile", || {
            self.providers.runtime_probe.reconcile_on_startup()
        }) {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = %error.code,
                "Agent runtime probe startup reconciliation failed"
            );
        }
        if let Err(error) =
            startup_stage_async("remote_gateway_start", self.remote.gateway.start()).await
        {
            let _ = self.agent.runtime_lifecycle.stop().await;
            return Err(error);
        }
        if let Err(error) = startup_stage_async(
            "remote_connectivity_reconcile",
            self.remote.connectivity.reconcile_on_startup(),
        )
        .await
        {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = %error.code,
                "remote connectivity startup reconciliation failed"
            );
        }
        if let Err(error) = startup_stage_async("phone_runtime_start", self.phone.start()).await {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = %error.code,
                "phone virtual-screen runtime startup degraded"
            );
        }
        if let Err(error) = startup_stage("event_bridges_start", || self.spawn_event_bridges()) {
            let _ = self.remote.gateway.stop().await;
            let _ = self.agent.runtime_lifecycle.stop().await;
            return Err(error);
        }
        Ok(())
    }

    /// Ends managed Agent daemons that detached from the runtime's process
    /// tree once no Agent uses them. The first pass runs at startup, which is
    /// what clears daemons a previous run left behind; see `agent_daemons`.
    fn spawn_agent_daemon_sweep(self: &Arc<Self>) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let reclaimer = Arc::new(Mutex::new(agent_daemons::AgentDaemonReclaimer::new(
            &self.config.home_dir,
        )));
        tasks.push(tokio::spawn(async move {
            let mut interval = tokio::time::interval(agent_daemons::AGENT_DAEMON_SWEEP_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                let reclaimer = Arc::clone(&reclaimer);
                // The scan reads `/proc` and waits on the processes it signals.
                let _ = tokio::task::spawn_blocking(move || {
                    if let Ok(mut reclaimer) = reclaimer.lock() {
                        reclaimer.sweep(false);
                    }
                })
                .await;
            }
        }));
        Ok(())
    }

    fn spawn_native_config_watch(self: &Arc<Self>) -> VibexResult<()> {
        if cfg!(test) || self.config.is_isolated_test() {
            return Ok(());
        }
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        tasks.push(crate::native_config_watch::spawn_native_config_watcher(
            Arc::downgrade(self),
        ));
        Ok(())
    }

    /// Periodically refreshes signed plugin security advisories, quarantines
    /// affected plugins, and silently applies safe `auto_eligible` updates
    /// (unpinned, zero escalated permissions, permitted by auto-update policy)
    /// without requiring the user to open the Marketplace view. Performs zero
    /// network I/O when no plugins are installed, and is disabled in unit or
    /// isolated test runtimes.
    fn spawn_plugin_governance_loop(self: &Arc<Self>) -> VibexResult<()> {
        if cfg!(test) || self.config.is_isolated_test() {
            return Ok(());
        }
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let weak_runtime = Arc::downgrade(self);
        tasks.push(tokio::spawn(async move {
            const STARTUP_DELAY: std::time::Duration = std::time::Duration::from_secs(20);
            const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

            tokio::time::sleep(STARTUP_DELAY).await;
            let mut interval = tokio::time::interval(POLL_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            loop {
                interval.tick().await;
                let Some(runtime) = weak_runtime.upgrade() else {
                    break;
                };
                if runtime.shutting_down.load(Ordering::Acquire) {
                    break;
                }
                let home_dir = runtime.config.home_dir.clone();
                let db_path = runtime.providers.service().database_path().to_path_buf();
                let poll_res = tokio::task::spawn_blocking(move || {
                    let svc = vibex_config_switch::PluginConfigService::new(home_dir, db_path);
                    svc.poll_and_apply_auto_updates()
                })
                .await;
                match poll_res {
                    Ok(Ok(outcome)) => {
                        if !outcome.newly_quarantined.is_empty() {
                            tracing::warn!(
                                target: "vibex_plugins",
                                count = outcome.newly_quarantined.len(),
                                "Background security advisory check quarantined installed plugin(s)"
                            );
                        }
                        if !outcome.applied_updates.is_empty() {
                            tracing::info!(
                                target: "vibex_plugins",
                                count = outcome.applied_updates.len(),
                                "Background plugin patrol silently updated eligible plugin(s)"
                            );
                        }
                        if !outcome.failed_updates.is_empty() {
                            tracing::warn!(
                                target: "vibex_plugins",
                                failed = ?outcome.failed_updates,
                                "Some auto-eligible plugin updates failed and remain pending"
                            );
                        }
                        if !outcome.newly_quarantined.is_empty()
                            || !outcome.applied_updates.is_empty()
                            || !outcome.pending_candidates.is_empty()
                        {
                            let mutated_catalog = !outcome.newly_quarantined.is_empty()
                                || !outcome.applied_updates.is_empty();
                            let _ =
                                runtime
                                    .plugin_governance_events
                                    .send(PluginGovernancePollEvent {
                                        newly_quarantined: outcome.newly_quarantined,
                                        applied_updates: outcome.applied_updates,
                                        pending_candidates: outcome.pending_candidates,
                                    });
                            if mutated_catalog {
                                runtime.publish_remote_plugin_changed(
                                    &vibex_core::RemotePluginChangedEvent::CatalogChanged,
                                );
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        tracing::debug!(
                            target: "vibex_plugins",
                            error_code = %error.code,
                            "Background plugin governance poll skipped or failed: {error}"
                        );
                    }
                    Err(error) => {
                        tracing::debug!(
                            target: "vibex_plugins",
                            %error,
                            "Background plugin governance poll task panicked"
                        );
                    }
                }
            }
        }));
        Ok(())
    }

    /// Periodically refreshes subscription quotas only for Agents with active
    /// sessions (or whose tightest quota window just crossed its reset boundary).
    /// Performs zero network or subprocess work when no sessions are active.
    fn spawn_agent_quota_refresh_loop(self: &Arc<Self>) -> VibexResult<()> {
        if cfg!(test) || self.config.is_isolated_test() {
            return Ok(());
        }
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let weak_runtime = Arc::downgrade(self);
        tasks.push(tokio::spawn(async move {
            const REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5 * 60);
            const ACTIVE_SESSION_LOOKBACK_MS: i64 = 15 * 60 * 1_000;
            const QUOTA_STALE_MS: i64 = 5 * 60 * 1_000;

            let mut interval = tokio::time::interval(REFRESH_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Skip the immediate tick: Tier 1 cold-start warmup already handles
            // initial quota loading shortly after bootstrap.
            interval.tick().await;
            let mut last_tick_wall_ms = unix_timestamp_ms();
            loop {
                interval.tick().await;
                let Some(runtime) = weak_runtime.upgrade() else {
                    break;
                };
                if runtime.shutting_down.load(Ordering::Acquire) {
                    break;
                }
                let now_ms = unix_timestamp_ms();
                let wake_recovered =
                    crate::agent_self_check::is_wake_clock_jump(last_tick_wall_ms, now_ms);
                last_tick_wall_ms = now_ms;

                if wake_recovered {
                    let _ = runtime.agent_quota.reset_transient_backoffs();
                    let _ = runtime.reconcile_agent_readiness().await;
                }

                let sessions = match runtime.agent.list_sessions(false).await {
                    Ok(sessions) => sessions,
                    Err(_) => continue,
                };
                let mut target_agent_ids: BTreeSet<AgentId> = sessions
                    .into_iter()
                    .filter(|session| {
                        session.archived_at_ms.is_none()
                            && session.deleted_at_ms.is_none()
                            && (matches!(
                                session.state,
                                vibex_core::AgentSessionState::Initializing
                                    | vibex_core::AgentSessionState::Running
                                    | vibex_core::AgentSessionState::NeedsInput
                            ) || (!matches!(
                                session.state,
                                vibex_core::AgentSessionState::Closed
                                    | vibex_core::AgentSessionState::Archived
                            ) && now_ms.saturating_sub(
                                session.last_message_at_ms.max(session.updated_at_ms),
                            ) <= ACTIVE_SESSION_LOOKBACK_MS))
                    })
                    .map(|session| session.agent_id)
                    .collect();

                // On active ticks (when not already run during wake recovery),
                // run the zero-subprocess Tier-0 self-check so external CLI
                // logins or expired tokens propagate automatically.
                if !wake_recovered && !target_agent_ids.is_empty() {
                    let _ = runtime.reconcile_agent_readiness().await;
                }

                // After sleep/wake recovery, also re-check any Agent that had a
                // cached quota snapshot prior to sleep so reset windows show up
                // promptly across Desktop, Mobile, and TUI.
                if wake_recovered {
                    target_agent_ids.extend(runtime.agent_quota.cached_agent_ids());
                }

                if target_agent_ids.is_empty() {
                    continue;
                }
                let eligible = collect_eligible_background_quota_agents(
                    &runtime.providers.service(),
                    &runtime.agent.auth_contexts(),
                    Some(&target_agent_ids),
                );
                let due: Vec<AgentId> = eligible
                    .into_iter()
                    .filter(|agent_id| {
                        if wake_recovered {
                            return true;
                        }
                        match runtime.agent_quota.cached_quota(agent_id) {
                            None => true,
                            Some((snapshot, cached_at_ms)) => {
                                let stale = now_ms.saturating_sub(cached_at_ms) >= QUOTA_STALE_MS;
                                let reset_crossed = snapshot
                                    .tightest_window()
                                    .and_then(|window| window.resets_at_ms)
                                    .is_some_and(|resets_at_ms| resets_at_ms <= now_ms);
                                stale || reset_crossed
                            }
                        }
                    })
                    .collect();
                if due.is_empty() {
                    continue;
                }
                runtime
                    .agent_quota
                    .warm_subscription_quotas(due, true)
                    .await;
            }
        }));
        Ok(())
    }

    /// Re-reads every watched terminal on a slow tick.
    ///
    /// A screen can settle without new bytes, so byte-driven observation alone
    /// would leave a finished Agent showing `working` forever and would never
    /// let `working -> idle` accumulate the confirmations it needs. The sweep is
    /// the clock both of those depend on.
    fn spawn_terminal_observation_sweep(self: &Arc<Self>) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let weak_runtime = Arc::downgrade(self);
        tasks.push(tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_millis(300));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let Some(runtime) = weak_runtime.upgrade() else {
                    break;
                };
                // A PTY that ended has to be reported as such: the screen stops
                // changing, so nothing else in this loop will ever notice, and
                // the sidebar would keep showing a session whose Agent is gone —
                // with a page that writes into a dead process.
                runtime.retire_ended_terminal_sessions();
                let updates = runtime.scan_terminal_observations();
                if updates.is_empty() {
                    continue;
                }
                for update in updates {
                    if let Ok(session_id) = vibex_core::VibexSessionId::parse(update.session_id) {
                        // The CLI said its session is over. The process may still
                        // be there waiting for a second interrupt, so this is the
                        // only witness — a liveness check would keep the session
                        // open forever behind a prompt nobody can answer.
                        if update.exited {
                            // Stopped watching only once the retirement is
                            // written: a failed write leaves the session open,
                            // and a session nobody watches is one nothing can
                            // ever close again. The exit is published once, so
                            // staying watched does not repeat it.
                            match runtime.agent.manager().mark_session_terminal_ended(
                                &session_id,
                                update.native_session_id.as_deref(),
                            ) {
                                Ok(()) => runtime.unwatch_session_terminal(&update.terminal_id),
                                Err(error) => {
                                    tracing::warn!(
                                        target: "vibex_desktop",
                                        error_code = %error.code,
                                        "terminal session retirement failed"
                                    );
                                }
                            }
                            continue;
                        }
                        if let Err(error) = runtime.agent.manager().record_terminal_observation(
                            &session_id,
                            update.activity,
                            update.source,
                            update.observed_at_ms,
                        ) {
                            tracing::warn!(
                                target: "vibex_desktop",
                                error_code = %error.code,
                                "terminal observation write failed"
                            );
                        }
                    }
                }
            }
        }));
        Ok(())
    }

    fn spawn_startup_reconciliation(&self) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let deadline_manager = Arc::downgrade(&self.agent.manager);
        tasks.push(tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let Some(manager) = deadline_manager.upgrade() else {
                    break;
                };
                if let Err(error) = manager
                    .enforce_delegation_deadlines(vibex_core::unix_timestamp_ms())
                    .await
                {
                    tracing::warn!(target: "vibex_desktop", error_code = %error.code,
                        "team deadline maintenance failed");
                }
            }
        }));
        let runtime_selection = self.agent.runtime_selection.clone();
        let message_submission = self.agent.message_submission.clone();
        let manager = self.agent.manager.clone();
        let vibex_use = self.vibex_use.clone();
        let forge = self.forge.clone();
        tasks.push(tokio::spawn(async move {
            if let Err(error) = startup_stage_async(
                "runtime_selection_reconcile",
                runtime_selection.reconcile_on_startup(),
            )
            .await
            {
                tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %error.code,
                    "runtime selection background reconciliation failed"
                );
                return;
            }
            if let Err(error) = startup_stage("message_submission_reconcile", || {
                message_submission.reconcile_on_startup()
            }) {
                tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %error.code,
                    "message submission background reconciliation failed"
                );
            }
            if let Err(error) = vibex_use.recover_operations().await {
                tracing::warn!(target: "vibex_desktop", error_code = %error.code,
                    "Vibex-use operation recovery failed");
            }
            if let Err(error) = manager.reconcile_agent_delegations() {
                tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %error.code,
                    "Agent delegation background reconciliation failed"
                );
            }
            // A prompt that crossed the dispatch boundary before the process
            // died has no outcome to recover. It is recorded as ambiguous and
            // never replayed, which is the only honest answer.
            match vibex_use.recover_ambiguous_executions() {
                Ok(0) => {}
                Ok(count) => tracing::info!(
                    target: "vibex_desktop",
                    count,
                    "Vibex-use marked interrupted executions ambiguous"
                ),
                Err(error) => tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %error.code,
                    "Vibex-use execution recovery failed"
                ),
            }
            // Reconcile any interrupted Repo Hub write ledger rows (`Unknown`)
            // against remote Forge state without blocking startup (§5.2).
            match forge.reconcile_unknown_ledger_entries().await {
                Ok(summary) if summary.inspected > 0 => tracing::info!(
                    target: "vibex_forge",
                    inspected = summary.inspected,
                    committed = summary.reconciled_committed,
                    not_executed = summary.reconciled_not_executed,
                    still_unknown = summary.still_unknown,
                    "Forge startup action ledger reconciliation completed"
                ),
                Ok(_) => {}
                Err(error) => tracing::warn!(
                    target: "vibex_forge",
                    error_code = %error.code,
                    "Forge startup action ledger reconciliation failed"
                ),
            }
        }));
        Ok(())
    }

    /// Runs durable scheduled tasks (`ScheduledTaskRunner`, including Bot
    /// routines & LookAround) and opt-in Forge pre-review triage passes on a
    /// low-overhead background cadence.
    fn spawn_scheduled_task_runner(&self) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let manager = Arc::downgrade(&self.agent.manager);
        let bots = self.bots.clone();
        let forge = self.forge.clone();
        let plugin_home_dir = self.config.home_dir.clone();
        let plugin_db_path = self.providers.service().database_path().to_path_buf();
        let plugin_vibex_use = Arc::clone(&self.vibex_use);
        let plugin_im_channels = Arc::clone(&self.im_channels);
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut last_triage_ms: std::collections::HashMap<vibex_core::BotId, i64> =
                std::collections::HashMap::new();
            let mut triage_backoff_until_ms: i64 = 0;
            let mut steward_backoff_until_ms: i64 = 0;
            let mut plugin_schedule_state =
                plugin_connectors::PluginScheduleRuntimeState::default();
            loop {
                interval.tick().await;
                let Some(manager) = manager.upgrade() else {
                    break;
                };
                let now_ms = vibex_core::unix_timestamp_ms();
                match vibex_agent::ScheduledTaskRunner::new(&manager)
                    .tick(now_ms)
                    .await
                {
                    Ok(tick) if tick.claimed > 0 || tick.recovered > 0 => {
                        tracing::debug!(
                            target: "vibex_scheduler",
                            checked = tick.checked,
                            claimed = tick.claimed,
                            succeeded = tick.succeeded,
                            failed = tick.failed,
                            skipped = tick.skipped,
                            recovered = tick.recovered,
                            "scheduled task runner tick completed"
                        );
                    }
                    Ok(_) => {}
                    Err(error) => {
                        tracing::warn!(
                            target: "vibex_scheduler",
                            error_code = %error.code,
                            "scheduled task runner tick failed"
                        );
                    }
                }

                // Opt-in Forge Pre-Review Triage routine (§7.2.6): only runs for
                // active Bots whose owner opted into Look Around, throttled per
                // Bot interval and backed off immediately on Forge rate limits.
                if now_ms >= triage_backoff_until_ms
                    && let Ok(active_bots) = bots.list_bots(false)
                {
                    for bot in active_bots {
                        if bot.paused || !bot.look_around.enabled {
                            continue;
                        }
                        let min_interval_ms =
                            i64::from(bot.look_around.interval_minutes.max(15)) * 60_000;
                        let last = last_triage_ms.get(&bot.id).copied().unwrap_or(0);
                        if now_ms.saturating_sub(last) < min_interval_ms {
                            continue;
                        }
                        last_triage_ms.insert(bot.id.clone(), now_ms);
                        match bots.run_forge_pre_review_triage_routine(&bot.id, 3).await {
                            Ok(reports) => {
                                if reports.iter().any(|r| r.rate_limited) {
                                    triage_backoff_until_ms = now_ms.saturating_add(15 * 60_000);
                                    break;
                                }
                            }
                            Err(error) => {
                                tracing::debug!(
                                    target: "vibex_forge",
                                    bot_id = %bot.id,
                                    error_code = %error.code,
                                    "forge pre-review triage routine skipped"
                                );
                            }
                        }
                    }
                }

                // Bound Repo Steward incremental polling: cold-starts silently by
                // seeding cursors, enforces daily budget & dedup, and backs off on
                // Forge rate limits.
                if now_ms >= steward_backoff_until_ms {
                    match forge_watcher::poll_steward_repos_once(&forge, &bots, now_ms).await {
                        Ok(report) => {
                            if report.events_dispatched > 0 || report.cold_starts_seeded > 0 {
                                tracing::debug!(
                                    target: "vibex_forge",
                                    repos_polled = report.repos_polled,
                                    cold_starts_seeded = report.cold_starts_seeded,
                                    events_detected = report.events_detected,
                                    events_dispatched = report.events_dispatched,
                                    events_deduped = report.events_deduped,
                                    events_budget_blocked = report.events_budget_blocked,
                                    "repo steward watcher tick completed"
                                );
                            }
                            if report.rate_limited {
                                steward_backoff_until_ms = now_ms.saturating_add(15 * 60_000);
                            }
                        }
                        Err(error) => {
                            tracing::debug!(
                                target: "vibex_forge",
                                error_code = %error.code,
                                "repo steward watcher tick failed"
                            );
                        }
                    }
                }

                // Event-driven connector polling schedules (`contributes.schedules`, P2-1).
                if let Some(tool_runtime) = plugin_vibex_use.plugin_tool_runtime() {
                    match plugin_connectors::poll_plugin_schedules_once(
                        &plugin_home_dir,
                        &plugin_db_path,
                        &tool_runtime,
                        Some(&plugin_im_channels),
                        &mut plugin_schedule_state,
                        now_ms,
                    )
                    .await
                    {
                        Ok(report) if report.dispatched > 0 => {
                            tracing::debug!(
                                target: "vibex_plugins",
                                evaluated = report.evaluated,
                                dispatched = report.dispatched,
                                succeeded = report.succeeded,
                                failed = report.failed,
                                "plugin connector schedule tick completed"
                            );
                        }
                        Ok(_) => {}
                        Err(error) => {
                            tracing::debug!(
                                target: "vibex_plugins",
                                error_code = %error.code,
                                "plugin connector schedule tick failed"
                            );
                        }
                    }
                }
            }
        }));
        Ok(())
    }

    /// Subscribes to authority-side Agent notifications and dispatches
    /// matching `contributes.hooks` rules (e.g. `agent.turn.completed`) for
    /// enabled plugins across both Desktop and headless `vibex-server` (P2-2).
    fn spawn_plugin_lifecycle_hook_listener(&self) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let mut rx = self.agent.manager().subscribe_notifications();
        let home_dir = self.config.home_dir.clone();
        let db_path = self.providers.service().database_path().to_path_buf();
        let vibex_use = Arc::clone(&self.vibex_use);
        tasks.push(tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(intent) => {
                        if matches!(
                            intent.kind,
                            vibex_core::AgentNotificationKind::TurnCompleted
                        ) {
                            let payload = serde_json::json!({
                                "sessionId": intent.session_id.as_str(),
                                "notificationId": intent.notification_id,
                                "sourceEventId": intent.source_event_id.as_str(),
                                "createdAtMs": intent.created_at_ms,
                            });
                            let _ = plugin_connectors::dispatch_runtime_plugin_hooks(
                                &home_dir,
                                &db_path,
                                &vibex_use,
                                "agent.turn.completed",
                                payload,
                            )
                            .await;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        Ok(())
    }

    fn spawn_agent_bootstrap(&self) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let install_managed_adapters = self.config.install_managed_adapters;
        let install_service = self.agent.install_service.clone();
        let runtime_catalog = self.agent.runtime_catalog();
        let auth_contexts = self.agent.auth_contexts();
        let provider_config = self.providers.service();
        let db_path = provider_config.database_path().to_path_buf();
        let ui_state_path = self.ui_state_path();
        let runtime_option_events = self.events.clone();
        let runtime_option_gateway = self.remote.gateway.clone();
        let agent_quota = self.agent_quota.clone();
        let sidecar_command = self.config.delegation_sidecar_command.clone();
        let skip_host_discovery = cfg!(test) || self.config.is_isolated_test();
        tasks.push(tokio::spawn(async move {
            if skip_host_discovery && !install_managed_adapters {
                return;
            }
            if !skip_host_discovery
                && let Err(error) = first_start::ensure_dev_fake_agent_if_requested(
                    &provider_config,
                    sidecar_command,
                    &runtime_option_events,
                    &runtime_option_gateway,
                )
            {
                tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %error.code,
                    "failed to register VIBEX_FAKE_AGENT dev scenario runner"
                );
            }
            if !skip_host_discovery
                && let Err(error) = first_start::run_first_start_agent_discovery(
                    db_path,
                    ui_state_path,
                    provider_config.clone(),
                    auth_contexts.clone(),
                    runtime_option_events.clone(),
                    runtime_option_gateway.clone(),
                )
                .await
            {
                tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %error.code,
                    "first-start zero-config Agent auto-discovery failed"
                );
            }
            if install_managed_adapters {
                let agent_ids = match install_service.bootstrap_agent_ids() {
                    Ok(agent_ids) => agent_ids,
                    Err(error) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %error.code,
                            "managed ACP Agent bootstrap inventory failed"
                        );
                        Vec::new()
                    }
                };
                for agent_id in agent_ids {
                    let id = agent_id.as_str().to_string();
                    let prepared = install_service.ensure_installed(agent_id.clone()).await;
                    if let Err(error) = &prepared {
                        tracing::warn!(
                            target: "vibex_desktop",
                            agent_id = %id,
                            error_code = %error.code,
                            "managed ACP Agent background preparation failed"
                        );
                    }
                    // An application upgrade can repair a managed Agent and
                    // rewrite its command, arguments or version. That changes
                    // the launch identity the account catalogue is keyed by, so
                    // refresh it here rather than waiting for the whole
                    // inventory to finish (or for the reader to press "refresh
                    // models"). A failed repair is retried by `ensure_installed`
                    // on the next launch and must not spend a probe now.
                    if prepared.is_ok()
                        && let Err(error) =
                            auth_contexts.refresh_agent_model_catalog(&agent_id).await
                    {
                        tracing::warn!(
                            target: "vibex_desktop",
                            agent_id = %id,
                            error_code = %error.code,
                            "Agent account model catalog refresh after preparation failed"
                        );
                    }
                    // Repairs are per Agent and this loop is serialized behind
                    // the rest of the warm-up. Publish after each one so an
                    // Agent whose runtime path was just refreshed reaches the
                    // selectors immediately instead of when the whole
                    // inventory (installs, auth checks, probes) has finished.
                    let _ = runtime_option_events.send(DesktopEvent::ProviderConfigChanged(
                        ProviderConfigChangedEvent {
                            provider_profile_ids: Vec::new(),
                            phase: ProviderConfigChangePhase::ProfilesChanged,
                        },
                    ));
                    let _ = runtime_option_gateway.publish_provider_invalidation();
                }
            }
            let host_env = shell_env::host_shell_env_snapshot();
            match provider_config.list_agents(vibex_core::AgentListRequest {
                include_disabled: false,
            }) {
                Ok(agents) => {
                    for agent in agents.agents.into_iter().filter(|agent| {
                        agent.added
                            && agent.enabled
                            && agent.installed
                            && auth_contexts.supports_agent_account(&agent.id)
                    }) {
                        let context = match auth_contexts.ensure_default(&agent.id) {
                            Ok(context) => context,
                            Err(error) => {
                                tracing::warn!(
                                    target: "vibex_desktop",
                                    agent_id = %agent.id,
                                    error_code = %error.code,
                                    "Agent default authentication context bootstrap failed"
                                );
                                continue;
                            }
                        };
                        let context = if !skip_host_discovery {
                            auth_contexts
                                .apply_tier0_local_discovery(&agent.id, &host_env)
                                .ok()
                                .flatten()
                                .unwrap_or(context)
                        } else {
                            context
                        };
                        if !matches!(
                            context.status,
                            vibex_core::AgentAuthContextStatus::Unverified
                                | vibex_core::AgentAuthContextStatus::Unavailable
                        ) {
                            continue;
                        }
                        if let Err(error) = auth_contexts
                            .verify(vibex_core::AgentAuthContextVerifyRequest {
                                auth_context_id: context.id,
                                expected_context_revision: context.revision,
                                operation_id: None,
                            })
                            .await
                        {
                            tracing::warn!(
                                target: "vibex_desktop",
                                agent_id = %agent.id,
                                error_code = %error.code,
                                "Agent default authentication context verification failed"
                            );
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        target: "vibex_desktop",
                        error_code = %error.code,
                        "Agent default authentication context inventory failed"
                    );
                }
            }
            let mut runtime_options_changed = false;
            match auth_contexts.refresh_incomplete_model_catalogs().await {
                Ok(refreshed) => {
                    runtime_options_changed |= refreshed > 0;
                }
                Err(error) => {
                    tracing::warn!(
                        target: "vibex_desktop",
                        error_code = %error.code,
                        "Agent account runtime option refresh failed"
                    );
                }
            }
            match runtime_catalog.probe_missing_enabled_agents().await {
                Ok(result) => {
                    if !result.probed_agent_ids.is_empty() {
                        runtime_options_changed = true;
                    }
                    if !result.failed_agent_ids.is_empty() {
                        tracing::warn!(
                            target: "vibex_desktop",
                            failed_agent_count = result.failed_agent_ids.len(),
                            "Agent runtime option background probing failed"
                        );
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        target: "vibex_desktop",
                        error_code = %error.code,
                        "Agent runtime option bootstrap failed"
                    );
                }
            }
            match runtime_catalog.probe_missing_enabled_profile_models().await {
                Ok(result) => {
                    if !result.probed_models.is_empty() {
                        runtime_options_changed = true;
                    }
                    if !result.failed_models.is_empty() {
                        tracing::warn!(
                            target: "vibex_desktop",
                            failed_model_count = result.failed_models.len(),
                            "Provider model runtime option background probing failed"
                        );
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        target: "vibex_desktop",
                        error_code = %error.code,
                        "Provider model runtime option bootstrap failed"
                    );
                }
            }
            if runtime_options_changed {
                let _ = runtime_option_events.send(DesktopEvent::ProviderConfigChanged(
                    ProviderConfigChangedEvent {
                        provider_profile_ids: Vec::new(),
                        phase: ProviderConfigChangePhase::RuntimeOptionsChanged,
                    },
                ));
                if let Err(error) = runtime_option_gateway.publish_provider_invalidation() {
                    tracing::warn!(
                        target: "vibex_desktop",
                        error_code = %error.code,
                        "Remote runtime option catalog invalidation failed"
                    );
                }
            }
            if !skip_host_discovery {
                tokio::time::sleep(std::time::Duration::from_millis(1_500)).await;
                let eligible = collect_eligible_background_quota_agents(
                    &provider_config,
                    &auth_contexts,
                    None,
                );
                if !eligible.is_empty() {
                    agent_quota.warm_subscription_quotas(eligible, false).await;
                }
            }
        }));
        Ok(())
    }

    fn spawn_agent_auth_context_consumer(&self) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let mut receiver = self.agent.auth_contexts.subscribe_changes();
        let events = self.events.clone();
        let gateway = self.remote.gateway.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                let first = match receiver.recv().await {
                    Ok(change) => change,
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let _ = events.send(DesktopEvent::ProviderConfigChanged(
                            ProviderConfigChangedEvent {
                                provider_profile_ids: Vec::new(),
                                phase: ProviderConfigChangePhase::RuntimeOptionsChanged,
                            },
                        ));
                        if let Err(error) = gateway.publish_provider_invalidation() {
                            tracing::warn!(
                                target: "vibex_desktop",
                                error_code = %error.code,
                                "Remote Agent authentication catalog invalidation failed"
                            );
                        }
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                let mut agent_ids = BTreeSet::from([first.agent_id]);
                let mut auth_context_ids = BTreeSet::from([first.auth_context_id]);
                while let Ok(change) = receiver.try_recv() {
                    agent_ids.insert(change.agent_id);
                    auth_context_ids.insert(change.auth_context_id);
                }
                tracing::debug!(
                    target: "vibex_desktop",
                    agent_count = agent_ids.len(),
                    auth_context_count = auth_context_ids.len(),
                    "Agent authentication runtime options changed"
                );
                let _ = events.send(DesktopEvent::ProviderConfigChanged(
                    ProviderConfigChangedEvent {
                        provider_profile_ids: Vec::new(),
                        phase: ProviderConfigChangePhase::RuntimeOptionsChanged,
                    },
                ));
                if let Err(error) = gateway.publish_provider_invalidation() {
                    tracing::warn!(
                        target: "vibex_desktop",
                        error_code = %error.code,
                        "Remote Agent authentication catalog invalidation failed"
                    );
                }
            }
        }));
        Ok(())
    }

    fn spawn_event_bridges(&self) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let mut timeline = self.agent.manager.subscribe();
        let mut session_updates = self.agent.manager.subscribe_session_updates();
        let mut title_updates = self.agent.manager.subscribe_title_updates();
        let title_update_bots = self.bots.clone();
        let timeline_events = self.events.clone();
        let session_event_tx = self.events.clone();
        let session_gateway = self.remote.gateway.clone();
        let auth_contexts = self.agent.auth_contexts();
        let cli_intercept_forge = self.forge.clone();
        let cli_intercept_manager = self.agent.manager.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                match timeline.recv().await {
                    Ok(event) => {
                        let _ = timeline_events.send(DesktopEvent::Timeline(event.clone()));
                        if let TimelinePayload::Error(error) = &event.item.payload
                            && let Err(failure) = auth_contexts
                                .handle_timeline_authentication_required(
                                    &event.session_id,
                                    &error.code,
                                )
                                .await
                        {
                            tracing::warn!(
                                target: "vibex_desktop",
                                error_code = %failure.code,
                                "Agent authentication failure invalidation failed"
                            );
                        }
                        // Intercept Forge CLI commands (`gh pr`, `glab mr`, `tea pr`, `gh issue`)
                        // from session tool calls and command executions (§7.1.1).
                        let candidate_cmd: Option<&str> = match &event.item.payload {
                            TimelinePayload::Command(cmd) => Some(cmd.command.as_str()),
                            TimelinePayload::ToolCall(tool) => tool
                                .input_summary
                                .as_deref()
                                .or(Some(tool.summary.as_str())),
                            _ => None,
                        };
                        if let Some(cmd_text) = candidate_cmd
                            && (cmd_text.contains("gh ")
                                || cmd_text.contains("glab ")
                                || cmd_text.contains("tea "))
                            && let Ok(session) =
                                cli_intercept_manager.get_session(&event.session_id).await
                        {
                            let _ = cli_intercept_forge.intercept_cli_command(
                                &event.session_id,
                                &session.workspace_id,
                                cmd_text,
                            );
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        let _ = timeline_events.send(DesktopEvent::Lagged {
                            stream: DesktopEventStream::Timeline,
                            skipped,
                            refetch: AuthoritativeRefetch::for_stream(DesktopEventStream::Timeline),
                        });
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        // Mirror Bot PR & Issue NeedsYou escalations to bound IM channels (§7.3).
        let mut bot_events = self.bots.subscribe_events();
        let bot_im_channels = Arc::clone(&self.im_channels);
        let bots_for_im_items = self.bots.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                match bot_events.recv().await {
                    Ok(vibex_core::BotEvent::ItemUpserted { item })
                        if item.status == vibex_core::BotItemStatus::NeedsYou
                            && (!item.linked_pr_refs.is_empty()
                                || !item.linked_issue_refs.is_empty()) =>
                    {
                        let session_id = item
                            .question
                            .as_ref()
                            .and_then(|q| q.session_id.clone())
                            .or_else(|| item.origin_session_id.clone())
                            .or_else(|| {
                                bots_for_im_items
                                    .get_bot(&item.bot_id)
                                    .ok()
                                    .and_then(|bot| bot.home_session_id)
                            });
                        if let Some(session_id) = session_id {
                            let summary = item
                                .question
                                .as_ref()
                                .and_then(|q| q.detail.as_deref())
                                .or(item.summary.as_deref())
                                .unwrap_or(&item.title);
                            if let Some(pr) = item.linked_pr_refs.first() {
                                let _ = bot_im_channels
                                    .send_forge_ci_watch_notice(
                                        &session_id,
                                        &pr.repo,
                                        pr.number,
                                        &item.title,
                                        summary,
                                    )
                                    .await;
                            } else if let Some(issue) = item.linked_issue_refs.first() {
                                let _ = bot_im_channels
                                    .send_forge_issue_watch_notice(
                                        &session_id,
                                        &issue.repo,
                                        issue.number,
                                        &item.title,
                                        summary,
                                    )
                                    .await;
                            }
                        }
                    }
                    Ok(vibex_core::BotEvent::CloudAssistantProactiveMessage {
                        account_id,
                        bot_id,
                        session_id,
                        preview,
                        ..
                    }) => {
                        let proactive_enabled = bots_for_im_items
                            .cloud_assistants()
                            .and_then(|c| c.list_accounts().ok())
                            .and_then(|list| {
                                list.into_iter()
                                    .find(|a| a.account_id == account_id)
                                    .map(|a| a.receive_proactive)
                            })
                            .unwrap_or(true);
                        if proactive_enabled {
                            let bot_name = bots_for_im_items
                                .get_bot(&bot_id)
                                .ok()
                                .map(|b| b.name)
                                .unwrap_or_else(|| "Cloud Assistant".to_string());
                            let _ = bot_im_channels
                                .send_cloud_assistant_notice(
                                    &session_id,
                                    &format!("{bot_name} · Proactive update"),
                                    &preview,
                                )
                                .await;
                        }
                    }
                    Ok(vibex_core::BotEvent::CloudAssistantApprovalUpdated { ticket })
                        if ticket.status.is_pending() =>
                    {
                        if let Ok(accounts) = bots_for_im_items
                            .cloud_assistants()
                            .ok_or(())
                            .and_then(|c| c.list_accounts().map_err(|_| ()))
                            && let Some(acc) =
                                accounts.iter().find(|a| a.account_id == ticket.account_id)
                            && let Ok(bot) = bots_for_im_items.get_bot(&acc.bot_id)
                            && let Some(session_id) = bot.home_session_id
                        {
                            if ticket.options.is_empty() {
                                let detail = format!(
                                    "{}\nOpen {} to complete this action.",
                                    ticket.title,
                                    ticket
                                        .external_url
                                        .as_deref()
                                        .unwrap_or(&acc.connector_display_name)
                                );
                                let _ = bot_im_channels
                                    .send_cloud_assistant_notice(
                                        &session_id,
                                        &format!("{} · Action needs confirmation", bot.name),
                                        &detail,
                                    )
                                    .await;
                            } else {
                                let _ = bot_im_channels
                                    .send_cloud_assistant_approval_card(
                                        &session_id,
                                        &bot.name,
                                        &ticket,
                                    )
                                    .await;
                            }
                        }
                    }
                    Ok(vibex_core::BotEvent::CloudAssistantHandoffUpdated { handoff })
                        if handoff.phase
                            == vibex_core::CloudAssistantHandoffPhase::AwaitingConsent =>
                    {
                        let target_name = bots_for_im_items
                            .get_bot(&handoff.target_bot_id)
                            .ok()
                            .map(|b| b.name)
                            .unwrap_or_else(|| "Cloud Assistant".to_string());
                        let _ = bot_im_channels
                            .send_cloud_assistant_handoff_consent_card(
                                &handoff.source_session_id,
                                &target_name,
                                &handoff,
                            )
                            .await;
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        // Mirror Bot Forge offer cards (PR merge, issue/PR comment, post-merge worktree
        // cleanup, and pre-review triage) to bound IM channels (§7.3).
        let mut bot_offers = self.bots.subscribe_offers();
        let offer_im_channels = Arc::clone(&self.im_channels);
        let bots_for_im_offers = self.bots.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                match bot_offers.recv().await {
                    Ok((bot_id, home_session_id, card)) => {
                        if card.accepted {
                            continue;
                        }
                        let session_id = home_session_id.or_else(|| {
                            bots_for_im_offers
                                .get_bot(&bot_id)
                                .ok()
                                .and_then(|bot| bot.home_session_id)
                        });
                        let Some(session_id) = session_id else {
                            continue;
                        };
                        let idempotency_key = format!("bot-offer:{}", card.offer_id);
                        match card.kind.as_str() {
                            "forge_approve_pr_merge" => {
                                let input = serde_json::from_value::<
                                    vibex_core::MergeChangeRequestInput,
                                >(card.payload.clone())
                                .ok()
                                .or_else(|| {
                                    let repo = card
                                        .payload
                                        .get("repo")
                                        .and_then(serde_json::Value::as_str)
                                        .and_then(bot::parse_bot_watch_repo_ref)?;
                                    let pr_number = card
                                        .payload
                                        .get("prNumber")
                                        .and_then(serde_json::Value::as_u64)?;
                                    let expected_head_sha = card
                                        .payload
                                        .get("expectedHeadSha")
                                        .and_then(serde_json::Value::as_str)?
                                        .to_string();
                                    let method = card
                                        .payload
                                        .get("method")
                                        .and_then(|v| serde_json::from_value(v.clone()).ok())
                                        .unwrap_or(vibex_core::MergeMethod::Squash);
                                    let delete_branch = card
                                        .payload
                                        .get("deleteBranch")
                                        .and_then(serde_json::Value::as_bool)
                                        .unwrap_or(false);
                                    Some(vibex_core::MergeChangeRequestInput {
                                        repo,
                                        pr_number,
                                        method,
                                        expected_head_sha,
                                        delete_branch,
                                        commit_title: None,
                                        commit_message: None,
                                    })
                                });
                                if let Some(input) = input {
                                    let _ = offer_im_channels
                                        .send_forge_pr_merge_approval_card(
                                            &session_id,
                                            &idempotency_key,
                                            &input,
                                            &card.title,
                                        )
                                        .await;
                                }
                            }
                            "forge_approve_issue_comment" | "forge_approve_pr_comment" => {
                                let is_pr = card.kind == "forge_approve_pr_comment";
                                let input = serde_json::from_value::<vibex_core::PostCommentInput>(
                                    card.payload.clone(),
                                )
                                .ok()
                                .or_else(|| {
                                    let repo = card
                                        .payload
                                        .get("repo")
                                        .and_then(serde_json::Value::as_str)
                                        .and_then(bot::parse_bot_watch_repo_ref)?;
                                    let entity_number = card
                                        .payload
                                        .get(if is_pr { "prNumber" } else { "issueNumber" })
                                        .or_else(|| card.payload.get("entityNumber"))
                                        .and_then(serde_json::Value::as_u64)?;
                                    let body = card
                                        .payload
                                        .get("body")
                                        .or_else(|| card.payload.get("preview"))
                                        .and_then(serde_json::Value::as_str)?
                                        .to_string();
                                    Some(vibex_core::PostCommentInput {
                                        repo,
                                        entity_kind: if is_pr {
                                            vibex_core::ForgeEntityKind::Pr
                                        } else {
                                            vibex_core::ForgeEntityKind::Issue
                                        },
                                        entity_number,
                                        body,
                                    })
                                });
                                if let Some(input) = input {
                                    let _ = offer_im_channels
                                        .send_forge_issue_comment_approval_card(
                                            &session_id,
                                            &idempotency_key,
                                            &input,
                                            &card.title,
                                        )
                                        .await;
                                }
                            }
                            "forge_cleanup_worktree" => {
                                let repo_str =
                                    card.payload.get("repo").and_then(serde_json::Value::as_str);
                                let parsed_repo = repo_str.and_then(bot::parse_bot_watch_repo_ref);
                                let repo_key = card
                                    .payload
                                    .get("repoKey")
                                    .and_then(serde_json::Value::as_str)
                                    .map(String::from)
                                    .or_else(|| parsed_repo.as_ref().map(|r| r.repo_key()));
                                let repo_full_name = parsed_repo
                                    .as_ref()
                                    .map(|r| r.full_name())
                                    .or_else(|| repo_str.map(String::from));
                                let pr_number = card
                                    .payload
                                    .get("prNumber")
                                    .and_then(serde_json::Value::as_u64);
                                let worktree_path = card
                                    .payload
                                    .get("worktreePath")
                                    .and_then(serde_json::Value::as_str);
                                if let (
                                    Some(repo_key),
                                    Some(repo_full_name),
                                    Some(pr_number),
                                    Some(worktree_path),
                                ) = (repo_key, repo_full_name, pr_number, worktree_path)
                                {
                                    let _ = offer_im_channels
                                        .send_forge_cleanup_offer_card(
                                            &session_id,
                                            &idempotency_key,
                                            &repo_full_name,
                                            &repo_key,
                                            pr_number,
                                            worktree_path,
                                        )
                                        .await;
                                }
                            }
                            "forge_pre_review_triage" => {
                                if let (Some(repo), Some(pr_number)) = (
                                    card.payload.get("repo").and_then(serde_json::Value::as_str),
                                    card.payload
                                        .get("prNumber")
                                        .and_then(serde_json::Value::as_u64),
                                ) {
                                    let _ = offer_im_channels
                                        .send_forge_ci_watch_notice(
                                            &session_id,
                                            repo,
                                            pr_number,
                                            &card.title,
                                            &card.description,
                                        )
                                        .await;
                                }
                            }
                            _ => {}
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        tasks.push(tokio::spawn(async move {
            loop {
                match title_updates.recv().await {
                    Ok(session) => {
                        title_update_bots.notify_direct_topic_updated(&session.id);
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        tasks.push(tokio::spawn(async move {
            loop {
                match session_updates.recv().await {
                    Ok(session) => {
                        let session_id = session.id.clone();
                        let _ = session_event_tx.send(DesktopEvent::SessionUpdated(session));
                        // The catalogue revision names the row, so a client
                        // holding the revision before it reads only this row.
                        if let Err(error) = session_gateway
                            .publish_session_catalog_changes([session_id], std::iter::empty())
                        {
                            tracing::warn!(
                                target: "vibex_desktop",
                                error_code = %error.code,
                                "Remote session sidebar invalidation failed"
                            );
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        let _ = session_event_tx.send(DesktopEvent::Lagged {
                            stream: DesktopEventStream::Fanout,
                            skipped,
                            refetch: AuthoritativeRefetch::for_stream(DesktopEventStream::Fanout),
                        });
                        // The skipped snapshots are unknown, so no delta can
                        // cover them: every client behind this reads it all.
                        if let Err(error) = session_gateway.publish_catalog_reset() {
                            tracing::warn!(
                                target: "vibex_desktop",
                                error_code = %error.code,
                                "Remote session sidebar invalidation failed"
                            );
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        let mut session_removals = self.agent.manager.subscribe_session_removals();
        let removal_tx = self.events.clone();
        let removal_gateway = self.remote.gateway.clone();
        let removal_bots = self.bots.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                match session_removals.recv().await {
                    Ok(session_ids) => {
                        let removed = session_ids.clone();
                        let _ = removal_bots.pause_routines_for_deleted_sessions(&removed);
                        let _ = removal_tx.send(DesktopEvent::SessionsRemoved(session_ids));
                        // A remote client draws its list from the sidebar
                        // projection, so a removal has to invalidate it exactly
                        // as a snapshot update does.
                        if let Err(error) = removal_gateway
                            .publish_session_catalog_changes(std::iter::empty(), removed)
                        {
                            tracing::warn!(
                                target: "vibex_desktop",
                                error_code = %error.code,
                                "Remote session sidebar invalidation failed"
                            );
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        let _ = removal_tx.send(DesktopEvent::Lagged {
                            stream: DesktopEventStream::Fanout,
                            skipped,
                            refetch: AuthoritativeRefetch::for_stream(DesktopEventStream::Fanout),
                        });
                        if let Err(error) = removal_gateway.publish_catalog_reset() {
                            tracing::warn!(
                                target: "vibex_desktop",
                                error_code = %error.code,
                                "Remote session sidebar invalidation failed"
                            );
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        let mut session_interrupts = self.agent.manager.subscribe_session_interrupts();
        let interrupt_tx = self.events.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                match session_interrupts.recv().await {
                    Ok(session_id) => {
                        let _ = interrupt_tx.send(DesktopEvent::SessionInterrupted(session_id));
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        let _ = interrupt_tx.send(DesktopEvent::Lagged {
                            stream: DesktopEventStream::Fanout,
                            skipped,
                            refetch: AuthoritativeRefetch::for_stream(DesktopEventStream::Fanout),
                        });
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        let mut submission_events = self.agent.message_submission.subscribe_events();
        let submission_tx = self.events.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                match submission_events.recv().await {
                    Ok(event) => {
                        let _ = submission_tx.send(DesktopEvent::MessageSubmission(event));
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        let _ = submission_tx.send(DesktopEvent::Lagged {
                            stream: DesktopEventStream::Fanout,
                            skipped,
                            refetch: AuthoritativeRefetch::for_stream(DesktopEventStream::Fanout),
                        });
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        let mut runtime_events = self.agent.runtime_lifecycle.subscribe();
        let runtime_tx = self.events.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                match runtime_events.recv().await {
                    Ok(event) => {
                        let _ = runtime_tx.send(DesktopEvent::Runtime(event));
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        let _ = runtime_tx.send(DesktopEvent::Lagged {
                            stream: DesktopEventStream::Runtime,
                            skipped,
                            refetch: AuthoritativeRefetch::for_stream(DesktopEventStream::Runtime),
                        });
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        let mut selection_events = self.agent.runtime_selection.subscribe();
        let selection_tx = self.events.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                match selection_events.recv().await {
                    Ok(event) => {
                        let _ = selection_tx.send(DesktopEvent::RuntimeSelection(event));
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        let _ = selection_tx.send(DesktopEvent::Lagged {
                            stream: DesktopEventStream::RuntimeSelection,
                            skipped,
                            refetch: AuthoritativeRefetch::for_stream(
                                DesktopEventStream::RuntimeSelection,
                            ),
                        });
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
        Ok(())
    }

    fn spawn_app_update_consumer(&self) -> VibexResult<()> {
        if !self.app_update.automatic_checks_enabled() {
            return Ok(());
        }
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let service = self.app_update.clone();
        tasks.push(tokio::spawn(service.run_automatic_checks()));
        Ok(())
    }

    /// Advances the sweep over histories written before the timeline folded
    /// its update runs on disk.
    ///
    /// A reader opening such a session pays for every intermediate state the
    /// projection is about to discard, and the window it opens reaches a
    /// fraction as far — the session reads as a replay of how it was
    /// produced. Each slice writes one chunk through the streamed-append
    /// connection and yields, so a live turn's appends wait for a chunk rather
    /// than for a session.
    fn spawn_timeline_compaction(self: &Arc<Self>) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let weak_runtime = Arc::downgrade(self);
        let isolated_or_test = cfg!(test) || self.config.is_isolated_test();
        tasks.push(tokio::spawn(async move {
            // Give cold startup and UI hydration breathing room before scanning
            // historical timelines on multi-GB databases.
            if !isolated_or_test {
                tokio::time::sleep(TIMELINE_COMPACTION_STARTUP_DELAY).await;
            }
            loop {
                let Some(runtime) = weak_runtime.upgrade() else {
                    return;
                };
                if runtime.shutting_down.load(Ordering::Acquire) {
                    return;
                }
                let started = std::time::Instant::now();
                let pass_manager = runtime.agent.manager();
                let pass = match tokio::task::spawn_blocking(move || {
                    pass_manager.compact_historical_timelines()
                })
                .await
                {
                    Ok(Ok(pass)) => pass,
                    Ok(Err(error)) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %error.code,
                            "Timeline compaction sweep failed"
                        );
                        return;
                    }
                    Err(error) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error = %error,
                            "Timeline compaction blocking task failed"
                        );
                        return;
                    }
                };
                if pass.removed > 0 {
                    tracing::info!(
                        target: "vibex_desktop",
                        sessions = pass.sessions,
                        removed = pass.removed,
                        "Timeline compaction collapsed historical update runs"
                    );
                }
                if !pass.more || runtime.shutting_down.load(Ordering::Acquire) {
                    return;
                }
                drop(runtime);
                // Offloaded onto the blocking pool and duty-cycle paced so a
                // large historical database compacts gently in the background
                // without starving Tokio async workers or live SQLite writes.
                let delay = if isolated_or_test {
                    std::time::Duration::from_millis(25)
                } else {
                    Self::timeline_compaction_pacing_delay(started.elapsed(), pass.removed)
                };
                tokio::time::sleep(delay).await;
            }
        }));
        Ok(())
    }

    fn timeline_compaction_pacing_delay(
        elapsed: std::time::Duration,
        removed: usize,
    ) -> std::time::Duration {
        let floor = if removed > 0 {
            TIMELINE_COMPACTION_ACTIVE_PACING_DELAY
        } else {
            TIMELINE_COMPACTION_MIN_PACING_DELAY
        };
        elapsed
            .saturating_mul(3)
            .max(floor)
            .min(TIMELINE_COMPACTION_MAX_PACING_DELAY)
    }

    fn spawn_usage_consumer(
        &self,
        mut receiver: mpsc::UnboundedReceiver<vibex_agent::AgentUsageTelemetryEvent>,
    ) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let service = self.usage.clone();
        let events = self.events.clone();
        tasks.push(tokio::spawn(async move {
            while let Some(event) = receiver.recv().await {
                let svc = service.clone();
                let outcome =
                    tokio::task::spawn_blocking(move || svc.apply_telemetry_event(event)).await;
                match outcome {
                    Ok(Ok(true)) => {
                        let _ = events.send(DesktopEvent::UsageInvalidated);
                    }
                    Ok(Ok(false)) => {}
                    Ok(Err(error)) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %error.code,
                            "Agent usage telemetry persistence failed"
                        );
                    }
                    Err(error) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error = %error,
                            "Agent usage telemetry persistence task failed"
                        );
                    }
                }
            }
        }));
        Ok(())
    }

    fn spawn_compute_change_consumer(&self) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let mut changes = self.compute.subscribe();
        let gateway = self.remote.gateway.clone();
        tasks.push(tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                let _ = gateway.publish_device_invalidation();
            }
        }));
        Ok(())
    }

    fn spawn_agent_update_consumer(&self) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let mut updates = self.agent_updates.subscribe();
        let gateway = self.remote.gateway.clone();
        tasks.push(tokio::spawn(async move {
            while updates.changed().await.is_ok() {
                let _ = gateway.publish_provider_invalidation();
            }
        }));
        Ok(())
    }

    fn spawn_phone_lease_consumer(&self) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let mut leases = self.phone.subscribe_leases();
        let gateway = self.remote.gateway.clone();
        tasks.push(tokio::spawn(async move {
            while leases.changed().await.is_ok() {
                let _ = gateway.publish_device_invalidation();
            }
        }));
        Ok(())
    }

    fn spawn_provider_config_consumer(
        &self,
        mut receiver: mpsc::UnboundedReceiver<ProviderProfileMutationEvent>,
    ) -> VibexResult<()> {
        let mut tasks = self.tasks.lock().map_err(|_| {
            VibexError::process(
                "desktop_runtime_task_lock_failed",
                "desktop runtime task ownership is unavailable",
            )
        })?;
        let profile_events = self.events.clone();
        let profile_gateway = self.remote.gateway.clone();
        let runtime_option_events = self.events.clone();
        let runtime_option_gateway = self.remote.gateway.clone();
        let runtime_catalog = self.agent.runtime_catalog();
        let provider_config = self.providers.service();
        let auth_contexts = self.agent.auth_contexts();
        let skip_host_discovery = cfg!(test) || self.config.is_isolated_test();
        let (model_probe_sender, mut model_probe_receiver) = mpsc::unbounded_channel::<(
            BTreeMap<ProviderProfileId, bool>,
            BTreeSet<vibex_core::AgentId>,
        )>();
        tasks.push(tokio::spawn(async move {
            while let Some(first) = receiver.recv().await {
                let mut changes = vec![first];
                while let Ok(change) = receiver.try_recv() {
                    changes.push(change);
                }
                let mut latest_changes = BTreeMap::new();
                let mut changed_agent_ids = BTreeSet::new();
                for change in changes {
                    match change {
                        ProviderProfileMutationEvent::Saved(provider_profile_id) => {
                            latest_changes.insert(provider_profile_id, true);
                        }
                        ProviderProfileMutationEvent::Deleted(provider_profile_id) => {
                            latest_changes.insert(provider_profile_id, false);
                        }
                        ProviderProfileMutationEvent::AgentRuntimeChanged(agent_id) => {
                            changed_agent_ids.insert(agent_id);
                        }
                    }
                }
                if !latest_changes.is_empty() || !changed_agent_ids.is_empty() {
                    let provider_profile_ids = latest_changes.keys().cloned().collect();
                    let _ = profile_events.send(DesktopEvent::ProviderConfigChanged(
                        ProviderConfigChangedEvent {
                            provider_profile_ids,
                            phase: ProviderConfigChangePhase::ProfilesChanged,
                        },
                    ));
                    if let Err(error) = profile_gateway.publish_provider_invalidation() {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %error.code,
                            "Remote Provider projection invalidation failed"
                        );
                    }
                }
                let _ = model_probe_sender.send((latest_changes, changed_agent_ids));
            }
        }));
        tasks.push(tokio::spawn(async move {
            while let Some((latest_changes, changed_agent_ids)) = model_probe_receiver.recv().await
            {
                let mut probed_profile_ids = BTreeSet::new();
                for (provider_profile_id, saved) in latest_changes {
                    if !saved {
                        if let Err(error) =
                            runtime_catalog.delete_profile_model_snapshots(&provider_profile_id)
                        {
                            tracing::warn!(
                                target: "vibex_desktop",
                                provider_profile_id = %provider_profile_id,
                                error_code = %error.code,
                                "Provider model runtime option cleanup failed"
                            );
                        }
                        continue;
                    }
                    match runtime_catalog
                        .probe_profile_models(&provider_profile_id)
                        .await
                    {
                        Ok(result) => {
                            if !result.failed_models.is_empty() {
                                tracing::warn!(
                                    target: "vibex_desktop",
                                    provider_profile_id = %provider_profile_id,
                                    failed_model_count = result.failed_models.len(),
                                    "Provider model runtime option background probing failed"
                                );
                            }
                            if !result.probed_models.is_empty() {
                                probed_profile_ids.insert(provider_profile_id);
                            }
                        }
                        Err(error) => {
                            tracing::warn!(
                                target: "vibex_desktop",
                                provider_profile_id = %provider_profile_id,
                                error_code = %error.code,
                                "Provider model runtime option background probe failed"
                            );
                        }
                    }
                }
                let mut agent_runtime_options_changed = false;
                if !changed_agent_ids.is_empty() {
                    if !skip_host_discovery {
                        let host_env = shell_env::host_shell_env_snapshot();
                        let home = agent_local_account::resolve_user_home(&host_env);
                        for agent_id in &changed_agent_ids {
                            let _ = reconcile_agent_account_after_runtime_change(
                                &provider_config,
                                &auth_contexts,
                                agent_id,
                                home.as_deref(),
                                &host_env,
                                true,
                            )
                            .await;
                        }
                    }
                    // Switching an Agent's launch preference (local <-> managed)
                    // or command changes the active runtime fingerprint even when
                    // a cached catalog already exists for the target binary.
                    agent_runtime_options_changed = true;
                }
                if !probed_profile_ids.is_empty() || agent_runtime_options_changed {
                    let _ = runtime_option_events.send(DesktopEvent::ProviderConfigChanged(
                        ProviderConfigChangedEvent {
                            provider_profile_ids: probed_profile_ids.into_iter().collect(),
                            phase: ProviderConfigChangePhase::RuntimeOptionsChanged,
                        },
                    ));
                    if let Err(error) = runtime_option_gateway.publish_provider_invalidation() {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %error.code,
                            "Remote runtime option catalog invalidation failed"
                        );
                    }
                }
            }
        }));
        Ok(())
    }

    pub fn config(&self) -> &DesktopRuntimeConfig {
        &self.config
    }

    /// Broadcasts an authoritative plugin change event to connected Remote v2
    /// clients without duplicating local Desktop UI refresh work.
    pub fn publish_remote_plugin_changed(&self, event: &vibex_core::RemotePluginChangedEvent) {
        if let Err(error) = self.cloud_assistants.sync_plugin_connectors() {
            tracing::warn!(
                target: "vibex_cloud_assistant",
                error_code = %error.code,
                "Plugin Cloud Assistant connector sync after plugin change failed: {}",
                error.message
            );
        }
        if let Err(error) = self.remote.gateway.publish_plugin_invalidation(event) {
            tracing::warn!(
                target: "vibex_plugins",
                error_code = %error.code,
                "Remote plugin change invalidation broadcast failed"
            );
        }
    }

    /// The Desktop shell claims this to answer compact-client sidebar requests
    /// from the state it is rendering.
    pub fn sidebar_organization_bridge(&self) -> Arc<SidebarOrganizationBridge> {
        self.sidebar_organization.clone()
    }

    /// Attaches a file-backed responder to [`Self::sidebar_organization_bridge`]
    /// for runtimes running without a Desktop shell (`vibex-server` over SSH or
    /// a TUI authority seat).
    pub fn start_headless_sidebar_organization_bridge(&self) {
        let handle = sidebar_organization::spawn_headless_sidebar_organization_bridge(
            self.sidebar_organization.clone(),
            self.ui_state_path(),
            self.agent.clone(),
            self.workspace.clone(),
            self.bots.clone(),
            self.vibex_use.clone(),
            self.remote.gateway(),
            self.events.subscribe(),
        );
        self.tasks
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(handle);
    }

    /// The display bridge a shell attaches to.
    ///
    /// The shell is the single writer of the live layout, so it claims this
    /// bridge and publishes what it can show; the runtime only ever asks.
    pub fn session_group_presentation_bridge(&self) -> Arc<SessionGroupPresentationBridge> {
        self.session_group_presentation.clone()
    }

    /// The Vibex-use domain service shared by the Agent tools and the product's
    /// own user intents.
    pub fn vibex_use(&self) -> Arc<VibexUseService> {
        self.vibex_use.clone()
    }

    /// Persistent Bot orchestration, isolated home memory, and Worker wake
    /// service owned by this authoritative runtime.
    pub fn bots(&self) -> BotHandle {
        self.bots.clone()
    }

    /// Authoritative full-duplex Bot Live Co-Pilot session coordinator
    /// (single-Bot desktop write lease, vendor-agnostic `LiveCortexBackend`,
    /// deictic pointer grounding, and redacted timeline archival).
    pub fn bot_live(&self) -> Arc<BotLiveCoPilotRuntime> {
        self.bot_live.clone()
    }

    /// Global offline & remote Speech-to-Text service (native `cpal` capture,
    /// `transcribe.cpp` isolated worker + Silero VAD, and single mic lease).
    pub fn speech(&self) -> Arc<vibex_speech::SpeechService> {
        self.speech.clone()
    }

    /// Resolves a persisted [`vibex_desktop_model::SpeechUiState`] into a
    /// concrete [`vibex_speech::SpeechTranscriptionSource`] (resolving any
    /// Provider Profile base URL and secret through `ProviderConfigService`).
    pub fn resolve_speech_transcription_source(
        &self,
        state: &vibex_desktop_model::SpeechUiState,
    ) -> VibexResult<Option<vibex_speech::SpeechTranscriptionSource>> {
        if !state.enabled {
            return Ok(None);
        }
        match state.stt_source {
            vibex_desktop_model::SpeechSttSource::Off => Ok(None),
            vibex_desktop_model::SpeechSttSource::Builtin => {
                Ok(Some(vibex_speech::SpeechTranscriptionSource::Builtin {
                    model_id: state.builtin_model_id.clone(),
                    acceleration: state.acceleration,
                    idle_unload_secs: state.idle_unload_secs,
                    language: state.language.clone(),
                }))
            }
            vibex_desktop_model::SpeechSttSource::LocalLoopback => {
                Ok(Some(vibex_speech::SpeechTranscriptionSource::HttpEndpoint(
                    vibex_realtime::ComposedSttEndpoint {
                        base_url: state.local_base_url.clone(),
                        model: "whisper-1".to_string(),
                        language: state.language.clone(),
                        bearer_token: None,
                        local_loopback_only: true,
                        timeout: std::time::Duration::from_secs(30),
                    },
                )))
            }
            vibex_desktop_model::SpeechSttSource::Provider => {
                let Some(profile_id) = state
                    .provider_profile_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Err(VibexError::validation(
                        "speech_provider_not_configured",
                        "select a Provider Profile in Settings > Speech before using provider STT",
                    ));
                };
                let provider_service = self.providers.service();
                let (base_url, bearer_token) =
                    crate::bot_live::resolve_provider_http_endpoint(&provider_service, profile_id)?;
                Ok(Some(vibex_speech::SpeechTranscriptionSource::HttpEndpoint(
                    vibex_realtime::ComposedSttEndpoint {
                        base_url,
                        model: state.provider_model.clone(),
                        language: state.language.clone(),
                        bearer_token,
                        local_loopback_only: false,
                        timeout: std::time::Duration::from_secs(30),
                    },
                )))
            }
        }
    }

    /// Forge & Repository Hub runtime service (PR/Issue/CI/Release CLI integration,
    /// idempotent write ledger, two-tier session links, and Bot handoff).
    pub fn forge(&self) -> ForgeHandle {
        self.forge.clone()
    }

    /// Runtime-level handle to connected remote Vibex peer instances used by
    /// Bot cross-instance worker orchestration.
    pub fn peer_pool(&self) -> PeerPoolHandle {
        self.peer_pool.clone()
    }

    pub fn cloud_assistants(&self) -> CloudAssistantHandle {
        self.cloud_assistants.clone()
    }

    /// Attaches a host-provided [`PeerRuntimePool`] (such as the desktop
    /// shell's `RuntimePool` adapter or a headless server's peer manager) and
    /// immediately resumes background event pumps for active remote delegations.
    pub fn attach_peer_pool(&self, pool: Arc<dyn PeerRuntimePool>) {
        self.peer_pool.attach_pool(pool);
    }

    /// Verifies and ingests one real-time inbound Forge webhook (GitHub, GitLab,
    /// or Forgejo/Gitea) directly into this runtime's Repo Steward pipeline.
    pub async fn ingest_forge_webhook(
        &self,
        secrets: &ForgeWebhookSecrets,
        req: ForgeWebhookRequest,
    ) -> VibexResult<ForgeWebhookOutcome> {
        forge_webhook::handle_forge_webhook(
            &self.forge,
            &self.bots,
            secrets,
            req,
            unix_timestamp_ms(),
        )
        .await
    }

    /// Starts serving Vibex-use tool calls for one shell.
    pub fn start_vibex_use_presentation(
        &self,
    ) -> mpsc::UnboundedReceiver<SessionGroupPresentationRequest> {
        self.session_group_presentation.attach()
    }

    /// Returns the live mirror consumed by the RemoteGateway.
    pub fn timeline_display_settings_bridge(&self) -> Arc<TimelineDisplaySettingsBridge> {
        self.timeline_display_settings.clone()
    }

    pub fn timeline_display_settings(&self) -> AgentTimelineDisplaySettings {
        self.timeline_display_settings.get()
    }

    pub fn set_timeline_display_settings(&self, settings: AgentTimelineDisplaySettings) {
        self.timeline_display_settings.set(settings);
    }

    /// Returns the live mirror of unsent desktop composer drafts consumed by the RemoteGateway.
    pub fn composer_drafts_bridge(&self) -> Arc<ComposerDraftsBridge> {
        self.composer_drafts.clone()
    }

    pub fn session_composer_draft(&self, session_id: &str) -> Option<String> {
        self.composer_drafts.get(session_id)
    }

    pub fn set_session_composer_draft(&self, session_id: impl Into<String>, text: Option<String>) {
        self.composer_drafts.set(session_id, text);
    }

    pub fn replace_session_composer_drafts(&self, drafts: BTreeMap<String, String>) {
        self.composer_drafts.replace_all(drafts);
    }

    pub fn retain_session_composer_drafts(&self, keep: impl FnMut(&str) -> bool) {
        self.composer_drafts.retain(keep);
    }

    pub fn app_update(&self) -> AppUpdateService {
        self.app_update.clone()
    }

    pub fn agent_updates(&self) -> Arc<AgentUpdateMonitor> {
        Arc::clone(&self.agent_updates)
    }

    /// Subscribes to background plugin governance events (newly quarantined
    /// advisories, silently applied updates, and pending manual updates).
    pub fn subscribe_plugin_governance_events(
        &self,
    ) -> broadcast::Receiver<PluginGovernancePollEvent> {
        self.plugin_governance_events.subscribe()
    }

    pub fn ui_state_path(&self) -> PathBuf {
        self.config.home_dir.join(DESKTOP_UI_STATE_FILE)
    }

    pub fn agent(&self) -> AgentHandle {
        self.agent.clone()
    }

    pub fn im_channels(&self) -> Arc<vibex_im_channel::ImChannelService> {
        Arc::clone(&self.im_channels)
    }

    /// The computer-use runtime: the engine helper, its loopback MCP endpoint
    /// and the redacted audit ledger.
    pub fn computer(&self) -> Arc<ComputerRuntime> {
        Arc::clone(&self.computer)
    }

    /// The embedded-browser runtime: the service, its loopback MCP endpoint and
    /// the tool-delivery matrix.
    pub fn browser(&self) -> Arc<BrowserRuntime> {
        Arc::clone(&self.browser)
    }

    /// The native Office document runtime: the shared session service and its
    /// loopback `Office` MCP endpoint.
    pub fn office(&self) -> Arc<OfficeRuntime> {
        Arc::clone(&self.office)
    }

    /// The authoritative paged PDF rendering runtime for remote/mobile clients.
    pub fn pdf(&self) -> Arc<PdfRuntime> {
        Arc::clone(&self.pdf)
    }

    /// The authoritative structured data workbench runtime (`CSV`, `TSV`, `SQLite`, `Parquet`).
    pub fn data(&self) -> Arc<DataRuntime> {
        Arc::clone(&self.data)
    }

    /// The authoritative bounded archive inspector & extractor runtime.
    pub fn archive(&self) -> Arc<ArchiveRuntime> {
        Arc::clone(&self.archive)
    }

    /// The authoritative native media workbench & HTTP 206 streaming runtime.
    pub fn media(&self) -> Arc<MediaRuntime> {
        Arc::clone(&self.media)
    }

    /// Verifies and dispatches an inbound plugin webhook delivery
    /// (`POST /webhooks/plugins/<slug>/<hook_id>`, P2-1).
    pub async fn ingest_plugin_webhook(
        &self,
        req: vibex_core::PluginWebhookIngestRequest,
    ) -> VibexResult<vibex_core::PluginWebhookIngestResponse> {
        plugin_connectors::ingest_plugin_webhook(
            &self.config.home_dir,
            self.providers.service().database_path(),
            &self.vibex_use,
            Some(&self.im_channels),
            req,
        )
        .await
    }

    /// Evaluates authority-side declarative plugin hooks for a runtime
    /// lifecycle event (`agent.turn.completed`, `workspace.file.saved`,
    /// `git.committed`, etc., P2-2).
    pub async fn dispatch_plugin_lifecycle_hook(
        &self,
        event_name: &str,
        payload: serde_json::Value,
    ) -> usize {
        plugin_connectors::dispatch_runtime_plugin_hooks(
            &self.config.home_dir,
            self.providers.service().database_path(),
            &self.vibex_use,
            event_name,
            payload,
        )
        .await
    }

    /// Host-side MCP Apps (SEP-1865) bridge proxy service.
    pub fn mcp_app_bridge(&self) -> Arc<McpAppBridgeService> {
        Arc::clone(&self.mcp_app_bridge)
    }

    /// The Android virtual-screen phone control runtime over `RemoteGateway`.
    /// Applies the reader's Relay live-preview preference to the running
    /// gateway.
    ///
    /// The gateway refuses live frames on the Relay leg when this is off; it
    /// never affects a Direct connection, where the bandwidth is the reader's
    /// own network rather than a shared or metered link.
    pub fn set_relay_live_preview(&self, enabled: bool) {
        let _ = self.remote.gateway().set_relay_live_preview(enabled);
    }

    /// Returns whether the active Relay server allows live phone preview
    /// (`true` when Relay is disabled or the server does not disallow it).
    pub fn relay_server_allows_live_preview(&self) -> bool {
        self.remote.gateway().relay_server_live_preview_allowed()
    }

    pub fn phone(&self) -> Arc<PhoneRuntime> {
        Arc::clone(&self.phone)
    }

    pub fn compute(&self) -> Arc<ComputeRuntime> {
        Arc::clone(&self.compute)
    }

    pub fn providers(&self) -> ProviderHandle {
        self.providers.clone()
    }

    /// The local model gateway: one loopback endpoint that routes each call to
    /// whichever shared Provider serves the requested model.
    pub fn model_gateway(&self) -> Arc<ModelGatewayService> {
        Arc::clone(&self.model_gateway)
    }

    /// Re-publishes the gateway catalogue into every bound Agent's hidden Profile
    /// after provider, route, or binding mutations.
    pub fn refresh_gateway_catalog(&self) -> VibexResult<()> {
        let provider = self.providers.service();
        self.model_gateway.invalidate_snapshot();
        match self.model_gateway.base_url() {
            Some(base_url) => {
                let catalog: Vec<String> = provider
                    .gateway_model_catalog()?
                    .into_iter()
                    .map(|model| model.display_id())
                    .collect();
                provider.refresh_gateway_profiles(&base_url, &catalog)
            }
            None => provider.deactivate_gateway_profiles(),
        }
        .map(|_| ())
    }

    /// The advisory model catalogue. A read never blocks and never fails: it
    /// answers "no suggestion" for every reason it cannot help.
    pub fn model_catalog(&self) -> Arc<CatalogCache> {
        Arc::clone(&self.model_catalog)
    }

    pub fn model_catalog_status(&self) -> vibex_core::ModelCatalogStatus {
        self.model_catalog.status(vibex_core::unix_timestamp_ms())
    }

    /// Refreshes the advisory catalogue with the same timeout the bootstrap
    /// refresh uses. A failure is reported to the caller that asked; the
    /// editor's suggestions stay on the previous document.
    pub async fn refresh_model_catalog(&self) -> VibexResult<vibex_core::ModelCatalogStatus> {
        let client = model_catalog_http_client()?;
        self.model_catalog
            .refresh(&client, vibex_core::unix_timestamp_ms())
            .await
            .map_err(|error| {
                VibexError::capability(
                    "model_catalog_refresh_failed",
                    format!("the model catalogue could not be refreshed: {error}"),
                )
            })?;
        Ok(self.model_catalog_status())
    }

    pub fn usage(&self) -> AgentUsageService {
        self.usage.clone()
    }

    pub fn agent_quota(&self) -> AgentSubscriptionQuotaService {
        self.agent_quota.clone()
    }

    /// Runs a zero-subprocess, zero-keychain Tier-0 self-check across added &
    /// enabled Agents to detect external CLI logins, plan/account metadata
    /// updates, or expired sign-in tokens, broadcasting updates to all
    /// connected surfaces when state changes.
    pub async fn reconcile_agent_readiness(
        &self,
    ) -> VibexResult<crate::agent_self_check::AgentReadinessSelfCheckReport> {
        let host_env = crate::shell_env::host_shell_env_snapshot();
        let Some(home) = crate::agent_local_account::resolve_user_home(&host_env) else {
            return Ok(crate::agent_self_check::AgentReadinessSelfCheckReport::default());
        };
        let db_path = self.config.database_path.clone();
        let provider_config = self.providers.service();
        let auth_contexts = self.agent.auth_contexts();
        let now_ms = unix_timestamp_ms();
        let report = tokio::task::spawn_blocking(move || {
            crate::agent_self_check::reconcile_agent_readiness_with_home(
                &db_path,
                &provider_config,
                &auth_contexts,
                &home,
                &host_env,
                now_ms,
            )
        })
        .await
        .map_err(|error| {
            VibexError::process(
                "agent_self_check_join_failed",
                format!("Agent readiness self-check panicked: {error}"),
            )
        })??;

        if report.has_changes() {
            let _ = self.events.send(DesktopEvent::ProviderConfigChanged(
                ProviderConfigChangedEvent {
                    provider_profile_ids: Vec::new(),
                    phase: ProviderConfigChangePhase::ProfilesChanged,
                },
            ));
            let _ = self.events.send(DesktopEvent::ProviderConfigChanged(
                ProviderConfigChangedEvent {
                    provider_profile_ids: Vec::new(),
                    phase: ProviderConfigChangePhase::RuntimeOptionsChanged,
                },
            ));
            let _ = self.remote.gateway().publish_provider_invalidation();
        }

        if !report.promoted_agents.is_empty() {
            let promoted_set: BTreeSet<AgentId> = report.promoted_agents.iter().cloned().collect();
            let eligible = collect_eligible_background_quota_agents(
                &self.providers.service(),
                &self.agent.auth_contexts(),
                Some(&promoted_set),
            );
            if !eligible.is_empty() {
                self.agent_quota
                    .warm_subscription_quotas(eligible, false)
                    .await;
            }
        }

        if !cfg!(test)
            && !self.config.is_isolated_test()
            && !self.shutting_down.load(Ordering::Acquire)
        {
            let auth_contexts = self.agent.auth_contexts();
            if let Some(mut lease) = auth_contexts.try_begin_background_catalog_refresh() {
                let events = self.events.clone();
                let gateway = self.remote.gateway();
                tokio::spawn(async move {
                    loop {
                        match auth_contexts.refresh_incomplete_model_catalogs().await {
                            Ok(refreshed) if refreshed > 0 => {
                                let _ = events.send(DesktopEvent::ProviderConfigChanged(
                                    ProviderConfigChangedEvent {
                                        provider_profile_ids: Vec::new(),
                                        phase: ProviderConfigChangePhase::RuntimeOptionsChanged,
                                    },
                                ));
                                let _ = gateway.publish_provider_invalidation();
                            }
                            Ok(_) => {}
                            Err(error) => {
                                tracing::debug!(
                                    target: "vibex_desktop",
                                    error_code = %error.code,
                                    "Agent account model catalog refresh after readiness check failed"
                                );
                            }
                        }
                        if !lease.finish_or_take_rerun() {
                            break;
                        }
                    }
                });
            }
        }

        Ok(report)
    }

    pub fn agent_token_usage_snapshot(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<Option<AgentTokenUsage>> {
        let attachment = self
            .agent
            .runtime_lifecycle()
            .get_session_attachment_snapshot(session_id)?
            .attachment;
        let binding_id = attachment.as_ref().map(|attachment| &attachment.binding_id);
        let persisted = self.usage.latest_token_usage(session_id, binding_id)?;
        Ok(merge_token_usage_snapshots(
            persisted,
            attachment.and_then(|attachment| attachment.usage),
        ))
    }

    pub fn agent_session_turn_token_usage(
        &self,
        session_id: &VibexSessionId,
    ) -> VibexResult<Vec<AgentSessionTurnTokenUsage>> {
        self.usage.session_turn_token_usage(session_id)
    }

    pub fn workspace(&self) -> WorkspaceHandle {
        self.workspace.clone()
    }

    pub fn files(&self) -> FileHandle {
        self.files.clone()
    }

    pub fn git(&self) -> GitHandle {
        self.git.clone()
    }

    pub fn terminals(&self) -> TerminalHandle {
        self.terminals.clone()
    }

    /// Starts observing a terminal-mode session's PTY.
    ///
    /// The tap only enqueues bytes; the emulator and the rules run in
    /// [`TerminalHandle::scan_terminal_observations`].
    pub fn watch_session_terminal(
        &self,
        terminal_id: &TerminalId,
        session_id: impl Into<String>,
        agent_id: &AgentId,
        rows: u16,
        cols: u16,
    ) -> VibexResult<()> {
        let handle = self.terminals.clone();
        let session_id = session_id.into();
        session_terminal::watch_session_terminal(
            &handle.manager(),
            &handle.observations,
            terminal_id,
            &session_id,
            agent_id,
            rows,
            cols,
        );
        Ok(())
    }

    pub fn unwatch_session_terminal(&self, terminal_id: &TerminalId) {
        self.terminals.manager().clear_output_tap(terminal_id);
        if let Ok(mut observations) = self.terminals.observations.lock() {
            observations.unwatch(terminal_id);
        }
    }

    /// Re-confirms every watched terminal and returns what changed.
    ///
    /// The sweep exists because a screen can settle without new bytes: a TUI
    /// that stops repainting must still be re-read once its reading ages out,
    /// and `working -> idle` needs several agreeing scans.
    pub fn scan_terminal_observations(&self) -> Vec<terminal_observation::ObservationUpdate> {
        let Ok(mut observations) = self.terminals.observations.lock() else {
            return Vec::new();
        };
        observations.scan_all(unix_timestamp_ms())
    }

    /// Marks sessions whose terminal process has ended.
    ///
    /// The observation loop reads a screen, and a screen that stopped changing
    /// looks exactly like one whose Agent is thinking. Only the process tells the
    /// two apart, so this asks the launcher — and stops watching a terminal it
    /// can no longer read.
    fn retire_ended_terminal_sessions(&self) {
        let Some(launcher) = self.agent.manager().session_terminal_launcher() else {
            return;
        };
        let watched = {
            let Ok(observations) = self.terminals.observations.lock() else {
                return;
            };
            observations.watched_terminals()
        };
        for (terminal_id, session_id) in watched {
            if launcher.is_running(&terminal_id) {
                continue;
            }
            self.unwatch_session_terminal(&terminal_id);
            let Ok(session_id) = vibex_core::VibexSessionId::parse(session_id) else {
                continue;
            };
            if let Err(error) = self
                .agent
                .manager()
                .mark_session_terminal_ended(&session_id, None)
            {
                tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %error.code,
                    "terminal session retirement failed"
                );
            }
        }
    }

    /// Rebuilds the PTY of every terminal-mode session recorded on disk.    /// Rebuilds the PTY of every terminal-mode session recorded on disk.
    ///
    /// A runtime restart must not silently strand a session that was created in
    /// terminal mode: the row survives, so the page would draw an empty
    /// terminal. The recorded argv is what makes the rebuild the *same*
    /// command — a resume id or a model override is not recoverable from the
    /// shell name alone.
    ///
    /// A session whose command cannot be rebuilt keeps its row and is marked
    /// `Error`, which is the honest answer: the reader sees which session did
    /// not come back instead of an empty page.
    pub fn restore_session_terminals(&self) -> VibexResult<Vec<AgentSession>> {
        let connection = self.db_pool.open_migrated()?;
        let pending = vibex_db::SessionTerminalRepository::list_all(&connection)?;
        if pending.is_empty() {
            return Ok(Vec::new());
        }
        let Some(launcher) = self.agent.manager().session_terminal_launcher() else {
            return Ok(Vec::new());
        };
        let mut restored = Vec::new();
        for record in pending {
            let Some(session) = vibex_db::SessionRepository::get(&connection, &record.session_id)?
            else {
                // The session was deleted while its link row survived a crash.
                let _ =
                    vibex_db::SessionTerminalRepository::delete(&connection, &record.session_id);
                continue;
            };
            if !session.transport.is_terminal() {
                continue;
            }
            // Closed and Error sessions keep their link row so a manual restart
            // can replay the same command and profile, but they must not get a
            // process back automatically on startup.
            if matches!(
                session.state,
                vibex_core::AgentSessionState::Closed | vibex_core::AgentSessionState::Error
            ) {
                continue;
            }
            // Already running: the caller restored it earlier in this process.
            if self
                .terminals
                .manager()
                .snapshot(&record.terminal_id)
                .is_ok()
            {
                continue;
            }
            // Credentials are re-resolved from the Profile rather than read
            // back: the link row stores which Profile was used, never what it
            // resolved to. A Claude session also gets its settings file
            // rewritten, because the projection it names can have changed since
            // the process was last started.
            let environment = match record.provider_profile_id.as_ref() {
                Some(profile_id) => match self
                    .agent
                    .manager()
                    .terminal_session_env_overlays(profile_id, &session)
                {
                    Ok(environment) => environment,
                    Err(error) => {
                        tracing::warn!(
                            target: "vibex_desktop",
                            error_code = %error.code,
                            "terminal session profile could not be re-resolved"
                        );
                        vibex_agent::TerminalSessionEnvironment::default()
                    }
                },
                None => vibex_agent::TerminalSessionEnvironment::default(),
            };
            let mut argv = record.argv.clone();
            if let Some(settings_path) = environment.claude_settings_path.as_deref() {
                vibex_agent::apply_claude_settings_argument(
                    &mut argv,
                    &session.agent_id,
                    settings_path,
                );
            }
            // The MCP delivery is re-minted for this launch and stays out of
            // the recorded argv, exactly as on create and restart.
            let mut launch_argv = argv.clone();
            let mut launch_env = environment.env;
            self.agent.manager().apply_terminal_session_mcp(
                &session,
                &mut launch_argv,
                &mut launch_env,
            );
            let spec = vibex_core::TerminalSessionLaunchSpec {
                agent_id: session.agent_id.clone(),
                workspace_id: record.workspace_id.clone(),
                workspace_root: session.workspace_root.clone(),
                argv: launch_argv,
                env: launch_env,
                title: session.title.clone(),
                rows: 24,
                cols: 100,
            };
            match launcher.restore(&spec, &record.terminal_id) {
                Ok(Some(handle)) => {
                    vibex_db::SessionTerminalRepository::upsert_with_profile(
                        &connection,
                        &session.id,
                        &handle.terminal_id,
                        &record.workspace_id,
                        &argv,
                        &session.workspace_root,
                        record.provider_profile_id.as_ref(),
                    )?;
                    let _ = self.watch_session_terminal(
                        &handle.terminal_id,
                        session.id.as_str().to_string(),
                        &session.agent_id,
                        24,
                        100,
                    );
                    // The announced snapshot has to carry the link, or the
                    // client draws a restored session with no terminal.
                    restored.push(
                        match vibex_db::SessionTerminalRepository::get_with_terminal(
                            &connection,
                            &session.id,
                        )? {
                            Some(hydrated) => hydrated,
                            None => session,
                        },
                    );
                }
                Ok(None) | Err(_) => {
                    vibex_db::SessionRepository::update_state(
                        &connection,
                        &session.id,
                        vibex_core::AgentSessionState::Error,
                    )?;
                    if let Some(updated) =
                        vibex_db::SessionRepository::get(&connection, &session.id)?
                    {
                        restored.push(updated);
                    }
                }
            }
        }
        Ok(restored)
    }

    /// Lists persisted and currently running terminals for a workspace. Active
    /// PTYs win over their persisted snapshot. Persisted open sessions are
    /// restored before they are returned so every visible id has a live PTY.
    pub fn list_terminals(&self, workspace_id: &WorkspaceId) -> VibexResult<Vec<TerminalSession>> {
        self.ensure_accepting_actions()?;
        let _lifecycle = self.terminals.lock_lifecycle()?;
        let connection = self.db_pool.open_migrated()?;
        let stored = TerminalSessionRepository::list(&connection, workspace_id)?;
        let manager = self.terminals.manager();
        let live = manager.list(workspace_id)?;
        let live_by_id = live
            .iter()
            .map(|session| (session.id.clone(), session.clone()))
            .collect::<BTreeMap<_, _>>();
        let mut workspace_root = None;
        let mut visible = Vec::new();
        let session_terminals = vibex_db::SessionTerminalRepository::terminal_ids(&connection)?;

        // A row that says `Running` with no PTY behind it is the record of a
        // shell a previous runtime never shut down. Only the newest of them is
        // brought back; the rest are retired below, so a workspace cannot
        // accumulate a tab strip of dead shells that respawn on every listing.
        let ghosts = stored
            .iter()
            .filter(|session| {
                !session_terminals.contains(&session.id) && !live_by_id.contains_key(&session.id)
            })
            .filter(|session| terminal_session_should_restore(session))
            .map(|session| session.id.clone())
            .collect::<Vec<_>>();
        let revivable = ghosts
            .iter()
            .rev()
            .take(TERMINAL_RESTORE_LIMIT)
            .cloned()
            .collect::<Vec<_>>();

        for session in stored {
            // A session's terminal belongs to the session page, not to this
            // list: showing it as a tab would let the reader close the Agent's
            // process from a surface that does not own it.
            if session_terminals.contains(&session.id) {
                continue;
            }
            if let Some(live_session) = live_by_id.get(&session.id) {
                TerminalSessionRepository::upsert(&connection, live_session)?;
                if terminal_session_visible(live_session) {
                    visible.push(live_session.clone());
                }
            } else if revivable.contains(&session.id) {
                if workspace_root.is_none() {
                    let (_, workspace) = WorkspaceRepository::get(&connection, workspace_id)?
                        .ok_or_else(|| {
                            VibexError::validation("workspace_not_found", "workspace was not found")
                        })?;
                    workspace_root = Some(PathBuf::from(workspace.root_path));
                }
                let restored = manager.restore(
                    workspace_root
                        .as_ref()
                        .expect("terminal workspace root initialized"),
                    session,
                )?;
                TerminalSessionRepository::upsert(&connection, &restored)?;
                visible.push(restored);
            } else if ghosts.contains(&session.id) {
                // Nothing is running for this row and nothing will be: say so
                // once, instead of restoring it again on the next listing.
                let retired = retire_terminal_session(session);
                TerminalSessionRepository::upsert(&connection, &retired)?;
            }
        }
        for session in live {
            if terminal_session_visible(&session)
                && !session_terminals.contains(&session.id)
                && !visible.iter().any(|stored| stored.id == session.id)
            {
                TerminalSessionRepository::upsert(&connection, &session)?;
                visible.push(session);
            }
        }
        Ok(visible)
    }

    /// Creates a Composer-owned terminal and durably records its session
    /// metadata. Rendering and PTY interaction remain native-surface concerns.
    pub fn create_terminal(
        &self,
        workspace_root: impl AsRef<Path>,
        request: TerminalCreateRequest,
    ) -> VibexResult<TerminalSession> {
        self.ensure_accepting_actions()?;
        let _lifecycle = self.terminals.lock_lifecycle()?;
        let session = self.terminals.manager().create(workspace_root, request)?;
        let connection = self.db_pool.open_migrated()?;
        TerminalSessionRepository::upsert(&connection, &session)?;
        Ok(session)
    }

    /// Stops a terminal and persists the final status so every desktop shell
    /// observes the same lifecycle on its next terminal-list refresh.
    pub fn kill_terminal(&self, terminal_id: &TerminalId) -> VibexResult<TerminalSession> {
        self.ensure_accepting_actions()?;
        let _lifecycle = self.terminals.lock_lifecycle()?;
        let session = self.terminals.manager().kill(terminal_id)?;
        let connection = self.db_pool.open_migrated()?;
        TerminalSessionRepository::upsert(&connection, &session)?;
        Ok(session)
    }

    /// Restarts an existing terminal with a different shell and persists the
    /// updated session metadata for every desktop surface.
    pub fn switch_terminal_shell(
        &self,
        request: &TerminalSwitchShellRequest,
    ) -> VibexResult<TerminalSession> {
        self.ensure_accepting_actions()?;
        let _lifecycle = self.terminals.lock_lifecycle()?;
        let session = self.terminals.manager().switch_shell(request)?;
        let connection = self.db_pool.open_migrated()?;
        TerminalSessionRepository::upsert(&connection, &session)?;
        Ok(session)
    }

    pub fn scheduled(&self) -> ScheduledHandle {
        self.scheduled.clone()
    }

    pub fn automation(&self) -> AutomationHandle {
        self.automation.clone()
    }

    pub fn diagnostics(&self) -> DiagnosticsHandle {
        self.diagnostics.clone()
    }

    pub fn backup(&self) -> BackupHandle {
        self.backup.clone()
    }

    /// Creates a consistent SQLite backup snapshot before switching into the
    /// Nightly update channel or installing a Nightly update, retaining only
    /// the three newest pre-nightly backups under `<home_dir>/backups/`.
    pub fn create_pre_nightly_backup(&self) -> VibexResult<PathBuf> {
        let backups_root = self.config.home_dir.join("backups");
        std::fs::create_dir_all(&backups_root).map_err(|error| {
            VibexError::storage(
                "pre_nightly_backup_dir_create_failed",
                "failed to prepare pre-nightly backup directory",
            )
            .with_diagnostic("error", error.to_string())
        })?;
        let version: String = env!("CARGO_PKG_VERSION")
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let timestamp_ms = vibex_core::unix_timestamp_ms();
        let backup_dir = backups_root.join(format!("pre-nightly-{timestamp_ms}-{version}"));
        let result = self.backup.create(backup_dir)?;
        prune_pre_nightly_backups(&backups_root, 3);
        Ok(result.backup_dir)
    }

    pub fn remote(&self) -> RemoteHandle {
        self.remote.clone()
    }

    pub fn remote_connectivity(&self) -> RemoteConnectivityController {
        self.remote.connectivity()
    }

    pub fn set_home_owner_gateway_publisher(&self, publisher: Option<HomeOwnerGatewayPublisher>) {
        self.remote
            .connectivity()
            .set_home_owner_gateway_publisher(publisher);
    }

    pub fn local_gateway_record(&self) -> Option<HomeLocalGatewayRecord> {
        remote_connectivity::gateway_local_record(&self.remote.gateway())
    }

    pub async fn ensure_local_client_gateway(&self) -> VibexResult<HomeLocalGatewayRecord> {
        self.ensure_accepting_actions()?;
        if let Some(record) = self.local_gateway_record() {
            return Ok(record);
        }
        let gateway = self.remote.gateway();
        let primary = gateway
            .start_local_client_gateway(remote_connectivity::LOCAL_LAN_GATEWAY_PORT)
            .await;
        let info = match primary {
            Ok(info) => info,
            Err(_) => gateway.start_local_client_gateway(0).await?,
        };
        self.remote.connectivity().publish_local_gateway_update();
        let port = info.bound_addr.port();
        Ok(HomeLocalGatewayRecord {
            endpoint: format!("https://127.0.0.1:{port}"),
            port,
            tls_mode: RemoteGatewayTlsPolicy::PinnedCertificate
                .wire_name()
                .to_string(),
            pinned_certificate: true,
        })
    }

    pub async fn activity_summary(&self) -> HomeRuntimeActivity {
        let active_agent_turns = self
            .agent
            .list_sessions(false)
            .await
            .map(|sessions| {
                sessions
                    .iter()
                    .filter(|session| {
                        matches!(
                            session.state,
                            vibex_core::AgentSessionState::Running
                                | vibex_core::AgentSessionState::Initializing
                        )
                    })
                    .count()
            })
            .unwrap_or(0);
        let active_terminals = self.terminals.manager().active_count();
        let connected_clients = self.remote.gateway().status().active_connections;
        HomeRuntimeActivity {
            active_agent_turns,
            active_terminals,
            connected_clients,
        }
    }

    pub fn relay(&self) -> RelayClientRuntime {
        self.relay.clone()
    }

    pub fn operator(&self) -> Arc<OperatorRuntimeController> {
        Arc::clone(&self.operator)
    }

    /// Returns the typed facade used by the GPUI management center.
    pub fn management(&self) -> ManagementHandle {
        ManagementHandle {
            home_dir: self.config.home_dir.clone(),
            agent_updates: Arc::clone(&self.agent_updates),
            providers: self.providers.clone(),
            model_gateway: Arc::clone(&self.model_gateway),
            model_catalog: Arc::clone(&self.model_catalog),
            im_channels: Arc::clone(&self.im_channels),
            operator: Arc::clone(&self.operator),
            compute: Arc::clone(&self.compute),
            scheduled: self.scheduled.clone(),
            automation: self.automation.clone(),
            diagnostics: self.diagnostics.clone(),
            backup: self.backup.clone(),
            remote: self.remote.clone(),
            relay: self.relay.clone(),
        }
    }

    pub fn storage_usage(&self) -> VibexResult<StorageUsage> {
        self.ensure_accepting_actions()?;
        storage::storage_usage(&self.config.home_dir)
    }

    pub async fn clear_storage(
        &self,
        kind: StorageCleanupKind,
    ) -> VibexResult<StorageCleanupReport> {
        self.ensure_accepting_actions()?;
        storage::clear_storage(self, kind).await
    }

    pub fn polling_policy(&self) -> DesktopPollingPolicy {
        self.polling
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    pub fn ensure_accepting_actions(&self) -> VibexResult<()> {
        if self.is_shutting_down() {
            Err(VibexError::conflict(
                "desktop_runtime_shutting_down",
                "desktop runtime is shutting down and cannot accept new actions",
            ))
        } else {
            Ok(())
        }
    }

    async fn shutdown_inner(&self) -> VibexResult<()> {
        if self.shutting_down.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let mut first_error = None;
        self.agent_updates.shutdown();
        self.peer_pool.shutdown();
        self.cloud_assistants.shutdown();
        self.operator.stop().await;
        self.im_channels.stop().await;
        let plugin_mcp_proxy = self
            .plugin_mcp_proxy
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(proxy) = plugin_mcp_proxy {
            proxy.shutdown().await;
        }
        if let Err(error) = self.relay.stop().await {
            record_shutdown_error(&mut first_error, error);
        }
        if let Err(error) = self.remote.gateway.stop().await {
            record_shutdown_error(&mut first_error, error);
        }
        match self.terminals.manager.shutdown_all() {
            Ok(terminal_shutdown) => {
                if !terminal_shutdown.sessions.is_empty() {
                    let persist = (|| -> VibexResult<()> {
                        let connection = self.terminals.db_pool.open_migrated()?;
                        for terminal in terminal_shutdown.sessions {
                            TerminalSessionRepository::upsert(&connection, &terminal)?;
                        }
                        Ok(())
                    })();
                    if let Err(error) = persist {
                        record_shutdown_error(&mut first_error, error);
                    }
                }
                for error in terminal_shutdown.failures {
                    record_shutdown_error(&mut first_error, error);
                }
            }
            Err(error) => record_shutdown_error(&mut first_error, error),
        }
        // Stop any active Bot Live Co-Pilot session and dispose hidden Bot
        // standby topics before closing the model gateway and agent runtime so
        // no standby rows or empty native transcripts outlive graceful shutdown.
        self.bot_live.shutdown().await;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), self.bots.shutdown()).await;
        self.speech.shutdown().await;
        // The gateway stops before the Agent runtime: a process that is still
        // running should see its endpoint disappear rather than be handed a
        // half-shut service.
        self.model_gateway.shutdown().await;
        // The browser goes down next to the terminals: both own a process tree
        // that must not outlive the runtime, and both are cheap to stop
        // explicitly. `kill_on_drop` is a net, not the plan.
        self.browser.shutdown().await;
        // Computer use goes down next to the browser: both own a process tree
        // and a privileged channel, and the helper must release held input
        // before the runtime exits.
        self.computer.shutdown().await;
        self.phone.shutdown().await;
        self.office.shutdown().await;
        if let Err(error) = self.agent.runtime_lifecycle.stop().await {
            record_shutdown_error(&mut first_error, error);
        }
        // A daemon an Agent detached from its process group outlives every
        // group stopped above. With none of the runtime's Agents left, the ones
        // nothing else uses are ended now rather than left for the next start.
        let home_dir = self.config.home_dir.clone();
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            tokio::task::spawn_blocking(move || {
                agent_daemons::AgentDaemonReclaimer::new(&home_dir).sweep(true)
            }),
        )
        .await;
        let _ = self.events.send(DesktopEvent::Shutdown);
        let tasks = match self.tasks.lock() {
            Ok(mut tasks) => tasks.drain(..).collect::<Vec<_>>(),
            Err(_) => {
                record_shutdown_error(
                    &mut first_error,
                    VibexError::process(
                        "desktop_runtime_task_lock_failed",
                        "desktop runtime task ownership is unavailable",
                    ),
                );
                Vec::new()
            }
        };
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), task).await;
        }
        match self.home_lock.lock() {
            Ok(mut home_lock) => {
                home_lock.take();
            }
            Err(_) => record_shutdown_error(
                &mut first_error,
                VibexError::process(
                    "desktop_runtime_home_lock_state_failed",
                    "desktop runtime home lock state is unavailable",
                ),
            ),
        }
        if let Some(error) = first_error {
            Err(error)
        } else {
            Ok(())
        }
    }
}

pub(crate) fn merge_token_usage_snapshots(
    persisted: Option<AgentTokenUsage>,
    live: Option<AgentTokenUsage>,
) -> Option<AgentTokenUsage> {
    let mut usage = persisted.or_else(|| live.clone())?;
    let Some(live) = live else {
        return Some(usage);
    };
    if live.input_tokens.is_some() {
        usage.input_tokens = live.input_tokens;
    }
    if live.output_tokens.is_some() {
        usage.output_tokens = live.output_tokens;
    }
    if live.thought_tokens.is_some() {
        usage.thought_tokens = live.thought_tokens;
    }
    if live.cached_read_tokens.is_some() {
        usage.cached_read_tokens = live.cached_read_tokens;
    }
    if live.cached_write_tokens.is_some() {
        usage.cached_write_tokens = live.cached_write_tokens;
    }
    if live.total_tokens.is_some() {
        usage.total_tokens = live.total_tokens;
    }
    if live.context_window_used_tokens.is_some() {
        usage.context_window_used_tokens = live.context_window_used_tokens;
    }
    if live.context_window_size_tokens.is_some() {
        usage.context_window_size_tokens = live.context_window_size_tokens;
    }
    usage.active_turn = live.active_turn;
    Some(usage)
}

/// Serves the runtime's own usage service over Remote v2.
///
/// The live snapshot merges the persisted usage facts with the currently
/// attached runtime, which is exactly what the local workbench reads, so a
/// paired client and the desktop authority report the same numbers.
struct AgentUsageSource {
    usage: AgentUsageService,
    agent_quota: AgentSubscriptionQuotaService,
    lifecycle: Arc<RuntimeLifecycleService>,
}

#[async_trait]
impl RemoteAgentUsageSource for AgentUsageSource {
    async fn session_token_usage(
        &self,
        session_id: &vibex_core::VibexSessionId,
    ) -> VibexResult<Option<AgentTokenUsage>> {
        let attachment = self
            .lifecycle
            .get_session_attachment_snapshot(session_id)?
            .attachment;
        let binding_id = attachment.as_ref().map(|attachment| &attachment.binding_id);
        let persisted = self.usage.latest_token_usage(session_id, binding_id)?;
        Ok(merge_token_usage_snapshots(
            persisted,
            attachment.and_then(|attachment| attachment.usage),
        ))
    }

    async fn session_turn_token_usage(
        &self,
        session_id: &vibex_core::VibexSessionId,
    ) -> VibexResult<Vec<AgentSessionTurnTokenUsage>> {
        let usage = self.usage.clone();
        let session_id = session_id.clone();
        tokio::task::spawn_blocking(move || usage.session_turn_token_usage(&session_id))
            .await
            .map_err(|_| {
                VibexError::process(
                    "agent_turn_usage_query_task_failed",
                    "Agent turn usage query task did not complete",
                )
            })?
    }

    async fn usage_statistics(
        &self,
        request: vibex_core::AgentUsageStatisticsRequest,
    ) -> VibexResult<vibex_core::AgentUsageStatistics> {
        let usage = self.usage.clone();
        tokio::task::spawn_blocking(move || usage.query_statistics(request))
            .await
            .map_err(|_| {
                VibexError::process(
                    "agent_usage_query_task_failed",
                    "Agent usage query task did not complete",
                )
            })?
    }

    async fn agent_subscription_quota(
        &self,
        agent_id: &vibex_core::AgentId,
        force_refresh: bool,
    ) -> VibexResult<vibex_core::AgentSubscriptionQuota> {
        Ok(self
            .agent_quota
            .get_agent_quota(agent_id, force_refresh)
            .await)
    }

    async fn list_agent_subscription_quotas(
        &self,
        force_refresh: bool,
    ) -> VibexResult<vibex_core::AgentSubscriptionQuotaList> {
        Ok(self.agent_quota.list_all_quotas(force_refresh).await)
    }
}

struct McpAppBridgeSource {
    bridge: Arc<McpAppBridgeService>,
}

#[async_trait]
impl RemoteMcpAppBridgeSource for McpAppBridgeSource {
    async fn proxy_mcp_app_bridge(
        &self,
        request: McpAppBridgeRequest,
    ) -> VibexResult<McpAppBridgeResponse> {
        self.bridge.proxy_bridge(request).await
    }
}

fn default_update_channel_for_mode(
    mode: DesktopRuntimeMode,
    current_version: &str,
) -> UpdateChannel {
    match mode {
        DesktopRuntimeMode::Stable | DesktopRuntimeMode::ReleaseStable => {
            if vibex_app_update::is_nightly_version_str(current_version) {
                UpdateChannel::Nightly
            } else {
                UpdateChannel::Stable
            }
        }
        DesktopRuntimeMode::ReleaseCandidate => UpdateChannel::Rc,
        DesktopRuntimeMode::Preview | DesktopRuntimeMode::Headless => UpdateChannel::Preview,
    }
}

fn prune_pre_nightly_backups(backups_root: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(backups_root) else {
        return;
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_dir() {
                return None;
            }
            let name = entry.file_name().to_str()?.to_string();
            name.starts_with("pre-nightly-").then_some((name, path))
        })
        .collect();
    if dirs.len() <= keep {
        return;
    }
    dirs.sort_by(|left, right| right.0.cmp(&left.0));
    for (_, stale) in dirs.into_iter().skip(keep) {
        let _ = std::fs::remove_dir_all(stale);
    }
}

/// How many persisted terminals one workspace brings back to life on its own.
///
/// A reader works in one terminal; every other row is the record of a shell
/// that has already run. Restoring them all is what turned the phone's terminal
/// surface into a wall of dead tabs: each listing started a PTY for every row a
/// previous crash had left `Running`, and each of those PTYs then outlived the
/// listing and was restored again on the next one.
const TERMINAL_RESTORE_LIMIT: usize = 1;

fn terminal_session_should_restore(session: &TerminalSession) -> bool {
    session.status == vibex_core::TerminalStatus::Running
}

fn terminal_session_visible(session: &TerminalSession) -> bool {
    session.status == vibex_core::TerminalStatus::Running
}

/// A persisted terminal with no PTY behind it, marked as what it is.
///
/// The status is the only thing a later listing reads, so the row has to say
/// `Killed` for the ghost to stop coming back.
fn retire_terminal_session(mut session: TerminalSession) -> TerminalSession {
    let now = vibex_core::unix_timestamp_ms();
    session.status = vibex_core::TerminalStatus::Killed;
    session.updated_at_ms = now;
    session.closed_at_ms.get_or_insert(now);
    session
}

fn record_shutdown_error(first_error: &mut Option<VibexError>, error: VibexError) {
    if first_error.is_none() {
        *first_error = Some(error);
    } else {
        tracing::warn!(
            target: "vibex_desktop",
            error_code = %error.code,
            "additional desktop runtime shutdown step failed"
        );
    }
}

#[async_trait]
impl DesktopRuntimeFacade for DesktopRuntime {
    fn subscribe(&self) -> DesktopEventReceiver {
        DesktopEventReceiver::new(self.events.subscribe())
    }

    async fn list_sessions(&self, include_archived: bool) -> Result<Vec<AgentSession>, VibexError> {
        self.ensure_accepting_actions()?;
        self.agent.list_sessions(include_archived).await
    }

    async fn fetch_timeline(
        &self,
        request: FetchTimelineRequest,
    ) -> Result<TimelinePage, VibexError> {
        self.ensure_accepting_actions()?;
        self.agent.fetch_timeline(request).await
    }

    async fn shutdown(&self) -> Result<(), VibexError> {
        self.shutdown_inner().await
    }
}

impl Drop for DesktopRuntime {
    fn drop(&mut self) {
        if let Ok(tasks) = self.tasks.get_mut() {
            for task in tasks.drain(..) {
                task.abort();
            }
        }
        if let Ok(lock) = self.home_lock.get_mut() {
            lock.take();
        }
    }
}

async fn reconcile_agent_account_after_runtime_change(
    provider_config: &ProviderConfigService,
    auth_contexts: &AgentAuthContextService,
    agent_id: &AgentId,
    home: Option<&Path>,
    host_env: &shell_env::HostShellEnvSnapshot,
    allow_verify: bool,
) -> bool {
    if !auth_contexts.supports_agent_account(agent_id) {
        return false;
    }
    let agent = match provider_config.list_agents_cached(vibex_core::AgentListRequest {
        include_disabled: true,
    }) {
        Ok(response) => response
            .agents
            .into_iter()
            .find(|entry| entry.id == *agent_id),
        Err(error) => {
            tracing::warn!(
                target: "vibex_desktop",
                agent_id = %agent_id,
                error_code = %error.code,
                "Agent snapshot lookup failed during runtime preference reconciliation"
            );
            return false;
        }
    };
    let Some(agent) = agent.filter(|entry| entry.added && entry.enabled) else {
        return false;
    };
    let mut context = match auth_contexts.ensure_default(agent_id) {
        Ok(context) => context,
        Err(error) => {
            tracing::warn!(
                target: "vibex_desktop",
                agent_id = %agent_id,
                error_code = %error.code,
                "Agent default authentication context lookup failed after runtime change"
            );
            return false;
        }
    };
    let initial_status = context.status;
    let mut changed = false;
    if let Some(home_dir) = home {
        match auth_contexts.apply_tier0_local_discovery_with_home(agent_id, home_dir, host_env) {
            Ok(Some(updated)) => {
                if updated != context {
                    changed = true;
                }
                context = updated;
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(
                    target: "vibex_desktop",
                    agent_id = %agent_id,
                    error_code = %error.code,
                    "Tier-0 local credential reconciliation failed after runtime change"
                );
            }
        }
    }
    if allow_verify
        && agent.installed
        && matches!(
            context.status,
            vibex_core::AgentAuthContextStatus::Unverified
                | vibex_core::AgentAuthContextStatus::Unavailable
        )
    {
        match auth_contexts
            .verify(vibex_core::AgentAuthContextVerifyRequest {
                auth_context_id: context.id.clone(),
                expected_context_revision: context.revision,
                operation_id: None,
            })
            .await
        {
            Ok(_) => return true,
            Err(error) => {
                tracing::warn!(
                    target: "vibex_desktop",
                    agent_id = %agent_id,
                    error_code = %error.code,
                    "Agent authentication verification failed after runtime change"
                );
                return changed || initial_status != context.status;
            }
        }
    }
    if context.status == vibex_core::AgentAuthContextStatus::Authenticated {
        match auth_contexts.refresh_agent_model_catalog(agent_id).await {
            Ok(refreshed) => {
                changed |= refreshed > 0;
            }
            Err(error) => {
                tracing::warn!(
                    target: "vibex_desktop",
                    agent_id = %agent_id,
                    error_code = %error.code,
                    "Agent account model catalog refresh failed after runtime change"
                );
            }
        }
    }
    changed
}

fn collect_eligible_background_quota_agents(
    provider_config: &ProviderConfigService,
    auth_contexts: &AgentAuthContextService,
    only_agents: Option<&BTreeSet<AgentId>>,
) -> Vec<AgentId> {
    let Ok(agent_list) = provider_config.list_agents(vibex_core::AgentListRequest {
        include_disabled: false,
    }) else {
        return Vec::new();
    };
    let mut contexts_by_agent: BTreeMap<String, AgentAuthContext> = BTreeMap::new();
    if let Ok(contexts) = auth_contexts.list() {
        for context in contexts {
            let key = context.agent_id.as_str().to_string();
            let replace = match contexts_by_agent.get(&key) {
                None => true,
                Some(existing) => {
                    let new_auth =
                        context.status == vibex_core::AgentAuthContextStatus::Authenticated;
                    let old_auth =
                        existing.status == vibex_core::AgentAuthContextStatus::Authenticated;
                    (new_auth && !old_auth)
                        || (new_auth == old_auth && context.updated_at_ms > existing.updated_at_ms)
                }
            };
            if replace {
                contexts_by_agent.insert(key, context);
            }
        }
    }
    agent_list
        .agents
        .into_iter()
        .filter(|agent| agent.added && agent.enabled && agent.installed)
        .filter(|agent| only_agents.is_none_or(|allowed| allowed.contains(&agent.id)))
        .filter(|agent| {
            let (status, account_kind) = contexts_by_agent
                .get(agent.id.as_str())
                .map(|ctx| (ctx.status, ctx.account_kind))
                .unwrap_or_else(|| {
                    if agent.id.as_str() == "deepseek-harness" {
                        (
                            vibex_core::AgentAuthContextStatus::Unverified,
                            Some(vibex_core::AgentAccountKind::ApiKey),
                        )
                    } else {
                        (vibex_core::AgentAuthContextStatus::Unverified, None)
                    }
                });
            agent_quota::is_eligible_for_background_quota_probe(&agent.id, status, account_kind)
        })
        .map(|agent| agent.id)
        .collect()
}

/// Backfills `session_side_chats` from any legacy grants and persisted
/// `desktop-ui-state.json` links before side-chat ownership became
/// authoritative in SQLite (or when an older remote client created a side chat
/// against an upgraded host). Best-effort so a corrupt UI state file never
/// blocks runtime boot.
fn reconcile_legacy_side_chats_from_ui_state(db_pool: &DbConnectionPool, ui_state_path: &Path) {
    let pairs: Vec<(VibexSessionId, VibexSessionId)> = if ui_state_path.exists() {
        match vibex_desktop_model::UiStateStore::new(ui_state_path).load_read_only() {
            Ok(loaded) => loaded
                .state
                .session
                .side_chat_sessions
                .iter()
                .filter_map(|(parent_id, side_chat_id)| {
                    let parent = VibexSessionId::parse(parent_id.clone()).ok()?;
                    let side_chat = VibexSessionId::parse(side_chat_id.clone()).ok()?;
                    (parent != side_chat).then_some((parent, side_chat))
                })
                .collect(),
            Err(error) => {
                tracing::warn!(
                    target: "vibex_desktop",
                    %error,
                    "failed to read desktop UI state for legacy side-chat reconciliation"
                );
                Vec::new()
            }
        }
    } else {
        Vec::new()
    };
    match db_pool.open_migrated() {
        Ok(conn) => {
            if let Err(error) = (|| -> VibexResult<()> {
                vibex_db::SessionSideChatRepository::reconcile_from_grants(&conn)?;
                if !pairs.is_empty() {
                    vibex_db::SessionSideChatRepository::reconcile_from_pairs(&conn, &pairs)?;
                }
                Ok(())
            })() {
                tracing::warn!(
                    target: "vibex_desktop",
                    error_code = %error.code,
                    "failed to reconcile legacy side-chat links into database"
                );
            }
        }
        Err(error) => {
            tracing::warn!(
                target: "vibex_desktop",
                error_code = %error.code,
                "failed to open database for legacy side-chat reconciliation"
            );
        }
    }
}

fn build_agent_manager(
    config: &DesktopRuntimeConfig,
    observability: Arc<RuntimeObservability>,
    profile_change_listener: Arc<dyn ProviderProfileChangeListener>,
    terminal_host: Arc<dyn vibex_agent_acp::AcpTerminalHost>,
) -> VibexResult<(AgentManager, ProviderConfigService, Arc<AcpRuntimeClient>)> {
    let db_path = config.database_path.clone();
    let mut manager = AgentManager::new_with_observability(&db_path, observability.clone())?;
    let db_pool = manager.database_pool().clone();
    let bootstrap_config_service = ProviderConfigService::with_pool(db_pool.clone());
    let acp_runtime = Arc::new(AcpRuntimeClient::with_terminal_host_and_observability(
        bootstrap_config_service,
        terminal_host,
        observability,
    ));
    // A saved Profile may launch another adapter, so the command catalogs
    // remembered for it go with the save.
    let command_catalogs = vibex_agent_acp::CommandCatalogCache::default();
    let acp_config_service = ProviderConfigService::with_pool(db_pool)
        .with_profile_change_listener(acp_runtime.clone())
        .with_profile_change_listener(Arc::new(command_catalogs.clone()))
        .with_profile_change_listener(profile_change_listener);
    let acp_provider = Arc::new(
        AcpAgentProvider::with_config_service(acp_runtime.clone(), acp_config_service.clone())
            .with_command_catalogs(command_catalogs),
    );
    for definition in vibex_core::builtin_agent_definitions() {
        if definition.runtime_kind == AgentRuntimeKind::Acp {
            manager.register_runtime(
                acp_runtime.route_key_for_agent(&definition.id),
                acp_provider.clone(),
            )?;
        }
    }
    manager.register_generic_acp_runtime(acp_provider)?;
    Ok((manager, acp_config_service, acp_runtime))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_core::{
        AcpAdapterId, AgentAuthContextStatus, AgentAuthModelCatalogSnapshot,
        AgentAuthModelCatalogStatus, AgentModelDiscoverySource, AgentSessionSafety,
        AgentSessionState, BindingState, NativeStateHomeId, ProviderKind, ProviderOptions,
        ProviderProfileCreateRequest, ProviderProfileDeleteRequest, RuntimeBinding,
        SessionRuntimeConfigState, SessionRuntimeSelection, TerminalStatus, TransportKind,
        WorkspaceMode,
    };
    use vibex_db::{
        AgentAuthContextRepository, AgentAuthModelCatalogRepository, AgentSessionRuntimeRepository,
        SessionRepository,
    };

    /// A row left `Running` by a runtime that died is a ghost: its process is
    /// gone. Restoring every ghost is what put dozens of identical, unusable
    /// shells in one tab strip, and each listing made the pile bigger.
    #[test]
    fn only_the_newest_ghost_terminal_is_restored() {
        let ghost = |title: &str, status: TerminalStatus| TerminalSession {
            id: TerminalId::new(),
            workspace_id: WorkspaceId::new(),
            title: title.to_owned(),
            shell: "/bin/sh".to_owned(),
            cwd: "/tmp".to_owned(),
            rows: 24,
            cols: 80,
            status,
            created_at_ms: 1,
            updated_at_ms: 1,
            closed_at_ms: None,
        };
        // A terminal that is genuinely alive is never a candidate.
        assert!(!terminal_session_should_restore(&ghost(
            "live",
            TerminalStatus::Exited
        )));
        assert!(!terminal_session_should_restore(&ghost(
            "stale",
            TerminalStatus::Stale
        )));
        assert!(terminal_session_should_restore(&ghost(
            "ghost",
            TerminalStatus::Running
        )));
        // Retiring one says `Killed`, which is what stops it coming back.
        let retired = retire_terminal_session(ghost("ghost", TerminalStatus::Running));
        assert_eq!(retired.status, TerminalStatus::Killed);
        assert!(retired.closed_at_ms.is_some());
        assert!(!terminal_session_should_restore(&retired));
        // One workspace brings back one shell, not one per row.
        assert_eq!(TERMINAL_RESTORE_LIMIT, 1);
    }

    #[test]
    fn live_token_usage_overlays_the_persisted_snapshot() {
        let persisted = AgentTokenUsage {
            input_tokens: Some(600),
            output_tokens: Some(400),
            cached_read_tokens: Some(300),
            total_tokens: Some(1_000),
            context_window_used_tokens: Some(1_000),
            context_window_size_tokens: Some(200_000),
            ..AgentTokenUsage::default()
        };
        let live = AgentTokenUsage {
            input_tokens: Some(650),
            context_window_used_tokens: Some(1_100),
            ..AgentTokenUsage::default()
        };

        let merged = merge_token_usage_snapshots(Some(persisted), Some(live)).unwrap();
        assert_eq!(merged.input_tokens, Some(650));
        assert_eq!(merged.output_tokens, Some(400));
        assert_eq!(merged.cached_read_tokens, Some(300));
        assert_eq!(merged.context_window_used_tokens, Some(1_100));
        assert_eq!(merged.context_window_size_tokens, Some(200_000));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn runtime_applies_a_staged_rc_import_before_it_serves() {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path();
        let source_home = base.join(RC_HOME_DIRECTORY);
        std::fs::create_dir_all(&source_home).unwrap();
        {
            let mut connection = open_database(&source_home.join("vibex.db")).unwrap();
            apply_migrations(&mut connection).unwrap();
            WorkspaceRepository::ensure(
                &connection,
                source_home.join("rc-workspace"),
                WorkspaceMode::CurrentCheckout,
            )
            .unwrap();
        }
        let target_home = base.join(RELEASE_STABLE_HOME_DIRECTORY);
        std::fs::create_dir_all(&target_home).unwrap();
        stage_rc_import(&source_home, &target_home).unwrap();
        assert!(rc_import_pending(&target_home));

        let runtime = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(&target_home))
            .await
            .unwrap();
        assert!(!rc_import_pending(&target_home));
        let connection = open_database(&runtime.config.database_path).unwrap();
        let workspaces = WorkspaceRepository::list(&connection).unwrap();
        assert_eq!(workspaces.len(), 1);
        assert!(workspaces[0].1.root_path.ends_with("rc-workspace"));
        runtime.shutdown().await.unwrap();
    }

    #[test]
    fn managed_agent_bootstrap_stays_off_the_runtime_ready_path() {
        let source = include_str!("lib.rs");
        let start = source
            .split_once("    pub async fn start(config: DesktopRuntimeConfig)")
            .and_then(|(_, tail)| tail.split_once("\n    async fn activate("))
            .map(|(body, _)| body)
            .expect("runtime start should remain inspectable");
        let activate = source
            .split_once("    async fn activate(")
            .and_then(|(_, tail)| tail.split_once("\n    fn spawn_agent_bootstrap("))
            .map(|(body, _)| body)
            .expect("runtime activation should remain inspectable");
        let bootstrap = source
            .split_once("    fn spawn_agent_bootstrap(")
            .and_then(|(_, tail)| tail.split_once("\n    fn spawn_event_bridges("))
            .map(|(body, _)| body)
            .expect("background Agent bootstrap should remain inspectable");
        let manager = source
            .split_once("fn build_agent_manager(")
            .and_then(|(_, tail)| tail.split_once("\n#[cfg(test)]"))
            .map(|(body, _)| body)
            .expect("agent manager construction should remain inspectable");
        let provider_consumer = source
            .split_once("    fn spawn_provider_config_consumer(")
            .and_then(|(_, tail)| tail.split_once("\n    pub fn config("))
            .map(|(body, _)| body)
            .expect("Provider mutation consumer should remain inspectable");

        assert!(start.contains("runtime.activate().await?;"));
        assert!(start.contains("runtime.spawn_agent_bootstrap()?;"));
        assert!(
            start.find("runtime.activate().await?;")
                < start.find("runtime.spawn_agent_bootstrap()?;")
        );
        assert!(!activate.contains("refresh_missing().await"));
        assert!(!manager.contains("install_service.install"));
        assert!(bootstrap.contains("install_service.bootstrap_agent_ids()"));
        assert!(bootstrap.contains("install_service.ensure_installed(agent_id.clone())"));
        // A repair can rewrite the Agent's launch identity, so the account
        // catalogue is refreshed before the loop's invalidation is published.
        assert!(bootstrap.contains("refresh_agent_model_catalog(&agent_id)"));
        // Every repaired Agent publishes an invalidation immediately: the
        // selectors must not wait for the whole install/probe inventory.
        let install_loop = bootstrap
            .split_once("for agent_id in agent_ids {")
            .and_then(|(_, tail)| tail.split_once("match provider_config.list_agents("))
            .map(|(loop_body, _)| loop_body)
            .expect("the managed Agent preparation loop should remain inspectable");
        assert!(install_loop.contains("ProviderConfigChangePhase::ProfilesChanged"));
        assert!(install_loop.contains("runtime_option_gateway.publish_provider_invalidation()"));
        assert!(install_loop.contains("refresh_agent_model_catalog(&agent_id)"));
        assert!(!bootstrap.contains("refresh_missing"));
        assert!(bootstrap.contains("agent.added"));
        assert!(bootstrap.contains("agent.enabled"));
        assert!(bootstrap.contains("agent.installed"));
        assert!(bootstrap.contains("auth_contexts.supports_agent_account(&agent.id)"));
        assert!(bootstrap.contains("auth_contexts.ensure_default(&agent.id)"));
        assert!(bootstrap.contains("vibex_core::AgentAuthContextStatus::Unverified"));
        assert!(bootstrap.contains("vibex_core::AgentAuthContextStatus::Unavailable"));
        assert!(
            bootstrap.find("auth_contexts.ensure_default(&agent.id)")
                < bootstrap.find("auth_contexts.refresh_incomplete_model_catalogs().await")
        );
        assert!(
            bootstrap.find("auth_contexts.refresh_incomplete_model_catalogs().await")
                < bootstrap.find("runtime_catalog.probe_missing_enabled_agents().await")
        );
        assert!(bootstrap.contains("refresh_incomplete_model_catalogs().await"));
        assert!(bootstrap.contains("runtime_catalog.probe_missing_enabled_agents().await"));
        assert!(bootstrap.contains("probe_missing_enabled_profile_models().await"));
        assert!(bootstrap.contains("ProviderConfigChangePhase::RuntimeOptionsChanged"));
        assert!(!provider_consumer.contains("refresh_profile"));
        assert!(!provider_consumer.contains("invalidate_profile_snapshot"));
        assert!(provider_consumer.contains("probe_profile_models"));
        assert!(provider_consumer.contains("RuntimeOptionsChanged"));
    }

    #[test]
    fn startup_logs_use_stable_stage_boundaries_and_durations() {
        let source = include_str!("lib.rs");
        assert!(source.contains("vibex-startup: stage-begin stage={stage}"));
        assert!(
            source.contains("stage-end stage={stage} result=success duration_ms={duration_ms}")
        );
        assert!(source.contains("result=failed error_code={} duration_ms={duration_ms}"));
        for stage in [
            "runtime_config_validate",
            "runtime_home_prepare",
            "agent_service_initialize",
            "runtime_activate",
            "worktree_reconcile",
            "runtime_lifecycle_start",
            "runtime_probe_reconcile",
            "remote_gateway_start",
            "remote_connectivity_reconcile",
            "runtime_selection_reconcile",
            "message_submission_reconcile",
        ] {
            assert!(source.contains(stage), "missing startup stage {stage}");
        }
    }

    #[test]
    fn agent_reconciliation_preheats_after_runtime_activation_without_blocking_ready() {
        let source = include_str!("lib.rs");
        let start = source
            .split_once("    async fn start_inner(")
            .and_then(|(_, tail)| tail.split_once("\n    async fn activate("))
            .map(|(body, _)| body)
            .expect("runtime start should remain inspectable");
        let activate = source
            .split_once("    async fn activate_inner(")
            .and_then(|(_, tail)| tail.split_once("\n    fn spawn_startup_reconciliation("))
            .map(|(body, _)| body)
            .expect("blocking runtime activation should remain inspectable");
        let background = source
            .split_once("    fn spawn_startup_reconciliation(")
            .and_then(|(_, tail)| tail.split_once("\n    fn spawn_agent_bootstrap("))
            .map(|(body, _)| body)
            .expect("background startup reconciliation should remain inspectable");

        assert!(start.contains("runtime.activate().await?;"));
        assert!(start.contains("runtime.spawn_startup_reconciliation()"));
        assert!(!activate.contains("runtime_selection.reconcile_on_startup()"));
        assert!(!activate.contains("message_submission.reconcile_on_startup()"));
        assert!(background.contains("tasks.push(tokio::spawn(async move"));
        assert!(background.contains("runtime_selection.reconcile_on_startup()"));
        assert!(background.contains("message_submission.reconcile_on_startup()"));
    }

    #[test]
    fn workspace_browse_roots_default_to_the_runtime_home_and_reject_unsafe_entries() {
        let home = if cfg!(windows) {
            Path::new(r"C:\data")
        } else {
            Path::new("/data")
        };
        let repos = home.join("repos");
        let home_str = home.to_string_lossy().into_owned();
        let repos_str = repos.to_string_lossy().into_owned();
        assert_eq!(
            configured_browse_roots(None, home).unwrap(),
            vec![home.to_path_buf()]
        );
        assert_eq!(
            configured_browse_roots(
                Some(vec![home_str.clone(), repos_str.clone(), home_str.clone(),]),
                home,
            )
            .unwrap(),
            vec![home.to_path_buf(), repos.clone()],
            "entries keep declaration order and collapse duplicates"
        );

        let invalid_entries = [
            "repos".to_string(),
            "./repos".to_string(),
            format!("{home_str}/../etc"),
            format!("{repos_str}/.."),
        ];
        for entry in invalid_entries {
            let error = configured_browse_roots(Some(vec![entry.clone()]), home)
                .expect_err("an unusable browse root must fail the runtime config");
            assert_eq!(error.code, "workspace_browse_root_invalid");
            assert!(
                error
                    .diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.key == "entry" && diagnostic.value == entry)
            );
        }
    }

    #[test]
    fn headless_runtimes_store_provider_secrets_on_the_host() {
        use vibex_config_switch::secrets::ProviderSecretStore;

        if std::env::var_os("VIBEX_PROVIDER_SECRET_STORE").is_some() {
            // The explicit override wins over the deployment-mode default.
            return;
        }
        let mut config = DesktopRuntimeConfig::isolated_test("/tmp/vibex-secret-store-mode-test");
        config.mode = DesktopRuntimeMode::Headless;
        let headless = provider_secret_store_config(&config);
        assert_eq!(headless.store(), ProviderSecretStore::HostFile);
        assert_eq!(headless.root(), Some(config.home_dir.as_path()));

        config.mode = DesktopRuntimeMode::Preview;
        let desktop = provider_secret_store_config(&config);
        assert_eq!(desktop.store(), ProviderSecretStore::OsKeychain);
        assert_eq!(desktop.root(), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn isolated_runtime_uses_one_home_lock_and_releases_it_on_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_test(dir.path());
        let runtime = DesktopRuntime::start(config.clone()).await.unwrap();
        let error = match DesktopRuntime::start(config.clone()).await {
            Ok(_) => panic!("second runtime unexpectedly acquired the same home"),
            Err(error) => error,
        };
        assert_eq!(error.code, "desktop_runtime_home_locked");
        assert!(runtime.workspace().list().unwrap().is_empty());
        runtime.shutdown().await.unwrap();
        let replacement = DesktopRuntime::start(config).await.unwrap();
        replacement.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn home_lock_retry_recovers_when_the_previous_owner_releases_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_test(dir.path());
        // Hold the home lock directly: a real runtime's shutdown can take
        // seconds, which would make this test slow without making it more
        // truthful about the retry it covers.
        let held =
            crate::home_lock::DesktopHomeLock::acquire(dir.path(), &config.application_id).unwrap();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            drop(held);
        });
        let replacement = DesktopRuntime::start_with_home_lock_retry_for(
            config,
            8,
            std::time::Duration::from_millis(50),
        )
        .await
        .expect("a released home lock must be re-acquired");
        replacement.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn home_lock_retry_still_reports_a_live_owner() {
        let dir = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_test(dir.path());
        let runtime = DesktopRuntime::start(config.clone()).await.unwrap();
        let started = Instant::now();
        let error = match DesktopRuntime::start_with_home_lock_retry_for(
            config,
            3,
            std::time::Duration::from_millis(20),
        )
        .await
        {
            Ok(_) => panic!("a live owner must keep the home locked"),
            Err(error) => error,
        };
        assert_eq!(error.code, "desktop_runtime_home_locked");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_authentication_failure_invalidates_only_the_current_account_revision() {
        let home = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_test(home.path());
        let agent_id = vibex_core::AgentId::parse("codex").unwrap();
        ProviderConfigService::new(&config.database_path)
            .update_agent_config(vibex_core::AgentUpdateConfigRequest {
                agent_id: agent_id.clone(),
                added: Some(false),
                enabled: Some(false),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: None,
            })
            .unwrap();
        let runtime = DesktopRuntime::start(config.clone()).await.unwrap();
        let service = runtime.agent().auth_contexts();
        let initial = service.ensure_default(&agent_id).unwrap();
        let now = vibex_core::unix_timestamp_ms();
        let mut conn = open_database(&config.database_path).unwrap();
        let authenticated = AgentAuthContextRepository::compare_and_set(
            &conn,
            &initial.id,
            initial.revision,
            AgentAuthContextStatus::Authenticated,
            None,
            Some("browser-login"),
            Some(now),
            false,
        )
        .unwrap();
        let (_project, workspace) = WorkspaceRepository::ensure(
            &conn,
            home.path().join("workspace"),
            WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let session = AgentSession {
            id: vibex_core::VibexSessionId::new(),
            title: "Authentication failure".to_string(),
            project_id: workspace.project_id.clone(),
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: agent_id.clone(),
            state: AgentSessionState::Idle,
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Acp,
            terminal: None,
        };
        SessionRepository::insert(&conn, &session).unwrap();
        let selection =
            SessionRuntimeSelection::agent_default(agent_id.clone(), authenticated.id.clone());
        let binding = RuntimeBinding {
            binding_id: vibex_core::RuntimeBindingId::new(),
            session_id: session.id.clone(),
            agent_id,
            transport_kind: TransportKind::Acp,
            auth_source: selection.auth_source.clone(),
            auth_source_revision: authenticated.revision,
            adapter_id: AcpAdapterId::parse("codex-acp").unwrap(),
            adapter_version: "test-v1".to_string(),
            adapter_compatibility_identity: "codex-acp@test".to_string(),
            native_session_id: Some("native-test".to_string()),
            native_state_home_id: NativeStateHomeId::new(),
            provider_resume_identity: None,
            process_spawn_fingerprint: "spawn-test".to_string(),
            session_runtime_config_state: SessionRuntimeConfigState::default(),
            capability_snapshot: None,
            restore_compatibility_key: None,
            last_context_sequence: 0,
            last_summary_sequence: 0,
            context_bridge_version: 0,
            activation_generation: 1,
            binding_state: BindingState::Current,
            created_by_switch_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        AgentSessionRuntimeRepository::initialize_runtime_selection(
            &mut conn, &binding, &selection,
        )
        .unwrap();
        AgentAuthModelCatalogRepository::upsert(
            &conn,
            &AgentAuthModelCatalogSnapshot {
                auth_context_id: authenticated.id.clone(),
                auth_context_revision: authenticated.revision,
                runtime_fingerprint: "spawn-test".to_string(),
                discovery_source: AgentModelDiscoverySource::AgentDefault,
                status: AgentAuthModelCatalogStatus::AgentDefaultOnly,
                models: Vec::new(),
                runtime_options_complete: true,
                model_names_complete: true,
                default_reasoning_efforts: Vec::new(),
                default_modes: Vec::new(),
                default_features: Vec::new(),
                last_success_at_ms: Some(now),
                last_attempt_at_ms: now,
                last_error_code: None,
            },
        )
        .unwrap();
        drop(conn);

        let mut changes = service.subscribe_changes();
        assert!(
            service
                .handle_timeline_authentication_required(
                    &session.id,
                    "provider_authentication_required",
                )
                .await
                .unwrap()
        );
        let changed = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                match changes.recv().await {
                    Ok(changed) if changed.auth_context_id == authenticated.id => break changed,
                    Ok(_) => continue,
                    Err(error) => panic!("authentication context change stream closed: {error}"),
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(changed.auth_context_id, authenticated.id);
        let current = service.get(&authenticated.id).unwrap();
        assert_eq!(
            current.status,
            AgentAuthContextStatus::AuthenticationRequired
        );
        assert_eq!(current.revision, authenticated.revision + 1);
        let conn = open_database(&config.database_path).unwrap();
        assert!(
            AgentAuthModelCatalogRepository::get(
                &conn,
                &authenticated.id,
                authenticated.revision,
                "spawn-test",
            )
            .unwrap()
            .is_none()
        );
        drop(conn);
        assert!(
            !service
                .handle_timeline_authentication_required(
                    &session.id,
                    "provider_authentication_required",
                )
                .await
                .unwrap()
        );
        assert_eq!(
            service.get(&authenticated.id).unwrap().revision,
            current.revision
        );

        runtime.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn provider_mutations_publish_only_profile_changes() {
        let home = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_test(home.path());
        let provider_config = ProviderConfigService::new(&config.database_path);
        for agent_id in ["claude", "codex"] {
            provider_config
                .update_agent_config(vibex_core::AgentUpdateConfigRequest {
                    agent_id: vibex_core::AgentId::parse(agent_id).unwrap(),
                    added: Some(false),
                    enabled: Some(false),
                    label_override: None,
                    description_override: None,
                    order_index: None,
                    command: None,
                    env: None,
                    params: None,
                    program_preference: None,
                })
                .unwrap();
        }
        let runtime = DesktopRuntime::start(config).await.unwrap();
        let mut events = runtime.subscribe();
        let profile = runtime
            .management()
            .providers()
            .management()
            .create_profile(ProviderProfileCreateRequest {
                agent_id: Some(vibex_core::AgentId::parse("codex").unwrap()),
                kind: ProviderKind::Codex,
                display_name: "Evented provider".to_string(),
                account_alias: None,
                base_url: None,
                default_model: None,
                small_model: None,
                large_model: None,
                configured_models: Vec::new(),
                reasoning_effort: None,
                sandbox_defaults: None,
                network_defaults: None,
                permission_defaults: None,
                provider_options: Some(ProviderOptions::empty()),
                secret_references: Vec::new(),
            })
            .unwrap();

        let profiles_changed = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let DesktopEvent::ProviderConfigChanged(event) = events.recv().await.unwrap()
                    && event.phase == ProviderConfigChangePhase::ProfilesChanged
                {
                    break event;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            profiles_changed.provider_profile_ids,
            vec![profile.id.clone()]
        );

        let runtime_options_changed =
            tokio::time::timeout(std::time::Duration::from_millis(150), async {
                loop {
                    if let DesktopEvent::ProviderConfigChanged(event) = events.recv().await.unwrap()
                        && event.phase == ProviderConfigChangePhase::RuntimeOptionsChanged
                    {
                        break event;
                    }
                }
            })
            .await;
        assert!(runtime_options_changed.is_err());

        runtime
            .management()
            .providers()
            .management()
            .delete_profile(ProviderProfileDeleteRequest {
                provider_profile_id: profile.id.clone(),
            })
            .unwrap();
        let deleted = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if let DesktopEvent::ProviderConfigChanged(event) = events.recv().await.unwrap()
                    && event.phase == ProviderConfigChangePhase::ProfilesChanged
                {
                    break event;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(deleted.provider_profile_ids, vec![profile.id]);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn switching_agent_program_preference_publishes_profile_and_runtime_option_changes() {
        let home = tempfile::tempdir().unwrap();
        let config = DesktopRuntimeConfig::isolated_test(home.path());
        let opencode = vibex_core::AgentId::parse("opencode").unwrap();
        ProviderConfigService::new(&config.database_path)
            .update_agent_config(vibex_core::AgentUpdateConfigRequest {
                agent_id: opencode.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: Some(vibex_core::AgentProgramPreference::PreferManaged),
            })
            .unwrap();
        let runtime = DesktopRuntime::start(config).await.unwrap();
        let mut events = runtime.subscribe();

        runtime
            .management()
            .providers()
            .management()
            .update_agent_config(vibex_core::AgentUpdateConfigRequest {
                agent_id: opencode,
                added: None,
                enabled: None,
                label_override: None,
                description_override: None,
                order_index: None,
                command: None,
                env: None,
                params: None,
                program_preference: Some(vibex_core::AgentProgramPreference::PreferUser),
            })
            .unwrap();

        let (saw_profiles, saw_runtime_options) =
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                let mut profiles = false;
                let mut runtime_options = false;
                while !(profiles && runtime_options) {
                    if let DesktopEvent::ProviderConfigChanged(event) = events.recv().await.unwrap()
                    {
                        match event.phase {
                            ProviderConfigChangePhase::ProfilesChanged => profiles = true,
                            ProviderConfigChangePhase::RuntimeOptionsChanged => {
                                runtime_options = true;
                            }
                        }
                    }
                }
                (profiles, runtime_options)
            })
            .await
            .unwrap();
        assert!(saw_profiles);
        assert!(saw_runtime_options);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reconcile_agent_account_after_runtime_change_recovers_unavailable_and_respects_logout()
    {
        let dir = tempfile::tempdir().unwrap();
        let runtime_home = dir.path().join("runtime");
        let user_home = dir.path().join("user-home");
        let opencode_data = user_home.join(".local").join("share").join("opencode");
        let opencode_cfg = user_home.join(".config").join("opencode");
        std::fs::create_dir_all(&opencode_data).unwrap();
        std::fs::create_dir_all(&opencode_cfg).unwrap();
        std::fs::write(
            opencode_data.join("auth.json"),
            r#"{"bai":{"type":"api","key":"sk-test-local"}}"#,
        )
        .unwrap();
        std::fs::write(
            opencode_cfg.join("opencode.json"),
            r#"{"model":"bai/deepseek-v4.1-flash"}"#,
        )
        .unwrap();

        let config = DesktopRuntimeConfig::isolated_test(&runtime_home);
        let runtime = DesktopRuntime::start(config.clone()).await.unwrap();
        let provider_config = runtime.providers().service();
        let auth_contexts = runtime.agent().auth_contexts();
        let opencode = vibex_core::AgentId::parse("opencode").unwrap();

        // Point opencode at a missing binary so background catalog discovery
        // fails fast without spawning any real host CLI while Tier-0 recovery
        // still promotes Unavailable -> Authenticated and seeds opencode.json models.
        provider_config
            .update_agent_config(vibex_core::AgentUpdateConfigRequest {
                agent_id: opencode.clone(),
                added: Some(true),
                enabled: Some(true),
                label_override: None,
                description_override: None,
                order_index: None,
                command: Some(vibex_core::AgentCommandConfig {
                    command: dir
                        .path()
                        .join("missing-opencode-binary")
                        .to_string_lossy()
                        .into_owned(),
                    args: vec!["acp".to_string()],
                }),
                env: None,
                params: None,
                program_preference: Some(vibex_core::AgentProgramPreference::CustomCommand),
            })
            .unwrap();

        let initial = auth_contexts.ensure_default(&opencode).unwrap();
        let conn = open_database(&config.database_path).unwrap();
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
        .unwrap();
        drop(conn);

        let host_env = shell_env::HostShellEnvSnapshot {
            source: vibex_core::ShellEnvSource::LoginShell,
            search_paths: Vec::new(),
            vars: BTreeMap::new(),
        };
        let changed = reconcile_agent_account_after_runtime_change(
            &provider_config,
            &auth_contexts,
            &opencode,
            Some(&user_home),
            &host_env,
            false,
        )
        .await;
        assert!(changed);

        let recovered = auth_contexts.get(&unavailable.id).unwrap();
        assert_eq!(recovered.status, AgentAuthContextStatus::Authenticated);
        assert_eq!(recovered.revision, unavailable.revision);

        let conn = open_database(&config.database_path).unwrap();
        let snapshots =
            AgentAuthModelCatalogRepository::list_current(&conn, std::slice::from_ref(&recovered))
                .unwrap();
        let seeded = snapshots
            .first()
            .expect("runtime change reconciliation should seed lightweight models");
        assert!(
            seeded
                .models
                .iter()
                .any(|model| model.model_id == "bai/deepseek-v4.1-flash")
        );

        // Explicit logout (`AuthenticationRequired`) must stay untouched on
        // subsequent runtime-preference changes.
        let logged_out = AgentAuthContextRepository::compare_and_set(
            &conn,
            &recovered.id,
            recovered.revision,
            AgentAuthContextStatus::AuthenticationRequired,
            None,
            None,
            None,
            true,
        )
        .unwrap();
        drop(conn);

        let after_logout = reconcile_agent_account_after_runtime_change(
            &provider_config,
            &auth_contexts,
            &opencode,
            Some(&user_home),
            &host_env,
            false,
        )
        .await;
        assert!(!after_logout);
        assert_eq!(
            auth_contexts.get(&logged_out.id).unwrap().status,
            AgentAuthContextStatus::AuthenticationRequired
        );

        runtime.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desktop_runtime_owns_remote_gateway_listener_lifecycle() {
        let home = tempfile::tempdir().unwrap();
        let mut config = DesktopRuntimeConfig::isolated_test(home.path());
        config.remote_gateway = RemoteGatewayConfig::loopback_enabled("127.0.0.1:0");

        let runtime = DesktopRuntime::start(config).await.unwrap();
        let gateway = runtime.remote().gateway();
        let status = gateway.status();
        assert!(status.running);
        let address = status.bound_addr.unwrap();
        assert!(tokio::net::TcpStream::connect(address).await.is_ok());

        runtime.shutdown().await.unwrap();
        assert!(!gateway.status().running);
        assert!(tokio::net::TcpStream::connect(address).await.is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn terminal_facade_persists_and_lists_composer_sessions() {
        let home = tempfile::tempdir().unwrap();
        let runtime = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(home.path()))
            .await
            .unwrap();
        let connection = open_database(&runtime.config.database_path).unwrap();
        let (_, workspace) =
            WorkspaceRepository::ensure(&connection, home.path(), WorkspaceMode::CurrentCheckout)
                .unwrap();
        let workspace_id = workspace.id;
        let terminal = runtime
            .create_terminal(
                home.path(),
                TerminalCreateRequest {
                    workspace_id: workspace_id.clone(),
                    title: Some("Composer terminal".into()),
                    shell: None,
                    cwd: None,
                    rows: 24,
                    cols: 80,
                },
            )
            .unwrap();
        let listed = runtime.list_terminals(&workspace_id).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, terminal.id);
        assert_eq!(listed[0].title, "Composer terminal");
        let switched = runtime
            .switch_terminal_shell(&TerminalSwitchShellRequest {
                terminal_id: terminal.id.clone(),
                shell: terminal.shell.clone(),
            })
            .unwrap();
        assert_eq!(switched.id, terminal.id);
        assert_eq!(switched.shell, terminal.shell);
        let killed = runtime.kill_terminal(&terminal.id).unwrap();
        assert_eq!(killed.status, TerminalStatus::Killed);
        let listed = runtime.list_terminals(&workspace_id).unwrap();
        assert!(listed.is_empty());
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn terminal_facade_restores_persisted_open_sessions_before_listing_them() {
        let home = tempfile::tempdir().unwrap();
        let runtime = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(home.path()))
            .await
            .unwrap();
        let connection = open_database(&runtime.config.database_path).unwrap();
        let (_, workspace) =
            WorkspaceRepository::ensure(&connection, home.path(), WorkspaceMode::CurrentCheckout)
                .unwrap();
        #[cfg(target_os = "windows")]
        let shell = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
        #[cfg(not(target_os = "windows"))]
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
        let now = vibex_core::unix_timestamp_ms();
        let stored = TerminalSession {
            id: TerminalId::new(),
            workspace_id: workspace.id.clone(),
            title: "Restored Composer terminal".into(),
            shell,
            cwd: home.path().to_string_lossy().into_owned(),
            rows: 18,
            cols: 100,
            status: TerminalStatus::Running,
            created_at_ms: now,
            updated_at_ms: now,
            closed_at_ms: None,
        };
        TerminalSessionRepository::upsert(&connection, &stored).unwrap();

        let listed = runtime.list_terminals(&workspace.id).unwrap();

        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, stored.id);
        assert_eq!(listed[0].status, TerminalStatus::Running);
        assert!(
            runtime
                .terminals()
                .manager()
                .raw_snapshot(&stored.id)
                .is_ok()
        );
        runtime.shutdown().await.unwrap();
    }

    /// A closed terminal session is not given a process back at startup.
    ///
    /// Its link row survives a quit so a restart can offer the same command, but
    /// the page draws the "Agent has exited" placeholder for this state and can
    /// never attach to a PTY. Rebuilding one left a live process behind a closed
    /// row, and the restart then answered "already running" and did nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn restoring_session_terminals_leaves_a_closed_session_without_a_process() {
        let home = tempfile::tempdir().unwrap();
        let runtime = DesktopRuntime::start(DesktopRuntimeConfig::isolated_test(home.path()))
            .await
            .unwrap();
        let connection = open_database(&runtime.config.database_path).unwrap();
        let (project, workspace) = WorkspaceRepository::ensure(
            &connection,
            home.path(),
            vibex_core::WorkspaceMode::CurrentCheckout,
        )
        .unwrap();
        let now = vibex_core::unix_timestamp_ms();
        let session = AgentSession {
            id: vibex_core::VibexSessionId::new(),
            title: "codex tui".to_string(),
            project_id: project.id,
            workspace_id: workspace.id.clone(),
            workspace_root: workspace.root_path.clone(),
            workspace_mode: workspace.mode,
            agent_id: vibex_core::AgentId::parse("codex").unwrap(),
            state: AgentSessionState::Closed,
            safety: vibex_core::AgentSessionSafety::workspace_write_ask_on_risk(),
            created_at_ms: now,
            updated_at_ms: now,
            last_message_at_ms: now,
            archived_at_ms: None,
            deleted_at_ms: None,
            tools: Default::default(),
            transport: vibex_core::SessionTransport::Terminal,
            terminal: None,
        };
        SessionRepository::insert(&connection, &session).unwrap();
        let terminal_id = TerminalId::new();
        vibex_db::SessionTerminalRepository::upsert_with_profile(
            &connection,
            &session.id,
            &terminal_id,
            &workspace.id,
            &["codex".to_string()],
            &session.workspace_root,
            None,
        )
        .unwrap();
        drop(connection);

        let restored = runtime.restore_session_terminals().unwrap();

        assert!(
            restored.is_empty(),
            "a closed session must not be announced as restored"
        );
        assert!(
            runtime
                .terminals()
                .manager()
                .raw_snapshot(&terminal_id)
                .is_err(),
            "a closed session must not get a process nothing can attach to"
        );
        let connection = open_database(&runtime.config.database_path).unwrap();
        assert_eq!(
            SessionRepository::get(&connection, &session.id)
                .unwrap()
                .expect("the row survives the startup")
                .state,
            AgentSessionState::Closed,
            "skipping the restore must not change the session's state"
        );
        runtime.shutdown().await.unwrap();
    }

    /// A paired client tells a desktop it can also sit in front of apart from
    /// a headless server through the gateway's advertised kind, so the two
    /// constructors must never agree.
    #[test]
    fn the_gateway_advertises_whether_it_is_a_desktop_or_a_headless_server() {
        let desktop = DesktopRuntimeConfig::isolated_preview("/tmp/vibex-home");
        assert_eq!(
            desktop.remote_gateway.server_kind,
            vibex_core::RemoteServerKind::Desktop
        );
        let candidate = DesktopRuntimeConfig::isolated_release_candidate("/tmp/vibex-home");
        assert_eq!(
            candidate.remote_gateway.server_kind,
            vibex_core::RemoteServerKind::Desktop
        );

        // The headless constructor reads only process environment and the
        // filesystem; it builds a config without starting anything.
        let headless = DesktopRuntimeConfig::headless_from_environment().expect("headless config");
        assert_eq!(headless.mode, DesktopRuntimeMode::Headless);
        assert_eq!(
            headless.remote_gateway.server_kind,
            vibex_core::RemoteServerKind::Headless
        );
    }

    #[test]
    fn preview_home_and_identity_are_isolated_from_stable() {
        let preview = DesktopRuntimeConfig::isolated_preview("/tmp/vibex-home");
        assert_eq!(preview.application_id, PREVIEW_APP_ID);
        assert!(preview.home_dir.ends_with(PREVIEW_HOME_DIRECTORY));
        assert!(preview.database_path.starts_with(&preview.home_dir));
    }

    #[test]
    fn default_preview_configuration_is_isolated_and_enables_raw_terminal_bytes() {
        let preview = DesktopRuntimeConfig::preview_default().unwrap();
        assert_eq!(preview.mode, DesktopRuntimeMode::Preview);
        assert_eq!(preview.application_id, PREVIEW_APP_ID);
        assert!(preview.home_dir.ends_with(PREVIEW_HOME_DIRECTORY));

        let manager = TerminalManager::with_raw_observation_capacity(
            NATIVE_TERMINAL_RING_CAPACITY,
            NATIVE_TERMINAL_RAW_CAPACITY_BYTES,
        );
        assert_eq!(
            manager.raw_observation_capacity(),
            Some(NATIVE_TERMINAL_RAW_CAPACITY_BYTES)
        );
    }

    #[test]
    fn release_candidate_configuration_is_explicitly_isolated() {
        let rc = DesktopRuntimeConfig::isolated_release_candidate("/tmp/vibex-home");
        assert_eq!(rc.mode, DesktopRuntimeMode::ReleaseCandidate);
        assert_eq!(rc.application_id, RC_APP_ID);
        assert!(rc.home_dir.ends_with(RC_HOME_DIRECTORY));
        assert!(!rc.home_dir.ends_with(PREVIEW_HOME_DIRECTORY));
        assert!(rc.database_path.starts_with(&rc.home_dir));
    }

    #[test]
    fn release_stable_configuration_uses_a_transferred_copy_not_tauri_home() {
        let stable = DesktopRuntimeConfig::isolated_release_stable("/tmp/vibex-home");
        assert_eq!(stable.mode, DesktopRuntimeMode::ReleaseStable);
        assert_eq!(stable.application_id, STABLE_DESKTOP_APP_ID);
        assert!(stable.home_dir.ends_with(RELEASE_STABLE_HOME_DIRECTORY));
        assert!(!stable.home_dir.ends_with(PREVIEW_HOME_DIRECTORY));
        assert!(!stable.home_dir.ends_with(RC_HOME_DIRECTORY));
        assert!(stable.database_path.starts_with(&stable.home_dir));
    }

    #[test]
    fn release_runtime_modes_select_their_exact_update_channel() {
        assert_eq!(
            default_update_channel_for_mode(DesktopRuntimeMode::Preview, "0.1.14"),
            UpdateChannel::Preview
        );
        assert_eq!(
            default_update_channel_for_mode(DesktopRuntimeMode::ReleaseCandidate, "0.1.14"),
            UpdateChannel::Rc
        );
        assert_eq!(
            default_update_channel_for_mode(DesktopRuntimeMode::ReleaseStable, "0.1.14"),
            UpdateChannel::Stable
        );
    }

    #[test]
    fn runtime_configuration_rejects_parent_path_traversal() {
        let mut config = DesktopRuntimeConfig::isolated_test("/tmp/vibex-foundation-home");
        config.database_path = config.home_dir.join("nested/../outside.db");
        let error = config.validate().unwrap_err();
        assert_eq!(error.code, "desktop_runtime_path_traversal");
    }

    #[test]
    fn nightly_version_defaults_stable_mode_to_nightly_channel_only() {
        assert_eq!(
            default_update_channel_for_mode(
                DesktopRuntimeMode::ReleaseStable,
                "0.1.15-nightly.1.20261213"
            ),
            UpdateChannel::Nightly
        );
        assert_eq!(
            default_update_channel_for_mode(DesktopRuntimeMode::ReleaseStable, "0.1.14"),
            UpdateChannel::Stable
        );
        assert_eq!(
            default_update_channel_for_mode(
                DesktopRuntimeMode::Preview,
                "0.1.15-nightly.1.20261213"
            ),
            UpdateChannel::Preview
        );
        assert_eq!(
            default_update_channel_for_mode(
                DesktopRuntimeMode::ReleaseCandidate,
                "0.1.15-nightly.1.20261213"
            ),
            UpdateChannel::Rc
        );
    }

    #[test]
    fn prune_pre_nightly_backups_keeps_three_newest_snapshots() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for name in [
            "pre-nightly-1000-0.1.14",
            "pre-nightly-2000-0.1.14",
            "pre-nightly-3000-0.1.15-nightly.1.20261213",
            "pre-nightly-4000-0.1.15-nightly.2.20261214",
            "unrelated-backup",
        ] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        prune_pre_nightly_backups(root, 3);
        assert!(!root.join("pre-nightly-1000-0.1.14").exists());
        assert!(root.join("pre-nightly-2000-0.1.14").exists());
        assert!(
            root.join("pre-nightly-3000-0.1.15-nightly.1.20261213")
                .exists()
        );
        assert!(
            root.join("pre-nightly-4000-0.1.15-nightly.2.20261214")
                .exists()
        );
        assert!(root.join("unrelated-backup").exists());
    }

    #[test]
    fn model_catalog_redirect_policy_blocks_downgrades_ssrf_and_excess_hops() {
        let public_https = url::Url::parse("https://models.dev/api.json").unwrap();
        let public_cdn = url::Url::parse("https://cdn.models.dev/api.json").unwrap();
        let public_http = url::Url::parse("http://models.dev/api.json").unwrap();
        let local_a = url::Url::parse("http://127.0.0.1:18080/a.json").unwrap();
        let local_b = url::Url::parse("http://127.0.0.1:18080/b.json").unwrap();

        assert!(
            model_catalog_redirect_allowed(std::slice::from_ref(&public_https), &public_cdn)
                .is_ok()
        );
        assert!(model_catalog_redirect_allowed(std::slice::from_ref(&local_a), &local_b).is_ok());

        let five_hops = vec![
            public_https.clone(),
            public_cdn.clone(),
            public_https.clone(),
            public_cdn.clone(),
            public_https.clone(),
        ];
        assert!(model_catalog_redirect_allowed(&five_hops, &public_cdn).is_ok());
        let mut six_hops = five_hops;
        six_hops.push(public_cdn.clone());
        assert!(model_catalog_redirect_allowed(&six_hops, &public_https).is_err());

        // HTTPS -> HTTP downgrade and non-HTTP(S) schemes are blocked.
        assert!(
            model_catalog_redirect_allowed(std::slice::from_ref(&public_https), &public_http)
                .is_err()
        );
        let file_url = url::Url::parse("file:///etc/passwd").unwrap();
        assert!(
            model_catalog_redirect_allowed(std::slice::from_ref(&public_https), &file_url).is_err()
        );

        // Public -> local/private/link-local/CGNAT/unspecified/broadcast/multicast/metadata blocked.
        let prohibited_targets = [
            "http://127.0.0.1:8080/secret",
            "https://127.0.0.1:8443/secret",
            "http://169.254.169.254/latest/meta-data/",
            "https://169.254.169.254/latest/meta-data/",
            "http://[::ffff:127.0.0.1]/secret",
            "https://[::ffff:127.0.0.1]/secret",
            "https://[::ffff:169.254.169.254]/latest/meta-data/",
            "https://10.0.0.1/internal",
            "https://172.16.0.1/internal",
            "https://192.168.1.1/internal",
            "https://100.64.0.1/cgnat",
            "https://0.0.0.0/unspecified",
            "https://255.255.255.255/broadcast",
            "https://224.0.0.1/multicast",
            "https://[::1]/loopback",
            "https://[::]/unspecified",
            "https://[fc00::1]/ula",
            "https://[fe80::1]/link-local",
            "https://[ff02::1]/multicast",
            "https://localhost/secret",
            "https://api.localhost/secret",
            "https://printer.local/secret",
            "https://metadata.google.internal/computeMetadata/v1/",
            "https://metadata.goog/computeMetadata/v1/",
            "https://instance-data/latest/meta-data/",
        ];
        for raw in prohibited_targets {
            let target = url::Url::parse(raw).unwrap();
            assert!(
                model_catalog_redirect_allowed(std::slice::from_ref(&public_https), &target)
                    .is_err(),
                "public HTTPS -> {raw} must be blocked"
            );
            assert!(
                model_catalog_redirect_allowed(std::slice::from_ref(&public_http), &target)
                    .is_err(),
                "public HTTP -> {raw} must be blocked"
            );
        }

        // Local -> public -> local bounce is blocked.
        assert!(
            model_catalog_redirect_allowed(&[local_a.clone(), public_https.clone()], &local_b)
                .is_err()
        );
    }

    #[tokio::test]
    async fn model_catalog_http_client_pools_recovers_from_poison_and_hardens_redirects() {
        use std::sync::atomic::AtomicUsize;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        // 1. Pools across identical `network_proxy::revision()` calls and reuses keep-alive TCP.
        let current_rev = crate::network_proxy::revision();
        let first_client = model_catalog_http_client().expect("init pooled catalog client");
        {
            let cache = MODEL_CATALOG_HTTP_CLIENT_CACHE
                .get()
                .expect("catalog cache initialized");
            let guard = cache.lock().unwrap_or_else(|p| p.into_inner());
            assert_eq!(guard.as_ref().map(|(rev, _)| *rev), Some(current_rev));
        }

        let keepalive_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let keepalive_addr = keepalive_listener.local_addr().unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let accepted_server = Arc::clone(&accepted);
        let keepalive_server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = keepalive_listener.accept().await {
                accepted_server.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 2048];
                for _ in 0..2 {
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    let reply =
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\n{}";
                    if socket.write_all(reply).await.is_err() {
                        break;
                    }
                }
            }
        });

        let keepalive_url = format!("http://{keepalive_addr}/api.json");
        assert_eq!(
            first_client
                .get(&keepalive_url)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "{}"
        );
        let second_client = model_catalog_http_client().expect("reuse pooled catalog client");
        assert_eq!(
            second_client
                .get(&keepalive_url)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            "{}"
        );
        keepalive_server.await.unwrap();
        if crate::network_proxy::revision() == current_rev {
            assert_eq!(
                accepted.load(Ordering::SeqCst),
                1,
                "pooled model_catalog_http_client must reuse TCP keep-alive across identical revisions"
            );
        }

        // 2. Stale revision refreshes to current revision.
        {
            let cache = MODEL_CATALOG_HTTP_CLIENT_CACHE
                .get()
                .expect("catalog cache initialized");
            let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
            *guard = Some((current_rev.wrapping_sub(1), first_client.clone()));
        }
        let refreshed_rev = crate::network_proxy::revision();
        let _ = model_catalog_http_client().expect("refresh stale catalog client");
        {
            let cache = MODEL_CATALOG_HTTP_CLIENT_CACHE
                .get()
                .expect("catalog cache initialized");
            let guard = cache.lock().unwrap_or_else(|p| p.into_inner());
            assert_eq!(guard.as_ref().map(|(rev, _)| *rev), Some(refreshed_rev));
        }

        // 3. Recovers cleanly from a poisoned cache mutex.
        let _ = std::thread::spawn(|| {
            let cache = MODEL_CATALOG_HTTP_CLIENT_CACHE.get_or_init(|| Mutex::new(None));
            let _guard = cache.lock().unwrap_or_else(|p| p.into_inner());
            panic!("intentional model catalog cache poison");
        })
        .join();
        let cache = MODEL_CATALOG_HTTP_CLIENT_CACHE
            .get()
            .expect("catalog cache initialized");
        assert!(cache.is_poisoned());
        let recovered_client = model_catalog_http_client()
            .expect("model_catalog_http_client must recover from poison");

        // 4. Local -> local redirect succeeds, while >5 hops fails.
        let local_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local_addr = local_listener.local_addr().unwrap();
        let local_server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = local_listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let resp = if path == "/old" {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{local_addr}/new\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                } else if path == "/new" {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}"
                        .to_string()
                } else if let Some(step) = path
                    .strip_prefix("/loop/")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{local_addr}/loop/{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        step + 1
                    )
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let body = recovered_client
            .get(format!("http://{local_addr}/old"))
            .send()
            .await
            .expect("local -> local redirect must succeed")
            .text()
            .await
            .unwrap();
        assert_eq!(body, "{}");

        let loop_err = recovered_client
            .get(format!("http://{local_addr}/loop/0"))
            .send()
            .await
            .expect_err(">5 catalog redirects must be blocked");
        assert!(
            loop_err.is_redirect(),
            "expected redirect error, got {loop_err}"
        );
        local_server.abort();

        // 5. Public -> loopback SSRF redirect is blocked before connecting to loopback target.
        let victim_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let victim_addr = victim_listener.local_addr().unwrap();
        let victim_hits = Arc::new(AtomicUsize::new(0));
        let victim_hits_server = Arc::clone(&victim_hits);
        let victim_server = tokio::spawn(async move {
            while victim_listener.accept().await.is_ok() {
                victim_hits_server.fetch_add(1, Ordering::SeqCst);
            }
        });

        let attacker_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let attacker_addr = attacker_listener.local_addr().unwrap();
        let attacker_server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = attacker_listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{victim_addr}/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let public_client = reqwest::Client::builder()
            .no_proxy()
            .resolve("models.dev", attacker_addr)
            .redirect(model_catalog_redirect_policy())
            .build()
            .unwrap();
        let ssrf_err = public_client
            .get(format!(
                "http://models.dev:{}/api.json",
                attacker_addr.port()
            ))
            .send()
            .await
            .expect_err("public -> loopback catalog redirect must be blocked");
        assert!(
            ssrf_err.is_redirect(),
            "expected redirect error, got {ssrf_err}"
        );
        assert_eq!(
            victim_hits.load(Ordering::SeqCst),
            0,
            "blocked SSRF redirect must never connect to loopback target"
        );

        attacker_server.abort();
        victim_server.abort();
    }

    #[test]
    fn decode_pcm16_wav_to_16k_handles_mono_resampled_and_invalid() {
        let pcm_16k: Vec<i16> = vec![0, 500, -500, 1200, -1200, 32767, -32768];
        let wav_16k = vibex_realtime::encode_pcm16_wav(&pcm_16k, 16_000);
        assert_eq!(decode_pcm16_wav_to_16k(&wav_16k), Some(pcm_16k));

        let pcm_48k: Vec<i16> = vec![1_000; 960];
        let wav_48k = vibex_realtime::encode_pcm16_wav(&pcm_48k, 48_000);
        let decoded = decode_pcm16_wav_to_16k(&wav_48k).expect("48kHz WAV should decode");
        assert_eq!(decoded.len(), 320);
        assert_eq!(decoded[0], 1_000);

        assert!(decode_pcm16_wav_to_16k(b"not a wav").is_none());
        assert!(decode_pcm16_wav_to_16k(&[]).is_none());
    }
}
