//! Real-time inbound Forge Webhook engine for GitHub, GitLab, and Forgejo/Gitea.
//!
//! Verifies webhook authenticity in constant time (RFC 2104 HMAC-SHA256 for
//! GitHub and Forgejo/Gitea, constant-time secret token for GitLab), normalizes
//! platform payloads into canonical [`RepoStewardEvent`]s, filters self-authored
//! and `<!-- vibex-op:... -->` feedback loops, applies `.vibex/steward.yml`
//! policy overlays, and feeds directly into the shared
//! [`crate::forge_watcher::ingest_steward_events_with_dispatcher`] pipeline so
//! overlapping webhooks and incremental polls deduplicate cleanly via SQLite.

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use vibex_core::{
    AutomationRuleMode, ForgeKind, ForgeRepoRef, RepoStewardBinding, RepoStewardEvent,
    ReviewCommentAuthorKind, StewardWatchScope, VibexError, VibexResult,
    classify_review_comment_author, is_default_or_release_branch,
};
use vibex_db::{BotRepository, ForgeStewardRepository, open_database};

use crate::forge_watcher::{
    StewardDispatchFuture, StewardDispatchPayload, author_matches_steward_scope,
    ingest_steward_events_with_dispatcher, is_self_authored_or_vibex_comment,
    resolve_effective_steward_binding, resolve_steward_watch_author,
};
use crate::{BotHandle, ForgeHandle};

/// Maximum number of delivery IDs tracked in memory for fast duplicate suppression.
/// Cross-restart and webhook-vs-poll deduplication is still guaranteed by SQLite's
/// `UNIQUE(dedup_digest)` constraint in `forge_automation_runs`.
const DELIVERY_CACHE_CAPACITY: usize = 4096;

static RECENT_DELIVERIES: LazyLock<Mutex<DeliveryIdCache>> =
    LazyLock::new(|| Mutex::new(DeliveryIdCache::new(DELIVERY_CACHE_CAPACITY)));

fn record_delivery_if_new(cache: &Mutex<DeliveryIdCache>, cache_key: String) -> bool {
    cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .record_if_new(cache_key)
}

struct DeliveryIdCache {
    capacity: usize,
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl DeliveryIdCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            set: HashSet::with_capacity(capacity),
            order: VecDeque::with_capacity(capacity),
        }
    }

    /// Returns `true` if `key` is newly recorded, or `false` if already seen.
    fn record_if_new(&mut self, key: String) -> bool {
        if self.set.contains(&key) {
            return false;
        }
        if self.order.len() >= self.capacity
            && let Some(evicted) = self.order.pop_front()
        {
            self.set.remove(&evicted);
        }
        self.set.insert(key.clone());
        self.order.push_back(key);
        true
    }
}

/// Supported inbound webhook providers.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ForgeWebhookProvider {
    GitHub,
    GitLab,
    Forgejo,
}

impl ForgeWebhookProvider {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::GitLab => "gitlab",
            Self::Forgejo => "forgejo",
        }
    }

    pub const fn matches_forge_kind(self, kind: ForgeKind) -> bool {
        match self {
            Self::GitHub => matches!(kind, ForgeKind::GitHub),
            Self::GitLab => matches!(kind, ForgeKind::GitLab),
            Self::Forgejo => matches!(kind, ForgeKind::Forgejo | ForgeKind::Gitea),
        }
    }
}

/// Shared secrets configured on the webhook listener.
///
/// Unset providers fail closed (`forge_webhook_not_configured`) rather than
/// accepting unauthenticated traffic.
#[derive(Clone, Default)]
pub struct ForgeWebhookSecrets {
    pub github_secret: Option<String>,
    pub gitlab_token: Option<String>,
    pub forgejo_secret: Option<String>,
}

impl ForgeWebhookSecrets {
    pub fn secret_for(&self, provider: ForgeWebhookProvider) -> Option<&str> {
        let raw = match provider {
            ForgeWebhookProvider::GitHub => self.github_secret.as_deref(),
            ForgeWebhookProvider::GitLab => self.gitlab_token.as_deref(),
            ForgeWebhookProvider::Forgejo => self.forgejo_secret.as_deref(),
        };
        raw.map(str::trim).filter(|s| !s.is_empty())
    }

    pub fn has_any_configured(&self) -> bool {
        self.secret_for(ForgeWebhookProvider::GitHub).is_some()
            || self.secret_for(ForgeWebhookProvider::GitLab).is_some()
            || self.secret_for(ForgeWebhookProvider::Forgejo).is_some()
    }
}

impl fmt::Debug for ForgeWebhookSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForgeWebhookSecrets")
            .field(
                "github_secret",
                &if self.secret_for(ForgeWebhookProvider::GitHub).is_some() {
                    "<configured>"
                } else {
                    "<unset>"
                },
            )
            .field(
                "gitlab_token",
                &if self.secret_for(ForgeWebhookProvider::GitLab).is_some() {
                    "<configured>"
                } else {
                    "<unset>"
                },
            )
            .field(
                "forgejo_secret",
                &if self.secret_for(ForgeWebhookProvider::Forgejo).is_some() {
                    "<configured>"
                } else {
                    "<unset>"
                },
            )
            .finish()
    }
}

/// Raw inbound HTTP webhook request handed to [`handle_forge_webhook`].
#[derive(Debug, Clone)]
pub struct ForgeWebhookRequest {
    pub provider: ForgeWebhookProvider,
    /// Platform event header (`X-GitHub-Event`, `X-Gitlab-Event`, `X-Forgejo-Event` / `X-Gitea-Event`).
    pub event_type: Option<String>,
    /// Optional delivery UUID (`X-GitHub-Delivery`, `X-Gitlab-Event-UUID`, `X-Forgejo-Delivery`).
    pub delivery_id: Option<String>,
    /// Authentication header (`X-Hub-Signature-256`, `X-Gitlab-Token`, `X-Forgejo-Signature` / `X-Gitea-Signature`).
    pub signature_header: Option<String>,
    /// Raw untouched HTTP request body bytes (verified before JSON parsing).
    pub body: Vec<u8>,
}

/// Processing disposition of one verified inbound webhook delivery.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ForgeWebhookStatus {
    Ping,
    Accepted,
    Ignored,
    DuplicateDelivery,
    UnboundRepo,
    BotPaused,
}

/// Structured result returned to HTTP handlers and callers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForgeWebhookOutcome {
    pub provider: ForgeWebhookProvider,
    pub status: ForgeWebhookStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_key: Option<String>,
    pub events_detected: usize,
    pub events_dispatched: usize,
    pub events_deduped: usize,
    pub events_budget_blocked: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

// ---------------------------------------------------------------------------
// Cryptographic Verification (RFC 2104 HMAC-SHA256 + Constant-Time Compare)
// ---------------------------------------------------------------------------

/// Computes RFC 2104 HMAC-SHA256 using `sha2::Sha256`.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;

    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(key);
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let outer_digest = outer.finalize();

    let mut out = [0u8; 32];
    out.copy_from_slice(&outer_digest);
    out
}

/// Computes lowercase hex-encoded HMAC-SHA256.
pub fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    let digest = hmac_sha256(key, message);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Constant-time byte-slice equality check (prevents timing side channels).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = decode_hex_nibble(bytes[i * 2])?;
        let lo = decode_hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Some(out)
}

const fn decode_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Verifies GitHub's `X-Hub-Signature-256: sha256=<64-hex>` header in constant time.
pub fn verify_github_signature(secret: &str, body: &[u8], signature_header: Option<&str>) -> bool {
    if secret.is_empty() {
        return false;
    }
    let Some(raw) = signature_header.map(str::trim) else {
        return false;
    };
    let Some(hex) = raw.strip_prefix("sha256=") else {
        return false;
    };
    let Some(provided) = decode_hex_32(hex) else {
        return false;
    };
    let expected = hmac_sha256(secret.as_bytes(), body);
    constant_time_eq(&expected, &provided)
}

