//! Native subscription account and quota collectors for supported Agents.
//!
//! Each user-visible Agent exposes account and quota telemetry differently
//! (official CLI subcommands, official CLI JSON-RPC servers, official public
//! API-key balance endpoints, local session telemetry, or non-secret local
//! account state). This service adapts to each Agent individually, prefers
//! official CLI interfaces over direct HTTP calls, never extracts or transmits
//! third-party OAuth tokens to private endpoints, caches results briefly in
//! memory, and falls back honestly to local state when live quota telemetry is
//! unavailable.

use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde_json::Value;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader,
};
use tokio::process::Command;
use vibex_core::{
    AgentId, AgentQuotaBalance, AgentQuotaDetailItem, AgentQuotaStatus, AgentQuotaWindow,
    AgentQuotaWindowKind, AgentSubscriptionQuota, AgentSubscriptionQuotaList,
    USER_VISIBLE_AGENT_IDS, builtin_agent_definitions, unix_timestamp_ms,
};

const CACHE_TTL_MS: i64 = 60_000;
const COLLECTOR_TIMEOUT: Duration = Duration::from_secs(18);
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const HTTP_TIMEOUT: Duration = Duration::from_secs(6);
const CLI_TIMEOUT: Duration = Duration::from_secs(4);
const CODEX_APP_SERVER_TIMEOUT: Duration = Duration::from_secs(8);
const ANTIGRAVITY_CLI_TIMEOUT: Duration = Duration::from_secs(15);
const ANTIGRAVITY_ACP_SERVER_TIMEOUT: Duration = Duration::from_secs(14);
const QUOTA_CHILD_REAP_TIMEOUT: Duration = Duration::from_secs(2);
const KEYCHAIN_DENIAL_BACKOFF_MS: i64 = 10 * 60 * 1_000;
const BACKOFF_SCHEDULE_MS: [i64; 3] = [60_000, 5 * 60_000, 15 * 60_000];
const WARMUP_MAX_CONCURRENCY: usize = 4;
const USER_AGENT: &str = "Vibex-Desktop/0.1";
const MAX_QUOTA_HTTP_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_QUOTA_CLI_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_QUOTA_RPC_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ANTIGRAVITY_USAGE_MARKDOWN_BYTES: usize = 256 * 1024;
const MAX_CODEX_SESSION_TAIL_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CODEX_SESSION_JSONL_FILES: usize = 1_024;
const MAX_LOCAL_QUOTA_FILE_BYTES: u64 = 4 * 1024 * 1024;

static QUOTA_HTTP_CLIENT_CACHE: OnceLock<Mutex<Option<(u64, reqwest::Client)>>> = OnceLock::new();

/// Explicit HTTPS-only origin allowlist for read-only vendor quota/balance probes.
///
/// Every direct HTTP quota request must pass [`Self::validate_url`] before
/// sending any credential header, and always uses [`build_http_client`] which
/// disables automatic redirects so `Authorization` headers cannot leak across
/// origins.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReadOnlyVendorProbe {
    pub(crate) allowed_origins: &'static [&'static str],
}

impl ReadOnlyVendorProbe {
    pub(crate) const DEEPSEEK_BALANCE: Self = Self {
        allowed_origins: &["https://api.deepseek.com"],
    };

    pub(crate) fn validate_url(&self, raw_url: &str) -> Result<reqwest::Url, &'static str> {
        let parsed = reqwest::Url::parse(raw_url).map_err(|_| "invalid_probe_url")?;
        if parsed.scheme() != "https" {
            return Err("probe_url_must_be_https");
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err("probe_url_userinfo_forbidden");
        }
        let origin = parsed.origin().ascii_serialization();
        if !self
            .allowed_origins
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&origin))
        {
            return Err("probe_url_origin_not_allowlisted");
        }
        Ok(parsed)
    }
}

/// Ephemeral in-memory credential wrapper used only during a single read-only
/// vendor request. Its `Debug` output is always redacted and its byte buffer
/// is overwritten with zeroes when dropped.
pub(crate) struct TransientSecret {
    inner: String,
}

impl TransientSecret {
    pub(crate) fn new(secret: String) -> Self {
        Self { inner: secret }
    }

    pub(crate) fn expose(&self) -> &str {
        &self.inner
    }
}

impl std::fmt::Debug for TransientSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl Drop for TransientSecret {
    fn drop(&mut self) {
        // SAFETY: overwriting UTF-8 string bytes with ASCII NUL preserves valid UTF-8.
        unsafe {
            for byte in self.inner.as_bytes_mut() {
                std::ptr::write_volatile(byte, 0);
            }
        }
        self.inner.clear();
    }
}

/// Records temporary 10-minute backoffs when an OS keychain/secret lookup is
/// denied or cancelled so background probes never repeatedly prompt the user.
#[derive(Default)]
pub(crate) struct KeychainBackoffTracker {
    blocked_until_ms: Mutex<HashMap<String, i64>>,
}

impl KeychainBackoffTracker {
    #[allow(dead_code)]
    pub(crate) fn record_denial(&self, key: &str, now_ms: i64) {
        let mut guard = self
            .blocked_until_ms
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.insert(
            key.to_string(),
            now_ms.saturating_add(KEYCHAIN_DENIAL_BACKOFF_MS),
        );
    }

    #[allow(dead_code)]
    pub(crate) fn is_blocked(&self, key: &str, now_ms: i64) -> bool {
        let guard = self
            .blocked_until_ms
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(key).copied().is_some_and(|until| now_ms < until)
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct ProbeBackoffEntry {
    consecutive_failures: u32,
    next_allowed_at_ms: i64,
}

impl ProbeBackoffEntry {
    fn record_failure(&mut self, now_ms: i64) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let idx = usize::try_from(self.consecutive_failures.saturating_sub(1))
            .unwrap_or(BACKOFF_SCHEDULE_MS.len() - 1)
            .min(BACKOFF_SCHEDULE_MS.len() - 1);
        self.next_allowed_at_ms = now_ms.saturating_add(BACKOFF_SCHEDULE_MS[idx]);
    }

    fn is_cooling_down(&self, now_ms: i64) -> bool {
        self.consecutive_failures > 0 && now_ms < self.next_allowed_at_ms
    }
}

#[derive(Clone)]
struct QuotaEventPublishers {
    events: tokio::sync::broadcast::Sender<crate::DesktopEvent>,
    remote_gateway: vibex_remote::RemoteGateway,
}

#[derive(Debug, Clone)]
struct CachedQuota {
    snapshot: AgentSubscriptionQuota,
    cached_at_ms: i64,
}

#[derive(Clone, Default)]
pub struct AgentSubscriptionQuotaService {
    cache: Arc<Mutex<HashMap<String, CachedQuota>>>,
    backoff: Arc<Mutex<HashMap<String, ProbeBackoffEntry>>>,
    in_flight_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    limit_notices: Arc<crate::agent_limit_notices::AgentLimitNoticeTracker>,
    publishers: Arc<Mutex<Option<QuotaEventPublishers>>>,
    #[allow(dead_code)]
    keychain_backoff: Arc<KeychainBackoffTracker>,
    managed_installs: Option<Arc<crate::AgentInstallService>>,
    acp_runtime: Option<Arc<vibex_agent_acp::AcpRuntimeClient>>,
}

impl AgentSubscriptionQuotaService {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_managed_installs(managed_installs: Arc<crate::AgentInstallService>) -> Self {
        Self {
            managed_installs: Some(managed_installs),
            ..Self::default()
        }
    }

    /// Attaches the live ACP runtime client so active ACP processes that
    /// support `quota/status` and `quota/status_update` feed directly into the
    /// authoritative quota cache and limit-notice pipeline without spawning new
    /// subprocesses.
    pub fn with_acp_runtime(mut self, acp_runtime: Arc<vibex_agent_acp::AcpRuntimeClient>) -> Self {
        self.acp_runtime = Some(acp_runtime);
        self
    }

    /// Spawns a background task forwarding live ACP `quota/status_update`
    /// broadcasts into [`Self::ingest_live_acp_quota`].
    pub(crate) fn spawn_acp_quota_listener(&self) -> Option<tokio::task::JoinHandle<()>> {
        let acp_runtime = self.acp_runtime.clone()?;
        let service = self.clone();
        let mut rx = acp_runtime.subscribe_quota_updates();
        Some(tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(snapshot) => {
                        service.ingest_live_acp_quota(snapshot);
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }))
    }

    /// Merges a live ACP quota snapshot (`quota/status_update` or
    /// `quota/status`) into the cache and broadcasts updated quota/limit-notice
    /// events to all connected clients.
    pub fn ingest_live_acp_quota(
        &self,
        incoming: AgentSubscriptionQuota,
    ) -> AgentSubscriptionQuota {
        let now_ms = unix_timestamp_ms();
        let agent_key = incoming.agent_id.as_str().to_string();
        let merged = {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let merged = match cache.get(&agent_key) {
                Some(existing) => merge_acp_quota_snapshot(&existing.snapshot, incoming),
                None => incoming,
            };
            cache.insert(
                agent_key.clone(),
                CachedQuota {
                    snapshot: merged.clone(),
                    cached_at_ms: now_ms,
                },
            );
            merged
        };
        if merged.status == AgentQuotaStatus::Available {
            self.backoff
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&agent_key);
        }
        self.publish_snapshot(&merged);
        merged
    }

    /// Attaches the runtime event bus and remote gateway so refreshed quotas
    /// and deduplicated limit notices are pushed proactively to all clients.
    pub(crate) fn attach_event_publishers(
        &self,
        events: tokio::sync::broadcast::Sender<crate::DesktopEvent>,
        remote_gateway: vibex_remote::RemoteGateway,
    ) {
        let mut guard = self
            .publishers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(QuotaEventPublishers {
            events,
            remote_gateway,
        });
    }

    /// Returns the currently cached quota snapshot for `agent_id` without I/O.
    pub fn cached_quota(&self, agent_id: &AgentId) -> Option<(AgentSubscriptionQuota, i64)> {
        let cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache
            .get(agent_id.as_str())
            .cloned()
            .map(|entry| (entry.snapshot, entry.cached_at_ms))
    }

    /// Lists all Agents that currently hold a cached quota snapshot.
    pub fn cached_agent_ids(&self) -> Vec<AgentId> {
        let cache = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache
            .keys()
            .filter_map(|raw| AgentId::parse(raw).ok())
            .collect()
    }

    /// Clears transient probe-failure backoffs (e.g. after host sleep/wake or
    /// network recovery) while keeping user-denied keychain backoff intact.
    pub fn reset_transient_backoffs(&self) -> usize {
        let mut guard = self
            .backoff
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let count = guard.len();
        guard.clear();
        count
    }

    fn lock_for_agent(&self, agent_id: &AgentId) -> Arc<tokio::sync::Mutex<()>> {
        let mut guard = self
            .in_flight_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .entry(agent_id.as_str().to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    fn publish_snapshot(&self, snapshot: &AgentSubscriptionQuota) {
        let notices = self.limit_notices.observe(snapshot);
        let publishers = self
            .publishers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some(publishers) = publishers else {
            return;
        };
        let _ = publishers
            .events
            .send(crate::DesktopEvent::AgentQuotaUpdated(Box::new(
                snapshot.clone(),
            )));
        let _ = publishers
            .remote_gateway
            .publish_agent_quota_updated(snapshot);
        for notice in notices {
            let _ = publishers
                .events
                .send(crate::DesktopEvent::AgentQuotaLimitNotice(notice.clone()));
            let _ = publishers
                .remote_gateway
                .publish_agent_quota_limit_notice(&notice);
        }
    }

    pub async fn get_agent_quota(
        &self,
        agent_id: &AgentId,
        force_refresh: bool,
    ) -> AgentSubscriptionQuota {
        let now_ms = unix_timestamp_ms();
        if !force_refresh {
            let cached = self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(agent_id.as_str())
                .filter(|entry| now_ms.saturating_sub(entry.cached_at_ms) < CACHE_TTL_MS)
                .map(|entry| entry.snapshot.clone());
            if let Some(snapshot) = cached {
                return snapshot;
            }
            let cooling_down = self
                .backoff
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(agent_id.as_str())
                .is_some_and(|entry| entry.is_cooling_down(now_ms));
            if cooling_down
                && let Some(snapshot) = self
                    .cache
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get(agent_id.as_str())
                    .map(|cached| cached.snapshot.clone())
            {
                return snapshot;
            }
        }

        let agent_lock = self.lock_for_agent(agent_id);
        let _single_flight = agent_lock.lock().await;

        let recheck_ms = unix_timestamp_ms();
        if !force_refresh
            && let Some(snapshot) = self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(agent_id.as_str())
                .filter(|entry| recheck_ms.saturating_sub(entry.cached_at_ms) < CACHE_TTL_MS)
                .map(|entry| entry.snapshot.clone())
        {
            return snapshot;
        }

        if let Some(acp_runtime) = self.acp_runtime.as_ref()
            && let Some(live) = acp_runtime.query_agent_quota(agent_id).await
            && live.status == AgentQuotaStatus::Available
        {
            return self.ingest_live_acp_quota(live);
        }

        let snapshot = collect_for_agent(agent_id, self.managed_installs.as_deref()).await;
        let finished_ms = unix_timestamp_ms();
        {
            let mut backoff = self
                .backoff
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if snapshot.status == AgentQuotaStatus::Error {
                backoff
                    .entry(agent_id.as_str().to_string())
                    .or_default()
                    .record_failure(finished_ms);
            } else {
                backoff.remove(agent_id.as_str());
            }
        }
        {
            let mut cache = self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache.insert(
                agent_id.as_str().to_string(),
                CachedQuota {
                    snapshot: snapshot.clone(),
                    cached_at_ms: finished_ms,
                },
            );
        }
        self.publish_snapshot(&snapshot);
        snapshot
    }

    /// Background Tier-1 / Tier-2 warmup for a bounded list of eligible Agents.
    ///
    /// Respects per-Agent single-flight locks, TTL cache, and failure backoff
    /// without ever starting persistent ACP daemons.
    pub async fn warm_subscription_quotas(&self, agent_ids: Vec<AgentId>, force_refresh: bool) {
        use futures_util::stream::{self, StreamExt as _};

        if agent_ids.is_empty() {
            return;
        }
        let service = self.clone();
        stream::iter(agent_ids)
            .map(move |agent_id| {
                let service = service.clone();
                async move {
                    let _ = service.get_agent_quota(&agent_id, force_refresh).await;
                }
            })
            .buffer_unordered(WARMUP_MAX_CONCURRENCY)
            .collect::<Vec<()>>()
            .await;
    }

    pub async fn list_all_quotas(&self, force_refresh: bool) -> AgentSubscriptionQuotaList {
        let mut futures = Vec::with_capacity(USER_VISIBLE_AGENT_IDS.len());
        for raw_id in USER_VISIBLE_AGENT_IDS {
            if let Ok(agent_id) = AgentId::parse(*raw_id) {
                let service = self.clone();
                futures
                    .push(async move { service.get_agent_quota(&agent_id, force_refresh).await });
            }
        }
        let items = futures_util::future::join_all(futures).await;
        AgentSubscriptionQuotaList {
            items,
            fetched_at_ms: unix_timestamp_ms(),
        }
    }
}

/// Anti-wake eligibility guard for background Tier-1/Tier-2 quota probes.
///
/// Skips third-party gateways, unauthenticated contexts, and plain API-key
/// configurations without a public balance endpoint so background refreshes
/// never waste subprocesses or network requests.
pub(crate) fn is_eligible_for_background_quota_probe(
    agent_id: &AgentId,
    auth_status: vibex_core::AgentAuthContextStatus,
    account_kind: Option<vibex_core::AgentAccountKind>,
) -> bool {
    match account_kind {
        Some(vibex_core::AgentAccountKind::Gateway) => false,
        Some(vibex_core::AgentAccountKind::ApiKey) => agent_id.as_str() == "deepseek-harness",
        Some(
            vibex_core::AgentAccountKind::Subscription
            | vibex_core::AgentAccountKind::ExternalCloud,
        ) => true,
        Some(vibex_core::AgentAccountKind::Unknown) | None => {
            auth_status == vibex_core::AgentAuthContextStatus::Authenticated
        }
    }
}

fn merge_acp_quota_snapshot(
    existing: &AgentSubscriptionQuota,
    mut incoming: AgentSubscriptionQuota,
) -> AgentSubscriptionQuota {
    if incoming.account_label.is_none() {
        incoming.account_label = existing.account_label.clone();
    }
    if incoming.plan_label.is_none() {
        incoming.plan_label = existing.plan_label.clone();
    }
    if incoming.auth_mode.is_none() {
        incoming.auth_mode = existing.auth_mode.clone();
    }
    if incoming.status != AgentQuotaStatus::Available
        && existing.status == AgentQuotaStatus::LocalOnly
    {
        incoming.status = existing.status;
        if incoming.details.is_empty() {
            incoming.details = existing.details.clone();
        }
    }
    incoming
}

fn agent_display_label(agent_id: &AgentId) -> String {
    builtin_agent_definitions()
        .into_iter()
        .find(|definition| definition.id == *agent_id)
        .map(|definition| definition.label)
        .unwrap_or_else(|| agent_id.as_str().to_string())
}

fn home_dir() -> Option<PathBuf> {
    let snapshot = crate::shell_env::host_shell_env_snapshot();
    crate::agent_local_account::resolve_user_home(&snapshot).or_else(|| {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
    })
}

fn build_http_client() -> Option<reqwest::Client> {
    let current_revision = crate::network_proxy::revision();
    let cache = QUOTA_HTTP_CLIENT_CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached_revision, client)) = guard.as_ref()
            && *cached_revision == current_revision
        {
            return Some(client.clone());
        }
    }

    let builder =
        crate::network_proxy::async_client_builder().unwrap_or_else(|_| reqwest::Client::builder());
    let client = builder
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .timeout(HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(USER_AGENT)
        .build()
        .ok()?;

    if crate::network_proxy::revision() == current_revision {
        let mut guard = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some((current_revision, client.clone()));
    }
    Some(client)
}

async fn read_bounded_http_body(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, &'static str> {
    if let Some(content_length) = resp.content_length()
        && content_length > max_bytes as u64
    {
        return Err("quota_http_response_too_large");
    }
    let initial_cap = resp
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map(|len| len.min(max_bytes).min(64 * 1024))
        .unwrap_or(0);
    let mut body = Vec::with_capacity(initial_cap);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "quota_http_response_read_failed")?
    {
        if chunk.len() > max_bytes.saturating_sub(body.len()) {
            return Err("quota_http_response_too_large");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn read_bounded_json_response(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Value, &'static str> {
    let body = read_bounded_http_body(resp, max_bytes).await?;
    serde_json::from_slice::<Value>(&body).map_err(|_| "quota_http_response_invalid_json")
}

fn empty_snapshot(
    agent_id: &AgentId,
    status: AgentQuotaStatus,
    source: &str,
    note: Option<String>,
) -> AgentSubscriptionQuota {
    AgentSubscriptionQuota {
        agent_id: agent_id.clone(),
        agent_label: agent_display_label(agent_id),
        status,
        source: source.to_string(),
        account_label: None,
        plan_label: None,
        auth_mode: None,
        windows: Vec::new(),
        balances: Vec::new(),
        details: Vec::new(),
        note,
        fetched_at_ms: unix_timestamp_ms(),
    }
}

async fn collect_for_agent(
    agent_id: &AgentId,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    let Some(home) = home_dir() else {
        return empty_snapshot(
            agent_id,
            AgentQuotaStatus::Unavailable,
            "none",
            Some("Home directory is unavailable".to_string()),
        );
    };

    let result = tokio::time::timeout(
        COLLECTOR_TIMEOUT,
        dispatch_agent_collector(agent_id, &home, managed_installs),
    )
    .await;

    match result {
        Ok(snapshot) => snapshot,
        Err(_) => empty_snapshot(
            agent_id,
            AgentQuotaStatus::Error,
            "timeout",
            Some("Timed out while querying native account quota".to_string()),
        ),
    }
}

async fn dispatch_agent_collector(
    agent_id: &AgentId,
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    match agent_id.as_str() {
        "claude" => collect_claude(agent_id, home, managed_installs).await,
        "codex" => collect_codex(agent_id, home, managed_installs).await,
        "gemini" => collect_gemini(agent_id, home).await,
        "antigravity" => collect_antigravity(agent_id, home, managed_installs).await,
        "copilot" => collect_copilot(agent_id, home).await,
        "cursor" => collect_cursor(agent_id, home, managed_installs).await,
        "grok" => collect_grok(agent_id, home, managed_installs).await,
        "zcode" => collect_zcode(agent_id, home).await,
        "kimi" => collect_kimi(agent_id, home).await,
        "deepseek-harness" => collect_deepseek_harness(agent_id, home).await,
        "hermes" => collect_hermes(agent_id, home).await,
        "cline" => collect_cline(agent_id, home).await,
        "opencode" => collect_opencode(agent_id, home, managed_installs).await,
        "pi" => collect_pi(agent_id, home).await,
        "codebuddy-code" => collect_codebuddy(agent_id, home).await,
        "devin" => collect_devin(agent_id, home, managed_installs).await,
        "qwen-code" => collect_qwen_code(agent_id, home).await,
        "trae" => collect_trae(agent_id, home).await,
        "omp" => collect_pi_family(agent_id, &home.join(".omp/agent"), "OMP").await,
        "kimchi" => collect_pi_family(agent_id, &home.join(".kimchi"), "Kimchi").await,
        "kilo" => collect_kilo(agent_id, home, managed_installs).await,
        "cagent" => collect_cagent(agent_id, home).await,
        "kiro" => collect_kiro(agent_id, home, managed_installs).await,
        "goose" => collect_goose(agent_id, home).await,
        "qoder" => collect_qoder(agent_id, home, false).await,
        "qoder-cn" => collect_qoder(agent_id, home, true).await,
        "factory-droid" => collect_factory_droid(agent_id, home).await,
        _ => empty_snapshot(
            agent_id,
            AgentQuotaStatus::Unavailable,
            "none",
            Some("No native subscription quota adapter is registered for this Agent".to_string()),
        ),
    }
}

fn open_regular_file_no_follow(path: &Path) -> Option<(std::fs::File, std::fs::Metadata)> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(not(unix))]
    {
        let lstat = std::fs::symlink_metadata(path).ok()?;
        if lstat.file_type().is_symlink() || !lstat.file_type().is_file() {
            return None;
        }
    }
    let file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    Some((file, meta))
}

fn read_bounded_regular_text_file(path: &Path, max_bytes: u64) -> Option<String> {
    let (file, meta) = open_regular_file_no_follow(path)?;
    if meta.len() > max_bytes {
        return None;
    }
    let initial_cap = usize::try_from(meta.len().min(64 * 1024)).unwrap_or(0);
    let mut buf = Vec::with_capacity(initial_cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > max_bytes {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn read_json_file(path: &Path) -> Option<Value> {
    let raw = read_text_file(path)?;
    serde_json::from_str(&raw).ok()
}

fn read_text_file(path: &Path) -> Option<String> {
    read_bounded_regular_text_file(path, MAX_LOCAL_QUOTA_FILE_BYTES)
}

fn non_empty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToString::to_string)
}

fn value_as_f64(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    if let Some(number) = value.as_f64() {
        return number.is_finite().then_some(number);
    }
    if let Some(text) = value.as_str() {
        return text.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    }
    None
}

fn parse_timestamp_ms(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(number) = value.as_i64() {
        // Distinguish Unix seconds from Unix milliseconds.
        if number > 10_000_000_000 {
            return Some(number);
        }
        if number > 1_000_000_000 {
            return Some(number.saturating_mul(1_000));
        }
        return None;
    }
    if let Some(number) = value.as_f64()
        && number.is_finite()
        && number > 1_000_000_000.0
    {
        return if number > 10_000_000_000.0 {
            Some(number as i64)
        } else {
            Some((number * 1_000.0) as i64)
        };
    }
    if let Some(text) = value.as_str() {
        let trimmed = text.trim();
        if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
            return Some(dt.timestamp_millis());
        }
        if let Ok(dt) = trimmed.parse::<DateTime<Utc>>() {
            return Some(dt.timestamp_millis());
        }
        if let Ok(num) = trimmed.parse::<i64>() {
            return if num > 10_000_000_000 {
                Some(num)
            } else if num > 1_000_000_000 {
                Some(num.saturating_mul(1_000))
            } else {
                None
            };
        }
    }
    None
}

