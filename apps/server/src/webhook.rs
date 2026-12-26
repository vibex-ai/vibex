//! Dedicated opt-in HTTP listener for real-time inbound Forge webhooks
//! (`POST /webhooks/github`, `POST /webhooks/gitlab`, `POST /webhooks/forgejo`,
//! and `GET /webhooks/health`).
//!
//! Kept isolated from the paired-device `RemoteGateway` listener so public
//! webhook reverse proxies (Caddy, nginx, Cloudflare Tunnel) never share the
//! device-control attack surface.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Serialize;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use vibex_core::VibexError;
use vibex_desktop_runtime::{
    DesktopRuntime, ForgeWebhookOutcome, ForgeWebhookProvider, ForgeWebhookRequest,
    ForgeWebhookSecrets,
};

/// Hard body limit (2 MiB) for inbound Forge webhooks to guard against payload floods.
const MAX_WEBHOOK_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct WebhookServerConfig {
    pub bind_addr: SocketAddr,
    pub secrets: ForgeWebhookSecrets,
}

impl WebhookServerConfig {
    /// Resolves optional webhook listener configuration from CLI `--webhook-bind`
    /// and environment variables:
    /// - `VIBEX_WEBHOOK_BIND` (e.g. `127.0.0.1:8788`)
    /// - `VIBEX_GITHUB_WEBHOOK_SECRET`
    /// - `VIBEX_GITLAB_WEBHOOK_TOKEN`
    /// - `VIBEX_FORGEJO_WEBHOOK_SECRET`
    pub fn from_env_and_args(
        bind_override: Option<SocketAddr>,
    ) -> Result<Option<Self>, VibexError> {
        let env_bind = std::env::var("VIBEX_WEBHOOK_BIND")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());

        let bind_addr = match (bind_override, env_bind) {
            (Some(addr), _) => addr,
            (None, Some(raw)) => raw.parse::<SocketAddr>().map_err(|err| {
                VibexError::validation(
                    "webhook_bind_addr_invalid",
                    format!("invalid VIBEX_WEBHOOK_BIND address `{raw}`: {err}"),
                )
            })?,
            (None, None) => return Ok(None),
        };

        let read_secret = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };

        let secrets = ForgeWebhookSecrets {
            github_secret: read_secret("VIBEX_GITHUB_WEBHOOK_SECRET"),
            gitlab_token: read_secret("VIBEX_GITLAB_WEBHOOK_TOKEN"),
            forgejo_secret: read_secret("VIBEX_FORGEJO_WEBHOOK_SECRET"),
        };

        Ok(Some(Self { bind_addr, secrets }))
    }
}

#[derive(Clone)]
struct WebhookAppState {
    runtime: Arc<DesktopRuntime>,
    secrets: Arc<ForgeWebhookSecrets>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WebhookErrorBody {
    error_code: String,
    message: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WebhookHealthBody {
    status: &'static str,
    providers: WebhookProviderHealth,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WebhookProviderHealth {
    github: bool,
    gitlab: bool,
    forgejo: bool,
}

pub struct WebhookServerHandle {
    pub bound_addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
}

impl WebhookServerHandle {
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.task.await;
    }
}

/// Builds the Axum router serving `/webhooks/health`, `/webhooks/github`,
/// `/webhooks/gitlab`, and `/webhooks/forgejo`.
pub fn build_webhook_router(runtime: Arc<DesktopRuntime>, secrets: ForgeWebhookSecrets) -> Router {
    let state = WebhookAppState {
        runtime,
        secrets: Arc::new(secrets),
    };

    Router::new()
        .route("/webhooks/health", get(handle_health))
        .route("/webhooks/github", post(handle_github_webhook))
        .route("/webhooks/gitlab", post(handle_gitlab_webhook))
        .route("/webhooks/forgejo", post(handle_forgejo_webhook))
        .route(
            "/webhooks/plugins/{slug}/{hook_id}",
            post(handle_plugin_webhook),
        )
        .layer(DefaultBodyLimit::max(MAX_WEBHOOK_BODY_BYTES))
        .with_state(state)
}

/// Spawns the standalone webhook HTTP listener on `config.bind_addr`.
pub async fn spawn_webhook_server(
    config: WebhookServerConfig,
    runtime: Arc<DesktopRuntime>,
) -> Result<WebhookServerHandle, VibexError> {
    let listener = TcpListener::bind(config.bind_addr).await.map_err(|err| {
        VibexError::process(
            "webhook_listener_bind_failed",
            format!(
                "failed to bind webhook listener on {}: {err}",
                config.bind_addr
            ),
        )
    })?;
    let bound_addr = listener.local_addr().map_err(|err| {
        VibexError::process(
            "webhook_listener_addr_failed",
            format!("failed to resolve bound webhook address: {err}"),
        )
    })?;

    let app = build_webhook_router(runtime, config.secrets);
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    let task = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
        });
        if let Err(err) = server.await {
            eprintln!("webhook_listener=error message={err}");
        }
    });

    Ok(WebhookServerHandle {
        bound_addr,
        shutdown_tx: Some(shutdown_tx),
        task,
    })
}