/// Verifies Forgejo / Gitea's `X-Forgejo-Signature` or `X-Gitea-Signature`
/// header (accepts either raw `<64-hex>` or `sha256=<64-hex>`) in constant time.
pub fn verify_forgejo_signature(secret: &str, body: &[u8], signature_header: Option<&str>) -> bool {
    if secret.is_empty() {
        return false;
    }
    let Some(raw) = signature_header.map(str::trim) else {
        return false;
    };
    let hex = raw.strip_prefix("sha256=").unwrap_or(raw);
    let Some(provided) = decode_hex_32(hex) else {
        return false;
    };
    let expected = hmac_sha256(secret.as_bytes(), body);
    constant_time_eq(&expected, &provided)
}

/// Verifies GitLab's `X-Gitlab-Token` shared secret header in constant time.
pub fn verify_gitlab_token(secret: &str, token_header: Option<&str>) -> bool {
    if secret.is_empty() {
        return false;
    }
    let Some(provided) = token_header else {
        return false;
    };
    constant_time_eq(secret.as_bytes(), provided.as_bytes())
}

fn verify_request_auth(
    secrets: &ForgeWebhookSecrets,
    req: &ForgeWebhookRequest,
) -> VibexResult<()> {
    let Some(secret) = secrets.secret_for(req.provider) else {
        return Err(VibexError::validation(
            "forge_webhook_not_configured",
            format!(
                "{} webhook secret is not configured on this server",
                req.provider.as_str()
            ),
        ));
    };

    let valid = match req.provider {
        ForgeWebhookProvider::GitHub => {
            verify_github_signature(secret, &req.body, req.signature_header.as_deref())
        }
        ForgeWebhookProvider::GitLab => {
            verify_gitlab_token(secret, req.signature_header.as_deref())
        }
        ForgeWebhookProvider::Forgejo => {
            verify_forgejo_signature(secret, &req.body, req.signature_header.as_deref())
        }
    };

    if !valid {
        return Err(VibexError::permission(
            "forge_webhook_signature_invalid",
            format!(
                "invalid or missing {} webhook signature/token",
                req.provider.as_str()
            ),
        ));
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Public Entrypoints
// ---------------------------------------------------------------------------

/// Verifies, normalizes, and dispatches one inbound Forge webhook into the
/// production Steward Bot pipeline (M4 AI PR review, M5 workflow state machine,
/// M6 two-stage CI flake triage, and Steward Bot wake).
pub async fn handle_forge_webhook(
    forge: &ForgeHandle,
    bots: &BotHandle,
    secrets: &ForgeWebhookSecrets,
    req: ForgeWebhookRequest,
    now_ms: i64,
) -> VibexResult<ForgeWebhookOutcome> {
    let prepared = match prepare_verified_webhook(forge, secrets, req, true)? {
        PreparedWebhook::ShortCircuit(outcome) => return Ok(outcome),
        PreparedWebhook::Ready(ready) => ready,
    };

    let report = crate::forge_watcher::ingest_steward_events(
        forge,
        bots,
        &prepared.binding,
        prepared.events,
        now_ms,
    )
    .await?;

    Ok(ForgeWebhookOutcome {
        provider: prepared.provider,
        status: if report.events_detected == 0 {
            ForgeWebhookStatus::Ignored
        } else {
            ForgeWebhookStatus::Accepted
        },
        event_type: Some(prepared.event_type),
        delivery_id: prepared.delivery_id,
        repo_key: Some(prepared.binding.repo_key),
        events_detected: report.events_detected,
        events_dispatched: report.events_dispatched,
        events_deduped: report.events_deduped,
        events_budget_blocked: report.events_budget_blocked,
        reason: None,
    })
}

/// Testable webhook entrypoint parameterized by a custom steward dispatcher.
pub async fn handle_forge_webhook_with_dispatcher<F>(
    forge: &ForgeHandle,
    secrets: &ForgeWebhookSecrets,
    req: ForgeWebhookRequest,
    now_ms: i64,
    use_delivery_cache: bool,
    dispatch: F,
) -> VibexResult<ForgeWebhookOutcome>
where
    F: FnMut(StewardDispatchPayload) -> StewardDispatchFuture<'static>,
{
    let prepared = match prepare_verified_webhook(forge, secrets, req, use_delivery_cache)? {
        PreparedWebhook::ShortCircuit(outcome) => return Ok(outcome),
        PreparedWebhook::Ready(ready) => ready,
    };

    let report = ingest_steward_events_with_dispatcher(
        forge,
        &prepared.binding,
        prepared.events,
        now_ms,
        dispatch,
    )
    .await?;

    Ok(ForgeWebhookOutcome {
        provider: prepared.provider,
        status: if report.events_detected == 0 {
            ForgeWebhookStatus::Ignored
        } else {
            ForgeWebhookStatus::Accepted
        },
        event_type: Some(prepared.event_type),
        delivery_id: prepared.delivery_id,
        repo_key: Some(prepared.binding.repo_key),
        events_detected: report.events_detected,
        events_dispatched: report.events_dispatched,
        events_deduped: report.events_deduped,
        events_budget_blocked: report.events_budget_blocked,
        reason: None,
    })
}

struct ReadyWebhook {
    provider: ForgeWebhookProvider,
    event_type: String,
    delivery_id: Option<String>,
    binding: RepoStewardBinding,
    events: Vec<(RepoStewardEvent, Option<String>)>,
}

enum PreparedWebhook {
    ShortCircuit(ForgeWebhookOutcome),
    Ready(Box<ReadyWebhook>),
}

fn prepare_verified_webhook(
    forge: &ForgeHandle,
    secrets: &ForgeWebhookSecrets,
    req: ForgeWebhookRequest,
    use_delivery_cache: bool,
) -> VibexResult<PreparedWebhook> {
    // 1. Always verify HMAC / secret token BEFORE touching JSON or SQLite.
    verify_request_auth(secrets, &req)?;

    let event_type = req
        .event_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            VibexError::validation(
                "forge_webhook_event_missing",
                "missing platform event type header",
            )
        })?;

    let delivery_id = req
        .delivery_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // 2. Fast-track ping / health verification deliveries.
    if event_type.eq_ignore_ascii_case("ping") {
        return Ok(PreparedWebhook::ShortCircuit(ForgeWebhookOutcome {
            provider: req.provider,
            status: ForgeWebhookStatus::Ping,
            event_type: Some(event_type),
            delivery_id,
            repo_key: None,
            events_detected: 0,
            events_dispatched: 0,
            events_deduped: 0,
            events_budget_blocked: 0,
            reason: Some("pong".to_string()),
        }));
    }

    // 3. Parse JSON payload.
    let payload: Value = serde_json::from_slice(&req.body).map_err(|err| {
        VibexError::validation(
            "forge_webhook_payload_invalid",
            format!("invalid JSON webhook payload: {err}"),
        )
    })?;

    // 4. Delivery-ID deduplication (fast path for immediate platform redeliveries).
    if use_delivery_cache && let Some(ref did) = delivery_id {
        let cache_key = format!("{}:{did}", req.provider.as_str());
        if !record_delivery_if_new(&RECENT_DELIVERIES, cache_key) {
            return Ok(PreparedWebhook::ShortCircuit(ForgeWebhookOutcome {
                provider: req.provider,
                status: ForgeWebhookStatus::DuplicateDelivery,
                event_type: Some(event_type),
                delivery_id,
                repo_key: None,
                events_detected: 0,
                events_dispatched: 0,
                events_deduped: 1,
                events_budget_blocked: 0,
                reason: Some("duplicate webhook delivery id".to_string()),
            }));
        }
    }

    // 5. Resolve canonical repo reference from payload & match an active L3 steward binding.
    let Some((repo_host, repo_full_name)) = extract_webhook_repo_identity(req.provider, &payload)
    else {
        return Ok(PreparedWebhook::ShortCircuit(ForgeWebhookOutcome {
            provider: req.provider,
            status: ForgeWebhookStatus::Ignored,
            event_type: Some(event_type),
            delivery_id,
            repo_key: None,
            events_detected: 0,
            events_dispatched: 0,
            events_deduped: 0,
            events_budget_blocked: 0,
            reason: Some("webhook payload has no repository identity".to_string()),
        }));
    };

    let candidate_repo_key = format!(
        "{}/{}",
        repo_host.to_ascii_lowercase(),
        repo_full_name.trim_matches('/')
    );

    let Some(raw_binding) =
        find_matching_steward_binding(forge, req.provider, &candidate_repo_key, &repo_full_name)?
    else {
        return Ok(PreparedWebhook::ShortCircuit(ForgeWebhookOutcome {
            provider: req.provider,
            status: ForgeWebhookStatus::UnboundRepo,
            event_type: Some(event_type),
            delivery_id,
            repo_key: Some(candidate_repo_key),
            events_detected: 0,
            events_dispatched: 0,
            events_deduped: 0,
            events_budget_blocked: 0,
            reason: Some("no enabled steward binding matches this repository".to_string()),
        }));
    };

    // 6. Verify bound steward Bot is active (not paused/archived).
    let bot_active = {
        let conn = open_database(forge.db_path())?;
        BotRepository::get(&conn, &raw_binding.bot_id)?
            .is_some_and(|bot| !bot.paused && bot.archived_at_ms.is_none())
    };
    if !bot_active {
        return Ok(PreparedWebhook::ShortCircuit(ForgeWebhookOutcome {
            provider: req.provider,
            status: ForgeWebhookStatus::BotPaused,
            event_type: Some(event_type),
            delivery_id,
            repo_key: Some(raw_binding.repo_key),
            events_detected: 0,
            events_dispatched: 0,
            events_deduped: 0,
            events_budget_blocked: 0,
            reason: Some("bound steward bot is paused or archived".to_string()),
        }));
    }

    // 7. Apply optional `.vibex/steward.yml` overlay (with hard runtime guardrails).
    let binding = resolve_effective_steward_binding(forge, &raw_binding);

    // 8. Translate platform-specific JSON into normalized RepoStewardEvents.
    let events = match req.provider {
        ForgeWebhookProvider::GitHub => translate_github_webhook(&binding, &event_type, &payload),
        ForgeWebhookProvider::GitLab => translate_gitlab_webhook(&binding, &event_type, &payload),
        ForgeWebhookProvider::Forgejo => translate_forgejo_webhook(&binding, &event_type, &payload),
    };

    if events.is_empty() {
        return Ok(PreparedWebhook::ShortCircuit(ForgeWebhookOutcome {
            provider: req.provider,
            status: ForgeWebhookStatus::Ignored,
            event_type: Some(event_type),
            delivery_id,
            repo_key: Some(binding.repo_key),
            events_detected: 0,
            events_dispatched: 0,
            events_deduped: 0,
            events_budget_blocked: 0,
            reason: Some("event did not match any active steward policy rule".to_string()),
        }));
    }

    Ok(PreparedWebhook::Ready(Box::new(ReadyWebhook {
        provider: req.provider,
        event_type,
        delivery_id,
        binding,
        events,
    })))
}