fn decode_jwt_payload(token: &str) -> Option<Value> {
    let payload_segment = token.split('.').nth(1)?;
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_segment)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload_segment))
        .ok()?;
    serde_json::from_slice(&decoded).ok()
}

fn title_case_plan(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = trimmed.replace(['_', '-'], " ");
    normalized
        .split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => format!(
                    "{}{}",
                    first.to_ascii_uppercase(),
                    chars.as_str().to_ascii_lowercase()
                ),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliLaunchSpec {
    program: String,
    prefix_args: Vec<String>,
    path_entries: Vec<String>,
}

impl CliLaunchSpec {
    fn bare(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            prefix_args: Vec::new(),
            path_entries: Vec::new(),
        }
    }

    fn from_path(path: PathBuf) -> Self {
        let mut path_entries = Vec::new();
        if let Some(parent) = path.parent() {
            path_entries.push(parent.to_string_lossy().into_owned());
        }
        Self {
            program: path.to_string_lossy().into_owned(),
            prefix_args: Vec::new(),
            path_entries,
        }
    }

    fn build_command(&self, args: &[&str]) -> Command {
        let mut cmd = hidden_quota_command(&self.program);
        cmd.args(&self.prefix_args).args(args);
        if !self.path_entries.is_empty() {
            let separator = if cfg!(windows) { ';' } else { ':' };
            let inherited = std::env::var("PATH").unwrap_or_default();
            let mut path = self.path_entries.join(&separator.to_string());
            if !inherited.is_empty() {
                path.push(separator);
                path.push_str(&inherited);
            }
            cmd.env("PATH", path);
        }
        cmd
    }
}

fn hidden_quota_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    vibex_agent_acp::sanitize_inherited_appimage_environment(cmd.as_std_mut());
    vibex_core::process_environment::apply_windows_no_window(cmd.as_std_mut());
    vibex_agent_acp::apply_windows_node_preload_hook_to_command(cmd.as_std_mut());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.as_std_mut().process_group(0);
    }
    let host_env = crate::shell_env::host_shell_env_snapshot();
    if let Some(host_path) = host_env.vars.get("PATH")
        && !host_path.trim().is_empty()
    {
        cmd.env("PATH", host_path);
    }
    cmd
}

struct QuotaChildGuard {
    child: tokio::process::Child,
}

impl QuotaChildGuard {
    fn new(child: tokio::process::Child) -> Self {
        Self { child }
    }

    fn kill_process_group(&self) {
        #[cfg(unix)]
        if let Some(pid) = self.child.id()
            && let Ok(pgid) = libc::pid_t::try_from(pid)
            && pgid > 0
        {
            // SAFETY: `hidden_quota_command` isolates every quota subprocess in
            // its own process group (`process_group(0)`), so `pgid == pid` only
            // signals this subprocess tree while the child remains unreaped.
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }

    async fn kill_and_reap(&mut self) {
        self.kill_process_group();
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(QUOTA_CHILD_REAP_TIMEOUT, self.child.wait()).await;
    }
}

impl Deref for QuotaChildGuard {
    type Target = tokio::process::Child;

    fn deref(&self) -> &Self::Target {
        &self.child
    }
}

impl DerefMut for QuotaChildGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}

impl Drop for QuotaChildGuard {
    fn drop(&mut self) {
        self.kill_process_group();
        let _ = self.child.start_kill();
    }
}

fn spawn_quota_command(mut cmd: Command) -> std::io::Result<QuotaChildGuard> {
    let runtime_handle = tokio::runtime::Handle::try_current().ok();
    vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        let _runtime_guard = runtime_handle.as_ref().map(tokio::runtime::Handle::enter);
        vibex_core::process_environment::attach_parent_death_signal(cmd.as_std_mut());
        cmd.spawn().map(QuotaChildGuard::new)
    })
}

async fn read_bounded_pipe_draining<R>(mut reader: R, max_bytes: usize) -> std::io::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut out = Vec::new();
    let mut scratch = [0u8; 8192];
    loop {
        let n = match reader.read(&mut scratch).await {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        let remaining = max_bytes.saturating_sub(out.len());
        if remaining > 0 {
            let take = n.min(remaining);
            out.extend_from_slice(&scratch[..take]);
        }
    }
    Ok(out)
}

#[derive(Debug, PartialEq, Eq)]
enum BoundedRpcLine {
    Line(String),
    Oversized,
    Eof,
}

async fn read_bounded_draining_rpc_line<R>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<BoundedRpcLine>
where
    R: AsyncBufRead + Unpin,
{
    let mut buf = Vec::new();
    let mut oversized = false;
    loop {
        let available = match reader.fill_buf().await {
            Ok(available) => available,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if available.is_empty() {
            if oversized {
                return Ok(BoundedRpcLine::Oversized);
            }
            if buf.is_empty() {
                return Ok(BoundedRpcLine::Eof);
            }
            return Ok(BoundedRpcLine::Line(
                String::from_utf8_lossy(&buf).into_owned(),
            ));
        }

        let newline_pos = available.iter().position(|&b| b == b'\n');
        if oversized {
            match newline_pos {
                Some(pos) => {
                    reader.consume(pos + 1);
                    return Ok(BoundedRpcLine::Oversized);
                }
                None => {
                    let len = available.len();
                    reader.consume(len);
                    continue;
                }
            }
        }

        match newline_pos {
            Some(pos) => {
                let remaining = max_bytes.saturating_sub(buf.len());
                if pos > remaining {
                    reader.consume(pos + 1);
                    return Ok(BoundedRpcLine::Oversized);
                }
                buf.extend_from_slice(&available[..pos]);
                reader.consume(pos + 1);
                if buf.last() == Some(&b'\r') {
                    buf.pop();
                }
                return Ok(BoundedRpcLine::Line(
                    String::from_utf8_lossy(&buf).into_owned(),
                ));
            }
            None => {
                let remaining = max_bytes.saturating_sub(buf.len());
                if available.len() > remaining {
                    buf = Vec::new();
                    oversized = true;
                } else {
                    buf.extend_from_slice(available);
                }
                let len = available.len();
                reader.consume(len);
            }
        }
    }
}

fn push_capped_utf8(dst: &mut String, chunk: &str, max_bytes: usize) {
    let remaining = max_bytes.saturating_sub(dst.len());
    if remaining == 0 || chunk.is_empty() {
        return;
    }
    if chunk.len() <= remaining {
        dst.push_str(chunk);
        return;
    }
    let mut end = remaining;
    while end > 0 && !chunk.is_char_boundary(end) {
        end -= 1;
    }
    dst.push_str(&chunk[..end]);
}

fn push_unique_cli_spec(candidates: &mut Vec<CliLaunchSpec>, candidate: CliLaunchSpec) {
    if !candidates.iter().any(|existing| {
        existing.program == candidate.program && existing.prefix_args == candidate.prefix_args
    }) {
        candidates.push(candidate);
    }
}

fn executable_name_variants(name: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        if name.to_ascii_lowercase().ends_with(".exe") {
            vec![name.to_string()]
        } else {
            vec![format!("{name}.exe"), name.to_string()]
        }
    }
    #[cfg(not(windows))]
    {
        vec![name.to_string()]
    }
}

fn common_user_bin_dirs(home: &Path, agent_id: Option<&AgentId>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if agent_id.is_some_and(|id| id.as_str() == "antigravity") {
        dirs.push(home.join(".gemini/antigravity-cli/bin"));
        dirs.push(home.join(".gemini/antigravity/bin"));
    }
    dirs.push(home.join(".local/bin"));
    dirs.push(home.join(".npm-global/bin"));
    dirs.push(home.join(".bun/bin"));
    dirs.push(home.join(".volta/bin"));
    dirs.push(home.join(".cargo/bin"));
    #[cfg(unix)]
    {
        dirs.push(PathBuf::from("/usr/local/bin"));
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
    }
    dirs
}

fn cli_launch_candidates(
    agent_id: Option<&AgentId>,
    binary_names: &[&str],
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> Vec<CliLaunchSpec> {
    let mut candidates = Vec::new();
    for &binary in binary_names {
        push_unique_cli_spec(&mut candidates, CliLaunchSpec::bare(binary));
    }
    if let (Some(agent_id), Some(installs)) = (agent_id, managed_installs)
        && let Some(managed) = installs.native_cli_launch(agent_id)
    {
        push_unique_cli_spec(
            &mut candidates,
            CliLaunchSpec {
                program: managed.program,
                prefix_args: managed.arguments,
                path_entries: managed.path_entries,
            },
        );
    }
    for dir in common_user_bin_dirs(home, agent_id) {
        for &binary in binary_names {
            for variant in executable_name_variants(binary) {
                let candidate = dir.join(variant);
                if candidate.is_file() {
                    push_unique_cli_spec(&mut candidates, CliLaunchSpec::from_path(candidate));
                }
            }
        }
    }
    candidates
}

async fn run_cli_spec_output(
    spec: &CliLaunchSpec,
    args: &[&str],
    timeout: Duration,
) -> Option<(bool, String, String)> {
    let mut cmd = spec.build_command(args);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = spawn_quota_command(cmd).ok()?;
    let stdout = child.stdout.take()?;
    let stderr = child.stderr.take()?;

    let collected = tokio::time::timeout(timeout, async {
        let (stdout_res, stderr_res) = tokio::join!(
            read_bounded_pipe_draining(stdout, MAX_QUOTA_CLI_OUTPUT_BYTES),
            read_bounded_pipe_draining(stderr, MAX_QUOTA_CLI_OUTPUT_BYTES),
        );
        let stdout_bytes = stdout_res.ok()?;
        let stderr_bytes = stderr_res.ok()?;
        let status = child.wait().await.ok()?;
        Some((status.success(), stdout_bytes, stderr_bytes))
    })
    .await;

    match collected {
        Ok(Some((success, stdout_bytes, stderr_bytes))) => Some((
            success,
            String::from_utf8_lossy(&stdout_bytes).into_owned(),
            String::from_utf8_lossy(&stderr_bytes).into_owned(),
        )),
        _ => {
            child.kill_and_reap().await;
            None
        }
    }
}

async fn run_cli_candidates_output(
    candidates: &[CliLaunchSpec],
    args: &[&str],
    timeout: Duration,
) -> Option<(bool, String, String)> {
    for candidate in candidates {
        if let Some(output) = run_cli_spec_output(candidate, args, timeout).await {
            return Some(output);
        }
    }
    None
}

async fn run_cli_candidates_capture(
    candidates: &[CliLaunchSpec],
    args: &[&str],
    timeout: Duration,
) -> Option<String> {
    let (success, stdout, _) = run_cli_candidates_output(candidates, args, timeout).await?;
    success.then_some(stdout)
}

fn push_detail(details: &mut Vec<AgentQuotaDetailItem>, label: impl Into<String>, value: String) {
    let label = label.into();
    let trimmed = value.trim();
    if !trimmed.is_empty()
        && !details
            .iter()
            .any(|item| item.label.eq_ignore_ascii_case(&label))
    {
        details.push(AgentQuotaDetailItem {
            label,
            value: trimmed.to_string(),
        });
    }
}

fn push_detail_str(details: &mut Vec<AgentQuotaDetailItem>, label: &str, value: String) {
    push_detail(details, label, value);
}

fn is_file_fresh(path: &Path, max_age: Duration) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return false;
    }
    let Ok(modified) = meta.modified() else {
        return false;
    };
    let Ok(elapsed) = modified.elapsed() else {
        return true;
    };
    elapsed <= max_age
}

// ============================================================================
// 1. Claude Code
// ============================================================================

async fn collect_claude(
    agent_id: &AgentId,
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    let mut claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    let mut cli_logged_in = false;
    let mut cli_auth_method: Option<String> = None;

    // Query official `claude auth status --json` rather than extracting OAuth
    // tokens or calling undocumented Anthropic OAuth endpoints directly.
    let claude_candidates =
        cli_launch_candidates(Some(agent_id), &["claude"], home, managed_installs);
    if let Some((_, stdout, _)) = run_cli_candidates_output(
        &claude_candidates,
        &["auth", "status", "--json"],
        CLI_TIMEOUT,
    )
    .await
        && let Ok(status_json) = serde_json::from_str::<Value>(stdout.trim())
    {
        cli_logged_in = status_json
            .get("loggedIn")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        cli_auth_method = non_empty_str(status_json.get("authMethod"));

        if let Some(dir) = non_empty_str(status_json.get("configDirectory")) {
            claude_dir = PathBuf::from(dir);
        }
        if let Some(email) = non_empty_str(
            status_json
                .get("email")
                .or_else(|| status_json.get("emailAddress")),
        ) {
            snapshot.account_label = Some(email);
        }
        if let Some(plan) = non_empty_str(status_json.get("subscriptionType")) {
            let formatted = title_case_plan(&plan);
            if !formatted.is_empty() {
                snapshot.plan_label = Some(formatted);
            }
        }
        if let Some(org) = non_empty_str(
            status_json
                .get("orgName")
                .or_else(|| status_json.get("organizationName")),
        ) {
            push_detail_str(&mut snapshot.details, "Organization", org);
        }
        if let Some(provider) = non_empty_str(status_json.get("apiProvider")) {
            push_detail_str(
                &mut snapshot.details,
                "API provider",
                title_case_plan(&provider),
            );
        }
        if cli_logged_in {
            snapshot.source = "cli".to_string();
        }
    }

    // Supplement non-secret display metadata from local ~/.claude.json.
    if let Some(root_config) = read_json_file(&home.join(".claude.json"))
        && let Some(oauth_account) = root_config.get("oauthAccount")
    {
        if snapshot.account_label.is_none() {
            snapshot.account_label = non_empty_str(oauth_account.get("emailAddress"))
                .or_else(|| non_empty_str(oauth_account.get("displayName")));
        }
        if let Some(org) = non_empty_str(oauth_account.get("organizationName")) {
            push_detail_str(&mut snapshot.details, "Organization", org);
        }
    }

    // Read only non-secret subscription tier display metadata from local state
    // if present; never read or transmit OAuth access tokens.
    if let Some(creds_json) = read_json_file(&claude_dir.join(".credentials.json"))
        && let Some(oauth_creds) = creds_json.get("claudeAiOauth")
    {
        if snapshot.plan_label.is_none()
            && let Some(sub) = non_empty_str(oauth_creds.get("subscriptionType"))
        {
            let formatted = title_case_plan(&sub);
            if !formatted.is_empty() {
                snapshot.plan_label = Some(formatted);
            }
        }
        if let Some(tier) = non_empty_str(oauth_creds.get("rateLimitTier")) {
            push_detail_str(&mut snapshot.details, "Rate limit tier", tier);
        }
    }

    // Check optional local rate-limit snapshot mirrored by Claude Code's
    // official `statusLine` hook if fresh (last 24 hours).
    for cache_name in ["rate-limit.json", "rate_limits.json"] {
        let cache_path = claude_dir.join(cache_name);
        if is_file_fresh(&cache_path, Duration::from_secs(24 * 3600))
            && let Some(payload) = read_json_file(&cache_path)
        {
            parse_claude_rate_limits_payload(&payload, &mut snapshot);
            if !snapshot.windows.is_empty() {
                snapshot.status = AgentQuotaStatus::Available;
                snapshot.auth_mode = Some("Claude OAuth".to_string());
                snapshot.source = "statusline_cache".to_string();
                snapshot.note = Some("From local Claude Code statusLine telemetry".to_string());
                return snapshot;
            }
        }
    }

    let is_api_key_auth = cli_auth_method
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("api_key") || m.eq_ignore_ascii_case("apikey"));
    if is_api_key_auth {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
        snapshot.note = Some(
            "Using Anthropic API key; subscription quota applies to Claude OAuth sign-in"
                .to_string(),
        );
        return snapshot;
    }

    if cli_logged_in || snapshot.account_label.is_some() {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some(match cli_auth_method.as_deref() {
            Some("oauth_token") | Some("claudeai") | Some("oauth") => "Claude OAuth".to_string(),
            Some(other) => title_case_plan(other),
            None => "Claude OAuth".to_string(),
        });
        snapshot.note = Some(
            "Signed in via Claude CLI; check live limits via /usage inside Claude Code".to_string(),
        );
        return snapshot;
    }

    if std::env::var("ANTHROPIC_API_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
        snapshot.note = Some(
            "Using ANTHROPIC_API_KEY; subscription quota applies to Claude OAuth sign-in"
                .to_string(),
        );
    }

    snapshot
}

fn parse_claude_rate_limits_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    let root = payload.get("rate_limits").unwrap_or(payload);
    let known_windows = [
        ("five_hour", "5h window", Some(5 * 3600)),
        ("seven_day", "7d window", Some(7 * 86400)),
        ("seven_day_sonnet", "7d Sonnet", Some(7 * 86400)),
        ("seven_day_opus", "7d Opus", Some(7 * 86400)),
        ("seven_day_oauth_apps", "7d OAuth apps", Some(7 * 86400)),
    ];

    for (key, label, duration_secs) in known_windows {
        let Some(bucket) = root.get(key).filter(|v| v.is_object()) else {
            continue;
        };
        let Some(used_pct) = value_as_f64(
            bucket
                .get("used_percentage")
                .or_else(|| bucket.get("utilization")),
        ) else {
            continue;
        };
        let mut window = AgentQuotaWindow::from_used_percent(
            key,
            label,
            AgentQuotaWindowKind::RollingWindow,
            used_pct,
        );
        window.window_seconds = duration_secs;
        window.resets_at_ms = parse_timestamp_ms(bucket.get("resets_at"));
        snapshot.windows.push(window);
    }

    if let Some(extra) = root.get("extra_usage").filter(|v| v.is_object()) {
        let is_enabled = extra
            .get("is_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if is_enabled {
            let used = value_as_f64(extra.get("used_credits")).map(|v| v / 100.0);
            let limit = value_as_f64(extra.get("monthly_limit")).map(|v| v / 100.0);
            let currency =
                non_empty_str(extra.get("currency")).unwrap_or_else(|| "USD".to_string());
            if let Some(used_val) = used {
                let remaining = limit.map(|l| (l - used_val).max(0.0)).unwrap_or(0.0);
                snapshot.balances.push(AgentQuotaBalance {
                    label: "Extra usage".to_string(),
                    currency,
                    total: remaining,
                    granted: None,
                    topped_up: None,
                    used: Some(used_val),
                    limit,
                });
            }
            if let Some(util) = value_as_f64(
                extra
                    .get("used_percentage")
                    .or_else(|| extra.get("utilization")),
            ) {
                snapshot.windows.push(AgentQuotaWindow::from_used_percent(
                    "extra_usage",
                    "Monthly extra usage",
                    AgentQuotaWindowKind::BillingCycle,
                    util,
                ));
            }
        }
    }
}

// ============================================================================
// 2. Codex CLI
// ============================================================================

async fn collect_codex(
    agent_id: &AgentId,
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    let codex_home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    let codex_candidates =
        cli_launch_candidates(Some(agent_id), &["codex"], home, managed_installs);

    // 1. Prefer official `codex app-server` JSON-RPC (`account/read` and
    //    `account/rateLimits/read`) so Codex CLI itself handles auth & quota
    //    without extracting OAuth tokens or calling private ChatGPT endpoints.
    if let Some(rpc_result) = query_codex_app_server_quota(&codex_candidates).await {
        let mut saw_account = false;
        if let Some(account_res) = rpc_result.account.as_ref() {
            saw_account = parse_codex_app_server_account(account_res, &mut snapshot);
        }
        if let Some(rate_limits_res) = rpc_result.rate_limits.as_ref() {
            parse_codex_app_server_rate_limits(rate_limits_res, &mut snapshot);
            if !snapshot.windows.is_empty() || !snapshot.balances.is_empty() {
                if snapshot.auth_mode.is_none() {
                    snapshot.auth_mode = Some("ChatGPT OAuth".to_string());
                }
                snapshot.status = AgentQuotaStatus::Available;
                snapshot.source = "cli_app_server".to_string();
                snapshot.note = None;
                return snapshot;
            }
        }
        if saw_account && snapshot.status == AgentQuotaStatus::ApiKeyOnly {
            return snapshot;
        }
    }

    // 2. Supplement non-secret local account metadata from auth.json if present.
    if let Some(auth) = read_json_file(&codex_home.join("auth.json")) {
        let auth_mode_raw = non_empty_str(auth.get("auth_mode"));
        let tokens = auth.get("tokens");
        let id_token = non_empty_str(tokens.and_then(|v| v.get("id_token")));
        if let Some(jwt) = id_token.as_deref().and_then(decode_jwt_payload) {
            if snapshot.account_label.is_none() {
                snapshot.account_label = non_empty_str(jwt.get("email"));
            }
            if snapshot.plan_label.is_none()
                && let Some(plan) = non_empty_str(
                    jwt.get("https://api.openai.com/auth")
                        .and_then(|v| v.get("chatgpt_plan_type")),
                )
            {
                snapshot.plan_label = Some(title_case_plan(&plan));
            }
        }

        if auth_mode_raw.as_deref() == Some("apikey")
            || (tokens.is_none() && non_empty_str(auth.get("OPENAI_API_KEY")).is_some())
        {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.note = Some("Configured with an OpenAI API key".to_string());
            return snapshot;
        }
        if tokens.is_some() || snapshot.account_label.is_some() {
            snapshot.auth_mode = Some("ChatGPT OAuth".to_string());
            if snapshot.status == AgentQuotaStatus::Unauthenticated {
                snapshot.status = AgentQuotaStatus::LocalOnly;
            }
        }
    }

    // 3. Fallback: inspect newest local Codex rollout session log for recent rate_limits event.
    if let Some(rate_limits) = find_latest_codex_session_rate_limits(&codex_home.join("sessions")) {
        parse_codex_session_rate_limits(&rate_limits, &mut snapshot);
        if !snapshot.windows.is_empty() || !snapshot.balances.is_empty() {
            if snapshot.auth_mode.is_none() {
                snapshot.auth_mode = Some("ChatGPT OAuth".to_string());
            }
            snapshot.status = AgentQuotaStatus::Available;
            snapshot.source = "session_log".to_string();
            snapshot.note = Some("From latest local Codex session telemetry".to_string());
            return snapshot;
        }
    }

    // 4. Fallback: check `codex login status` CLI output or OPENAI_API_KEY env.
    if snapshot.status == AgentQuotaStatus::Unauthenticated
        && let Some((success, stdout, stderr)) =
            run_cli_candidates_output(&codex_candidates, &["login", "status"], CLI_TIMEOUT).await
    {
        let combined = format!("{stdout}\n{stderr}");
        let lower = combined.to_ascii_lowercase();
        if success && lower.contains("logged in") {
            if lower.contains("api key") {
                snapshot.status = AgentQuotaStatus::ApiKeyOnly;
                snapshot.auth_mode = Some("API Key".to_string());
                snapshot.source = "cli".to_string();
                snapshot.note = Some("Configured with an OpenAI API key".to_string());
                return snapshot;
            }
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("ChatGPT OAuth".to_string());
            snapshot.source = "cli".to_string();
        }
    }

    if snapshot.status == AgentQuotaStatus::Unauthenticated
        && std::env::var("OPENAI_API_KEY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
        snapshot.note =
            Some("Using OPENAI_API_KEY; subscription windows apply to ChatGPT OAuth".to_string());
        return snapshot;
    }

    if snapshot.status == AgentQuotaStatus::LocalOnly && snapshot.note.is_none() {
        snapshot.note = Some(
            "Signed in locally; Codex app-server did not return active rate limits".to_string(),
        );
    }
    snapshot
}