fn header_string(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

async fn handle_health(State(state): State<WebhookAppState>) -> Json<WebhookHealthBody> {
    Json(WebhookHealthBody {
        status: "ok",
        providers: WebhookProviderHealth {
            github: state
                .secrets
                .secret_for(ForgeWebhookProvider::GitHub)
                .is_some(),
            gitlab: state
                .secrets
                .secret_for(ForgeWebhookProvider::GitLab)
                .is_some(),
            forgejo: state
                .secrets
                .secret_for(ForgeWebhookProvider::Forgejo)
                .is_some(),
        },
    })
}

async fn handle_github_webhook(
    State(state): State<WebhookAppState>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    let req = ForgeWebhookRequest {
        provider: ForgeWebhookProvider::GitHub,
        event_type: header_string(&headers, "x-github-event"),
        delivery_id: header_string(&headers, "x-github-delivery"),
        signature_header: header_string(&headers, "x-hub-signature-256"),
        body: body.to_vec(),
    };
    dispatch_http_webhook(&state, req).await
}

async fn handle_gitlab_webhook(
    State(state): State<WebhookAppState>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    let req = ForgeWebhookRequest {
        provider: ForgeWebhookProvider::GitLab,
        event_type: header_string(&headers, "x-gitlab-event"),
        delivery_id: header_string(&headers, "x-gitlab-event-uuid")
            .or_else(|| header_string(&headers, "x-gitlab-webhook-uuid")),
        signature_header: header_string(&headers, "x-gitlab-token"),
        body: body.to_vec(),
    };
    dispatch_http_webhook(&state, req).await
}

async fn handle_forgejo_webhook(
    State(state): State<WebhookAppState>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    let req = ForgeWebhookRequest {
        provider: ForgeWebhookProvider::Forgejo,
        event_type: header_string(&headers, "x-forgejo-event")
            .or_else(|| header_string(&headers, "x-gitea-event")),
        delivery_id: header_string(&headers, "x-forgejo-delivery")
            .or_else(|| header_string(&headers, "x-gitea-delivery")),
        signature_header: header_string(&headers, "x-forgejo-signature")
            .or_else(|| header_string(&headers, "x-gitea-signature"))
            .or_else(|| header_string(&headers, "x-hub-signature-256")),
        body: body.to_vec(),
    };
    dispatch_http_webhook(&state, req).await
}

async fn handle_plugin_webhook(
    State(state): State<WebhookAppState>,
    AxumPath((slug, hook_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut header_map = std::collections::BTreeMap::new();
    for (name, value) in &headers {
        if let Ok(val_str) = value.to_str() {
            header_map.insert(name.as_str().to_ascii_lowercase(), val_str.to_owned());
        }
    }
    let req = vibex_core::PluginWebhookIngestRequest {
        plugin_slug: slug,
        hook_id,
        headers: header_map,
        body: body.to_vec(),
    };
    match state.runtime.ingest_plugin_webhook(req).await {
        Ok(outcome) => {
            let body =
                serde_json::to_value(&outcome).unwrap_or_else(|_| json!({ "accepted": true }));
            (StatusCode::OK, Json(body))
        }
        Err(err) => {
            let status = match err.code.as_str() {
                "plugin_webhook_not_found" => StatusCode::NOT_FOUND,
                "plugin_webhook_secret_missing" => StatusCode::SERVICE_UNAVAILABLE,
                "plugin_webhook_signature_missing" | "plugin_webhook_signature_invalid" => {
                    StatusCode::UNAUTHORIZED
                }
                "plugin_webhook_payload_too_large" => StatusCode::PAYLOAD_TOO_LARGE,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            let body = serde_json::to_value(WebhookErrorBody {
                error_code: err.code,
                message: err.message,
            })
            .unwrap_or_else(|_| json!({ "errorCode": "internal_error" }));
            (status, Json(body))
        }
    }
}

async fn dispatch_http_webhook(
    state: &WebhookAppState,
    req: ForgeWebhookRequest,
) -> (StatusCode, Json<serde_json::Value>) {
    match state
        .runtime
        .ingest_forge_webhook(&state.secrets, req)
        .await
    {
        Ok(outcome) => outcome_to_http_response(outcome),
        Err(err) => error_to_http_response(err),
    }
}

fn outcome_to_http_response(outcome: ForgeWebhookOutcome) -> (StatusCode, Json<serde_json::Value>) {
    let body = serde_json::to_value(&outcome).unwrap_or_else(|_| json!({ "status": "accepted" }));
    (StatusCode::OK, Json(body))
}

fn error_to_http_response(err: VibexError) -> (StatusCode, Json<serde_json::Value>) {
    let status = match err.code.as_str() {
        "forge_webhook_not_configured" => StatusCode::SERVICE_UNAVAILABLE,
        "forge_webhook_signature_invalid" => StatusCode::UNAUTHORIZED,
        "forge_webhook_event_missing" | "forge_webhook_payload_invalid" => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let body = serde_json::to_value(WebhookErrorBody {
        error_code: err.code,
        message: err.message,
    })
    .unwrap_or_else(|_| json!({ "errorCode": "internal_error" }));
    (status, Json(body))
}

#[cfg(test)]
mod tests {
    use axum::body::{Body, to_bytes};
    use axum::http::{Method, Request};
    use tower::ServiceExt;
    use vibex_core::{
        AgentSessionSafety, BotAvatar, BotAvatarColor, BotAvatarKind, BotExecutionPolicy, BotId,
        BotLookAroundConfig, BotMemoryConfig, BotRecord, BotReplyStyle, BotTemplateId, ForgeKind,
        ForgeRepoRef, RepoAutomationPolicy, RepoStewardBinding, SessionToolSettings, WorkspaceId,
    };
    use vibex_db::{BotRepository, ForgeStewardRepository, open_database};
    use vibex_desktop_runtime::{DesktopRuntimeConfig, DesktopRuntimeFacade, hmac_sha256_hex};

    use super::*;

    async fn start_test_runtime() -> (tempfile::TempDir, std::path::PathBuf, Arc<DesktopRuntime>) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut config = DesktopRuntimeConfig::isolated_preview(tmp.path());
        config.remote_gateway.service.enabled = false;
        config.install_managed_adapters = false;
        config.acquire_home_lock = false;
        let db_path = config.database_path.clone();
        let runtime = DesktopRuntime::start(config).await.expect("start runtime");
        (tmp, db_path, runtime)
    }

    #[tokio::test]
    async fn webhook_router_enforces_health_fail_closed_auth_ping_and_idempotent_github_delivery() {
        let (_tmp, db_path, runtime) = start_test_runtime().await;

        // Seed an active steward Bot + GitHub binding in runtime's SQLite DB.
        let repo = ForgeRepoRef {
            kind: ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "acme".to_string(),
            name: "vibex-demo".to_string(),
            remote_name: "origin".to_string(),
        };
        let bot_id = BotId::new();
        let binding = RepoStewardBinding {
            repo_key: repo.repo_key(),
            repo,
            primary_project_id: None,
            primary_workspace_id: None,
            account_login: Some("vibex-bot".to_string()),
            auth_identity: vibex_core::StewardAuthIdentity::InheritedCli,
            bot_id: bot_id.clone(),
            enabled: true,
            policy: RepoAutomationPolicy::default(),
            poll_interval_secs: 60,
            daily_budget_micro_usd: None,
            max_concurrent_workers: 2,
            webhook_secret_ref: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        };
        {
            let conn = open_database(&db_path).expect("open db");
            let bot = BotRecord {
                id: bot_id.clone(),
                slug: format!("demo-steward-{}", bot_id.as_str()),
                name: "Demo Steward".to_string(),
                description: "Steward instructions".to_string(),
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
            ForgeStewardRepository::upsert_steward_binding(&conn, &binding)
                .expect("upsert binding");
        }

        let secrets = ForgeWebhookSecrets {
            github_secret: Some("whsec_http_test".to_string()),
            gitlab_token: None,
            forgejo_secret: None,
        };
        let app = build_webhook_router(Arc::clone(&runtime), secrets);

        // 1. GET /webhooks/health reports configured providers.
        let health_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/webhooks/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(health_res.status(), StatusCode::OK);
        let health_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(health_res.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(health_json["status"], "ok");
        assert_eq!(health_json["providers"]["github"], true);
        assert_eq!(health_json["providers"]["gitlab"], false);

        // 2. Unconfigured GitLab endpoint fails closed with 503 Service Unavailable.
        let gl_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/webhooks/gitlab")
                    .header("x-gitlab-event", "Issue Hook")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(gl_res.status(), StatusCode::SERVICE_UNAVAILABLE);

        // 3. GitHub endpoint rejects bad signature with 401 Unauthorized.
        let bad_sig_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/webhooks/github")
                    .header("x-github-event", "ping")
                    .header("x-hub-signature-256", "sha256=deadbeef")
                    .body(Body::from(r#"{"zen":"hello"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_sig_res.status(), StatusCode::UNAUTHORIZED);

        // 4. Valid signed GitHub `ping` returns 200 OK with status="ping".
        let ping_body = br#"{"zen":"Keep it logically awesome."}"#;
        let ping_sig = format!("sha256={}", hmac_sha256_hex(b"whsec_http_test", ping_body));
        let ping_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/webhooks/github")
                    .header("x-github-event", "ping")
                    .header("x-github-delivery", "http-ping-1")
                    .header("x-hub-signature-256", ping_sig)
                    .body(Body::from(ping_body.as_slice()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ping_res.status(), StatusCode::OK);
        let ping_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(ping_res.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(ping_json["status"], "ping");

        // 5. Valid signed GitHub `issues.opened` is accepted and records an automation run;
        //    immediate redelivery with the same delivery ID is suppressed as duplicate_delivery.
        let issue_body = serde_json::to_vec(&json!({
            "action": "opened",
            "repository": {
                "full_name": "acme/vibex-demo",
                "html_url": "https://github.com/acme/vibex-demo"
            },
            "sender": { "login": "contributor" },
            "issue": {
                "number": 101,
                "title": "Add webhook docs",
                "html_url": "https://github.com/acme/vibex-demo/issues/101",
                "user": { "login": "contributor" },
                "labels": []
            }
        }))
        .unwrap();
        let issue_sig = format!(
            "sha256={}",
            hmac_sha256_hex(b"whsec_http_test", &issue_body)
        );

        let first_res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/webhooks/github")
                    .header("x-github-event", "issues")
                    .header("x-github-delivery", "http-issue-101-deliv")
                    .header("x-hub-signature-256", &issue_sig)
                    .body(Body::from(issue_body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(first_res.status(), StatusCode::OK);
        let first_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(first_res.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(first_json["status"], "accepted");
        assert_eq!(first_json["eventsDetected"], 1);

        let dup_res = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/webhooks/github")
                    .header("x-github-event", "issues")
                    .header("x-github-delivery", "http-issue-101-deliv")
                    .header("x-hub-signature-256", issue_sig)
                    .body(Body::from(issue_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(dup_res.status(), StatusCode::OK);
        let dup_json: serde_json::Value =
            serde_json::from_slice(&to_bytes(dup_res.into_body(), 64 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(dup_json["status"], "duplicate_delivery");
        assert_eq!(dup_json["eventsDeduped"], 1);

        let _ = runtime.shutdown().await;
    }
}