// ---------------------------------------------------------------------------
// Repository Identity Extraction & Binding Lookup
// ---------------------------------------------------------------------------

fn parse_url_host(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let host_port = rest.split('/').next()?;
    let host = host_port.split(':').next()?.trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

fn extract_webhook_repo_identity(
    provider: ForgeWebhookProvider,
    payload: &Value,
) -> Option<(String, String)> {
    match provider {
        ForgeWebhookProvider::GitHub | ForgeWebhookProvider::Forgejo => {
            let repo = payload.get("repository")?;
            let full_name = repo
                .get("full_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let host = repo
                .get("html_url")
                .and_then(Value::as_str)
                .and_then(parse_url_host)
                .unwrap_or_else(|| match provider {
                    ForgeWebhookProvider::GitHub => "github.com".to_string(),
                    ForgeWebhookProvider::Forgejo => "codeberg.org".to_string(),
                    ForgeWebhookProvider::GitLab => "gitlab.com".to_string(),
                });
            Some((host, full_name))
        }
        ForgeWebhookProvider::GitLab => {
            let project = payload.get("project")?;
            let full_name = project
                .get("path_with_namespace")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let host = project
                .get("web_url")
                .and_then(Value::as_str)
                .or_else(|| {
                    payload
                        .get("repository")
                        .and_then(|r| r.get("homepage"))
                        .and_then(Value::as_str)
                })
                .and_then(parse_url_host)
                .unwrap_or_else(|| "gitlab.com".to_string());
            Some((host, full_name))
        }
    }
}

fn find_matching_steward_binding(
    forge: &ForgeHandle,
    provider: ForgeWebhookProvider,
    candidate_repo_key: &str,
    repo_full_name: &str,
) -> VibexResult<Option<RepoStewardBinding>> {
    let bindings = {
        let conn = open_database(forge.db_path())?;
        ForgeStewardRepository::list_steward_bindings(&conn, true)?
    };

    // 1. Exact host/owner/name match (case-insensitive).
    if let Some(exact) = bindings.iter().find(|b| {
        provider.matches_forge_kind(b.repo.kind)
            && b.repo_key.eq_ignore_ascii_case(candidate_repo_key)
    }) {
        return Ok(Some(exact.clone()));
    }

    // 2. Fallback match on provider + owner/name when unique (handles reverse-proxy
    //    or custom GHES / self-hosted Forgejo host aliases).
    let normalized_slug = repo_full_name.trim_matches('/');
    let slug_matches: Vec<_> = bindings
        .into_iter()
        .filter(|b| {
            provider.matches_forge_kind(b.repo.kind)
                && b.repo.full_name().eq_ignore_ascii_case(normalized_slug)
        })
        .collect();
    if slug_matches.len() == 1 {
        return Ok(slug_matches.into_iter().next());
    }

    Ok(None)
}

// ---------------------------------------------------------------------------
// Policy Helpers
// ---------------------------------------------------------------------------

fn review_comment_allowed_by_policy(binding: &RepoStewardBinding, author_login: &str) -> bool {
    let author_kind = classify_review_comment_author(
        author_login,
        Some(binding.repo.owner.as_str()),
        binding.account_login.as_deref(),
        &binding.policy.trusted_collaborator_logins,
        &binding.policy.trusted_bot_logins,
    );
    match author_kind {
        ReviewCommentAuthorKind::Owner | ReviewCommentAuthorKind::Collaborator => {
            binding.policy.pr_address_owner_feedback != AutomationRuleMode::Off
        }
        ReviewCommentAuthorKind::KnownReviewBot => {
            binding.policy.pr_address_trusted_bot_feedback != AutomationRuleMode::Off
        }
        ReviewCommentAuthorKind::ExternalHuman | ReviewCommentAuthorKind::GenericBot => {
            binding.policy.pr_address_external_feedback != AutomationRuleMode::Off
        }
    }
}

fn ci_failure_allowed_by_policy(binding: &RepoStewardBinding) -> bool {
    binding.policy.ci_triage_and_rerun_flake != AutomationRuleMode::Off
        || binding.policy.ci_auto_fix_pr != AutomationRuleMode::Off
        || binding.policy.ci_watch_default_branch != AutomationRuleMode::Off
}

fn str_at<'a>(val: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = val;
    for key in path {
        cur = cur.get(*key)?;
    }
    cur.as_str()
}

fn u64_at(val: &Value, path: &[&str]) -> Option<u64> {
    let mut cur = val;
    for key in path {
        cur = cur.get(*key)?;
    }
    cur.as_u64()
}

fn bool_at(val: &Value, path: &[&str]) -> Option<bool> {
    let mut cur = val;
    for key in path {
        cur = cur.get(*key)?;
    }
    cur.as_bool()
}

fn id_string_at(val: &Value, path: &[&str]) -> Option<String> {
    let mut cur = val;
    for key in path {
        cur = cur.get(*key)?;
    }
    if let Some(s) = cur.as_str() {
        Some(s.to_string())
    } else {
        cur.as_u64().map(|n| n.to_string())
    }
}

fn default_entity_url(repo: &ForgeRepoRef, segment: &str, number: u64) -> String {
    format!(
        "https://{}/{}/{}/{segment}/{number}",
        repo.host, repo.owner, repo.name
    )
}

// ---------------------------------------------------------------------------
// GitHub Webhook Translator
// ---------------------------------------------------------------------------

fn webhook_entity_matches_scope(binding: &RepoStewardBinding, author_login: Option<&str>) -> bool {
    match resolve_steward_watch_author(binding) {
        Ok(None) => true,
        Ok(Some(_)) => {
            author_login.is_some_and(|login| author_matches_steward_scope(binding, login))
        }
        Err(()) => false,
    }
}

pub fn translate_github_webhook(
    binding: &RepoStewardBinding,
    event_type: &str,
    payload: &Value,
) -> Vec<(RepoStewardEvent, Option<String>)> {
    let mut out = Vec::new();
    if resolve_steward_watch_author(binding).is_err() {
        return out;
    }
    let action = str_at(payload, &["action"]).unwrap_or("");
    let sender = str_at(payload, &["sender", "login"]).map(str::to_string);

    match event_type {
        "issues" => {
            let Some(issue) = payload.get("issue") else {
                return out;
            };
            if !webhook_entity_matches_scope(binding, str_at(issue, &["user", "login"])) {
                return out;
            }
            let Some(number) = u64_at(issue, &["number"]) else {
                return out;
            };
            let html_url = str_at(issue, &["html_url"])
                .map(str::to_string)
                .unwrap_or_else(|| default_entity_url(&binding.repo, "issues", number));

            if action == "opened"
                && (binding.policy.issue_triage_and_label != AutomationRuleMode::Off
                    || binding.policy.issue_auto_reply != AutomationRuleMode::Off)
            {
                let author = str_at(issue, &["user", "login"])
                    .or(sender.as_deref())
                    .unwrap_or("unknown")
                    .to_string();
                let title = str_at(issue, &["title"]).unwrap_or("").to_string();
                let labels = issue
                    .get("labels")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|l| l.get("name").and_then(Value::as_str))
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                out.push((
                    RepoStewardEvent::IssueOpened {
                        repo: binding.repo.clone(),
                        number,
                        author: author.clone(),
                        title,
                        labels,
                        html_url,
                    },
                    Some(author),
                ));
            } else if action == "labeled"
                && binding.policy.issue_implement_mode != AutomationRuleMode::Off
                && let Some(trigger) = binding.policy.issue_implement_on_label.as_deref()
                && let Some(label_name) = str_at(payload, &["label", "name"])
                && label_name.eq_ignore_ascii_case(trigger)
            {
                let actor = sender.clone().unwrap_or_else(|| "unknown".to_string());
                out.push((
                    RepoStewardEvent::IssueLabeled {
                        repo: binding.repo.clone(),
                        number,
                        label: label_name.to_string(),
                        actor: actor.clone(),
                        html_url,
                    },
                    Some(actor),
                ));
            }
        }
        "issue_comment" if action == "created" => {
            let Some(issue) = payload.get("issue") else {
                return out;
            };
            if !webhook_entity_matches_scope(binding, str_at(issue, &["user", "login"])) {
                return out;
            }
            let Some(comment) = payload.get("comment") else {
                return out;
            };
            let Some(number) = u64_at(issue, &["number"]) else {
                return out;
            };
            let body = str_at(comment, &["body"]).unwrap_or("");
            let author = str_at(comment, &["user", "login"])
                .or(sender.as_deref())
                .unwrap_or("unknown");
            if is_self_authored_or_vibex_comment(
                body,
                None,
                author,
                binding.effective_bot_actor_login(),
            ) {
                return out;
            }
            let comment_id = id_string_at(comment, &["id"]).unwrap_or_else(|| "0".to_string());
            let html_url = str_at(comment, &["html_url"])
                .or_else(|| str_at(issue, &["html_url"]))
                .map(str::to_string)
                .unwrap_or_else(|| default_entity_url(&binding.repo, "issues", number));

            if issue.get("pull_request").is_some() {
                if review_comment_allowed_by_policy(binding, author) {
                    out.push((
                        RepoStewardEvent::PrReviewCommented {
                            repo: binding.repo.clone(),
                            number,
                            thread_id: comment_id,
                            author: author.to_string(),
                            body: body.to_string(),
                            html_url,
                        },
                        Some(author.to_string()),
                    ));
                }
            } else if binding.policy.issue_auto_reply != AutomationRuleMode::Off {
                out.push((
                    RepoStewardEvent::IssueCommented {
                        repo: binding.repo.clone(),
                        number,
                        comment_id,
                        author: author.to_string(),
                        body: body.to_string(),
                        html_url,
                    },
                    Some(author.to_string()),
                ));
            }
        }
        "pull_request" => {
            let Some(pr) = payload.get("pull_request") else {
                return out;
            };
            if !webhook_entity_matches_scope(binding, str_at(pr, &["user", "login"])) {
                return out;
            }
            let Some(number) = u64_at(pr, &["number"]).or_else(|| u64_at(payload, &["number"]))
            else {
                return out;
            };
            let is_draft = bool_at(pr, &["draft"]).unwrap_or(false);
            let head_sha = str_at(pr, &["head", "sha"]).unwrap_or("").to_string();
            let head_ref = str_at(pr, &["head", "ref"]).unwrap_or("").to_string();
            let html_url = str_at(pr, &["html_url"])
                .map(str::to_string)
                .unwrap_or_else(|| default_entity_url(&binding.repo, "pull", number));
            let author = str_at(pr, &["user", "login"])
                .or(sender.as_deref())
                .unwrap_or("unknown")
                .to_string();

            let head_repo_full = str_at(pr, &["head", "repo", "full_name"]);
            let base_repo_full = str_at(pr, &["base", "repo", "full_name"]);
            let is_fork = match (head_repo_full, base_repo_full) {
                (Some(h), Some(b)) => !h.eq_ignore_ascii_case(b),
                _ => false,
            };

            match action {
                "opened" | "ready_for_review" | "reopened"
                    if !is_draft && binding.policy.pr_ai_review != AutomationRuleMode::Off =>
                {
                    let title = str_at(pr, &["title"]).unwrap_or("").to_string();
                    out.push((
                        RepoStewardEvent::PrOpenedOrReady {
                            repo: binding.repo.clone(),
                            number,
                            head_sha: head_sha.clone(),
                            author: author.clone(),
                            title,
                            is_fork,
                            html_url: html_url.clone(),
                        },
                        Some(author.clone()),
                    ));
                }
                "synchronize"
                    if !is_draft && binding.policy.pr_ai_review != AutomationRuleMode::Off =>
                {
                    let old_sha = str_at(payload, &["before"]).map(str::to_string);
                    out.push((
                        RepoStewardEvent::PrSynchronized {
                            repo: binding.repo.clone(),
                            number,
                            old_sha,
                            new_sha: head_sha.clone(),
                            html_url: html_url.clone(),
                        },
                        Some(author.clone()),
                    ));
                }
                "closed" if bool_at(pr, &["merged"]).unwrap_or(false) => {
                    out.push((
                        RepoStewardEvent::PrMerged {
                            repo: binding.repo.clone(),
                            number,
                            head_ref,
                            html_url: html_url.clone(),
                        },
                        sender.clone().or(Some(author.clone())),
                    ));
                }
                _ => {}
            }

            if str_at(pr, &["mergeable_state"]).is_some_and(|s| {
                s.eq_ignore_ascii_case("dirty") || s.eq_ignore_ascii_case("conflicting")
            }) && binding.policy.pr_resolve_conflicts != AutomationRuleMode::Off
            {
                out.push((
                    RepoStewardEvent::PrMergeConflictDetected {
                        repo: binding.repo.clone(),
                        number,
                        head_sha,
                        html_url,
                    },
                    Some(author),
                ));
            }
        }
        "pull_request_review_comment" if action == "created" => {
            let Some(pr) = payload.get("pull_request") else {
                return out;
            };
            if !webhook_entity_matches_scope(binding, str_at(pr, &["user", "login"])) {
                return out;
            }
            let Some(comment) = payload.get("comment") else {
                return out;
            };
            let Some(number) = u64_at(pr, &["number"]) else {
                return out;
            };
            let body = str_at(comment, &["body"]).unwrap_or("");
            let author = str_at(comment, &["user", "login"])
                .or(sender.as_deref())
                .unwrap_or("unknown");
            if is_self_authored_or_vibex_comment(
                body,
                None,
                author,
                binding.effective_bot_actor_login(),
            ) || !review_comment_allowed_by_policy(binding, author)
            {
                return out;
            }
            let thread_id = id_string_at(comment, &["in_reply_to_id"])
                .or_else(|| id_string_at(comment, &["id"]))
                .unwrap_or_else(|| "0".to_string());
            let html_url = str_at(comment, &["html_url"])
                .or_else(|| str_at(pr, &["html_url"]))
                .map(str::to_string)
                .unwrap_or_else(|| default_entity_url(&binding.repo, "pull", number));
            out.push((
                RepoStewardEvent::PrReviewCommented {
                    repo: binding.repo.clone(),
                    number,
                    thread_id,
                    author: author.to_string(),
                    body: body.to_string(),
                    html_url,
                },
                Some(author.to_string()),
            ));
        }
        "pull_request_review" if action == "submitted" => {
            let Some(pr) = payload.get("pull_request") else {
                return out;
            };
            if !webhook_entity_matches_scope(binding, str_at(pr, &["user", "login"])) {
                return out;
            }
            let Some(review) = payload.get("review") else {
                return out;
            };
            let Some(number) = u64_at(pr, &["number"]) else {
                return out;
            };
            let body = str_at(review, &["body"]).unwrap_or("").trim();
            if body.is_empty() {
                return out;
            }
            let author = str_at(review, &["user", "login"])
                .or(sender.as_deref())
                .unwrap_or("unknown");
            if is_self_authored_or_vibex_comment(
                body,
                None,
                author,
                binding.effective_bot_actor_login(),
            ) || !review_comment_allowed_by_policy(binding, author)
            {
                return out;
            }
            let thread_id = format!(
                "review-{}",
                id_string_at(review, &["id"]).unwrap_or_else(|| "0".to_string())
            );
            let html_url = str_at(review, &["html_url"])
                .or_else(|| str_at(pr, &["html_url"]))
                .map(str::to_string)
                .unwrap_or_else(|| default_entity_url(&binding.repo, "pull", number));
            out.push((
                RepoStewardEvent::PrReviewCommented {
                    repo: binding.repo.clone(),
                    number,
                    thread_id,
                    author: author.to_string(),
                    body: body.to_string(),
                    html_url,
                },
                Some(author.to_string()),
            ));
        }
        "workflow_run" if action == "completed" => {
            let Some(run) = payload.get("workflow_run") else {
                return out;
            };
            let conclusion = str_at(run, &["conclusion"]).unwrap_or("");
            let is_failure = matches!(
                conclusion.to_ascii_lowercase().as_str(),
                "failure" | "timed_out" | "startup_failure"
            );
            if !is_failure || !ci_failure_allowed_by_policy(binding) {
                return out;
            }
            let Some(run_id) = u64_at(run, &["id"]) else {
                return out;
            };
            let workflow_name = str_at(run, &["name"]).unwrap_or("CI").to_string();
            let branch = str_at(run, &["head_branch"]).unwrap_or("main").to_string();
            let head_sha = str_at(run, &["head_sha"]).unwrap_or("").to_string();
            let pr_number = run
                .get("pull_requests")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|p| u64_at(p, &["number"]));
            if binding.policy.watch_scope == StewardWatchScope::AuthoredByMe {
                let run_owner = str_at(run, &["actor", "login"])
                    .or_else(|| str_at(run, &["triggering_actor", "login"]))
                    .or_else(|| str_at(run, &["head_repository", "owner", "login"]));
                if pr_number.is_none()
                    || is_default_or_release_branch(&branch)
                    || !webhook_entity_matches_scope(binding, run_owner)
                {
                    return out;
                }
            }
            let html_url = str_at(run, &["html_url"])
                .map(str::to_string)
                .unwrap_or_else(|| default_entity_url(&binding.repo, "actions/runs", run_id));
            out.push((
                RepoStewardEvent::CiRunFailed {
                    repo: binding.repo.clone(),
                    run_id,
                    workflow_name,
                    branch,
                    pr_number,
                    head_sha,
                    html_url,
                },
                None,
            ));
        }
        "check_suite" if action == "completed" => {
            let Some(suite) = payload.get("check_suite") else {
                return out;
            };
            let conclusion = str_at(suite, &["conclusion"]).unwrap_or("");
            let head_sha = str_at(suite, &["head_sha"]).unwrap_or("").to_string();
            let branch = str_at(suite, &["head_branch"])
                .unwrap_or("main")
                .to_string();
            let pr_number = suite
                .get("pull_requests")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|p| u64_at(p, &["number"]));
            if binding.policy.watch_scope == StewardWatchScope::AuthoredByMe {
                let suite_owner =
                    str_at(suite, &["head_commit", "author", "username"]).or(sender.as_deref());
                if pr_number.is_none()
                    || is_default_or_release_branch(&branch)
                    || !webhook_entity_matches_scope(binding, suite_owner)
                {
                    return out;
                }
            }

            if conclusion.eq_ignore_ascii_case("success")
                && binding.policy.pr_merge_when_green != AutomationRuleMode::Off
                && let Some(number) = pr_number
            {
                out.push((
                    RepoStewardEvent::PrReadyToMerge {
                        repo: binding.repo.clone(),
                        number,
                        head_sha,
                        html_url: default_entity_url(&binding.repo, "pull", number),
                    },
                    sender,
                ));
            } else if matches!(
                conclusion.to_ascii_lowercase().as_str(),
                "failure" | "timed_out"
            ) && ci_failure_allowed_by_policy(binding)
                && let Some(run_id) = u64_at(suite, &["id"])
            {
                let workflow_name = str_at(suite, &["app", "name"])
                    .unwrap_or("Check Suite")
                    .to_string();
                let html_url = str_at(suite, &["url"])
                    .map(str::to_string)
                    .unwrap_or_else(|| default_entity_url(&binding.repo, "commit", run_id));
                out.push((
                    RepoStewardEvent::CiRunFailed {
                        repo: binding.repo.clone(),
                        run_id,
                        workflow_name,
                        branch,
                        pr_number,
                        head_sha,
                        html_url,
                    },
                    None,
                ));
            }
        }
        _ => {}
    }

    out
}