struct CodexAppServerQuota {
    account: Option<Value>,
    rate_limits: Option<Value>,
}

async fn query_codex_app_server_quota(candidates: &[CliLaunchSpec]) -> Option<CodexAppServerQuota> {
    tokio::time::timeout(CODEX_APP_SERVER_TIMEOUT, async {
        let mut child = None;
        for spec in candidates {
            let mut cmd = spec.build_command(&["app-server"]);
            cmd.stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            if let Ok(spawned) = spawn_quota_command(cmd) {
                child = Some(spawned);
                break;
            }
        }
        let mut child = child?;

        let mut stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let mut stdout_reader = BufReader::new(stdout);

        let init_req = serde_json::json!({
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": {
                    "name": "vibex-quota",
                    "version": "0.1.0"
                }
            }
        });
        stdin
            .write_all(format!("{init_req}\n").as_bytes())
            .await
            .ok()?;
        stdin.flush().await.ok()?;

        // Wait for initialize response (id == 1).
        loop {
            let line =
                match read_bounded_draining_rpc_line(&mut stdout_reader, MAX_QUOTA_RPC_LINE_BYTES)
                    .await
                {
                    Ok(BoundedRpcLine::Line(line)) => line,
                    Ok(BoundedRpcLine::Oversized) => continue,
                    Ok(BoundedRpcLine::Eof) | Err(_) => return None,
                };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg.get("id").and_then(Value::as_i64) == Some(1) {
                if msg.get("error").is_some() {
                    return None;
                }
                break;
            }
        }

        let requests = concat!(
            "{\"method\":\"initialized\"}\n",
            "{\"id\":2,\"method\":\"account/read\",\"params\":{}}\n",
            "{\"id\":3,\"method\":\"account/rateLimits/read\",\"params\":{}}\n"
        );
        stdin.write_all(requests.as_bytes()).await.ok()?;
        stdin.flush().await.ok()?;

        let mut account_res = None;
        let mut rate_limits_res = None;
        let mut saw_account_reply = false;
        let mut saw_rate_limits_reply = false;

        while !(saw_account_reply && saw_rate_limits_reply) {
            let line =
                match read_bounded_draining_rpc_line(&mut stdout_reader, MAX_QUOTA_RPC_LINE_BYTES)
                    .await
                {
                    Ok(BoundedRpcLine::Line(line)) => line,
                    Ok(BoundedRpcLine::Oversized) => continue,
                    Ok(BoundedRpcLine::Eof) => break,
                    Err(_) => return None,
                };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            match msg.get("id").and_then(Value::as_i64) {
                Some(2) => {
                    saw_account_reply = true;
                    account_res = msg.get("result").cloned();
                }
                Some(3) => {
                    saw_rate_limits_reply = true;
                    rate_limits_res = msg.get("result").cloned();
                }
                _ => {}
            }
        }

        drop(stdin);
        child.kill_and_reap().await;
        Some(CodexAppServerQuota {
            account: account_res,
            rate_limits: rate_limits_res,
        })
    })
    .await
    .ok()
    .flatten()
}

fn parse_codex_app_server_account(result: &Value, snapshot: &mut AgentSubscriptionQuota) -> bool {
    let Some(account) = result.get("account").filter(|v| v.is_object()) else {
        return false;
    };
    let account_type = non_empty_str(account.get("type")).unwrap_or_default();
    match account_type.as_str() {
        "chatgpt" => {
            snapshot.auth_mode = Some("ChatGPT OAuth".to_string());
            snapshot.account_label = non_empty_str(account.get("email"));
            if let Some(plan) = non_empty_str(account.get("planType")) {
                snapshot.plan_label = Some(title_case_plan(&plan));
            }
            if let Some(ws) = non_empty_str(account.get("workspaceName")) {
                push_detail_str(&mut snapshot.details, "Workspace", ws);
            }
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.source = "cli_app_server".to_string();
            true
        }
        "apiKey" => {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.source = "cli_app_server".to_string();
            snapshot.note = Some(
                "Configured with an OpenAI API key; rate-limit windows apply to ChatGPT sign-in"
                    .to_string(),
            );
            true
        }
        "amazonBedrock" | "gcp" => {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some(title_case_plan(&account_type));
            snapshot.source = "cli_app_server".to_string();
            true
        }
        _ => false,
    }
}

fn parse_codex_app_server_rate_limits(result: &Value, snapshot: &mut AgentSubscriptionQuota) {
    let parse_window = |obj: &Value, id: &str, default_label: &str| -> Option<AgentQuotaWindow> {
        let used = value_as_f64(obj.get("usedPercent").or_else(|| obj.get("used_percent")))?;
        let mins = obj
            .get("windowDurationMins")
            .or_else(|| obj.get("window_minutes"))
            .and_then(Value::as_u64);
        let label = match mins {
            Some(300) => "5h window".to_string(),
            Some(10080) => "7d window".to_string(),
            Some(m) if m >= 1440 => format!("{}d window", m / 1440),
            Some(m) if m >= 60 => format!("{}h window", m / 60),
            _ => default_label.to_string(),
        };
        let mut window = AgentQuotaWindow::from_used_percent(
            id,
            label,
            AgentQuotaWindowKind::RollingWindow,
            used,
        );
        window.window_seconds = mins.map(|m| m.saturating_mul(60));
        window.resets_at_ms =
            parse_timestamp_ms(obj.get("resetsAt").or_else(|| obj.get("resets_at")));
        Some(window)
    };

    if let Some(rl) = result.get("rateLimits").filter(|v| v.is_object()) {
        if snapshot.plan_label.is_none()
            && let Some(plan) = non_empty_str(rl.get("planType").or_else(|| rl.get("plan_type")))
        {
            snapshot.plan_label = Some(title_case_plan(&plan));
        }
        if let Some(primary) = rl.get("primary").filter(|v| v.is_object())
            && let Some(window) = parse_window(primary, "primary", "5h window")
        {
            snapshot.windows.push(window);
        }
        if let Some(secondary) = rl.get("secondary").filter(|v| v.is_object())
            && let Some(window) = parse_window(secondary, "secondary", "7d window")
        {
            snapshot.windows.push(window);
        }
        if let Some(credits) = rl.get("credits").filter(|v| v.is_object()) {
            let unlimited = credits
                .get("unlimited")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if unlimited {
                push_detail_str(&mut snapshot.details, "Credits", "Unlimited".to_string());
            } else if let Some(balance) = value_as_f64(credits.get("balance")) {
                snapshot.balances.push(AgentQuotaBalance {
                    label: "Credits".to_string(),
                    currency: "USD".to_string(),
                    total: balance,
                    granted: None,
                    topped_up: None,
                    used: None,
                    limit: None,
                });
            }
        }
    }

    // Surface extra model-specific limit buckets (e.g. code review) when distinct.
    if let Some(by_id) = result.get("rateLimitsByLimitId").and_then(Value::as_object) {
        for (limit_id, bucket) in by_id {
            if limit_id.eq_ignore_ascii_case("codex") || !bucket.is_object() {
                continue;
            }
            let prefix =
                non_empty_str(bucket.get("limitName")).unwrap_or_else(|| title_case_plan(limit_id));
            if let Some(primary) = bucket.get("primary").filter(|v| v.is_object())
                && let Some(mut window) =
                    parse_window(primary, &format!("{limit_id}_primary"), "Primary")
            {
                window.label = format!("{prefix} · {}", window.label);
                snapshot.windows.push(window);
            }
        }
    }
}

fn read_codex_session_tail(path: &Path, max_tail_bytes: u64) -> Option<String> {
    let (mut file, meta) = open_regular_file_no_follow(path)?;
    let file_len = meta.len();
    let offset = file_len.saturating_sub(max_tail_bytes);
    if offset > 0 {
        file.seek(SeekFrom::Start(offset)).ok()?;
    }
    let to_read = file_len.saturating_sub(offset);
    let initial_cap = usize::try_from(to_read.min(64 * 1024)).unwrap_or(0);
    let mut buf = Vec::with_capacity(initial_cap);
    file.take(to_read).read_to_end(&mut buf).ok()?;

    let slice = if offset > 0 {
        let newline_pos = buf.iter().position(|&byte| byte == b'\n')?;
        &buf[newline_pos + 1..]
    } else {
        buf.as_slice()
    };
    Some(String::from_utf8_lossy(slice).into_owned())
}

fn find_latest_codex_session_rate_limits(sessions_dir: &Path) -> Option<Value> {
    let dir_meta = std::fs::symlink_metadata(sessions_dir).ok()?;
    if dir_meta.file_type().is_symlink() || !dir_meta.file_type().is_dir() {
        return None;
    }
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    collect_jsonl_files(sessions_dir, 4, &mut files);
    files.sort_by_key(|a| std::cmp::Reverse(a.0));

    for (_, path) in files.into_iter().take(5) {
        let Some(content) = read_codex_session_tail(&path, MAX_CODEX_SESSION_TAIL_BYTES) else {
            continue;
        };
        for line in content.lines().rev() {
            if !line.contains("rate_limits") {
                continue;
            }
            let Ok(entry) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if let Some(rl) = entry
                .get("payload")
                .and_then(|p| p.get("rate_limits"))
                .filter(|v| v.is_object())
            {
                return Some(rl.clone());
            }
        }
    }
    None
}

fn collect_jsonl_files(dir: &Path, depth: usize, out: &mut Vec<(std::time::SystemTime, PathBuf)>) {
    if depth == 0 || out.len() >= MAX_CODEX_SESSION_JSONL_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_CODEX_SESSION_JSONL_FILES {
            break;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            collect_jsonl_files(&path, depth - 1, out);
        } else if file_type.is_file()
            && path.extension().and_then(|e| e.to_str()) == Some("jsonl")
            && let Ok(meta) = std::fs::symlink_metadata(&path)
            && !meta.file_type().is_symlink()
            && meta.file_type().is_file()
            && let Ok(modified) = meta.modified()
        {
            out.push((modified, path));
        }
    }
}

fn parse_codex_session_rate_limits(rl: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(plan) = non_empty_str(rl.get("plan_type")) {
        snapshot.plan_label = Some(title_case_plan(&plan));
    }
    for (key, default_label) in [("primary", "5h window"), ("secondary", "7d window")] {
        let Some(obj) = rl.get(key).filter(|v| v.is_object()) else {
            continue;
        };
        let Some(used) = value_as_f64(obj.get("used_percent")) else {
            continue;
        };
        let mins = obj.get("window_minutes").and_then(Value::as_u64);
        let label = match mins {
            Some(300) => "5h window".to_string(),
            Some(10080) => "7d window".to_string(),
            Some(m) if m >= 1440 => format!("{}d window", m / 1440),
            Some(m) if m >= 60 => format!("{}h window", m / 60),
            _ => default_label.to_string(),
        };
        let mut window = AgentQuotaWindow::from_used_percent(
            key,
            label,
            AgentQuotaWindowKind::RollingWindow,
            used,
        );
        window.window_seconds = mins.map(|m| m.saturating_mul(60));
        window.resets_at_ms = parse_timestamp_ms(obj.get("resets_at"));
        snapshot.windows.push(window);
    }
    if let Some(credits) = rl.get("credits").filter(|v| v.is_object())
        && let Some(balance) = value_as_f64(credits.get("balance"))
    {
        snapshot.balances.push(AgentQuotaBalance {
            label: "Credits".to_string(),
            currency: "USD".to_string(),
            total: balance,
            granted: None,
            topped_up: None,
            used: None,
            limit: None,
        });
    }
}

// ============================================================================
// 3. Gemini CLI & 4. Antigravity
// ============================================================================

async fn collect_gemini(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let gemini_dir = home.join(".gemini");
    let accounts = read_json_file(&gemini_dir.join("google_accounts.json"));
    let oauth_creds_path = gemini_dir.join("oauth_creds.json");
    let oauth_creds = read_json_file(&oauth_creds_path);
    let settings = read_json_file(&gemini_dir.join("settings.json"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );
    snapshot.account_label = non_empty_str(accounts.as_ref().and_then(|v| v.get("active")));

    if let Some(id_token) = non_empty_str(oauth_creds.as_ref().and_then(|v| v.get("id_token")))
        && snapshot.account_label.is_none()
        && let Some(jwt) = decode_jwt_payload(&id_token)
    {
        snapshot.account_label = non_empty_str(jwt.get("email"));
    }

    if let Some(model) = non_empty_str(
        settings
            .as_ref()
            .and_then(|v| v.get("model"))
            .and_then(|m| m.get("name").or(Some(m))),
    ) {
        push_detail_str(&mut snapshot.details, "Default model", model);
    }

    let has_oauth = oauth_creds_path.is_file() || snapshot.account_label.is_some();

    if has_oauth {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some("Google OAuth".to_string());
        snapshot.note = Some(
            "Signed in with Google OAuth; Gemini CLI does not expose a non-interactive quota command"
                .to_string(),
        );
        return snapshot;
    }

    if std::env::var("GEMINI_API_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
        snapshot.note =
            Some("Using GEMINI_API_KEY; quota windows apply to Google OAuth login".to_string());
    }

    snapshot
}

async fn collect_antigravity(
    agent_id: &AgentId,
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    let acp_token = read_json_file(&home.join(".gemini/antigravity-acp/acp_token.json"));
    let acp_business_token =
        read_json_file(&home.join(".gemini/antigravity-acp/acp_business_token.json"));
    let acp_settings = read_json_file(&home.join(".gemini/antigravity-acp/settings.json"));
    let cli_acp_auth_state =
        read_json_file(&home.join(".gemini/antigravity-cli/cache/acp-auth-state.json"));
    let acp_auth_type = non_empty_str(
        acp_settings
            .as_ref()
            .and_then(|v| v.get("auth"))
            .and_then(|v| v.get("type")),
    )
    .or_else(|| {
        non_empty_str(
            cli_acp_auth_state
                .as_ref()
                .and_then(|v| v.get("methodId").or_else(|| v.get("authMethod"))),
        )
    });
    let onboarding = read_json_file(&home.join(".gemini/antigravity-cli/cache/onboarding.json"));
    let google_accounts = read_json_file(&home.join(".gemini/google_accounts.json"));
    let google_active_email = non_empty_str(google_accounts.as_ref().and_then(|v| v.get("active")));
    let has_cli_credential_scope = home
        .join(".config/antigravity/credential-user-scope")
        .is_file();

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    let has_acp_oauth_login = acp_token.is_some()
        || acp_business_token.is_some()
        || matches!(
            acp_auth_type.as_deref(),
            Some("oauth-personal" | "oauth-business" | "agent-platform")
        );
    let has_cli_login = has_cli_credential_scope
        || cli_acp_auth_state.is_some()
        || onboarding
            .as_ref()
            .and_then(|v| v.get("onboardingComplete"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

    if let Some(pid) =
        non_empty_str(acp_token.as_ref().and_then(|v| v.get("project_id"))).or_else(|| {
            non_empty_str(
                acp_business_token
                    .as_ref()
                    .and_then(|v| v.get("project_id")),
            )
        })
    {
        push_detail(&mut snapshot.details, "Project", pid);
    }

    // 1. Prefer Vibex's managed Antigravity runtime.
    //    - Unified 1.5.x managed binaries (`antigravity` / `agy`) expose a
    //      direct `usage --json` subcommand that returns structured quota
    //      buckets without creating throwaway ACP conversations.
    //    - Legacy `agy_acp_server` (`<= 1.5.2`), or a unified binary whose
    //      `usage --json` returned no buckets, falls back to ACP `/usage`.
    let mut ran_acp_server = false;
    let mut ran_managed_cli_program: Option<String> = None;
    if (has_acp_oauth_login || has_cli_login)
        && let Some(command) =
            managed_installs.and_then(|installs| installs.managed_acp_command(agent_id))
    {
        if is_unified_antigravity_cli_command(&command.command) {
            let spec = CliLaunchSpec::from_path(PathBuf::from(&command.command));
            if let Some((true, raw, _)) =
                run_cli_spec_output(&spec, &["usage", "--json"], ANTIGRAVITY_CLI_TIMEOUT).await
            {
                ran_managed_cli_program = Some(command.command.clone());
                if let Ok(payload) = serde_json::from_str::<Value>(&raw) {
                    parse_antigravity_cli_quota_payload(&payload, &mut snapshot);
                }
                if !snapshot.windows.is_empty() {
                    let (log_email, log_auth_method) = read_antigravity_cli_log_account(home);
                    snapshot.account_label = log_email.or(google_active_email);
                    snapshot.auth_mode = Some(
                        acp_auth_type
                            .as_deref()
                            .map(format_antigravity_acp_auth_mode)
                            .or_else(|| {
                                log_auth_method
                                    .as_deref()
                                    .map(|m| format!("Google OAuth ({})", title_case_plan(m)))
                            })
                            .unwrap_or_else(|| "Google OAuth".to_string()),
                    );
                    snapshot.status = AgentQuotaStatus::Available;
                    snapshot.source = "cli_command".to_string();
                    snapshot.note = None;
                    return snapshot;
                }
            }
        }
        ran_acp_server = true;
        if let Some(acp_quota) = query_antigravity_acp_server_quota(&command, home).await {
            if snapshot.plan_label.is_none()
                && let Some(tier) = acp_quota.tier_name
            {
                snapshot.plan_label = Some(tier);
            }
            parse_antigravity_acp_usage_markdown(&acp_quota.usage_markdown, &mut snapshot);
            if !snapshot.windows.is_empty() {
                let (log_email, _) = read_antigravity_cli_log_account(home);
                snapshot.account_label = google_active_email.or(log_email);
                snapshot.auth_mode = Some(
                    acp_auth_type
                        .as_deref()
                        .map(format_antigravity_acp_auth_mode)
                        .unwrap_or_else(|| {
                            if acp_business_token.is_some() {
                                "Google OAuth (Business)".to_string()
                            } else {
                                "Google OAuth".to_string()
                            }
                        }),
                );
                snapshot.status = AgentQuotaStatus::Available;
                snapshot.source = "acp_server".to_string();
                snapshot.note = None;
                return snapshot;
            }
        }
    }

    // 2. Fallback: query an externally installed `agy` CLI when Vibex's
    //    managed ACP server is not installed, not signed in, or did not return
    //    active quota buckets.
    let (log_email, log_auth_method) = read_antigravity_cli_log_account(home);
    snapshot.account_label = log_email.or(google_active_email);
    let has_local_login = has_acp_oauth_login || has_cli_login || snapshot.account_label.is_some();

    if let Some(ref auth_type) = acp_auth_type {
        snapshot.auth_mode = Some(format_antigravity_acp_auth_mode(auth_type));
    } else if let Some(ref auth_method) = log_auth_method {
        snapshot.auth_mode = Some(format!("Google OAuth ({})", title_case_plan(auth_method)));
    } else if has_local_login {
        snapshot.auth_mode = Some("Google OAuth".to_string());
    }

    let mut ran_official_cli = ran_managed_cli_program.is_some();
    for candidate in cli_launch_candidates(
        Some(agent_id),
        &["agy", "antigravity"],
        home,
        managed_installs,
    ) {
        if ran_managed_cli_program
            .as_deref()
            .is_some_and(|program| candidate.program == program && candidate.prefix_args.is_empty())
        {
            continue;
        }
        let mut candidate_succeeded = false;
        for cli_args in [
            &["usage", "--json"][..],
            &[
                "--print",
                "/quota",
                "--output-format",
                "json",
                "--print-timeout",
                "12s",
            ][..],
        ] {
            let Some((success, raw, _)) =
                run_cli_spec_output(&candidate, cli_args, ANTIGRAVITY_CLI_TIMEOUT).await
            else {
                continue;
            };
            if !success {
                continue;
            }
            candidate_succeeded = true;
            ran_official_cli = true;
            if let Ok(payload) = serde_json::from_str::<Value>(&raw) {
                parse_antigravity_cli_quota_payload(&payload, &mut snapshot);
            }
            if !snapshot.windows.is_empty() {
                let (fresh_email, fresh_method) = read_antigravity_cli_log_account(home);
                if let Some(email) = fresh_email {
                    snapshot.account_label = Some(email);
                }
                if snapshot.auth_mode.is_none() {
                    snapshot.auth_mode = Some(
                        fresh_method
                            .as_deref()
                            .map(|m| format!("Google OAuth ({})", title_case_plan(m)))
                            .unwrap_or_else(|| "Antigravity CLI".to_string()),
                    );
                }
                snapshot.status = AgentQuotaStatus::Available;
                snapshot.source = "cli_command".to_string();
                snapshot.note = None;
                return snapshot;
            }
        }
        if candidate_succeeded {
            break;
        }
    }

    if has_local_login {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.note = Some(if ran_acp_server {
            "Signed in locally; Antigravity ACP server did not return active quota buckets"
                .to_string()
        } else if ran_official_cli {
            "Signed in locally; official agy CLI did not return active quota buckets".to_string()
        } else {
            "Signed in locally; install Antigravity in Vibex or sign in to the official agy CLI to inspect live quota"
                .to_string()
        });
    }

    snapshot
}

fn is_unified_antigravity_cli_command(command: &str) -> bool {
    let name = Path::new(command.trim())
        .file_name()
        .and_then(|file| file.to_str())
        .unwrap_or(command.trim())
        .to_ascii_lowercase();
    let stem = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".cmd"))
        .or_else(|| name.strip_suffix(".bat"))
        .unwrap_or(&name);
    matches!(stem, "agy" | "antigravity")
}

fn format_antigravity_acp_auth_mode(auth_type: &str) -> String {
    match auth_type.trim().to_ascii_lowercase().as_str() {
        "oauth-personal" => "Google OAuth (Personal)".to_string(),
        "oauth-business" => "Google OAuth (Business)".to_string(),
        "gemini-api-key" => "Gemini API Key".to_string(),
        "agent-platform" => "Gemini Enterprise (Agent Platform)".to_string(),
        other => format!("Google OAuth ({})", title_case_plan(other)),
    }
}

struct AntigravityAcpServerQuota {
    tier_name: Option<String>,
    usage_markdown: String,
}

async fn query_antigravity_acp_server_quota(
    command: &vibex_core::AgentCommandConfig,
    home: &Path,
) -> Option<AntigravityAcpServerQuota> {
    let probe_session_id = Arc::new(Mutex::new(None::<String>));
    let session_slot = Arc::clone(&probe_session_id);
    let home_owned = home.to_path_buf();
    let result = tokio::time::timeout(ANTIGRAVITY_ACP_SERVER_TIMEOUT, async move {
        let mut cmd = hidden_quota_command(&command.command);
        cmd.args(&command.args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let mut child = spawn_quota_command(cmd).ok()?;
        let mut stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let mut stdout_reader = BufReader::new(stdout);

        let init_req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": {
                    "name": "vibex-quota",
                    "version": "0.1.0"
                }
            }
        });
        stdin
            .write_all(format!("{init_req}\n").as_bytes())
            .await
            .ok()?;
        stdin.flush().await.ok()?;

        loop {
            let line =
                match read_bounded_draining_rpc_line(&mut stdout_reader, MAX_QUOTA_RPC_LINE_BYTES)
                    .await
                {
                    Ok(BoundedRpcLine::Line(line)) => line,
                    Ok(BoundedRpcLine::Oversized) => continue,
                    Ok(BoundedRpcLine::Eof) | Err(_) => return None,
                };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg.get("id").and_then(Value::as_i64) == Some(1) {
                if msg.get("error").is_some() {
                    return None;
                }
                break;
            }
        }

        let new_session_req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "session/new",
            "params": {
                "cwd": home_owned.to_string_lossy(),
                "mcpServers": []
            }
        });
        stdin
            .write_all(format!("{new_session_req}\n").as_bytes())
            .await
            .ok()?;
        stdin.flush().await.ok()?;

        let (session_id, tier_name) = loop {
            let line =
                match read_bounded_draining_rpc_line(&mut stdout_reader, MAX_QUOTA_RPC_LINE_BYTES)
                    .await
                {
                    Ok(BoundedRpcLine::Line(line)) => line,
                    Ok(BoundedRpcLine::Oversized) => continue,
                    Ok(BoundedRpcLine::Eof) | Err(_) => return None,
                };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg.get("id").and_then(Value::as_i64) == Some(2) {
                if msg.get("error").is_some() {
                    return None;
                }
                let result = msg.get("result")?;
                let sid = non_empty_str(result.get("sessionId"))?;
                let tier = non_empty_str(
                    result
                        .get("_meta")
                        .and_then(|meta| meta.get("antigravity"))
                        .and_then(|agy| agy.get("tier"))
                        .and_then(|tier| tier.get("name")),
                );
                break (sid, tier);
            }
        };

        {
            let mut guard = session_slot
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = Some(session_id.clone());
        }

        let prompt_req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "session/prompt",
            "params": {
                "sessionId": session_id,
                "prompt": [{
                    "type": "text",
                    "text": "/usage"
                }]
            }
        });
        stdin
            .write_all(format!("{prompt_req}\n").as_bytes())
            .await
            .ok()?;
        stdin.flush().await.ok()?;

        let mut usage_markdown = String::new();
        loop {
            let line =
                match read_bounded_draining_rpc_line(&mut stdout_reader, MAX_QUOTA_RPC_LINE_BYTES)
                    .await
                {
                    Ok(BoundedRpcLine::Line(line)) => line,
                    Ok(BoundedRpcLine::Oversized) => continue,
                    Ok(BoundedRpcLine::Eof) | Err(_) => return None,
                };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg.get("method").and_then(Value::as_str) == Some("session/update") {
                let update = msg.get("params").and_then(|p| p.get("update"));
                if update
                    .and_then(|u| u.get("sessionUpdate"))
                    .and_then(Value::as_str)
                    == Some("agent_message_chunk")
                    && let Some(content) = update.and_then(|u| u.get("content"))
                    && content.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(text) = content.get("text").and_then(Value::as_str)
                {
                    push_capped_utf8(
                        &mut usage_markdown,
                        text,
                        MAX_ANTIGRAVITY_USAGE_MARKDOWN_BYTES,
                    );
                }
                continue;
            }
            if msg.get("id").and_then(Value::as_i64) == Some(3) {
                if msg.get("error").is_some() {
                    return None;
                }
                break;
            }
        }

        drop(stdin);
        child.kill_and_reap().await;

        Some(AntigravityAcpServerQuota {
            tier_name,
            usage_markdown,
        })
    })
    .await
    .ok()
    .flatten();

    if let Some(sid) = probe_session_id
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
    {
        cleanup_antigravity_acp_probe_conversation(home, &sid);
    }

    result
}

