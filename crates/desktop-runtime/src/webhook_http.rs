//! Shared opt-in HTTP listener for inbound Forge and Plugin webhooks
//! (`POST /webhooks/github`, `POST /webhooks/gitlab`, `POST /webhooks/forgejo`,
//! `POST /webhooks/plugins/{slug}/{hook_id}`, and `GET /webhooks/health`).
//!
//! Used by both headless `vibex-server` (`--webhook-bind` / `VIBEX_WEBHOOK_BIND`)
//! and opt-in `vibex-desktop` sessions (`--webhook-bind` / `VIBEX_WEBHOOK_BIND`),
//! remaining completely disabled (zero bound ports) unless explicitly configured.
//!
//! Kept isolated from the paired-device `RemoteGateway` listener so public
//! webhook reverse proxies (Caddy, nginx, Cloudflare Tunnel) never share the
//! device-control attack surface.

use std::collections::BTreeMap;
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
use vibex_core::{PluginWebhookIngestRequest, VibexError};

use crate::{
    DesktopRuntime, ForgeWebhookOutcome, ForgeWebhookProvider, ForgeWebhookRequest,
    ForgeWebhookSecrets,
};

/// Hard body limit (2 MiB) for inbound Forge & plugin webhooks to guard against payload floods.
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
    plugin_webhooks_enabled: usize,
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
    task: Option<JoinHandle<()>>,
}

impl WebhookServerHandle {
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for WebhookServerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

/// Builds the Axum router serving `/webhooks/health`, `/webhooks/github`,
/// `/webhooks/gitlab`, `/webhooks/forgejo`, and `/webhooks/plugins/{slug}/{hook_id}`.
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

/// Spawns the standalone opt-in webhook HTTP listener on `config.bind_addr`.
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
            tracing::warn!(target: "vibex.webhook", %err, "webhook listener stopped with error");
        }
    });

    Ok(WebhookServerHandle {
        bound_addr,
        shutdown_tx: Some(shutdown_tx),
        task: Some(task),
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
    let cfg = state.runtime.config();
    let plugin_webhooks_enabled =
        vibex_config_switch::PluginConfigService::new(&cfg.home_dir, &cfg.database_path)
            .list_installed_plugins()
            .map(|list| {
                list.plugins
                    .into_iter()
                    .filter(|p| p.lifecycle_state == vibex_core::PluginLifecycleState::Enabled)
                    .map(|p| p.manifest.contributes.webhooks.len())
                    .sum()
            })
            .unwrap_or(0);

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
        plugin_webhooks_enabled,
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
    let mut header_map = BTreeMap::new();
    for (name, value) in &headers {
        if let Ok(val_str) = value.to_str() {
            header_map.insert(name.as_str().to_ascii_lowercase(), val_str.to_owned());
        }
    }
    let req = PluginWebhookIngestRequest {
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