// ---------------------------------------------------------------------------
// GitLab Webhook Translator
// ---------------------------------------------------------------------------

pub fn translate_gitlab_webhook(
    binding: &RepoStewardBinding,
    event_type: &str,
    payload: &Value,
) -> Vec<(RepoStewardEvent, Option<String>)> {
    let mut out = Vec::new();
    if resolve_steward_watch_author(binding).is_err() {
        return out;
    }
    let actor = str_at(payload, &["user", "username"])
        .or_else(|| str_at(payload, &["user_username"]))
        .map(str::to_string);
    let attrs = payload.get("object_attributes");

    match event_type {
        "Issue Hook" => {
            let Some(attrs) = attrs else { return out };
            if !webhook_entity_matches_scope(binding, actor.as_deref()) {
                return out;
            }
            let action = str_at(attrs, &["action"]).unwrap_or("");
            let Some(number) = u64_at(attrs, &["iid"]) else {
                return out;
            };
            if action == "open"
                && (binding.policy.issue_triage_and_label != AutomationRuleMode::Off
                    || binding.policy.issue_auto_reply != AutomationRuleMode::Off)
            {
                let author = actor.clone().unwrap_or_else(|| "unknown".to_string());
                let title = str_at(attrs, &["title"]).unwrap_or("").to_string();
                let html_url = str_at(attrs, &["url"])
                    .map(str::to_string)
                    .unwrap_or_else(|| default_entity_url(&binding.repo, "-/issues", number));
                let labels = payload
                    .get("labels")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|l| l.get("title").and_then(Value::as_str))
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                out.push((
                    RepoStewardEvent::IssueOpened {
                        repo: binding.repo.clone(),
                        number,
                        author: author.clone(),
                        title,
                        labels,
                        html_url,
                    },
                    Some(author),
                ));
            }
        }
        "Merge Request Hook" => {
            let Some(attrs) = attrs else { return out };
            if !webhook_entity_matches_scope(binding, actor.as_deref()) {
                return out;
            }
            let action = str_at(attrs, &["action"]).unwrap_or("");
            let Some(number) = u64_at(attrs, &["iid"]) else {
                return out;
            };
            let is_draft = bool_at(attrs, &["work_in_progress"])
                .or_else(|| bool_at(attrs, &["draft"]))
                .unwrap_or(false);
            let head_sha = str_at(attrs, &["last_commit", "id"])
                .unwrap_or("")
                .to_string();
            let head_ref = str_at(attrs, &["source_branch"]).unwrap_or("").to_string();
            let html_url = str_at(attrs, &["url"])
                .map(str::to_string)
                .unwrap_or_else(|| default_entity_url(&binding.repo, "-/merge_requests", number));
            let author = actor.clone().unwrap_or_else(|| "unknown".to_string());

            let source_id = u64_at(attrs, &["source_project_id"]);
            let target_id = u64_at(attrs, &["target_project_id"]);
            let is_fork = match (source_id, target_id) {
                (Some(s), Some(t)) => s != t,
                _ => false,
            };

            match action {
                "open" | "reopen"
                    if !is_draft && binding.policy.pr_ai_review != AutomationRuleMode::Off =>
                {
                    let title = str_at(attrs, &["title"]).unwrap_or("").to_string();
                    out.push((
                        RepoStewardEvent::PrOpenedOrReady {
                            repo: binding.repo.clone(),
                            number,
                            head_sha,
                            author: author.clone(),
                            title,
                            is_fork,
                            html_url,
                        },
                        Some(author),
                    ));
                }
                "update"
                    if !is_draft
                        && str_at(attrs, &["oldrev"]).is_some()
                        && binding.policy.pr_ai_review != AutomationRuleMode::Off =>
                {
                    let old_sha = str_at(attrs, &["oldrev"]).map(str::to_string);
                    out.push((
                        RepoStewardEvent::PrSynchronized {
                            repo: binding.repo.clone(),
                            number,
                            old_sha,
                            new_sha: head_sha,
                            html_url,
                        },
                        Some(author),
                    ));
                }
                "merge" => {
                    out.push((
                        RepoStewardEvent::PrMerged {
                            repo: binding.repo.clone(),
                            number,
                            head_ref,
                            html_url,
                        },
                        Some(author),
                    ));
                }
                _ => {}
            }
        }
        "Note Hook" => {
            let Some(attrs) = attrs else { return out };
            if binding.policy.watch_scope == StewardWatchScope::AuthoredByMe {
                let entity_author = str_at(payload, &["merge_request", "author", "username"])
                    .or_else(|| str_at(payload, &["issue", "author", "username"]));
                if !webhook_entity_matches_scope(binding, entity_author) {
                    return out;
                }
            }
            let body = str_at(attrs, &["note"]).unwrap_or("");
            let author = actor.as_deref().unwrap_or("unknown");
            if is_self_authored_or_vibex_comment(
                body,
                None,
                author,
                binding.effective_bot_actor_login(),
            ) {
                return out;
            }
            let noteable_type = str_at(attrs, &["noteable_type"]).unwrap_or("");
            let note_id = id_string_at(attrs, &["id"]).unwrap_or_else(|| "0".to_string());
            let html_url = str_at(attrs, &["url"]).unwrap_or("").to_string();

            if noteable_type == "MergeRequest"
                && let Some(mr_iid) = u64_at(payload, &["merge_request", "iid"])
                && review_comment_allowed_by_policy(binding, author)
            {
                out.push((
                    RepoStewardEvent::PrReviewCommented {
                        repo: binding.repo.clone(),
                        number: mr_iid,
                        thread_id: str_at(attrs, &["discussion_id"])
                            .map(str::to_string)
                            .unwrap_or(note_id),
                        author: author.to_string(),
                        body: body.to_string(),
                        html_url,
                    },
                    Some(author.to_string()),
                ));
            } else if noteable_type == "Issue"
                && let Some(issue_iid) = u64_at(payload, &["issue", "iid"])
                && binding.policy.issue_auto_reply != AutomationRuleMode::Off
            {
                out.push((
                    RepoStewardEvent::IssueCommented {
                        repo: binding.repo.clone(),
                        number: issue_iid,
                        comment_id: note_id,
                        author: author.to_string(),
                        body: body.to_string(),
                        html_url,
                    },
                    Some(author.to_string()),
                ));
            }
        }
        "Pipeline Hook" => {
            let Some(attrs) = attrs else { return out };
            let status = str_at(attrs, &["status"]).unwrap_or("");
            let Some(run_id) = u64_at(attrs, &["id"]) else {
                return out;
            };
            let branch = str_at(attrs, &["ref"]).unwrap_or("main").to_string();
            let head_sha = str_at(attrs, &["sha"]).unwrap_or("").to_string();
            let pr_number = u64_at(payload, &["merge_request", "iid"]);
            if binding.policy.watch_scope == StewardWatchScope::AuthoredByMe
                && (pr_number.is_none()
                    || is_default_or_release_branch(&branch)
                    || !webhook_entity_matches_scope(binding, actor.as_deref()))
            {
                return out;
            }
            let html_url = str_at(attrs, &["url"])
                .map(str::to_string)
                .unwrap_or_else(|| default_entity_url(&binding.repo, "-/pipelines", run_id));

            if status.eq_ignore_ascii_case("failed") && ci_failure_allowed_by_policy(binding) {
                out.push((
                    RepoStewardEvent::CiRunFailed {
                        repo: binding.repo.clone(),
                        run_id,
                        workflow_name: "GitLab Pipeline".to_string(),
                        branch,
                        pr_number,
                        head_sha,
                        html_url,
                    },
                    None,
                ));
            } else if status.eq_ignore_ascii_case("success")
                && binding.policy.pr_merge_when_green != AutomationRuleMode::Off
                && let Some(number) = pr_number
            {
                out.push((
                    RepoStewardEvent::PrReadyToMerge {
                        repo: binding.repo.clone(),
                        number,
                        head_sha,
                        html_url: default_entity_url(&binding.repo, "-/merge_requests", number),
                    },
                    actor,
                ));
            }
        }
        _ => {}
    }

    out
}