fn cleanup_antigravity_acp_probe_conversation(home: &Path, session_id: &str) {
    let trimmed = session_id.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return;
    }
    for subdir in [".gemini/antigravity-cli", ".gemini/antigravity-acp"] {
        let base = home.join(subdir);
        let dir = base.join("conversations");
        for suffix in ["db", "db-shm", "db-wal", "meta"] {
            let _ = std::fs::remove_file(dir.join(format!("{trimmed}.{suffix}")));
        }
        let _ = std::fs::remove_dir_all(base.join("brain").join(trimmed));
        let summaries_db = base.join("conversation_summaries.db");
        if summaries_db.is_file()
            && let Ok(conn) = rusqlite::Connection::open_with_flags(
                &summaries_db,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
        {
            let _ = conn.busy_timeout(Duration::from_millis(200));
            let _ = conn.execute(
                "DELETE FROM conversation_summaries WHERE conversation_id = ?1",
                rusqlite::params![trimmed],
            );
        }
    }
}

fn parse_antigravity_acp_reset_time(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    for format in ["%b %d, %Y, %H:%M UTC", "%b %d, %Y %H:%M UTC"] {
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(trimmed, format) {
            return Some(dt.and_utc().timestamp_millis());
        }
    }
    parse_timestamp_ms(Some(&Value::String(trimmed.to_string()))).filter(|&ms| ms > 0)
}

fn parse_antigravity_acp_usage_markdown(markdown: &str, snapshot: &mut AgentSubscriptionQuota) {
    let mut in_quota_section = false;
    let mut current_group: Option<String> = None;
    let mut group_windows: Vec<(u8, AgentQuotaWindow)> = Vec::new();

    let flush_group = |windows: &mut Vec<(u8, AgentQuotaWindow)>,
                       snapshot: &mut AgentSubscriptionQuota| {
        windows.sort_by_key(|(rank, _)| *rank);
        snapshot
            .windows
            .extend(windows.drain(..).map(|(_, window)| window));
    };

    for raw_line in markdown.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("###") {
            let heading = heading.trim();
            if heading.eq_ignore_ascii_case("quota limits") || heading.eq_ignore_ascii_case("quota")
            {
                in_quota_section = true;
                continue;
            }
            if in_quota_section {
                break;
            }
            continue;
        }
        if !in_quota_section {
            continue;
        }

        // Model group summary line: `*(Models within this group: ...)*`
        if let Some(group_short) = current_group.as_deref()
            && let Some(inner) = trimmed
                .strip_prefix("*(")
                .and_then(|s| s.strip_suffix(")*"))
            && let Some(models) = inner.strip_prefix("Models within this group:")
        {
            let models_summary = models.trim();
            if !models_summary.is_empty() {
                push_detail(
                    &mut snapshot.details,
                    group_short.to_string(),
                    models_summary.to_string(),
                );
            }
            continue;
        }

        // Top-level group header: `- **Gemini Models**`
        if let Some(rest) = raw_line.strip_prefix("- **")
            && let Some(group_name) = rest.strip_suffix("**")
            && !group_name.contains("**")
            && !group_name.trim_end().ends_with(':')
        {
            flush_group(&mut group_windows, snapshot);
            current_group = Some(shorten_antigravity_group_label(group_name));
            continue;
        }

        // Bucket line: `  - **Weekly Limit Remaining:** 93% remaining (resets Dec 08, 2026, 08:48 UTC)`
        let Some(group_short) = current_group.as_deref() else {
            continue;
        };
        let Some(rest) = trimmed.strip_prefix("- **") else {
            continue;
        };
        let Some((label_part, value_part)) = rest.split_once("**") else {
            continue;
        };
        let name_raw = label_part.trim().trim_end_matches(':').trim();
        let value_trimmed = value_part.trim().trim_start_matches(':').trim();
        let Some((pct_str, after_pct)) = value_trimmed.split_once('%') else {
            continue;
        };
        let Some(remaining_pct) = pct_str
            .split_whitespace()
            .last()
            .and_then(|token| token.parse::<f64>().ok())
            .filter(|pct| pct.is_finite())
        else {
            continue;
        };

        let (win_short, window_seconds, sort_rank) = parse_antigravity_window_meta("", name_raw);
        let mut window = AgentQuotaWindow::from_remaining_percent(
            format!("{group_short}:{win_short}"),
            format!("{group_short} · {win_short}"),
            AgentQuotaWindowKind::RollingWindow,
            remaining_pct.clamp(0.0, 100.0),
        );
        window.window_seconds = window_seconds;
        if let Some(resets_start) = after_pct.find("(resets ") {
            let after_prefix = &after_pct[resets_start + "(resets ".len()..];
            if let Some(end_paren) = after_prefix.find(')') {
                window.resets_at_ms = parse_antigravity_acp_reset_time(&after_prefix[..end_paren]);
            }
        }
        group_windows.push((sort_rank, window));
    }

    flush_group(&mut group_windows, snapshot);
}

fn parse_antigravity_auth_result_log(content: &str) -> (Option<String>, Option<String>) {
    for line in content.lines().rev() {
        let Some(idx) = line.find("applyAuthResult:") else {
            continue;
        };
        let rest = &line[idx + "applyAuthResult:".len()..];
        let mut email = None;
        let mut auth_method = None;
        for part in rest.split(',') {
            let trimmed = part.trim();
            if let Some(val) = trimmed.strip_prefix("email=") {
                let v = val.trim();
                if !v.is_empty() {
                    email = Some(v.to_string());
                }
            } else if let Some(val) = trimmed.strip_prefix("authMethod=") {
                let v = val.trim();
                if !v.is_empty() {
                    auth_method = Some(v.to_string());
                }
            }
        }
        if email.is_some() || auth_method.is_some() {
            return (email, auth_method);
        }
    }
    (None, None)
}

fn read_antigravity_cli_log_account(home: &Path) -> (Option<String>, Option<String>) {
    let log_path = home.join(".gemini/antigravity-cli/cli.log");
    if let Some(content) = read_text_file(&log_path) {
        let parsed = parse_antigravity_auth_result_log(&content);
        if parsed.0.is_some() || parsed.1.is_some() {
            return parsed;
        }
    }
    // Antigravity 1.5.x ACP server writes timestamped logs under
    // `~/.gemini/antigravity-cli/log/acp-server-YYYYMMDD_HHMMSS-PID.log`.
    let acp_log_dir = home.join(".gemini/antigravity-cli/log");
    let Ok(entries) = std::fs::read_dir(&acp_log_dir) else {
        return (None, None);
    };
    let mut acp_logs = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_type()
                .is_ok_and(|ft| !ft.is_symlink() && ft.is_file())
        })
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("acp-server-") && name.ends_with(".log"))
        })
        .collect::<Vec<_>>();
    acp_logs.sort();
    for path in acp_logs.into_iter().rev().take(3) {
        if let Some(content) = read_text_file(&path) {
            let parsed = parse_antigravity_auth_result_log(&content);
            if parsed.0.is_some() || parsed.1.is_some() {
                return parsed;
            }
        }
    }
    (None, None)
}

fn shorten_antigravity_group_label(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("gemini models") {
        "Gemini".to_string()
    } else if trimmed.eq_ignore_ascii_case("claude and gpt models") {
        "Claude & GPT".to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_antigravity_window_meta(window_raw: &str, name_raw: &str) -> (String, Option<u64>, u8) {
    let lower = window_raw.trim().to_ascii_lowercase();
    let name_lower = name_raw.trim().to_ascii_lowercase();
    if lower == "5h" || name_lower.contains("five hour") || name_lower.contains("5-hour") {
        ("5h".to_string(), Some(5 * 3600), 0)
    } else if lower == "weekly" || lower == "7d" || name_lower.contains("weekly") {
        ("7d".to_string(), Some(7 * 86_400), 1)
    } else if !lower.is_empty() {
        (lower, None, 2)
    } else {
        (name_raw.trim().to_string(), None, 3)
    }
}

fn parse_antigravity_cli_quota_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(groups) = payload
        .get("command")
        .and_then(|c| c.get("data"))
        .and_then(|d| d.get("groups"))
        .and_then(Value::as_array)
    {
        for group in groups {
            let group_name =
                non_empty_str(group.get("name")).unwrap_or_else(|| "Quota".to_string());
            let group_short = shorten_antigravity_group_label(&group_name);

            if let Some(desc) = non_empty_str(group.get("description")) {
                let models_summary = desc
                    .strip_prefix("Models within this group:")
                    .map(str::trim)
                    .unwrap_or(desc.as_str());
                if !models_summary.is_empty() {
                    push_detail(
                        &mut snapshot.details,
                        group_short.clone(),
                        models_summary.to_string(),
                    );
                }
            }

            let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
                continue;
            };
            let mut group_windows: Vec<(u8, AgentQuotaWindow)> = Vec::new();
            for bucket in buckets {
                let Some(fraction) = value_as_f64(bucket.get("remaining_fraction")) else {
                    continue;
                };
                let remaining_pct = (fraction * 100.0).clamp(0.0, 100.0);
                let win_raw = non_empty_str(bucket.get("window")).unwrap_or_default();
                let name_raw = non_empty_str(bucket.get("name")).unwrap_or_default();
                let (win_short, window_seconds, sort_rank) =
                    parse_antigravity_window_meta(&win_raw, &name_raw);

                let id = non_empty_str(bucket.get("id"))
                    .unwrap_or_else(|| format!("{group_short}:{win_short}"));
                let label = format!("{group_short} · {win_short}");
                let mut window = AgentQuotaWindow::from_remaining_percent(
                    id,
                    label,
                    AgentQuotaWindowKind::RollingWindow,
                    remaining_pct,
                );
                window.window_seconds = window_seconds;
                // Official CLI reports Unix epoch 0 (1970-01-01T00:00:00Z) when a
                // 100%-remaining bucket has no active countdown window yet.
                window.resets_at_ms =
                    parse_timestamp_ms(bucket.get("reset_time")).filter(|&ms| ms > 0);
                window.detail = non_empty_str(bucket.get("description"));
                group_windows.push((sort_rank, window));
            }
            group_windows.sort_by_key(|(rank, _)| *rank);
            snapshot
                .windows
                .extend(group_windows.into_iter().map(|(_, w)| w));
        }
        if !snapshot.windows.is_empty() {
            return;
        }
    }

    // Fallback: parse TSV lines in `response` if `command.data.groups` is absent.
    let Some(response) = non_empty_str(payload.get("response")) else {
        return;
    };
    for (idx, line) in response.lines().enumerate() {
        let cols: Vec<&str> = line.split('\t').map(str::trim).collect();
        if cols.len() < 3 {
            continue;
        }
        let Some(pct) = cols[2].trim_end_matches('%').parse::<f64>().ok() else {
            continue;
        };
        let group_short = shorten_antigravity_group_label(cols[0]);
        let (win_short, window_seconds, _) = parse_antigravity_window_meta("", cols[1]);
        let mut window = AgentQuotaWindow::from_remaining_percent(
            format!("agy-tsv-{idx}"),
            format!("{group_short} · {win_short}"),
            AgentQuotaWindowKind::RollingWindow,
            pct,
        );
        window.window_seconds = window_seconds;
        if let Some(ts_col) = cols.get(3) {
            window.resets_at_ms = parse_timestamp_ms(Some(&Value::String((*ts_col).to_string())))
                .filter(|&ms| ms > 0);
        }
        snapshot.windows.push(window);
    }
}

// ============================================================================
// 5. GitHub Copilot
// ============================================================================

async fn collect_copilot(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    // 1. Prefer official `gh auth status` CLI output rather than extracting
    //    OAuth tokens or calling undocumented internal GitHub endpoints.
    let mut gh_logged_in = false;
    let gh_candidates = cli_launch_candidates(None, &["gh"], home, None);
    if let Some((success, stdout, stderr)) =
        run_cli_candidates_output(&gh_candidates, &["auth", "status"], CLI_TIMEOUT).await
    {
        let combined = format!("{stdout}\n{stderr}");
        if let Some((user, ok)) = parse_gh_auth_status_user(&combined) {
            snapshot.account_label = Some(user);
            gh_logged_in = ok || success;
            if gh_logged_in {
                snapshot.source = "cli".to_string();
            }
        }
    }

    // 2. Supplement non-secret username from local Copilot / gh config files
    //    without reading or transmitting any OAuth token values.
    let local_user = discover_github_copilot_local_user(home);
    if snapshot.account_label.is_none() {
        snapshot.account_label = local_user.clone();
    }

    let has_env_token = ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"]
        .into_iter()
        .any(|var| {
            std::env::var(var)
                .ok()
                .is_some_and(|v| !v.trim().is_empty())
        });

    if gh_logged_in || local_user.is_some() || has_env_token {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some(if has_env_token && !gh_logged_in && local_user.is_none() {
            "GitHub Token".to_string()
        } else {
            "GitHub OAuth".to_string()
        });
        snapshot.note = Some(
            "Signed in to GitHub; check remaining Copilot allowance via /usage or /statusline in Copilot CLI"
                .to_string(),
        );
    }

    snapshot
}

fn parse_gh_auth_status_user(output: &str) -> Option<(String, bool)> {
    for line in output.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(pos) = lower.find("account ") {
            let after = trimmed[pos + "account ".len()..].trim();
            let user = after
                .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            let is_logged_in =
                lower.contains("logged in to") && !lower.contains("failed to log in");
            return Some((user.to_string(), is_logged_in));
        }
    }
    None
}

fn discover_github_copilot_local_user(home: &Path) -> Option<String> {
    for file in [
        home.join(".config/github-copilot/apps.json"),
        home.join(".config/github-copilot/hosts.json"),
    ] {
        if let Some(Value::Object(map)) = read_json_file(&file) {
            for (_, entry) in map {
                if let Some(user) = non_empty_str(entry.get("user")) {
                    return Some(user);
                }
            }
        }
    }

    if let Some(content) = read_text_file(&home.join(".config/gh/hosts.yml")) {
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("user:") {
                let clean = val.trim().trim_matches('"').trim_matches('\'');
                if !clean.is_empty() {
                    return Some(clean.to_string());
                }
            }
        }
    }

    None
}

// ============================================================================
// 6. Cursor
// ============================================================================

async fn collect_cursor(
    agent_id: &AgentId,
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(cfg) = read_json_file(&home.join(".config/cursor/cli-config.json")) {
        if let Some(auth) = cfg.get("authInfo") {
            snapshot.account_label =
                non_empty_str(auth.get("email")).or_else(|| non_empty_str(auth.get("displayName")));
        }
        if let Some(model) = non_empty_str(cfg.get("model").and_then(|m| m.get("displayName"))) {
            push_detail(&mut snapshot.details, "Default model", model);
        }
    }

    // Query official Cursor CLI (`cursor-agent` / `agent`) rather than reading
    // editor SQLite databases or calling internal web endpoints.
    let mut cli_authenticated = false;
    for candidate in cli_launch_candidates(
        Some(agent_id),
        &["cursor-agent", "agent"],
        home,
        managed_installs,
    ) {
        let Some((success, raw, _)) =
            run_cli_spec_output(&candidate, &["about", "--format", "json"], CLI_TIMEOUT).await
        else {
            continue;
        };
        if !success {
            continue;
        }
        if let Ok(about) = serde_json::from_str::<Value>(&raw) {
            if let Some(email) = non_empty_str(about.get("userEmail")) {
                snapshot.account_label = Some(email);
                cli_authenticated = true;
            }
            if let Some(tier) = non_empty_str(about.get("subscriptionTier")) {
                snapshot.plan_label = Some(title_case_plan(&tier));
                cli_authenticated = true;
            }
            if let Some(version) = non_empty_str(about.get("cliVersion")) {
                push_detail(&mut snapshot.details, "CLI", version);
            }
            if let Some(model) = non_empty_str(about.get("model")) {
                push_detail(&mut snapshot.details, "Default model", model);
            }
            snapshot.source = "cli".to_string();
        }
        if !cli_authenticated
            && let Some((_, stdout, _)) =
                run_cli_spec_output(&candidate, &["status", "--format", "json"], CLI_TIMEOUT).await
            && let Ok(status_json) = serde_json::from_str::<Value>(stdout.trim())
            && status_json
                .get("isAuthenticated")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            cli_authenticated = true;
            if snapshot.account_label.is_none() {
                snapshot.account_label = non_empty_str(
                    status_json
                        .get("email")
                        .or_else(|| status_json.get("userEmail")),
                );
            }
        }
        break;
    }

    if cli_authenticated || snapshot.account_label.is_some() || snapshot.plan_label.is_some() {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some("Cursor Account".to_string());
        snapshot.note = Some(
            "Signed in via Cursor CLI; Cursor CLI does not expose a non-interactive quota command"
                .to_string(),
        );
    }
    snapshot
}

// ============================================================================
// 7. Grok CLI
// ============================================================================

async fn collect_grok(
    agent_id: &AgentId,
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(Value::Object(map)) = read_json_file(&home.join(".grok/auth.json"))
        && let Some((_, entry)) = map.into_iter().next()
    {
        snapshot.account_label =
            non_empty_str(entry.get("email")).or_else(|| non_empty_str(entry.get("first_name")));
        let auth_mode = non_empty_str(entry.get("auth_mode"));
        snapshot.auth_mode = auth_mode
            .as_deref()
            .map(title_case_plan)
            .or_else(|| Some("OAuth".to_string()));
        if let Some(principal) = non_empty_str(entry.get("principal_type")) {
            snapshot.plan_label = Some(title_case_plan(&principal));
        }
        if let Some(team) = non_empty_str(entry.get("team_id")) {
            push_detail(&mut snapshot.details, "Team", team);
        }
        snapshot.status = AgentQuotaStatus::LocalOnly;
    }

    // Try live `grok usage --json` when Grok's background leader daemon is active.
    let grok_candidates = cli_launch_candidates(Some(agent_id), &["grok"], home, managed_installs);
    if let Some(raw) =
        run_cli_candidates_capture(&grok_candidates, &["usage", "--json"], CLI_TIMEOUT).await
        && let Ok(payload) = serde_json::from_str::<Value>(&raw)
    {
        parse_grok_usage_payload(&payload, &mut snapshot);
        if !snapshot.windows.is_empty() || !snapshot.balances.is_empty() {
            snapshot.status = AgentQuotaStatus::Available;
            snapshot.source = "cli".to_string();
            return snapshot;
        }
    }

    if snapshot.status == AgentQuotaStatus::LocalOnly {
        snapshot.note = Some(
            "Signed in via Grok CLI; live plan usage is exposed while a Grok session is active"
                .to_string(),
        );
    } else if std::env::var("XAI_API_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
        snapshot.note = Some("Configured with XAI_API_KEY".to_string());
    }
    snapshot
}

fn parse_grok_usage_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(plan) = non_empty_str(payload.get("plan").or_else(|| payload.get("planName"))) {
        snapshot.plan_label = Some(title_case_plan(&plan));
    }
    if let Some(windows) = payload
        .get("windows")
        .or_else(|| payload.get("limits"))
        .and_then(Value::as_array)
    {
        for (idx, item) in windows.iter().enumerate() {
            let label = non_empty_str(item.get("label").or_else(|| item.get("name")))
                .unwrap_or_else(|| format!("Window {}", idx + 1));
            if let Some(used_pct) =
                value_as_f64(item.get("usedPercent").or_else(|| item.get("used_percent")))
            {
                let mut w = AgentQuotaWindow::from_used_percent(
                    format!("grok_{idx}"),
                    label,
                    AgentQuotaWindowKind::RollingWindow,
                    used_pct,
                );
                w.resets_at_ms =
                    parse_timestamp_ms(item.get("resetsAt").or_else(|| item.get("resets_at")));
                snapshot.windows.push(w);
            } else if let Some(rem_pct) = value_as_f64(
                item.get("remainingPercent")
                    .or_else(|| item.get("remaining_percent")),
            ) {
                let mut w = AgentQuotaWindow::from_remaining_percent(
                    format!("grok_{idx}"),
                    label,
                    AgentQuotaWindowKind::RollingWindow,
                    rem_pct,
                );
                w.resets_at_ms =
                    parse_timestamp_ms(item.get("resetsAt").or_else(|| item.get("resets_at")));
                snapshot.windows.push(w);
            }
        }
    }
}

// ============================================================================
// 8. ZCode
// ============================================================================

async fn collect_zcode(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let zcode_dir = home.join(".zcode/v2");
    let creds = read_json_file(&zcode_dir.join("credentials.json"));
    let cache = read_json_file(&zcode_dir.join("coding-plan-cache.json"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    let active_provider =
        non_empty_str(creds.as_ref().and_then(|v| v.get("oauth:active_provider")));
    if let Some(ref provider) = active_provider {
        push_detail(&mut snapshot.details, "Provider", title_case_plan(provider));
    }

    if let Some(user_info) = creds.as_ref().and_then(|v| {
        v.get("oauth:bigmodel:user_info")
            .or_else(|| v.get("oauth:zai:user_info"))
    }) {
        let parsed = match user_info {
            Value::String(raw) => serde_json::from_str::<Value>(raw).ok(),
            other => Some(other.clone()),
        };
        if let Some(info) = parsed {
            snapshot.account_label = non_empty_str(
                info.get("nickname")
                    .or_else(|| info.get("name"))
                    .or_else(|| info.get("phone"))
                    .or_else(|| info.get("email")),
            );
            if let Some(plan) = non_empty_str(info.get("plan").or_else(|| info.get("vipLevel"))) {
                snapshot.plan_label = Some(title_case_plan(&plan));
            }
        }
    }

    if let Some(cache_val) = cache.as_ref() {
        if let Some(items) = cache_val
            .get("entryStatus")
            .and_then(|v| v.get("items"))
            .and_then(Value::as_array)
        {
            let active_plans: Vec<String> = items
                .iter()
                .filter_map(|item| {
                    let status = non_empty_str(item.get("status"))?;
                    if status.eq_ignore_ascii_case("active")
                        || status.eq_ignore_ascii_case("subscribed")
                        || item.get("active").and_then(Value::as_bool) == Some(true)
                    {
                        non_empty_str(item.get("name").or_else(|| item.get("provider")))
                    } else {
                        None
                    }
                })
                .collect();
            if !active_plans.is_empty() && snapshot.plan_label.is_none() {
                snapshot.plan_label = Some(active_plans.join(" · "));
            }
        }
        // Parse any locally cached quota windows written by ZCode itself without
        // sending extracted OAuth tokens to internal endpoints.
        parse_zcode_local_cache_quota(cache_val, &mut snapshot);
    }

    let has_local_auth = creds.as_ref().is_some_and(|v| {
        v.get("oauth:bigmodel:access_token").is_some()
            || v.get("oauth:zai:access_token").is_some()
            || v.get("zcodejwttoken").is_some()
    }) || snapshot.account_label.is_some()
        || snapshot.plan_label.is_some();

    if !snapshot.windows.is_empty() {
        snapshot.status = AgentQuotaStatus::Available;
        snapshot.auth_mode = Some("Coding Plan OAuth".to_string());
        snapshot.source = "local_cache".to_string();
        snapshot.note = Some("From local ZCode coding-plan cache".to_string());
        return snapshot;
    }

    if has_local_auth {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some("Coding Plan OAuth".to_string());
        snapshot.note = Some(
            "Signed in locally; ZCode CLI does not expose a non-interactive quota command"
                .to_string(),
        );
    }
    snapshot
}

fn parse_zcode_local_cache_quota(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    let data = payload.get("data").unwrap_or(payload);
    if snapshot.plan_label.is_none()
        && let Some(level) = non_empty_str(data.get("level").or_else(|| data.get("planName")))
    {
        snapshot.plan_label = Some(title_case_plan(&level));
    }
    let Some(limits) = data.get("limits").and_then(Value::as_array) else {
        return;
    };
    for (idx, item) in limits.iter().enumerate() {
        let kind_str = non_empty_str(item.get("type")).unwrap_or_default();
        let unit_num = item.get("unit").and_then(Value::as_u64);
        let number = item.get("number").and_then(Value::as_u64);
        let label = match (kind_str.as_str(), unit_num, number) {
            ("TOKENS_LIMIT", Some(3), Some(n)) => format!("{n}h token window"),
            ("TOKENS_LIMIT", Some(6), Some(n)) => format!("{n}d token window"),
            ("TOKENS_LIMIT", _, _) => "Token window".to_string(),
            ("TIME_LIMIT", _, _) => "Tool / MCP calls".to_string(),
            _ => format!("Quota {}", idx + 1),
        };
        let used_pct = value_as_f64(item.get("percentage"));
        let used_amt = value_as_f64(item.get("currentValue"));
        let limit_amt = value_as_f64(item.get("usage"));
        let remaining_amt = value_as_f64(item.get("remaining"));
        let pct = used_pct.or_else(|| match (used_amt, limit_amt) {
            (Some(u), Some(l)) if l > 0.0 => Some((u / l) * 100.0),
            _ => None,
        });
        let Some(pct) = pct else {
            continue;
        };
        let mut window = AgentQuotaWindow::from_used_percent(
            format!("zcode_{idx}"),
            label,
            AgentQuotaWindowKind::RollingWindow,
            pct,
        );
        window.used_amount = used_amt;
        window.limit_amount = limit_amt;
        window.remaining_amount = remaining_amt;
        window.resets_at_ms = parse_timestamp_ms(item.get("nextResetTime"));
        snapshot.windows.push(window);
    }
}

// ============================================================================
// 9. Kimi CLI
// ============================================================================

async fn collect_kimi(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let kimi_home = std::env::var_os("KIMI_CODE_HOME")
        .or_else(|| std::env::var_os("KIMI_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".kimi"));
    let creds_path = kimi_home.join("credentials/kimi-code.json");
    let creds = read_json_file(&creds_path);

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(creds_val) = creds.as_ref() {
        snapshot.account_label = non_empty_str(
            creds_val
                .get("email")
                .or_else(|| creds_val.get("username"))
                .or_else(|| creds_val.get("user").and_then(|u| u.get("email"))),
        );
        if let Some(plan) = non_empty_str(creds_val.get("plan").or_else(|| creds_val.get("tier"))) {
            snapshot.plan_label = Some(title_case_plan(&plan));
        }
    }

    let has_oauth = creds_path.is_file()
        && creds
            .as_ref()
            .is_some_and(|v| v.get("access_token").is_some() || v.get("refresh_token").is_some());

    if has_oauth {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some("Kimi OAuth".to_string());
        snapshot.note =
            Some("Signed in via Kimi CLI; check live quota via /usage inside Kimi CLI".to_string());
        return snapshot;
    }

    if std::env::var("MOONSHOT_API_KEY")
        .or_else(|_| std::env::var("KIMI_API_KEY"))
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
        snapshot.note = Some("Configured with an API key".to_string());
    }
    snapshot
}

// ============================================================================
// 10. DeepSeek Harness
// ============================================================================

async fn collect_deepseek_harness(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let dsh_home = std::env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(model_cfg) = read_json_file(&dsh_home.join("acp-standalone-model.json"))
        && let Some(model) =
            non_empty_str(model_cfg.get("model").or_else(|| model_cfg.get("model_id")))
    {
        push_detail(&mut snapshot.details, "Standalone model", model);
    }

    let api_key = discover_deepseek_api_key(&dsh_home).map(TransientSecret::new);
    let Some(api_key) = api_key else {
        if dsh_home.join("settings.yaml").is_file() {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.note =
                Some("DeepSeek Harness settings found without a DeepSeek API key".to_string());
        }
        return snapshot;
    };

    snapshot.auth_mode = Some("API Key".to_string());
    if let Ok(url) =
        ReadOnlyVendorProbe::DEEPSEEK_BALANCE.validate_url("https://api.deepseek.com/user/balance")
        && let Some(client) = build_http_client()
        && let Ok(resp) = client
            .get(url)
            .header("Authorization", format!("Bearer {}", api_key.expose()))
            .header("Accept", "application/json")
            .send()
            .await
        && resp.status().is_success()
        && let Ok(payload) = read_bounded_json_response(resp, MAX_QUOTA_HTTP_RESPONSE_BYTES).await
    {
        parse_deepseek_balance_payload(&payload, &mut snapshot);
        if !snapshot.balances.is_empty() {
            snapshot.status = AgentQuotaStatus::Available;
            snapshot.source = "balance_api".to_string();
            return snapshot;
        }
    }

    snapshot.status = AgentQuotaStatus::ApiKeyOnly;
    snapshot.note =
        Some("DeepSeek API key configured; balance endpoint did not return balances".to_string());
    snapshot
}

fn discover_deepseek_api_key(dsh_home: &Path) -> Option<String> {
    if let Some(raw) = read_text_file(&dsh_home.join(".credentials.yaml")) {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') {
                continue;
            }
            if let Some((key, val)) = trimmed.split_once(':') {
                let k = key.trim().to_ascii_lowercase();
                if k == "api_key" || k == "deepseek_api_key" {
                    let clean = val.trim().trim_matches('"').trim_matches('\'');
                    if !clean.is_empty() && clean != "null" {
                        return Some(clean.to_string());
                    }
                }
            }
        }
    }
    std::env::var("DEEPSEEK_API_KEY")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn parse_deepseek_balance_payload(payload: &Value, snapshot: &mut AgentSubscriptionQuota) {
    if let Some(available) = payload.get("is_available").and_then(Value::as_bool) {
        push_detail(
            &mut snapshot.details,
            "Account status",
            if available { "Available" } else { "Exhausted" }.to_string(),
        );
    }
    if let Some(infos) = payload.get("balance_infos").and_then(Value::as_array) {
        for info in infos {
            let currency = non_empty_str(info.get("currency")).unwrap_or_else(|| "CNY".to_string());
            let Some(total) = value_as_f64(info.get("total_balance")) else {
                continue;
            };
            snapshot.balances.push(AgentQuotaBalance {
                label: format!("Balance ({currency})"),
                currency,
                total,
                granted: value_as_f64(info.get("granted_balance")),
                topped_up: value_as_f64(info.get("topped_up_balance")),
                used: None,
                limit: None,
            });
        }
    }
}

// ============================================================================
// 11. Hermes Agent
// ============================================================================

async fn collect_hermes(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let hermes_dir = home.join(".hermes");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    let Some(auth) = read_json_file(&hermes_dir.join("auth.json")) else {
        return snapshot;
    };

    parse_hermes_auth_payload(&auth, &mut snapshot);
    snapshot
}

fn parse_hermes_auth_payload(auth: &Value, snapshot: &mut AgentSubscriptionQuota) {
    let active_provider = non_empty_str(auth.get("active_provider"));
    if let Some(ref provider) = active_provider {
        snapshot.plan_label = Some(title_case_plan(provider));
    }

    let mut total_pool_entries = 0usize;
    let mut healthy_entries = 0usize;
    let mut total_requests = 0u64;

    if let Some(pool) = auth.get("credential_pool").and_then(Value::as_object) {
        for (provider_name, entries) in pool {
            let Some(list) = entries.as_array() else {
                continue;
            };
            for entry in list {
                total_pool_entries += 1;
                let label = non_empty_str(entry.get("label"))
                    .unwrap_or_else(|| format!("{provider_name} #{total_pool_entries}"));
                let status =
                    non_empty_str(entry.get("last_status")).unwrap_or_else(|| "ok".to_string());
                let reqs = entry
                    .get("request_count")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                total_requests = total_requests.saturating_add(reqs);
                let is_healthy = !status.eq_ignore_ascii_case("rate_limited")
                    && !status.eq_ignore_ascii_case("error");
                if is_healthy {
                    healthy_entries += 1;
                }
                if snapshot.account_label.is_none() {
                    snapshot.account_label = Some(label.clone());
                }
                let detail_val = if reqs > 0 {
                    format!("{status} · {reqs} reqs")
                } else {
                    status
                };
                push_detail(&mut snapshot.details, label, detail_val);
            }
        }
    }

    if total_pool_entries > 0 {
        snapshot.auth_mode = Some("Credential Pool".to_string());
        snapshot.status = AgentQuotaStatus::Available;
        let pct = (healthy_entries as f64 / total_pool_entries as f64) * 100.0;
        let mut window = AgentQuotaWindow::from_remaining_percent(
            "hermes_pool",
            "Healthy credentials",
            AgentQuotaWindowKind::RateLimit,
            pct,
        );
        window.remaining_amount = Some(healthy_entries as f64);
        window.limit_amount = Some(total_pool_entries as f64);
        window.used_amount = Some((total_pool_entries - healthy_entries) as f64);
        window.unit = Some("accounts".to_string());
        window.detail = Some(format!(
            "{healthy_entries}/{total_pool_entries} ready · {total_requests} reqs"
        ));
        snapshot.windows.push(window);
        return;
    }

    if let Some(providers) = auth.get("providers").and_then(Value::as_object)
        && !providers.is_empty()
    {
        let names = providers.keys().cloned().collect::<Vec<_>>().join(", ");
        snapshot.auth_mode = Some("Provider Auth".to_string());
        snapshot.status = AgentQuotaStatus::LocalOnly;
        push_detail(&mut snapshot.details, "Configured providers", names);
    }
}

// ============================================================================
// 12. Cline
// ============================================================================

async fn collect_cline(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let data_dir = home.join(".cline/data");
    let global_state = read_json_file(&data_dir.join("globalState.json"));
    let secrets = read_json_file(&data_dir.join("secrets.json"));

    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(state) = global_state.as_ref() {
        if let Some(provider) = non_empty_str(state.get("actModeApiProvider")) {
            snapshot.plan_label = Some(title_case_plan(&provider));
            push_detail(&mut snapshot.details, "Act provider", provider);
        }
        if let Some(model) = non_empty_str(state.get("actModeApiModelId")) {
            push_detail(&mut snapshot.details, "Act model", model);
        }
        if let Some(plan_model) = non_empty_str(state.get("planModeApiModelId")) {
            push_detail(&mut snapshot.details, "Plan model", plan_model);
        }
    }

    let has_cline_account = secrets
        .as_ref()
        .and_then(Value::as_object)
        .is_some_and(|s| {
            ["clineAccountId", "cline:clineAccountId", "clineApiKey"]
                .iter()
                .any(|k| {
                    s.get(*k)
                        .and_then(Value::as_str)
                        .is_some_and(|v| !v.trim().is_empty())
                })
        });

    if has_cline_account {
        snapshot.auth_mode = Some("Cline Account".to_string());
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.note = Some(
            "Signed in locally; check live credit balance via /account inside Cline CLI"
                .to_string(),
        );
        return snapshot;
    }

    if let Some(Value::Object(map)) = secrets {
        let configured_keys: Vec<String> = map
            .iter()
            .filter(|(_, v)| v.as_str().is_some_and(|s| !s.trim().is_empty()))
            .map(|(k, _)| k.trim_end_matches("ApiKey").to_string())
            .collect();
        if !configured_keys.is_empty() {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            push_detail(
                &mut snapshot.details,
                "Key providers",
                configured_keys.join(", "),
            );
            snapshot.note = Some("Configured with direct provider API keys".to_string());
            return snapshot;
        }
    }

    if !snapshot.details.is_empty() {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.note = Some("Local Cline configuration found".to_string());
    }
    snapshot
}

// ============================================================================
// 13. OpenCode
// ============================================================================

async fn collect_opencode(
    agent_id: &AgentId,
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(Value::Object(map)) = read_json_file(&home.join(".local/share/opencode/auth.json"))
    {
        let mut oauth_providers = Vec::new();
        let mut api_providers = Vec::new();
        for (provider, entry) in map {
            let kind = non_empty_str(entry.get("type")).unwrap_or_default();
            if kind.eq_ignore_ascii_case("oauth") {
                oauth_providers.push(provider);
            } else {
                api_providers.push(provider);
            }
        }
        if !oauth_providers.is_empty() {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("OAuth".to_string());
            snapshot.plan_label = Some(oauth_providers.join(" · "));
            push_detail(
                &mut snapshot.details,
                "OAuth providers",
                oauth_providers.join(", "),
            );
        } else if !api_providers.is_empty() {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.plan_label = Some(api_providers.join(" · "));
            push_detail(
                &mut snapshot.details,
                "API providers",
                api_providers.join(", "),
            );
        }
    }

    if let Some(cfg) = read_json_file(&home.join(".config/opencode/opencode.json"))
        && let Some(model) = non_empty_str(cfg.get("model"))
    {
        push_detail(&mut snapshot.details, "Default model", model);
    }

    // Optionally surface 7d stats reported by OpenCode CLI itself.
    let opencode_candidates =
        cli_launch_candidates(Some(agent_id), &["opencode"], home, managed_installs);
    if let Some(raw) =
        run_cli_candidates_capture(&opencode_candidates, &["stats", "--days", "7"], CLI_TIMEOUT)
            .await
    {
        parse_opencode_stats_text(&raw, &mut snapshot);
    }

    if snapshot.status.has_account_presence() && snapshot.note.is_none() {
        snapshot.note = Some(
            "OpenCode routes through configured provider accounts without a unified quota API"
                .to_string(),
        );
    }
    snapshot
}

fn parse_opencode_stats_text(raw: &str, snapshot: &mut AgentSubscriptionQuota) {
    for line in raw.lines() {
        let cleaned = line.replace(['│', '┌', '┐', '└', '┘', '─', '├', '┤'], " ");
        let trimmed = cleaned.trim();
        for prefix in [
            "Sessions",
            "Messages",
            "Total Cost",
            "Input",
            "Output",
            "Cache Read",
        ] {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let value = rest.trim().trim_start_matches(':').trim();
                if !value.is_empty() && value != "0" && value != "$0.00" {
                    push_detail(
                        &mut snapshot.details,
                        format!("CLI 7d {prefix}"),
                        value.to_string(),
                    );
                }
            }
        }
    }
}

// ============================================================================
// 14. Pi
// ============================================================================

async fn collect_pi(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let pi_dir = home.join(".pi/agent");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(Value::Object(map)) = read_json_file(&pi_dir.join("auth.json")) {
        let mut oauth = Vec::new();
        let mut api = Vec::new();
        for (provider, entry) in map {
            let kind = non_empty_str(entry.get("type")).unwrap_or_default();
            if kind.eq_ignore_ascii_case("oauth") {
                oauth.push(provider);
            } else {
                api.push(provider);
            }
        }
        if !oauth.is_empty() {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("OAuth".to_string());
            snapshot.plan_label = Some(oauth.join(" · "));
            push_detail(&mut snapshot.details, "OAuth providers", oauth.join(", "));
        } else if !api.is_empty() {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.plan_label = Some(api.join(" · "));
            push_detail(&mut snapshot.details, "API providers", api.join(", "));
        }
    }

    if let Some(settings) = read_json_file(&pi_dir.join("settings.json")) {
        if let Some(provider) = non_empty_str(settings.get("defaultProvider")) {
            push_detail(&mut snapshot.details, "Default provider", provider);
        }
        if let Some(model) = non_empty_str(settings.get("defaultModel")) {
            push_detail(&mut snapshot.details, "Default model", model);
        }
    }

    if snapshot.status.has_account_presence() {
        snapshot.note = Some("Multi-provider Pi auth detected locally".to_string());
    }
    snapshot
}

// ============================================================================
// 15. CodeBuddy Code
// ============================================================================

async fn collect_codebuddy(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let dir = home.join(".codebuddy");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(user_state) = read_json_file(&dir.join("user-state.json")) {
        snapshot.account_label = non_empty_str(
            user_state
                .get("email")
                .or_else(|| user_state.get("username"))
                .or_else(|| user_state.get("userName"))
                .or_else(|| user_state.get("uid")),
        );
        if let Some(plan) = non_empty_str(
            user_state
                .get("plan")
                .or_else(|| user_state.get("tier"))
                .or_else(|| user_state.get("subscription")),
        ) {
            snapshot.plan_label = Some(title_case_plan(&plan));
        }
    }

    if let Some(settings) = read_json_file(&dir.join("settings.json"))
        && let Some(model) = non_empty_str(
            settings
                .get("model")
                .or_else(|| settings.get("defaultModel")),
        )
    {
        push_detail(&mut snapshot.details, "Default model", model);
    }

    // Inspect CodeBuddy local_storage JSON files for login presence without exposing tokens.
    let storage_dir = dir.join("local_storage");
    if std::fs::symlink_metadata(&storage_dir).is_ok_and(|meta| meta.file_type().is_dir())
        && let Ok(entries) = std::fs::read_dir(&storage_dir)
    {
        for entry in entries.flatten().take(12) {
            if !entry
                .file_type()
                .is_ok_and(|ft| !ft.is_symlink() && ft.is_file())
            {
                continue;
            }
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(val) = read_json_file(&path) else {
                continue;
            };
            if snapshot.account_label.is_none() {
                snapshot.account_label = non_empty_str(
                    val.get("email")
                        .or_else(|| val.get("nickName"))
                        .or_else(|| val.get("userName")),
                );
            }
            if snapshot.plan_label.is_none()
                && let Some(plan) = non_empty_str(val.get("plan").or_else(|| val.get("vipType")))
            {
                snapshot.plan_label = Some(title_case_plan(&plan));
            }
        }
    }

    if snapshot.account_label.is_some() || snapshot.plan_label.is_some() {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some("CodeBuddy Account".to_string());
        snapshot.note =
            Some("CodeBuddy local state found; CLI does not expose a public quota API".to_string());
    } else if dir.is_dir() && !snapshot.details.is_empty() {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.note = Some("CodeBuddy configuration found locally".to_string());
    }
    snapshot
}

// ============================================================================
// 16. Devin CLI
// ============================================================================

async fn collect_devin(
    agent_id: &AgentId,
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    for candidate in [
        home.join(".devin/auth.json"),
        home.join(".devin/config.json"),
        home.join(".config/devin/auth.json"),
        home.join(".config/devin/config.json"),
    ] {
        if let Some(val) = read_json_file(&candidate) {
            if snapshot.account_label.is_none() {
                snapshot.account_label = non_empty_str(
                    val.get("email")
                        .or_else(|| val.get("user"))
                        .or_else(|| val.get("org")),
                );
            }
            if snapshot.plan_label.is_none()
                && let Some(plan) = non_empty_str(val.get("plan").or_else(|| val.get("tier")))
            {
                snapshot.plan_label = Some(title_case_plan(&plan));
            }
            if snapshot.account_label.is_some()
                || val.get("access_token").is_some()
                || val.get("token").is_some()
            {
                snapshot.status = AgentQuotaStatus::LocalOnly;
                snapshot.auth_mode = Some("Devin Account".to_string());
            }
        }
    }

    let devin_candidates =
        cli_launch_candidates(Some(agent_id), &["devin"], home, managed_installs);
    if let Some(raw) =
        run_cli_candidates_capture(&devin_candidates, &["auth", "status"], CLI_TIMEOUT).await
    {
        for line in raw.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Logged in as")
                && snapshot.account_label.is_none()
            {
                snapshot.account_label =
                    Some(rest.trim().trim_start_matches(':').trim().to_string());
                snapshot.status = AgentQuotaStatus::LocalOnly;
                snapshot.auth_mode = Some("Devin Account".to_string());
                snapshot.source = "cli".to_string();
            }
        }
    }

    if snapshot.status == AgentQuotaStatus::LocalOnly && snapshot.note.is_none() {
        snapshot.note = Some(
            "Signed in to Devin CLI; live ACU quota is shown in the Devin dashboard".to_string(),
        );
    }
    snapshot
}