// ---------------------------------------------------------------------------
// Forgejo / Gitea Webhook Translator
// ---------------------------------------------------------------------------

pub fn translate_forgejo_webhook(
    binding: &RepoStewardBinding,
    event_type: &str,
    payload: &Value,
) -> Vec<(RepoStewardEvent, Option<String>)> {
    // Forgejo/Gitea payloads mirror GitHub's schema closely (`issues`,
    // `issue_comment`, `pull_request`), with `pull_request_comment` as an alias
    // for PR timeline comments and `synchronized` as the PR sync action.
    if event_type == "pull_request_comment" {
        return translate_github_webhook(binding, "issue_comment", payload);
    }
    if event_type == "pull_request" && str_at(payload, &["action"]) == Some("synchronized") {
        let mut normalized = payload.clone();
        if let Some(obj) = normalized.as_object_mut() {
            obj.insert(
                "action".to_string(),
                Value::String("synchronize".to_string()),
            );
        }
        return translate_github_webhook(binding, "pull_request", &normalized);
    }
    translate_github_webhook(binding, event_type, payload)
}

// ---------------------------------------------------------------------------
// Unit & Integration Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;
    use vibex_core::{
        AgentSessionSafety, BotAvatar, BotAvatarColor, BotAvatarKind, BotExecutionPolicy, BotId,
        BotLookAroundConfig, BotMemoryConfig, BotRecord, BotReplyStyle, BotTemplateId, ForgeKind,
        ForgeRepoRef, RepoAutomationPolicy, RepoStewardBinding, SessionToolSettings, WorkspaceId,
    };
    use vibex_db::{BotRepository, ForgeStewardRepository, apply_migrations, open_database};
    use vibex_forge::{MockCliRunner, RateLimitBreaker};

    use super::*;
    use crate::forge_watcher::poll_steward_repos_with_dispatcher;

    fn test_binding(kind: ForgeKind, host: &str, owner: &str, name: &str) -> RepoStewardBinding {
        let repo = ForgeRepoRef {
            kind,
            host: host.to_string(),
            owner: owner.to_string(),
            name: name.to_string(),
            remote_name: "origin".to_string(),
        };
        RepoStewardBinding {
            repo_key: repo.repo_key(),
            repo,
            primary_project_id: None,
            primary_workspace_id: None,
            account_login: Some("vibex-bot".to_string()),
            auth_identity: vibex_core::StewardAuthIdentity::InheritedCli,
            bot_id: BotId::new(),
            enabled: true,
            policy: RepoAutomationPolicy::default(),
            poll_interval_secs: 60,
            daily_budget_micro_usd: None,
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        }
    }

    fn seed_test_forge_and_binding(
        binding: &RepoStewardBinding,
    ) -> (tempfile::TempDir, ForgeHandle) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let db_path = tmp.path().join("vibex.db");
        let mut conn = open_database(&db_path).expect("open db");
        apply_migrations(&mut conn).expect("migrate");

        let bot = BotRecord {
            id: binding.bot_id.clone(),
            slug: format!("steward-{}", binding.bot_id.as_str()),
            name: "Repo Steward".to_string(),
            description: "Manage repo".to_string(),
            backing_kind: vibex_core::BotBackingKind::LocalRuntime,
            cloud_assistant_account_id: None,
            avatar: BotAvatar {
                kind: BotAvatarKind::default(),
                tile_color: BotAvatarColor::Indigo,
                outfit: None,
                revision: 1,
            },
            reply_style: BotReplyStyle::Concise,
            soul: "Steward soul".to_string(),
            soul_sha256: "abc".to_string(),
            template_id: Some(BotTemplateId::RepoSteward),
            default_runtime: None,
            autonomy_preset: Default::default(),
            safety: AgentSessionSafety::workspace_write_ask_on_risk(),
            tools: SessionToolSettings::default(),
            execution_policy: BotExecutionPolicy::DelegateCodeWork,
            home_workspace_id: WorkspaceId::new(),
            home_session_id: None,
            allowed_project_ids: Vec::new(),
            skill_project_ids: Vec::new(),
            first_look_completed: true,
            paused: false,
            accepted_offers: Vec::new(),
            memory_config: BotMemoryConfig::default(),
            look_around: BotLookAroundConfig::default(),
            peer_link_preset: Default::default(),
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            archived_at_ms: None,
        };
        BotRepository::insert(&conn, &bot).expect("insert bot");
        ForgeStewardRepository::upsert_steward_binding(&conn, binding).expect("upsert binding");

        let runner = Arc::new(MockCliRunner::new());
        let forge = ForgeHandle::with_runner(db_path, runner, Arc::new(RateLimitBreaker::new()));
        (tmp, forge)
    }

    #[test]
    fn rfc2104_hmac_sha256_matches_known_test_vector_and_verifies_github_and_forgejo() {
        // RFC 4231 Test Case 2: key = "Jefe", data = "what do ya want for nothing?"
        let mac = hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            mac,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );

        let secret = "super-secret-key";
        let body = br#"{"zen":"Keep it logically awesome."}"#;
        let hex = hmac_sha256_hex(secret.as_bytes(), body);
        let gh_sig = format!("sha256={hex}");

        assert!(verify_github_signature(secret, body, Some(&gh_sig)));
        assert!(!verify_github_signature(secret, body, Some(&hex)));
        assert!(!verify_github_signature(secret, b"tampered", Some(&gh_sig)));
        assert!(!verify_github_signature(
            "wrong-secret",
            body,
            Some(&gh_sig)
        ));
        assert!(!verify_github_signature("", body, Some(&gh_sig)));

        assert!(verify_forgejo_signature(secret, body, Some(&hex)));
        assert!(verify_forgejo_signature(secret, body, Some(&gh_sig)));
        assert!(!verify_forgejo_signature(secret, b"tampered", Some(&hex)));

        assert!(verify_gitlab_token("gl-tok-123", Some("gl-tok-123")));
        assert!(!verify_gitlab_token("gl-tok-123", Some("gl-tok-124")));
        assert!(!verify_gitlab_token("", Some("")));
    }

    #[test]
    fn webhook_secrets_debug_never_leaks_plaintext() {
        let secrets = ForgeWebhookSecrets {
            github_secret: Some("gh_top_secret_999".to_string()),
            gitlab_token: None,
            forgejo_secret: Some("fj_top_secret_888".to_string()),
        };
        let rendered = format!("{secrets:?}");
        assert!(!rendered.contains("gh_top_secret_999"));
        assert!(!rendered.contains("fj_top_secret_888"));
        assert!(rendered.contains("<configured>"));
        assert!(rendered.contains("<unset>"));
    }

    #[tokio::test]
    async fn github_webhook_fail_closed_and_signature_rejection() {
        let binding = test_binding(ForgeKind::GitHub, "github.com", "acme", "app");
        let (_tmp, forge) = seed_test_forge_and_binding(&binding);

        let body = serde_json::to_vec(&json!({ "zen": "ok" })).unwrap();
        let req = ForgeWebhookRequest {
            provider: ForgeWebhookProvider::GitHub,
            event_type: Some("ping".to_string()),
            delivery_id: Some("deliv-fail-1".to_string()),
            signature_header: None,
            body: body.clone(),
        };

        // Fail closed when secret unset
        let err = handle_forge_webhook_with_dispatcher(
            &forge,
            &ForgeWebhookSecrets::default(),
            req.clone(),
            10_000,
            false,
            |_| Box::pin(async { Ok(()) }),
        )
        .await
        .expect_err("must reject when secret unset");
        assert_eq!(err.code, "forge_webhook_not_configured");

        // Reject invalid signature
        let secrets = ForgeWebhookSecrets {
            github_secret: Some("whsec_test".to_string()),
            ..Default::default()
        };
        let err =
            handle_forge_webhook_with_dispatcher(&forge, &secrets, req, 10_000, false, |_| {
                Box::pin(async { Ok(()) })
            })
            .await
            .expect_err("must reject invalid signature");
        assert_eq!(err.code, "forge_webhook_signature_invalid");
    }

    #[tokio::test]
    async fn github_webhook_dispatches_issue_and_filters_self_loops_and_dedups_redeliveries() {
        let binding = test_binding(ForgeKind::GitHub, "github.com", "acme", "app");
        let (_tmp, forge) = seed_test_forge_and_binding(&binding);
        let secrets = ForgeWebhookSecrets {
            github_secret: Some("whsec_live".to_string()),
            ..Default::default()
        };

        let dispatched: Arc<Mutex<Vec<StewardDispatchPayload>>> = Arc::new(Mutex::new(Vec::new()));

        // 1. Valid `issues.opened` webhook dispatches once.
        let issue_body = serde_json::to_vec(&json!({
            "action": "opened",
            "repository": {
                "full_name": "acme/app",
                "html_url": "https://github.com/acme/app"
            },
            "sender": { "login": "alice" },
            "issue": {
                "number": 42,
                "title": "Fix crash on startup",
                "html_url": "https://github.com/acme/app/issues/42",
                "user": { "login": "alice" },
                "labels": [{ "name": "bug" }]
            }
        }))
        .unwrap();
        let sig = format!("sha256={}", hmac_sha256_hex(b"whsec_live", &issue_body));

        let sink = Arc::clone(&dispatched);
        let outcome = handle_forge_webhook_with_dispatcher(
            &forge,
            &secrets,
            ForgeWebhookRequest {
                provider: ForgeWebhookProvider::GitHub,
                event_type: Some("issues".to_string()),
                delivery_id: Some("deliv-issue-42-a".to_string()),
                signature_header: Some(sig.clone()),
                body: issue_body.clone(),
            },
            20_000,
            false,
            move |p| {
                let sink = Arc::clone(&sink);
                Box::pin(async move {
                    sink.lock().unwrap().push(p);
                    Ok(())
                })
            },
        )
        .await
        .expect("webhook accepted");

        assert_eq!(outcome.status, ForgeWebhookStatus::Accepted);
        assert_eq!(outcome.events_detected, 1);
        assert_eq!(outcome.events_dispatched, 1);
        assert_eq!(dispatched.lock().unwrap().len(), 1);
        assert!(
            dispatched.lock().unwrap()[0]
                .sender_label
                .contains("GitHub:acme/app")
        );

        // 2. Semantic redelivery with a DIFFERENT delivery_id still deduplicates via SQLite!
        let sink = Arc::clone(&dispatched);
        let redelivery = handle_forge_webhook_with_dispatcher(
            &forge,
            &secrets,
            ForgeWebhookRequest {
                provider: ForgeWebhookProvider::GitHub,
                event_type: Some("issues".to_string()),
                delivery_id: Some("deliv-issue-42-b".to_string()),
                signature_header: Some(sig),
                body: issue_body,
            },
            21_000,
            false,
            move |p| {
                let sink = Arc::clone(&sink);
                Box::pin(async move {
                    sink.lock().unwrap().push(p);
                    Ok(())
                })
            },
        )
        .await
        .expect("redelivery handled");

        assert_eq!(redelivery.events_dispatched, 0);
        assert_eq!(redelivery.events_deduped, 1);
        assert_eq!(dispatched.lock().unwrap().len(), 1);

        // 3. Self-authored `<!-- vibex-op: -->` comment is ignored cleanly.
        let self_comment = serde_json::to_vec(&json!({
            "action": "created",
            "repository": {
                "full_name": "acme/app",
                "html_url": "https://github.com/acme/app"
            },
            "sender": { "login": "alice" },
            "issue": {
                "number": 42,
                "html_url": "https://github.com/acme/app/issues/42"
            },
            "comment": {
                "id": 9001,
                "body": "Automated triage <!-- vibex-op:issue-triage -->",
                "user": { "login": "alice" }
            }
        }))
        .unwrap();
        let comment_sig = format!("sha256={}", hmac_sha256_hex(b"whsec_live", &self_comment));
        let ignored = handle_forge_webhook_with_dispatcher(
            &forge,
            &secrets,
            ForgeWebhookRequest {
                provider: ForgeWebhookProvider::GitHub,
                event_type: Some("issue_comment".to_string()),
                delivery_id: Some("deliv-self-loop".to_string()),
                signature_header: Some(comment_sig),
                body: self_comment,
            },
            22_000,
            false,
            |_| Box::pin(async { Ok(()) }),
        )
        .await
        .expect("self loop ignored");
        assert_eq!(ignored.status, ForgeWebhookStatus::Ignored);
        assert_eq!(dispatched.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn gitlab_and_forgejo_webhooks_dispatch_with_platform_labels() {
        // GitLab Merge Request + Pipeline
        let gl_binding = test_binding(ForgeKind::GitLab, "gitlab.com", "team", "core");
        let (_tmp_gl, forge_gl) = seed_test_forge_and_binding(&gl_binding);
        let gl_secrets = ForgeWebhookSecrets {
            gitlab_token: Some("gl-secret-token".to_string()),
            ..Default::default()
        };
        let gl_dispatched: Arc<Mutex<Vec<StewardDispatchPayload>>> =
            Arc::new(Mutex::new(Vec::new()));

        let mr_body = serde_json::to_vec(&json!({
            "project": {
                "path_with_namespace": "team/core",
                "web_url": "https://gitlab.com/team/core"
            },
            "user": { "username": "dev1" },
            "object_attributes": {
                "action": "open",
                "iid": 17,
                "title": "Add streaming parser",
                "draft": false,
                "source_branch": "feat/stream",
                "source_project_id": 100,
                "target_project_id": 100,
                "url": "https://gitlab.com/team/core/-/merge_requests/17",
                "last_commit": { "id": "abcdef123456" }
            }
        }))
        .unwrap();

        let sink = Arc::clone(&gl_dispatched);
        let gl_out = handle_forge_webhook_with_dispatcher(
            &forge_gl,
            &gl_secrets,
            ForgeWebhookRequest {
                provider: ForgeWebhookProvider::GitLab,
                event_type: Some("Merge Request Hook".to_string()),
                delivery_id: Some("gl-uuid-1".to_string()),
                signature_header: Some("gl-secret-token".to_string()),
                body: mr_body,
            },
            30_000,
            false,
            move |p| {
                let sink = Arc::clone(&sink);
                Box::pin(async move {
                    sink.lock().unwrap().push(p);
                    Ok(())
                })
            },
        )
        .await
        .expect("gitlab mr accepted");

        assert_eq!(gl_out.status, ForgeWebhookStatus::Accepted);
        assert_eq!(gl_out.events_dispatched, 1);
        assert!(
            gl_dispatched.lock().unwrap()[0]
                .sender_label
                .starts_with("GitLab:team/core")
        );

        // Forgejo PR synchronized
        let fj_binding = test_binding(ForgeKind::Forgejo, "codeberg.org", "oss", "tool");
        let (_tmp_fj, forge_fj) = seed_test_forge_and_binding(&fj_binding);
        let fj_secrets = ForgeWebhookSecrets {
            forgejo_secret: Some("fj-secret".to_string()),
            ..Default::default()
        };
        let fj_dispatched: Arc<Mutex<Vec<StewardDispatchPayload>>> =
            Arc::new(Mutex::new(Vec::new()));

        let fj_body = serde_json::to_vec(&json!({
            "action": "synchronized",
            "before": "111111",
            "repository": {
                "full_name": "oss/tool",
                "html_url": "https://codeberg.org/oss/tool"
            },
            "sender": { "login": "oss" },
            "pull_request": {
                "number": 5,
                "draft": false,
                "title": "Fix build",
                "html_url": "https://codeberg.org/oss/tool/pulls/5",
                "user": { "login": "oss" },
                "head": { "sha": "222222", "ref": "fix/build" },
                "base": { "repo": { "full_name": "oss/tool" } }
            }
        }))
        .unwrap();
        let fj_sig = hmac_sha256_hex(b"fj-secret", &fj_body);
        let sink = Arc::clone(&fj_dispatched);
        let fj_out = handle_forge_webhook_with_dispatcher(
            &forge_fj,
            &fj_secrets,
            ForgeWebhookRequest {
                provider: ForgeWebhookProvider::Forgejo,
                event_type: Some("pull_request".to_string()),
                delivery_id: Some("fj-deliv-1".to_string()),
                signature_header: Some(fj_sig),
                body: fj_body,
            },
            31_000,
            false,
            move |p| {
                let sink = Arc::clone(&sink);
                Box::pin(async move {
                    sink.lock().unwrap().push(p);
                    Ok(())
                })
            },
        )
        .await
        .expect("forgejo pr sync accepted");

        assert_eq!(fj_out.status, ForgeWebhookStatus::Accepted);
        assert_eq!(fj_out.events_dispatched, 1);
        assert!(
            fj_dispatched.lock().unwrap()[0]
                .sender_label
                .starts_with("Forgejo:oss/tool")
        );
        // Verify polling skips Forgejo CI runs cleanly without crashing.
        let poll_report =
            poll_steward_repos_with_dispatcher(&forge_fj, 32_000, |_| Box::pin(async { Ok(()) }))
                .await
                .expect("poll runs cleanly");
        assert_eq!(poll_report.repos_polled, 1);
    }

    #[test]
    fn contributor_scope_webhook_filters_other_authors_and_default_branch_ci() {
        let mut binding = test_binding(ForgeKind::GitHub, "github.com", "upstream", "repo");
        binding.policy.watch_scope = StewardWatchScope::AuthoredByMe;
        binding.policy.issue_triage_and_label = AutomationRuleMode::Auto;
        binding.policy.pr_ai_review = AutomationRuleMode::Auto;
        binding.policy.ci_triage_and_rerun_flake = AutomationRuleMode::Auto;
        binding.account_login = Some("StillMoon".to_string());

        let other_issue = serde_json::json!({
            "action": "opened",
            "sender": { "login": "alice" },
            "issue": { "number": 10, "title": "Other user issue", "user": { "login": "alice" } }
        });
        assert!(translate_github_webhook(&binding, "issues", &other_issue).is_empty());

        let own_issue_comment = serde_json::json!({
            "action": "created",
            "sender": { "login": "maintainer" },
            "issue": { "number": 11, "user": { "login": "stillmoon" } },
            "comment": { "id": 99, "body": "Thanks for reporting!", "user": { "login": "maintainer" } }
        });
        assert_eq!(
            translate_github_webhook(&binding, "issue_comment", &own_issue_comment).len(),
            1
        );

        let default_ci_fail = serde_json::json!({
            "action": "completed",
            "workflow_run": {
                "id": 500,
                "name": "CI",
                "conclusion": "failure",
                "head_branch": "main",
                "head_sha": "abc123",
                "actor": { "login": "stillmoon" },
                "pull_requests": []
            }
        });
        assert!(translate_github_webhook(&binding, "workflow_run", &default_ci_fail).is_empty());

        // Missing login fails closed even on own issue.
        binding.account_login = None;
        assert!(translate_github_webhook(&binding, "issue_comment", &own_issue_comment).is_empty());
    }

    #[test]
    fn delivery_cache_recovers_poisoned_mutex() {
        let cache = Arc::new(Mutex::new(DeliveryIdCache::new(8)));
        let poison = Arc::clone(&cache);
        let _ = std::thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison delivery cache mutex");
        })
        .join();
        assert!(cache.is_poisoned());

        assert!(record_delivery_if_new(&cache, "github:deliv-1".to_string()));
        assert!(!record_delivery_if_new(
            &cache,
            "github:deliv-1".to_string()
        ));
    }
}