// ============================================================================
// 17. Qwen Code
// ============================================================================

async fn collect_qwen_code(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let dir = home.join(".qwen");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(oauth) = read_json_file(&dir.join("oauth_creds.json")) {
        snapshot.account_label = non_empty_str(
            oauth
                .get("email")
                .or_else(|| oauth.get("account"))
                .or_else(|| oauth.get("user")),
        );
        if oauth.get("access_token").is_some()
            || oauth.get("refresh_token").is_some()
            || snapshot.account_label.is_some()
        {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("Qwen OAuth".to_string());
            if let Some(resource) = non_empty_str(oauth.get("resource_url")) {
                push_detail(&mut snapshot.details, "Endpoint", resource);
            }
        }
    }

    if let Some(settings) = read_json_file(&dir.join("settings.json")) {
        if let Some(model) = non_empty_str(
            settings
                .pointer("/model/name")
                .or_else(|| settings.get("model")),
        ) {
            push_detail(&mut snapshot.details, "Default model", model);
        }
        if let Some(auth_type) = non_empty_str(
            settings
                .pointer("/security/auth/selectedType")
                .or_else(|| settings.get("selectedAuthType")),
        ) {
            push_detail(&mut snapshot.details, "Auth type", auth_type);
        }
    }

    if snapshot.status == AgentQuotaStatus::Unauthenticated
        && (std::env::var_os("DASHSCOPE_API_KEY").is_some_and(|v| !v.is_empty())
            || std::env::var_os("OPENAI_API_KEY").is_some_and(|v| !v.is_empty()))
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
    }

    if snapshot.status.has_account_presence() && snapshot.note.is_none() {
        snapshot.note = Some(
            "Qwen Code local auth detected; CLI does not expose a public quota API".to_string(),
        );
    }
    snapshot
}

// ============================================================================
// 18. TRAE CLI
// ============================================================================

async fn collect_trae(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let dir = home.join(".trae");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    for candidate in [dir.join("auth.json"), dir.join("credentials.json")] {
        let Some(val) = read_json_file(&candidate) else {
            continue;
        };
        if snapshot.account_label.is_none() {
            snapshot.account_label = non_empty_str(
                val.get("email")
                    .or_else(|| val.get("user"))
                    .or_else(|| val.get("username"))
                    .or_else(|| val.get("account")),
            );
        }
        if snapshot.plan_label.is_none()
            && let Some(plan) = non_empty_str(val.get("plan").or_else(|| val.get("tier")))
        {
            snapshot.plan_label = Some(title_case_plan(&plan));
        }
        if snapshot.account_label.is_some()
            || val.get("access_token").is_some()
            || val.get("token").is_some()
        {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("TRAE Account".to_string());
        }
    }

    if let Some(raw_toml) = read_text_file(&dir.join("traecli.toml")) {
        for line in raw_toml.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') {
                continue;
            }
            if let Some((key, raw_val)) = trimmed.split_once('=') {
                let key = key.trim();
                let value = raw_val
                    .split('#')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches(['"', '\'']);
                if value.is_empty() {
                    continue;
                }
                if key == "model" {
                    push_detail(&mut snapshot.details, "Default model", value.to_string());
                } else if key == "provider" {
                    push_detail(&mut snapshot.details, "Provider", value.to_string());
                }
            }
        }
    }

    if snapshot.status == AgentQuotaStatus::Unauthenticated
        && std::env::var_os("TRAE_API_KEY").is_some_and(|v| !v.is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
    }

    if snapshot.status.has_account_presence() && snapshot.note.is_none() {
        snapshot.note = Some(
            "TRAE CLI local account state detected; live plan quota is shown in the TRAE dashboard"
                .to_string(),
        );
    }
    snapshot
}

// ============================================================================
// 19 & 20. OMP / Kimchi (Pi-family multi-provider auth)
// ============================================================================

async fn collect_pi_family(agent_id: &AgentId, dir: &Path, label: &str) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(Value::Object(map)) = read_json_file(&dir.join("auth.json")) {
        let mut oauth = Vec::new();
        let mut api = Vec::new();
        for (provider, entry) in map {
            let kind = non_empty_str(entry.get("type")).unwrap_or_default();
            if kind.eq_ignore_ascii_case("oauth") {
                oauth.push(provider);
            } else {
                api.push(provider);
            }
        }
        oauth.sort();
        api.sort();
        if !oauth.is_empty() {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("OAuth".to_string());
            snapshot.plan_label = Some(oauth.join(" · "));
            push_detail(&mut snapshot.details, "OAuth providers", oauth.join(", "));
        } else if !api.is_empty() {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.plan_label = Some(api.join(" · "));
            push_detail(&mut snapshot.details, "API providers", api.join(", "));
        }
    }

    if let Some(settings) = read_json_file(&dir.join("settings.json")) {
        if let Some(provider) = non_empty_str(
            settings
                .get("defaultProvider")
                .or_else(|| settings.get("provider")),
        ) {
            push_detail(&mut snapshot.details, "Default provider", provider);
        }
        if let Some(model) = non_empty_str(
            settings
                .get("defaultModel")
                .or_else(|| settings.get("model")),
        ) {
            push_detail(&mut snapshot.details, "Default model", model);
        }
    }

    if snapshot.status.has_account_presence() {
        snapshot.note = Some(format!("Multi-provider {label} auth detected locally"));
    }
    snapshot
}

// ============================================================================
// 21. Kilo CLI (OpenCode-family)
// ============================================================================

async fn collect_kilo(
    agent_id: &AgentId,
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(Value::Object(map)) = read_json_file(&home.join(".local/share/kilo/auth.json")) {
        let mut oauth_providers = Vec::new();
        let mut api_providers = Vec::new();
        for (provider, entry) in map {
            let kind = non_empty_str(entry.get("type")).unwrap_or_default();
            if kind.eq_ignore_ascii_case("oauth") {
                oauth_providers.push(provider);
            } else {
                api_providers.push(provider);
            }
        }
        oauth_providers.sort();
        api_providers.sort();
        if !oauth_providers.is_empty() {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("OAuth".to_string());
            snapshot.plan_label = Some(oauth_providers.join(" · "));
            push_detail(
                &mut snapshot.details,
                "OAuth providers",
                oauth_providers.join(", "),
            );
        } else if !api_providers.is_empty() {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.plan_label = Some(api_providers.join(" · "));
            push_detail(
                &mut snapshot.details,
                "API providers",
                api_providers.join(", "),
            );
        }
    }

    if let Some(cfg) = read_json_file(&home.join(".config/kilo/kilo.json"))
        && let Some(model) = non_empty_str(cfg.get("model"))
    {
        push_detail(&mut snapshot.details, "Default model", model);
    }

    if snapshot.status == AgentQuotaStatus::Unauthenticated
        && std::env::var_os("KILO_API_KEY").is_some_and(|v| !v.is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
    }

    let kilo_candidates = cli_launch_candidates(Some(agent_id), &["kilo"], home, managed_installs);
    if let Some(raw) =
        run_cli_candidates_capture(&kilo_candidates, &["stats", "--days", "7"], CLI_TIMEOUT).await
    {
        parse_opencode_stats_text(&raw, &mut snapshot);
    }

    if snapshot.status.has_account_presence() && snapshot.note.is_none() {
        snapshot.note = Some(
            "Kilo routes through configured provider accounts without a unified quota API"
                .to_string(),
        );
    }
    snapshot
}

// ============================================================================
// 22. Docker Agent (cagent)
// ============================================================================

async fn collect_cagent(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let dir = home.join(".cagent");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(docker_cfg) = read_json_file(&home.join(".docker/config.json"))
        && docker_cfg
            .get("auths")
            .and_then(Value::as_object)
            .is_some_and(|auths| !auths.is_empty())
    {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some("Docker Auth".to_string());
    }

    if snapshot.status == AgentQuotaStatus::Unauthenticated {
        let env_providers: Vec<&str> = [
            ("OPENAI_API_KEY", "OpenAI"),
            ("ANTHROPIC_API_KEY", "Anthropic"),
            ("GEMINI_API_KEY", "Gemini"),
        ]
        .into_iter()
        .filter(|(key, _)| std::env::var_os(key).is_some_and(|v| !v.is_empty()))
        .map(|(_, label)| label)
        .collect();
        if !env_providers.is_empty() {
            snapshot.status = AgentQuotaStatus::ApiKeyOnly;
            snapshot.auth_mode = Some("API Key".to_string());
            snapshot.plan_label = Some(env_providers.join(" · "));
        }
    }

    // Surface cumulative local session token/cost stats from `~/.cagent/session.db`.
    let db_path = dir.join("session.db");
    if db_path.is_file()
        && let Ok(conn) = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        && let Ok((sessions, input_tokens, output_tokens, total_cost)) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0), COALESCE(SUM(cost), 0.0) FROM sessions",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, f64>(3)?,
                ))
            },
        )
        && sessions > 0
    {
        push_detail(
            &mut snapshot.details,
            "Local sessions",
            sessions.to_string(),
        );
        if input_tokens > 0 || output_tokens > 0 {
            push_detail(
                &mut snapshot.details,
                "Recorded tokens",
                format!("{input_tokens} in / {output_tokens} out"),
            );
        }
        if total_cost > 0.0 {
            push_detail(
                &mut snapshot.details,
                "Recorded cost",
                format!("${total_cost:.4}"),
            );
        }
        if snapshot.status == AgentQuotaStatus::Unauthenticated {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("Local Session DB".to_string());
        }
    }

    if snapshot.status.has_account_presence() && snapshot.note.is_none() {
        snapshot.note = Some(
            "Docker Agent uses configured model providers and local SQLite session telemetry"
                .to_string(),
        );
    }
    snapshot
}

// ============================================================================
// 23. Kiro CLI
// ============================================================================

async fn collect_kiro(
    agent_id: &AgentId,
    home: &Path,
    managed_installs: Option<&crate::AgentInstallService>,
) -> AgentSubscriptionQuota {
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(settings) = read_json_file(&home.join(".kiro/settings.json"))
        && let Some(model) = non_empty_str(settings.get("model"))
    {
        push_detail(&mut snapshot.details, "Default model", model);
    }

    let kiro_candidates =
        cli_launch_candidates(Some(agent_id), &["kiro-cli"], home, managed_installs);
    if let Some(raw) = run_cli_candidates_capture(&kiro_candidates, &["whoami"], CLI_TIMEOUT).await
    {
        let first_line = raw
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty() && !line.to_ascii_lowercase().contains("not logged in"));
        if let Some(identity) = first_line {
            snapshot.account_label = Some(identity.to_string());
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("Kiro Account".to_string());
            snapshot.source = "cli".to_string();
        }
    }

    if snapshot.status == AgentQuotaStatus::LocalOnly && snapshot.note.is_none() {
        snapshot.note = Some(
            "Signed in to Kiro CLI; credit usage is managed in the Kiro account portal".to_string(),
        );
    }
    snapshot
}

// ============================================================================
// 24. Goose
// ============================================================================

async fn collect_goose(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let config_dir = home.join(".config/goose");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    if let Some(raw_yaml) = read_text_file(&config_dir.join("config.yaml")) {
        for line in raw_yaml.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("GOOSE_PROVIDER:") {
                let value = rest.trim().trim_matches(['"', '\'']);
                if !value.is_empty() {
                    snapshot.plan_label = Some(title_case_plan(value));
                    push_detail(&mut snapshot.details, "Provider", value.to_string());
                }
            } else if let Some(rest) = trimmed.strip_prefix("GOOSE_MODEL:") {
                let value = rest.trim().trim_matches(['"', '\'']);
                if !value.is_empty() {
                    push_detail(&mut snapshot.details, "Default model", value.to_string());
                }
            }
        }
    }

    if config_dir.join("secrets.yaml").is_file() || snapshot.plan_label.is_some() {
        snapshot.status = AgentQuotaStatus::LocalOnly;
        snapshot.auth_mode = Some("Goose Provider Config".to_string());
        snapshot.note = Some(
            "Goose routes through your configured LLM provider without a unified quota API"
                .to_string(),
        );
    }
    snapshot
}

// ============================================================================
// 25 & 26. Qoder & Qoder CN
// ============================================================================

async fn collect_qoder(agent_id: &AgentId, home: &Path, is_cn: bool) -> AgentSubscriptionQuota {
    let dir = if is_cn {
        home.join(".qoder-cn")
    } else {
        home.join(".qoder")
    };
    let label = if is_cn { "Qoder CN" } else { "Qoder" };
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    for candidate in [dir.join("auth.json"), dir.join("credentials.json")] {
        let Some(val) = read_json_file(&candidate) else {
            continue;
        };
        if snapshot.account_label.is_none() {
            snapshot.account_label = non_empty_str(
                val.get("email")
                    .or_else(|| val.get("user"))
                    .or_else(|| val.get("username"))
                    .or_else(|| val.get("nickName")),
            );
        }
        if snapshot.plan_label.is_none()
            && let Some(plan) = non_empty_str(val.get("plan").or_else(|| val.get("tier")))
        {
            snapshot.plan_label = Some(title_case_plan(&plan));
        }
        if snapshot.account_label.is_some()
            || val.get("access_token").is_some()
            || val.get("token").is_some()
        {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some(format!("{label} Account"));
        }
    }

    if let Some(settings) = read_json_file(&dir.join("settings.json"))
        && let Some(model) = non_empty_str(
            settings
                .get("model")
                .or_else(|| settings.get("defaultModel")),
        )
    {
        push_detail(&mut snapshot.details, "Default model", model);
    }

    if snapshot.status == AgentQuotaStatus::Unauthenticated
        && std::env::var_os("QODER_API_KEY").is_some_and(|v| !v.is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
    }

    if snapshot.status.has_account_presence() && snapshot.note.is_none() {
        snapshot.note = Some(format!(
            "{label} local account detected; CLI does not expose a public quota API"
        ));
    }
    snapshot
}

// ============================================================================
// 27. Factory Droid
// ============================================================================

async fn collect_factory_droid(agent_id: &AgentId, home: &Path) -> AgentSubscriptionQuota {
    let dir = home.join(".factory");
    let mut snapshot = empty_snapshot(
        agent_id,
        AgentQuotaStatus::Unauthenticated,
        "local_state",
        None,
    );

    for candidate in [dir.join("auth.json"), dir.join("credentials.json")] {
        let Some(val) = read_json_file(&candidate) else {
            continue;
        };
        if snapshot.account_label.is_none() {
            snapshot.account_label = non_empty_str(
                val.get("email")
                    .or_else(|| val.get("user"))
                    .or_else(|| val.get("account")),
            );
        }
        if snapshot.plan_label.is_none()
            && let Some(plan) = non_empty_str(val.get("plan").or_else(|| val.get("tier")))
        {
            snapshot.plan_label = Some(title_case_plan(&plan));
        }
        if snapshot.account_label.is_some()
            || val.get("access_token").is_some()
            || val.get("token").is_some()
        {
            snapshot.status = AgentQuotaStatus::LocalOnly;
            snapshot.auth_mode = Some("Factory Account".to_string());
        }
    }

    if let Some(settings) = read_json_file(&dir.join("settings.json"))
        && let Some(model) = non_empty_str(
            settings
                .get("model")
                .or_else(|| settings.get("defaultModel")),
        )
    {
        push_detail(&mut snapshot.details, "Default model", model);
    }

    if snapshot.status == AgentQuotaStatus::Unauthenticated
        && std::env::var_os("FACTORY_API_KEY").is_some_and(|v| !v.is_empty())
    {
        snapshot.status = AgentQuotaStatus::ApiKeyOnly;
        snapshot.auth_mode = Some("API Key".to_string());
    }

    if snapshot.status.has_account_presence() && snapshot.note.is_none() {
        snapshot.note = Some(
            "Factory Droid local auth detected; token usage is shown in the Factory dashboard"
                .to_string(),
        );
    }
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_statusline_rate_limits_and_extra_usage() {
        let payload = serde_json::json!({
            "rate_limits": {
                "five_hour": {
                    "used_percentage": 24.5,
                    "resets_at": "2026-11-29T18:00:00Z"
                },
                "seven_day": {
                    "used_percentage": 61.0,
                    "resets_at": "2026-12-03T00:00:00Z"
                },
                "seven_day_sonnet": {
                    "utilization": 12.0,
                    "resets_at": "2026-12-03T00:00:00Z"
                },
                "extra_usage": {
                    "is_enabled": true,
                    "monthly_limit": 5000,
                    "used_credits": 1250,
                    "utilization": 25.0,
                    "currency": "USD"
                }
            }
        });
        let agent_id = AgentId::parse("claude").unwrap();
        let mut snapshot = empty_snapshot(
            &agent_id,
            AgentQuotaStatus::Available,
            "local_statusline",
            None,
        );
        parse_claude_rate_limits_payload(&payload, &mut snapshot);

        assert_eq!(snapshot.windows.len(), 4);
        assert_eq!(snapshot.windows[0].label, "5h window");
        assert_eq!(snapshot.windows[0].effective_used_percent(), Some(24.5));
        assert_eq!(
            snapshot.windows[0].effective_remaining_percent(),
            Some(75.5)
        );
        assert!(snapshot.windows[0].resets_at_ms.is_some());
        assert_eq!(snapshot.balances.len(), 1);
        assert!((snapshot.balances[0].total - 37.5).abs() < 0.01);
    }

    #[test]
    fn parses_codex_app_server_account_and_rate_limits() {
        let account_result = serde_json::json!({
            "account": {
                "type": "chatgpt",
                "email": "dev@example.com",
                "planType": "pro",
                "workspaceName": "Acme"
            }
        });
        let rate_limits_result = serde_json::json!({
            "rateLimits": {
                "planType": "pro",
                "primary": {
                    "usedPercent": 15.0,
                    "windowDurationMins": 300,
                    "resetsAt": 1795970000
                },
                "secondary": {
                    "usedPercent": 42.0,
                    "windowDurationMins": 10080,
                    "resetsAt": 1796500000
                },
                "credits": {
                    "hasCredits": true,
                    "unlimited": false,
                    "balance": "19.50"
                }
            },
            "rateLimitsByLimitId": {
                "codex": {
                    "primary": { "usedPercent": 15.0, "windowDurationMins": 300 }
                },
                "code_review": {
                    "limitName": "Code Review",
                    "primary": { "usedPercent": 30.0, "windowDurationMins": 10080 }
                }
            }
        });
        let agent_id = AgentId::parse("codex").unwrap();
        let mut snapshot = empty_snapshot(
            &agent_id,
            AgentQuotaStatus::Unauthenticated,
            "local_state",
            None,
        );
        assert!(parse_codex_app_server_account(
            &account_result,
            &mut snapshot
        ));
        parse_codex_app_server_rate_limits(&rate_limits_result, &mut snapshot);

        assert_eq!(snapshot.account_label.as_deref(), Some("dev@example.com"));
        assert_eq!(snapshot.plan_label.as_deref(), Some("Pro"));
        assert_eq!(snapshot.windows.len(), 3);
        assert_eq!(snapshot.windows[0].label, "5h window");
        assert_eq!(snapshot.windows[0].effective_used_percent(), Some(15.0));
        assert_eq!(snapshot.windows[1].label, "7d window");
        assert_eq!(snapshot.windows[1].effective_used_percent(), Some(42.0));
        assert_eq!(snapshot.windows[2].label, "Code Review · 7d window");
        assert_eq!(snapshot.balances.len(), 1);
        assert!((snapshot.balances[0].total - 19.5).abs() < 0.01);
    }

    #[test]
    fn parses_antigravity_cli_quota_json_and_tsv_fallback() {
        let payload = serde_json::json!({
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "description": "Models within this group: Gemini 4 Neon, Gemini 3.8 Flash",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 0.92,
                                    "reset_time": "2026-12-05T15:43:03Z"
                                },
                                {
                                    "id": "gemini-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 0.94,
                                    "reset_time": "2026-11-29T13:06:41Z"
                                }
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "description": "Models within this group: Claude Opus 5.5, GPT-OSS 120B",
                            "buckets": [
                                {
                                    "id": "3p-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 1.0,
                                    "reset_time": "1970-01-01T00:00:00Z"
                                },
                                {
                                    "id": "3p-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 1.0,
                                    "reset_time": "1970-01-01T00:00:00Z"
                                }
                            ]
                        }
                    ]
                }
            }
        });
        let agent_id = AgentId::parse("antigravity").unwrap();
        let mut snapshot =
            empty_snapshot(&agent_id, AgentQuotaStatus::Available, "cli_command", None);
        parse_antigravity_cli_quota_payload(&payload, &mut snapshot);

        assert_eq!(snapshot.windows.len(), 4);
        assert_eq!(snapshot.windows[0].label, "Gemini · 5h");
        assert!((snapshot.windows[0].effective_remaining_percent().unwrap() - 94.0).abs() < 0.01);
        assert!(snapshot.windows[0].resets_at_ms.is_some());
        assert_eq!(snapshot.windows[1].label, "Gemini · 7d");
        assert!((snapshot.windows[1].effective_remaining_percent().unwrap() - 92.0).abs() < 0.01);
        assert_eq!(snapshot.windows[2].label, "Claude & GPT · 5h");
        assert_eq!(snapshot.windows[2].resets_at_ms, None);
        assert_eq!(snapshot.windows[3].label, "Claude & GPT · 7d");
        assert_eq!(snapshot.windows[3].resets_at_ms, None);
        assert_eq!(snapshot.details.len(), 2);

        let tsv_payload = serde_json::json!({
            "response": "Gemini Models\tFive Hour Limit Remaining\t88%\t2026-11-29T13:06:41Z\nClaude and GPT models\tWeekly Limit Remaining\t100%\t1970-01-01T00:00:00Z\n"
        });
        let mut tsv_snapshot =
            empty_snapshot(&agent_id, AgentQuotaStatus::Available, "cli_command", None);
        parse_antigravity_cli_quota_payload(&tsv_payload, &mut tsv_snapshot);
        assert_eq!(tsv_snapshot.windows.len(), 2);
        assert_eq!(tsv_snapshot.windows[0].label, "Gemini · 5h");
        assert_eq!(
            tsv_snapshot.windows[0].effective_remaining_percent(),
            Some(88.0)
        );
        assert!(tsv_snapshot.windows[0].resets_at_ms.is_some());
        assert_eq!(tsv_snapshot.windows[1].label, "Claude & GPT · 7d");
        assert_eq!(tsv_snapshot.windows[1].resets_at_ms, None);
    }

    #[test]
    fn parses_gh_auth_status_accounts() {
        let logged_in = "github.com\n  ✓ Logged in to github.com account octocat (keyring)\n";
        assert_eq!(
            parse_gh_auth_status_user(logged_in),
            Some(("octocat".to_string(), true))
        );

        let expired = "github.com\n  X Failed to log in to github.com account octocat (default)\n";
        assert_eq!(
            parse_gh_auth_status_user(expired),
            Some(("octocat".to_string(), false))
        );
    }

    #[test]
    fn parses_zcode_local_cache_and_deepseek_and_hermes_payloads() {
        let zcode_payload = serde_json::json!({
            "data": {
                "level": "coding_pro",
                "limits": [
                    {
                        "type": "TOKENS_LIMIT",
                        "unit": 3,
                        "number": 5,
                        "percentage": 38,
                        "nextResetTime": 1795970000000i64
                    }
                ]
            }
        });
        let mut zcode = empty_snapshot(
            &AgentId::parse("zcode").unwrap(),
            AgentQuotaStatus::Available,
            "local_cache",
            None,
        );
        parse_zcode_local_cache_quota(&zcode_payload, &mut zcode);
        assert_eq!(zcode.windows.len(), 1);
        assert_eq!(zcode.windows[0].label, "5h token window");
        assert_eq!(zcode.windows[0].effective_used_percent(), Some(38.0));

        let ds_payload = serde_json::json!({
            "is_available": true,
            "balance_infos": [{
                "currency": "CNY",
                "total_balance": "42.80",
                "granted_balance": "10.00",
                "topped_up_balance": "32.80"
            }]
        });
        let mut ds = empty_snapshot(
            &AgentId::parse("deepseek-harness").unwrap(),
            AgentQuotaStatus::Available,
            "balance_api",
            None,
        );
        parse_deepseek_balance_payload(&ds_payload, &mut ds);
        assert_eq!(ds.balances.len(), 1);
        assert!((ds.balances[0].total - 42.8).abs() < 0.01);

        let hermes_payload = serde_json::json!({
            "active_provider": "openai",
            "credential_pool": {
                "openai": [
                    { "label": "work", "last_status": "ok", "request_count": 14 },
                    { "label": "backup", "last_status": "rate_limited", "request_count": 3 }
                ]
            }
        });
        let mut hermes = empty_snapshot(
            &AgentId::parse("hermes").unwrap(),
            AgentQuotaStatus::Unauthenticated,
            "local_state",
            None,
        );
        parse_hermes_auth_payload(&hermes_payload, &mut hermes);
        assert_eq!(hermes.status, AgentQuotaStatus::Available);
        assert_eq!(hermes.windows.len(), 1);
        assert_eq!(hermes.windows[0].effective_remaining_percent(), Some(50.0));
    }

    #[test]
    fn parses_antigravity_acp_usage_markdown() {
        let markdown = "\
### Session Usage
- **Session total:** data not available yet

### Quota Limits
- **Gemini Models**
  *(Models within this group: Gemini 4 Neon, Gemini 4 Carbon, Gemini 4 Hydrogen)*
  - **Weekly Limit Remaining:** 93% remaining (resets Dec 08, 2026, 08:48 UTC)
  - **Five Hour Limit Remaining:** 97% remaining (resets Dec 02, 2026, 16:31 UTC)
- **Claude and GPT models**
  *(Models within this group: Claude Opus 5.5, Claude Sonnet 5.5)*
  - **Weekly Limit Remaining:** 100% remaining (resets Dec 07, 2026, 08:27 UTC)
  - **Five Hour Limit Remaining:** 100% remaining
";
        let mut snapshot = empty_snapshot(
            &AgentId::parse("antigravity").unwrap(),
            AgentQuotaStatus::Unauthenticated,
            "acp_server",
            None,
        );
        parse_antigravity_acp_usage_markdown(markdown, &mut snapshot);
        assert_eq!(snapshot.windows.len(), 4);
        assert_eq!(snapshot.windows[0].label, "Gemini · 5h");
        assert_eq!(
            snapshot.windows[0].effective_remaining_percent(),
            Some(97.0)
        );
        assert_eq!(snapshot.windows[0].window_seconds, Some(5 * 3600));
        assert!(snapshot.windows[0].resets_at_ms.is_some());

        assert_eq!(snapshot.windows[1].label, "Gemini · 7d");
        assert_eq!(
            snapshot.windows[1].effective_remaining_percent(),
            Some(93.0)
        );
        assert_eq!(snapshot.windows[1].window_seconds, Some(7 * 86_400));
        assert!(snapshot.windows[1].resets_at_ms.is_some());

        assert_eq!(snapshot.windows[2].label, "Claude & GPT · 5h");
        assert_eq!(
            snapshot.windows[2].effective_remaining_percent(),
            Some(100.0)
        );
        assert_eq!(snapshot.windows[2].resets_at_ms, None);

        assert_eq!(snapshot.windows[3].label, "Claude & GPT · 7d");
        assert_eq!(
            snapshot.windows[3].effective_remaining_percent(),
            Some(100.0)
        );
        assert!(snapshot.windows[3].resets_at_ms.is_some());

        assert!(
            snapshot
                .details
                .iter()
                .any(|item| item.label == "Gemini" && item.value.contains("Gemini 4 Neon"))
        );
        assert!(
            snapshot
                .details
                .iter()
                .any(|item| item.label == "Claude & GPT" && item.value.contains("Claude Opus 5.5"))
        );

        // Antigravity 1.5.31+ renamed the heading from `### Quota Limits` to `### Quota`.
        let modern_markdown = "\
### Session
- **Session total:** data not available yet

### Quota
- **Gemini Models**
  *(Models within this group: Gemini 4 Neon, Gemini 4 Hydrogen)*
  - **Five Hour Limit Remaining:** 81% remaining (resets Dec 10, 2026, 05:00 UTC)
";
        let mut modern_snapshot = empty_snapshot(
            &AgentId::parse("antigravity").unwrap(),
            AgentQuotaStatus::Unauthenticated,
            "acp_server",
            None,
        );
        parse_antigravity_acp_usage_markdown(modern_markdown, &mut modern_snapshot);
        assert_eq!(modern_snapshot.windows.len(), 1);
        assert_eq!(modern_snapshot.windows[0].label, "Gemini · 5h");
        assert_eq!(
            modern_snapshot.windows[0].effective_remaining_percent(),
            Some(81.0)
        );
        assert!(modern_snapshot.windows[0].resets_at_ms.is_some());
    }

    #[test]
    fn antigravity_cli_log_reads_acp_server_logs_and_formats_agent_platform() {
        let temp = tempfile::tempdir().unwrap();
        let log_dir = temp.path().join(".gemini/antigravity-cli/log");
        std::fs::create_dir_all(&log_dir).unwrap();
        std::fs::write(
            log_dir.join("acp-server-20261218_100000-100.log"),
            "I1218 applyAuthResult: email=old@example.com, authMethod=oauth-personal\n",
        )
        .unwrap();
        std::fs::write(
            log_dir.join("acp-server-20261219_120000-200.log"),
            "I1219 applyAuthResult: email=new@example.com, authMethod=agent-platform\n",
        )
        .unwrap();

        let (email, method) = read_antigravity_cli_log_account(temp.path());
        assert_eq!(email.as_deref(), Some("new@example.com"));
        assert_eq!(method.as_deref(), Some("agent-platform"));
        assert_eq!(
            format_antigravity_acp_auth_mode("agent-platform"),
            "Gemini Enterprise (Agent Platform)"
        );
    }

    #[cfg(unix)]
    #[test]
    fn cli_launch_candidates_includes_user_bin_paths_and_probe_cleanup_is_safe() {
        let temp = tempfile::tempdir().unwrap();
        let agy_bin = temp.path().join(".gemini/antigravity-cli/bin/agy");
        std::fs::create_dir_all(agy_bin.parent().unwrap()).unwrap();
        std::fs::write(&agy_bin, b"#!/bin/sh\n").unwrap();

        let agy = AgentId::parse("antigravity").unwrap();
        let candidates = cli_launch_candidates(Some(&agy), &["agy"], temp.path(), None);
        assert!(
            candidates
                .iter()
                .any(|spec| spec.program == agy_bin.to_string_lossy())
        );

        let conv_dir = temp.path().join(".gemini/antigravity-acp/conversations");
        let brain_dir = temp.path().join(".gemini/antigravity-acp/brain/probe-123");
        let cli_conv_dir = temp.path().join(".gemini/antigravity-cli/conversations");
        let cli_brain_dir = temp.path().join(".gemini/antigravity-cli/brain/probe-123");
        std::fs::create_dir_all(&conv_dir).unwrap();
        std::fs::create_dir_all(&brain_dir).unwrap();
        std::fs::create_dir_all(&cli_conv_dir).unwrap();
        std::fs::create_dir_all(&cli_brain_dir).unwrap();
        let db_file = conv_dir.join("probe-123.db");
        let meta_file = conv_dir.join("probe-123.meta");
        let cli_db_file = cli_conv_dir.join("probe-123.db");
        let cli_summaries_db = temp
            .path()
            .join(".gemini/antigravity-cli/conversation_summaries.db");
        {
            let conn = rusqlite::Connection::open(&cli_summaries_db).unwrap();
            conn.execute_batch(
                "CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, title TEXT);
                 INSERT INTO conversation_summaries (conversation_id, title) VALUES ('probe-123', 'Probe');
                 INSERT INTO conversation_summaries (conversation_id, title) VALUES ('keep-456', 'Real Session');",
            )
            .unwrap();
        }
        std::fs::write(&db_file, b"").unwrap();
        std::fs::write(&meta_file, b"{}").unwrap();
        std::fs::write(brain_dir.join("artifact.txt"), b"probe").unwrap();
        std::fs::write(&cli_db_file, b"").unwrap();
        std::fs::write(cli_brain_dir.join("artifact.txt"), b"probe").unwrap();
        cleanup_antigravity_acp_probe_conversation(temp.path(), "probe-123");
        assert!(!db_file.exists());
        assert!(!meta_file.exists());
        assert!(!brain_dir.exists());
        assert!(!cli_db_file.exists());
        assert!(!cli_brain_dir.exists());
        {
            let conn = rusqlite::Connection::open(&cli_summaries_db).unwrap();
            let remaining: Vec<String> = conn
                .prepare(
                    "SELECT conversation_id FROM conversation_summaries ORDER BY conversation_id",
                )
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .map(|row| row.unwrap())
                .collect();
            assert_eq!(remaining, vec!["keep-456".to_string()]);
        }

        // Path traversal ids must be ignored.
        let outside = temp.path().join("outside.db");
        std::fs::write(&outside, b"keep").unwrap();
        cleanup_antigravity_acp_probe_conversation(temp.path(), "../../outside");
        assert!(outside.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn collect_antigravity_prefers_managed_acp_server_over_external_cli() {
        use std::os::unix::fs::PermissionsExt as _;

        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let acp_dir = home.join(".gemini/antigravity-acp");
        std::fs::create_dir_all(&acp_dir).unwrap();
        std::fs::write(
            acp_dir.join("acp_token.json"),
            r#"{"project_id":"demo-proj"}"#,
        )
        .unwrap();
        std::fs::write(
            acp_dir.join("settings.json"),
            r#"{"auth":{"type":"oauth-personal"}}"#,
        )
        .unwrap();

        // Install a fake `agy` CLI in user bin that records a marker if invoked.
        let cli_marker = temp.path().join("cli-invoked");
        let agy_cli = home.join(".gemini/antigravity-cli/bin/agy");
        std::fs::create_dir_all(agy_cli.parent().unwrap()).unwrap();
        std::fs::write(
            &agy_cli,
            format!(
                "#!/bin/sh\ntouch '{}'\necho '{{\"groups\":[]}}'\n",
                cli_marker.display()
            ),
        )
        .unwrap();
        let mut perms = std::fs::metadata(&agy_cli).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&agy_cli, perms).unwrap();

        // Register a fake Vibex-managed Antigravity ACP server.
        let db_path = temp.path().join("vibex.db");
        let managed_root = temp.path().join("managed-agents");
        let install_service = crate::AgentInstallService::new(
            &db_path,
            &managed_root,
            vibex_config_switch::ProviderConfigService::new(&db_path),
        )
        .unwrap();
        let install_root = managed_root.join("agents/antigravity/1.5.2-fixture");
        std::fs::create_dir_all(&install_root).unwrap();
        let acp_server = install_root.join("agy_acp_server.par");
        let server_script = r####"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
      ;;
    *'"method":"session/new"'*)
      printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"probe-acp-1","_meta":{"antigravity":{"tier":{"name":"Google AI Pro"}}}}}'
      ;;
    *'"method":"session/prompt"'*)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"### Quota Limits\n- **Gemini Models**\n  - **Five Hour Limit Remaining:** 88% remaining (resets Dec 08, 2026, 08:48 UTC)\n"}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
      exit 0
      ;;
  esac
done
"####;
        std::fs::write(&acp_server, server_script).unwrap();
        let mut server_perms = std::fs::metadata(&acp_server).unwrap().permissions();
        server_perms.set_mode(0o755);
        std::fs::set_permissions(&acp_server, server_perms).unwrap();
        std::fs::write(
            install_root.join("vibex-install.json"),
            serde_json::json!({
                "registryAgentId": "antigravity-acp",
                "version": "1.5.2",
                "fingerprint": "fixture",
                "distributionKind": "binary",
                "launch": {
                    "type": "binary",
                    "command": "agy_acp_server.par",
                    "args": ["--uid="]
                }
            })
            .to_string(),
        )
        .unwrap();
        {
            let mut conn = vibex_db::open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
            vibex_db::AgentManagedInstallationRepository::upsert(
                &conn,
                &vibex_db::AgentManagedInstallationRecord {
                    agent_id: AgentId::parse("antigravity").unwrap(),
                    registry_agent_id: "antigravity-acp".to_string(),
                    state: vibex_core::AgentManagedInstallState {
                        managed: true,
                        status: vibex_core::AgentManagedInstallStatus::Installed,
                        distribution_kind: Some(vibex_core::AgentManagedDistributionKind::Binary),
                        installed_version: Some("1.5.2".to_string()),
                        available_version: Some("1.5.2".to_string()),
                        last_error_code: None,
                        last_error_message: None,
                        updated_at_ms: Some(1),
                        progress: None,
                    },
                    install_root: Some(install_root.to_string_lossy().into_owned()),
                    command: Some(vibex_core::AgentCommandConfig {
                        command: acp_server.to_string_lossy().into_owned(),
                        args: vec!["--uid=".to_string()],
                    }),
                    updated_at_ms: 1,
                },
            )
            .unwrap();
        }

        let agent_id = AgentId::parse("antigravity").unwrap();
        let snapshot = collect_antigravity(&agent_id, &home, Some(&install_service)).await;
        assert_eq!(snapshot.status, AgentQuotaStatus::Available);
        assert_eq!(snapshot.source, "acp_server");
        assert_eq!(snapshot.plan_label.as_deref(), Some("Google AI Pro"));
        assert_eq!(
            snapshot.auth_mode.as_deref(),
            Some("Google OAuth (Personal)")
        );
        assert_eq!(snapshot.windows.len(), 1);
        assert_eq!(snapshot.windows[0].label, "Gemini · 5h");
        assert_eq!(
            snapshot.windows[0].effective_remaining_percent(),
            Some(88.0)
        );
        assert!(
            !cli_marker.exists(),
            "external agy CLI must not be invoked when Vibex-managed ACP server returns quota"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn collect_antigravity_unified_binary_prefers_usage_json_over_acp_probe() {
        use std::os::unix::fs::PermissionsExt as _;

        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let cli_cache = home.join(".gemini/antigravity-cli/cache");
        let cli_log_dir = home.join(".gemini/antigravity-cli/log");
        std::fs::create_dir_all(&cli_cache).unwrap();
        std::fs::create_dir_all(&cli_log_dir).unwrap();
        std::fs::write(
            cli_cache.join("acp-auth-state.json"),
            r#"{"methodId":"oauth-personal"}"#,
        )
        .unwrap();
        std::fs::write(
            cli_log_dir.join("acp-server-20261219_120000-42.log"),
            "I1219 applyAuthResult: email=tester@example.com, authMethod=oauth-personal\n",
        )
        .unwrap();

        let acp_marker = temp.path().join("acp-invoked");
        let db_path = temp.path().join("vibex.db");
        let managed_root = temp.path().join("managed-agents");
        let install_service = crate::AgentInstallService::new(
            &db_path,
            &managed_root,
            vibex_config_switch::ProviderConfigService::new(&db_path),
        )
        .unwrap();
        let install_root = managed_root.join("agents/antigravity/1.5.32-fixture");
        std::fs::create_dir_all(&install_root).unwrap();
        let unified_bin = install_root.join("antigravity");
        let script = format!(
            r####"#!/bin/sh
if [ "$1" = "usage" ] && [ "$2" = "--json" ]; then
  printf '%s\n' '{{"status":"SUCCESS","command":{{"name":"usage","data":{{"groups":[{{"name":"Gemini Models","buckets":[{{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.91,"reset_time":"2026-12-20T05:00:00Z"}}]}}]}}}}}}'
  exit 0
fi
touch '{}'
exit 1
"####,
            acp_marker.display()
        );
        std::fs::write(&unified_bin, script).unwrap();
        let mut perms = std::fs::metadata(&unified_bin).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&unified_bin, perms).unwrap();
        std::fs::write(
            install_root.join("vibex-install.json"),
            serde_json::json!({
                "registryAgentId": "antigravity-acp",
                "version": "1.5.32",
                "fingerprint": "fixture",
                "distributionKind": "binary",
                "launch": {
                    "type": "binary",
                    "command": "antigravity",
                    "args": ["acp"]
                }
            })
            .to_string(),
        )
        .unwrap();
        {
            let mut conn = vibex_db::open_database(&db_path).unwrap();
            vibex_db::apply_migrations(&mut conn).unwrap();
            vibex_db::AgentManagedInstallationRepository::upsert(
                &conn,
                &vibex_db::AgentManagedInstallationRecord {
                    agent_id: AgentId::parse("antigravity").unwrap(),
                    registry_agent_id: "antigravity-acp".to_string(),
                    state: vibex_core::AgentManagedInstallState {
                        managed: true,
                        status: vibex_core::AgentManagedInstallStatus::Installed,
                        distribution_kind: Some(vibex_core::AgentManagedDistributionKind::Binary),
                        installed_version: Some("1.5.32".to_string()),
                        available_version: Some("1.5.32".to_string()),
                        last_error_code: None,
                        last_error_message: None,
                        updated_at_ms: Some(1),
                        progress: None,
                    },
                    install_root: Some(install_root.to_string_lossy().into_owned()),
                    command: Some(vibex_core::AgentCommandConfig {
                        command: unified_bin.to_string_lossy().into_owned(),
                        args: vec!["acp".to_string()],
                    }),
                    updated_at_ms: 1,
                },
            )
            .unwrap();
        }

        let agent_id = AgentId::parse("antigravity").unwrap();
        let snapshot = collect_antigravity(&agent_id, &home, Some(&install_service)).await;
        assert_eq!(snapshot.status, AgentQuotaStatus::Available);
        assert_eq!(snapshot.source, "cli_command");
        assert_eq!(
            snapshot.account_label.as_deref(),
            Some("tester@example.com")
        );
        assert_eq!(
            snapshot.auth_mode.as_deref(),
            Some("Google OAuth (Personal)")
        );
        assert_eq!(snapshot.windows.len(), 1);
        assert_eq!(snapshot.windows[0].label, "Gemini · 5h");
        assert_eq!(
            snapshot.windows[0].effective_remaining_percent(),
            Some(91.0)
        );
        assert!(
            !acp_marker.exists(),
            "unified 1.5.32 binary must use `usage --json` without spawning an ACP session"
        );
    }

    #[test]
    fn production_quota_probes_use_hidden_quota_command() {
        let source = include_str!("agent_quota.rs");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("agent_quota.rs test module boundary");
        let count = production.matches("Command::new(").count();
        assert_eq!(
            count, 1,
            "every production subprocess in agent_quota.rs must go through hidden_quota_command"
        );
        assert!(production.contains("fn hidden_quota_command("));
        assert!(production.contains("sanitize_inherited_appimage_environment"));
        assert!(production.contains("apply_windows_no_window"));
        assert!(production.contains("apply_windows_node_preload_hook_to_command"));
        assert!(production.contains("fn spawn_quota_command("));
        assert!(production.contains("spawn_on_parent_death_signal_thread"));
        assert!(production.contains("attach_parent_death_signal"));
        assert_eq!(
            production.matches(".spawn()").count(),
            1,
            "every production subprocess in agent_quota.rs must spawn through spawn_quota_command"
        );
        assert_eq!(
            production.matches(".output()").count(),
            0,
            "production subprocesses in agent_quota.rs must not bypass spawn_quota_command via .output()"
        );
        assert!(
            production.contains("reqwest::redirect::Policy::none()"),
            "quota HTTP client must disable redirects so credentials cannot leak"
        );
    }

    #[test]
    fn read_only_vendor_probe_enforces_https_origin_allowlist() {
        let probe = ReadOnlyVendorProbe::DEEPSEEK_BALANCE;
        assert!(
            probe
                .validate_url("https://api.deepseek.com/user/balance")
                .is_ok()
        );
        assert_eq!(
            probe.validate_url("http://api.deepseek.com/user/balance"),
            Err("probe_url_must_be_https")
        );
        assert_eq!(
            probe.validate_url("https://evil.example/user/balance"),
            Err("probe_url_origin_not_allowlisted")
        );
        assert_eq!(
            probe.validate_url("https://api.deepseek.com:8443/user/balance"),
            Err("probe_url_origin_not_allowlisted")
        );
        assert_eq!(
            probe.validate_url("https://user:pass@api.deepseek.com/user/balance"),
            Err("probe_url_userinfo_forbidden")
        );
    }

    #[test]
    fn transient_secret_redacts_debug_and_keychain_backoff_enforces_10m_window() {
        let secret = TransientSecret::new("sk-top-secret-token".to_string());
        let debug = format!("{secret:?}");
        assert_eq!(debug, "[REDACTED]");
        assert!(!debug.contains("sk-top-secret-token"));
        assert_eq!(secret.expose(), "sk-top-secret-token");

        let tracker = KeychainBackoffTracker::default();
        assert!(!tracker.is_blocked("claude:oauth", 1_000));
        tracker.record_denial("claude:oauth", 1_000);
        assert!(tracker.is_blocked("claude:oauth", 1_000 + KEYCHAIN_DENIAL_BACKOFF_MS - 1));
        assert!(!tracker.is_blocked("claude:oauth", 1_000 + KEYCHAIN_DENIAL_BACKOFF_MS));
    }

    #[test]
    fn probe_backoff_escalates_1m_5m_15m_and_anti_wake_skips_gateways() {
        let mut backoff = ProbeBackoffEntry::default();
        backoff.record_failure(0);
        assert_eq!(backoff.next_allowed_at_ms, 60_000);
        backoff.record_failure(60_000);
        assert_eq!(backoff.next_allowed_at_ms, 60_000 + 5 * 60_000);
        backoff.record_failure(360_000);
        assert_eq!(backoff.next_allowed_at_ms, 360_000 + 15 * 60_000);
        backoff.record_failure(1_260_000);
        assert_eq!(backoff.next_allowed_at_ms, 1_260_000 + 15 * 60_000);

        let claude = AgentId::parse("claude").unwrap();
        let deepseek = AgentId::parse("deepseek-harness").unwrap();
        assert!(is_eligible_for_background_quota_probe(
            &claude,
            vibex_core::AgentAuthContextStatus::Authenticated,
            Some(vibex_core::AgentAccountKind::Subscription),
        ));
        assert!(!is_eligible_for_background_quota_probe(
            &claude,
            vibex_core::AgentAuthContextStatus::Authenticated,
            Some(vibex_core::AgentAccountKind::Gateway),
        ));
        assert!(!is_eligible_for_background_quota_probe(
            &claude,
            vibex_core::AgentAuthContextStatus::Authenticated,
            Some(vibex_core::AgentAccountKind::ApiKey),
        ));
        assert!(is_eligible_for_background_quota_probe(
            &deepseek,
            vibex_core::AgentAuthContextStatus::Authenticated,
            Some(vibex_core::AgentAccountKind::ApiKey),
        ));
        assert!(!is_eligible_for_background_quota_probe(
            &claude,
            vibex_core::AgentAuthContextStatus::Unverified,
            None,
        ));
    }

    #[test]
    fn reset_transient_backoffs_clears_probe_backoff_only() {
        let service = AgentSubscriptionQuotaService::new();
        {
            let mut guard = service.backoff.lock().expect("backoff lock");
            let mut entry = ProbeBackoffEntry::default();
            entry.record_failure(1_000);
            guard.insert("claude".to_string(), entry);
        }
        service
            .keychain_backoff
            .record_denial("claude:oauth", 1_000);

        assert_eq!(service.reset_transient_backoffs(), 1);
        assert_eq!(service.reset_transient_backoffs(), 0);
        // Keychain user-denial backoff must remain intact after sleep/wake reset.
        assert!(service.keychain_backoff.is_blocked("claude:oauth", 2_000));
    }

    #[tokio::test]
    async fn new_high_frequency_agent_quota_collectors_read_local_state_honestly() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();

        // Qwen Code OAuth + settings
        std::fs::create_dir_all(home.join(".qwen")).unwrap();
        std::fs::write(
            home.join(".qwen/oauth_creds.json"),
            r#"{"email":"qwen@example.com","access_token":"secret"}"#,
        )
        .unwrap();
        std::fs::write(
            home.join(".qwen/settings.json"),
            r#"{"model":{"name":"qwen3-coder-plus"}}"#,
        )
        .unwrap();
        let qwen = collect_qwen_code(&AgentId::parse("qwen-code").unwrap(), home).await;
        assert_eq!(qwen.status, AgentQuotaStatus::LocalOnly);
        assert_eq!(qwen.account_label.as_deref(), Some("qwen@example.com"));
        assert!(qwen.details.iter().any(|d| d.value == "qwen3-coder-plus"));

        // TRAE CLI auth + traecli.toml
        std::fs::create_dir_all(home.join(".trae")).unwrap();
        std::fs::write(
            home.join(".trae/auth.json"),
            r#"{"email":"dev@trae.ai","plan":"pro"}"#,
        )
        .unwrap();
        std::fs::write(
            home.join(".trae/traecli.toml"),
            "provider = \"doubao\"\nmodel = \"doubao-seed-code\"\n",
        )
        .unwrap();
        let trae = collect_trae(&AgentId::parse("trae").unwrap(), home).await;
        assert_eq!(trae.status, AgentQuotaStatus::LocalOnly);
        assert_eq!(trae.plan_label.as_deref(), Some("Pro"));
        assert!(trae.details.iter().any(|d| d.value == "doubao-seed-code"));

        // OMP multi-provider OAuth
        std::fs::create_dir_all(home.join(".omp/agent")).unwrap();
        std::fs::write(
            home.join(".omp/agent/auth.json"),
            r#"{"anthropic":{"type":"oauth"}}"#,
        )
        .unwrap();
        let omp = collect_pi_family(
            &AgentId::parse("omp").unwrap(),
            &home.join(".omp/agent"),
            "OMP",
        )
        .await;
        assert_eq!(omp.status, AgentQuotaStatus::LocalOnly);
        assert_eq!(omp.plan_label.as_deref(), Some("anthropic"));

        // Docker Agent (cagent) SQLite session token + cost telemetry
        std::fs::create_dir_all(home.join(".cagent")).unwrap();
        {
            let conn = rusqlite::Connection::open(home.join(".cagent/session.db")).unwrap();
            conn.execute_batch(
                "CREATE TABLE sessions (id TEXT PRIMARY KEY, input_tokens INTEGER, output_tokens INTEGER, cost REAL);
                 INSERT INTO sessions VALUES ('s1', 1200, 350, 0.0125);",
            )
            .unwrap();
        }
        let cagent = collect_cagent(&AgentId::parse("cagent").unwrap(), home).await;
        assert!(matches!(
            cagent.status,
            AgentQuotaStatus::LocalOnly | AgentQuotaStatus::ApiKeyOnly
        ));
        assert!(
            cagent
                .details
                .iter()
                .any(|d| d.label == "Recorded tokens" && d.value == "1200 in / 350 out")
        );
        assert!(
            cagent
                .details
                .iter()
                .any(|d| d.label == "Recorded cost" && d.value == "$0.0125")
        );

        // Goose YAML config
        std::fs::create_dir_all(home.join(".config/goose")).unwrap();
        std::fs::write(
            home.join(".config/goose/config.yaml"),
            "GOOSE_PROVIDER: anthropic\nGOOSE_MODEL: claude-sonnet-4-6\n",
        )
        .unwrap();
        let goose = collect_goose(&AgentId::parse("goose").unwrap(), home).await;
        assert_eq!(goose.status, AgentQuotaStatus::LocalOnly);
        assert_eq!(goose.plan_label.as_deref(), Some("Anthropic"));
        assert!(goose.details.iter().any(|d| d.value == "claude-sonnet-4-6"));

        // Qoder CN & Factory Droid
        std::fs::create_dir_all(home.join(".qoder-cn")).unwrap();
        std::fs::write(
            home.join(".qoder-cn/auth.json"),
            r#"{"nickName":"cn-dev","plan":"pro"}"#,
        )
        .unwrap();
        let qoder_cn = collect_qoder(&AgentId::parse("qoder-cn").unwrap(), home, true).await;
        assert_eq!(qoder_cn.status, AgentQuotaStatus::LocalOnly);
        assert_eq!(qoder_cn.account_label.as_deref(), Some("cn-dev"));

        std::fs::create_dir_all(home.join(".factory")).unwrap();
        std::fs::write(
            home.join(".factory/auth.json"),
            r#"{"email":"droid@factory.ai","plan":"team"}"#,
        )
        .unwrap();
        let droid = collect_factory_droid(&AgentId::parse("factory-droid").unwrap(), home).await;
        assert_eq!(droid.status, AgentQuotaStatus::LocalOnly);
        assert_eq!(droid.plan_label.as_deref(), Some("Team"));
    }

    #[test]
    fn ingest_live_acp_quota_merges_account_metadata_and_clears_backoff() {
        let service = AgentSubscriptionQuotaService::new();
        let claude = AgentId::parse("claude").unwrap();

        // Seed existing local-only account metadata and a transient failure backoff.
        {
            let mut cache = service.cache.lock().unwrap();
            cache.insert(
                "claude".to_string(),
                CachedQuota {
                    snapshot: AgentSubscriptionQuota {
                        agent_id: claude.clone(),
                        agent_label: "Claude Code".to_string(),
                        status: AgentQuotaStatus::LocalOnly,
                        source: "local_account".to_string(),
                        account_label: Some("dev@example.com".to_string()),
                        plan_label: Some("Claude Max".to_string()),
                        auth_mode: Some("oauth".to_string()),
                        windows: Vec::new(),
                        balances: Vec::new(),
                        details: Vec::new(),
                        note: None,
                        fetched_at_ms: 1_000,
                    },
                    cached_at_ms: 1_000,
                },
            );
        }
        {
            let mut backoff = service.backoff.lock().unwrap();
            backoff
                .entry("claude".to_string())
                .or_default()
                .record_failure(unix_timestamp_ms());
        }

        let live = AgentSubscriptionQuota {
            agent_id: claude.clone(),
            agent_label: "Claude Code".to_string(),
            status: AgentQuotaStatus::Available,
            source: "acp_quota_status_update".to_string(),
            account_label: None,
            plan_label: None,
            auth_mode: None,
            windows: vec![AgentQuotaWindow::from_used_percent(
                "plan:five_hour",
                "5-hour limit",
                AgentQuotaWindowKind::RollingWindow,
                92.0,
            )],
            balances: Vec::new(),
            details: Vec::new(),
            note: None,
            fetched_at_ms: 2_000,
        };

        let merged = service.ingest_live_acp_quota(live);
        assert_eq!(merged.status, AgentQuotaStatus::Available);
        assert_eq!(merged.source, "acp_quota_status_update");
        assert_eq!(merged.account_label.as_deref(), Some("dev@example.com"));
        assert_eq!(merged.plan_label.as_deref(), Some("Claude Max"));
        assert_eq!(merged.auth_mode.as_deref(), Some("oauth"));
        assert_eq!(merged.windows.len(), 1);
        assert_eq!(merged.windows[0].used_percent, Some(92.0));
        assert!(service.backoff.lock().unwrap().get("claude").is_none());
        let (cached, _) = service
            .cached_quota(&claude)
            .expect("merged quota should be cached");
        assert_eq!(cached.windows[0].used_percent, Some(92.0));
    }

    #[test]
    fn codex_session_tail_window_skips_early_lines_symlinks_and_caps_jsonl_scan() {
        let temp = tempfile::tempdir().unwrap();
        let sessions_dir = temp.path().join("sessions");
        std::fs::create_dir_all(&sessions_dir).unwrap();

        // 1. File > 2 MiB with an early rate_limits before the tail window and a fresh one inside the tail window.
        let large_log = sessions_dir.join("large.jsonl");
        let early = "{\"payload\":{\"rate_limits\":{\"plan_type\":\"free\",\"primary\":{\"used_percent\":11,\"window_minutes\":300}}}}\n";
        let latest = "{\"payload\":{\"rate_limits\":{\"plan_type\":\"pro\",\"primary\":{\"used_percent\":77,\"window_minutes\":300}}}}\n";
        // Pad with multi-byte UTF-8 (`é` = 2 bytes) so offset > 0 can land mid-character and must discard cleanly to next '\n'.
        let filler_line = format!("{{\"msg\":\"{}\"}}\n", "é".repeat(512));
        let mut bytes = Vec::with_capacity((MAX_CODEX_SESSION_TAIL_BYTES as usize) + 512 * 1024);
        bytes.extend_from_slice(early.as_bytes());
        while bytes.len() < (MAX_CODEX_SESSION_TAIL_BYTES as usize) + 256 * 1024 {
            bytes.extend_from_slice(filler_line.as_bytes());
        }
        bytes.extend_from_slice(latest.as_bytes());
        std::fs::write(&large_log, &bytes).unwrap();

        let found = find_latest_codex_session_rate_limits(&sessions_dir)
            .expect("should find rate_limits in tail window");
        assert_eq!(found.get("plan_type").and_then(Value::as_str), Some("pro"));
        assert_eq!(
            found
                .get("primary")
                .and_then(|p| p.get("used_percent"))
                .and_then(Value::as_f64),
            Some(77.0)
        );

        // 2. If rate_limits only exists BEFORE the 2 MiB tail window, it must not be read.
        let early_only_dir = temp.path().join("early_only");
        std::fs::create_dir_all(&early_only_dir).unwrap();
        let mut early_only_bytes =
            Vec::with_capacity((MAX_CODEX_SESSION_TAIL_BYTES as usize) + 512 * 1024);
        early_only_bytes.extend_from_slice(early.as_bytes());
        while early_only_bytes.len() < (MAX_CODEX_SESSION_TAIL_BYTES as usize) + 256 * 1024 {
            early_only_bytes.extend_from_slice(filler_line.as_bytes());
        }
        std::fs::write(early_only_dir.join("old.jsonl"), &early_only_bytes).unwrap();
        assert!(
            find_latest_codex_session_rate_limits(&early_only_dir).is_none(),
            "entries outside the 2 MiB tail window must not be scanned"
        );

        // 3. Symlinked JSONL files and directories are skipped.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = temp.path().join("outside");
            std::fs::create_dir_all(&outside).unwrap();
            let secret_log = outside.join("secret.jsonl");
            std::fs::write(&secret_log, latest).unwrap();

            let sym_sessions = temp.path().join("sym_sessions");
            std::fs::create_dir_all(&sym_sessions).unwrap();
            symlink(&secret_log, sym_sessions.join("linked.jsonl")).unwrap();
            symlink(&outside, sym_sessions.join("linked_dir")).unwrap();
            assert!(
                find_latest_codex_session_rate_limits(&sym_sessions).is_none(),
                "symlinked jsonl files and directories must be skipped"
            );
        }

        // 4. collect_jsonl_files caps candidate files at MAX_CODEX_SESSION_JSONL_FILES (1024).
        let many_dir = temp.path().join("many");
        std::fs::create_dir_all(&many_dir).unwrap();
        for idx in 0..(MAX_CODEX_SESSION_JSONL_FILES + 32) {
            std::fs::write(many_dir.join(format!("s-{idx:04}.jsonl")), b"{}\n").unwrap();
        }
        let mut collected = Vec::new();
        collect_jsonl_files(&many_dir, 4, &mut collected);
        assert_eq!(collected.len(), MAX_CODEX_SESSION_JSONL_FILES);
    }

    #[tokio::test]
    async fn bounded_draining_rpc_line_and_usage_markdown_cap_work_cleanly() {
        let mut stream = Vec::new();
        stream.extend_from_slice(b"{\"id\":1}\r\n");
        stream.extend_from_slice(&[b'x'; 256]);
        stream.push(b'\n');
        stream.extend_from_slice(b"{\"id\":2}\n");
        stream.extend_from_slice(&[b'y'; 200]);

        let mut reader = BufReader::with_capacity(16, &stream[..]);
        assert_eq!(
            read_bounded_draining_rpc_line(&mut reader, 64)
                .await
                .unwrap(),
            BoundedRpcLine::Line("{\"id\":1}".to_string())
        );
        assert_eq!(
            read_bounded_draining_rpc_line(&mut reader, 64)
                .await
                .unwrap(),
            BoundedRpcLine::Oversized
        );
        assert_eq!(
            read_bounded_draining_rpc_line(&mut reader, 64)
                .await
                .unwrap(),
            BoundedRpcLine::Line("{\"id\":2}".to_string())
        );
        assert_eq!(
            read_bounded_draining_rpc_line(&mut reader, 64)
                .await
                .unwrap(),
            BoundedRpcLine::Oversized
        );
        assert_eq!(
            read_bounded_draining_rpc_line(&mut reader, 64)
                .await
                .unwrap(),
            BoundedRpcLine::Eof
        );

        // Multi-byte UTF-8 capping must respect char boundaries and never exceed max_bytes.
        let mut md = String::new();
        push_capped_utf8(&mut md, "你好世界", 7);
        assert_eq!(md, "你好");
        assert!(md.len() <= 7);
        push_capped_utf8(&mut md, "abc", 7);
        assert_eq!(md, "你好a");
        assert_eq!(md.len(), 7);
    }

    #[tokio::test]
    async fn read_bounded_json_response_enforces_content_length_and_chunked_caps() {
        use std::io::{Read as _, Write as _};

        fn spawn_raw_http(raw_response: Vec<u8>) -> (String, std::thread::JoinHandle<()>) {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
            let addr = listener.local_addr().expect("local addr");
            let handle = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("accept");
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut req_buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while let Ok(n) = stream.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    req_buf.extend_from_slice(&chunk[..n]);
                    if req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let _ = stream.write_all(&raw_response);
                let _ = stream.flush();
            });
            (format!("http://{addr}/balance"), handle)
        }

        let current_rev = crate::network_proxy::revision();
        let client = build_http_client().expect("cached quota http client");
        {
            let cache = QUOTA_HTTP_CLIENT_CACHE.get().expect("cache initialized");
            let guard = cache.lock().unwrap_or_else(|p| p.into_inner());
            assert_eq!(guard.as_ref().map(|(rev, _)| *rev), Some(current_rev));
        }
        // Stale cached revision must refresh to current_rev.
        {
            let cache = QUOTA_HTTP_CLIENT_CACHE.get().expect("cache initialized");
            let mut guard = cache.lock().unwrap_or_else(|p| p.into_inner());
            *guard = Some((current_rev.wrapping_sub(1), client.clone()));
        }
        let client = build_http_client().expect("refreshed quota http client");
        {
            let cache = QUOTA_HTTP_CLIENT_CACHE.get().expect("cache initialized");
            let guard = cache.lock().unwrap_or_else(|p| p.into_inner());
            assert_eq!(guard.as_ref().map(|(rev, _)| *rev), Some(current_rev));
        }

        // 0. Redirects are disabled so credentials cannot follow cross-origin redirects.
        let redirect_resp =
            b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/leak\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec();
        let (url, handle) = spawn_raw_http(redirect_resp);
        let resp = client.get(&url).send().await.unwrap();
        let _ = handle.join();
        assert_eq!(resp.status(), reqwest::StatusCode::FOUND);

        // 1. Valid JSON within limit succeeds.
        let ok_body = r#"{"is_available":true,"balance_infos":[]}"#;
        let ok_resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            ok_body.len(),
            ok_body
        )
        .into_bytes();
        let (url, handle) = spawn_raw_http(ok_resp);
        let resp = client.get(&url).send().await.unwrap();
        let parsed = read_bounded_json_response(resp, 1024).await.unwrap();
        let _ = handle.join();
        assert_eq!(
            parsed.get("is_available").and_then(Value::as_bool),
            Some(true)
        );

        // 2. Oversized Content-Length is rejected upfront.
        let oversized_cl =
            b"HTTP/1.1 200 OK\r\nContent-Length: 2048\r\nConnection: close\r\n\r\n".to_vec();
        let (url, handle) = spawn_raw_http(oversized_cl);
        let resp = client.get(&url).send().await.unwrap();
        let err = read_bounded_json_response(resp, 1024).await.unwrap_err();
        let _ = handle.join();
        assert_eq!(err, "quota_http_response_too_large");

        // 3. Oversized chunked response without Content-Length is rejected while streaming.
        let mut chunked =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        let payload_chunk = vec![b' '; 512];
        for _ in 0..3 {
            chunked.extend_from_slice(b"200\r\n");
            chunked.extend_from_slice(&payload_chunk);
            chunked.extend_from_slice(b"\r\n");
        }
        chunked.extend_from_slice(b"0\r\n\r\n");
        let (url, handle) = spawn_raw_http(chunked);
        let resp = client.get(&url).send().await.unwrap();
        let err = read_bounded_json_response(resp, 1024).await.unwrap_err();
        let _ = handle.join();
        assert_eq!(err, "quota_http_response_too_large");
    }

    #[test]
    fn read_json_and_text_file_reject_oversized_and_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let valid_json = temp.path().join("valid.json");
        std::fs::write(&valid_json, r#"{"ok":true}"#).unwrap();
        assert_eq!(
            read_json_file(&valid_json).and_then(|v| v.get("ok").and_then(Value::as_bool)),
            Some(true)
        );
        assert_eq!(
            read_text_file(&valid_json).as_deref(),
            Some(r#"{"ok":true}"#)
        );

        // Oversized (> 4 MiB) file is rejected.
        let oversized = temp.path().join("oversized.txt");
        let oversized_len = (MAX_LOCAL_QUOTA_FILE_BYTES as usize) + 1;
        std::fs::write(&oversized, vec![b'a'; oversized_len]).unwrap();
        assert!(read_text_file(&oversized).is_none());
        assert!(read_json_file(&oversized).is_none());

        // Symlinked file is rejected on Unix.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = temp.path().join("link.json");
            symlink(&valid_json, &link).unwrap();
            assert!(read_text_file(&link).is_none());
            assert!(read_json_file(&link).is_none());
        }
    }

    #[tokio::test]
    async fn bounded_pipe_draining_and_process_group_timeout_cleanup_work() {
        let data = vec![b'a'; 32 * 1024];
        let drained = read_bounded_pipe_draining(&data[..], 1024).await.unwrap();
        assert_eq!(drained.len(), 1024);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let temp = tempfile::tempdir().unwrap();
            let grandchild_pid_file = temp.path().join("grandchild.pid");
            let script = temp.path().join("hang-tree.sh");
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\nsleep 30 &\necho $! > \"{}\"\nwait\n",
                    grandchild_pid_file.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

            let spec = CliLaunchSpec::from_path(script);
            let output = run_cli_spec_output(&spec, &[], Duration::from_millis(250)).await;
            assert!(output.is_none(), "hanging CLI wrapper must time out");

            if let Ok(raw_pid) = std::fs::read_to_string(&grandchild_pid_file)
                && let Ok(grandchild_pid) = raw_pid.trim().parse::<libc::pid_t>()
                && grandchild_pid > 0
            {
                let deadline = std::time::Instant::now() + Duration::from_secs(2);
                let mut alive = true;
                while std::time::Instant::now() < deadline {
                    // SAFETY: signal 0 only probes process existence.
                    let rc = unsafe { libc::kill(grandchild_pid, 0) };
                    if rc != 0 {
                        alive = false;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                assert!(
                    !alive,
                    "timed-out quota subprocess grandchild {grandchild_pid} must be terminated by killpg"
                );
            }
        }
    }

    #[test]
    fn quota_service_and_keychain_backoff_recover_after_mutex_poisoning() {
        let service = AgentSubscriptionQuotaService::new();
        let claude = AgentId::parse("claude").unwrap();

        let cache_ref = Arc::clone(&service.cache);
        let _ = std::thread::spawn(move || {
            let _g = cache_ref.lock().unwrap();
            panic!("poison cache");
        })
        .join();
        assert!(service.cache.is_poisoned());

        let backoff_ref = Arc::clone(&service.backoff);
        let _ = std::thread::spawn(move || {
            let mut g = backoff_ref.lock().unwrap();
            let mut entry = ProbeBackoffEntry::default();
            entry.record_failure(1_000);
            g.insert("claude".to_string(), entry);
            panic!("poison backoff");
        })
        .join();
        assert!(service.backoff.is_poisoned());

        let pubs_ref = Arc::clone(&service.publishers);
        let _ = std::thread::spawn(move || {
            let _g = pubs_ref.lock().unwrap();
            panic!("poison publishers");
        })
        .join();
        assert!(service.publishers.is_poisoned());

        let kc_ref = Arc::clone(&service.keychain_backoff);
        let _ = std::thread::spawn(move || {
            let mut g = kc_ref.blocked_until_ms.lock().unwrap();
            g.insert("claude:oauth".to_string(), 10_000);
            panic!("poison keychain backoff");
        })
        .join();
        assert!(service.keychain_backoff.blocked_until_ms.is_poisoned());

        // All operations must recover cleanly instead of silently failing.
        assert!(service.keychain_backoff.is_blocked("claude:oauth", 5_000));
        service.keychain_backoff.record_denial("codex:oauth", 5_000);
        assert!(service.keychain_backoff.is_blocked("codex:oauth", 6_000));
        assert_eq!(service.reset_transient_backoffs(), 1);

        let live = AgentSubscriptionQuota {
            agent_id: claude.clone(),
            agent_label: "Claude Code".to_string(),
            status: AgentQuotaStatus::Available,
            source: "acp_quota_status_update".to_string(),
            account_label: Some("recovered@example.com".to_string()),
            plan_label: None,
            auth_mode: None,
            windows: Vec::new(),
            balances: Vec::new(),
            details: Vec::new(),
            note: None,
            fetched_at_ms: 2_000,
        };
        let merged = service.ingest_live_acp_quota(live);
        assert_eq!(
            merged.account_label.as_deref(),
            Some("recovered@example.com")
        );
        assert_eq!(service.cached_agent_ids(), vec![claude.clone()]);
        assert_eq!(
            service
                .cached_quota(&claude)
                .and_then(|(s, _)| s.account_label),
            Some("recovered@example.com".to_string())
        );
    }
}
