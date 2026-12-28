//! Dedicated opt-in HTTP listener for real-time inbound Forge and plugin
//! webhooks (`POST /webhooks/github`, `POST /webhooks/gitlab`,
//! `POST /webhooks/forgejo`, `POST /webhooks/plugins/{slug}/{hook_id}`, and
//! `GET /webhooks/health`).
//!
//! Re-exports the authoritative shared webhook server from
//! [`vibex_desktop_runtime::webhook_http`] so `vibex-server` and opt-in
//! `vibex-desktop` share one identical security-hardened router.

#[allow(unused_imports)]
pub use vibex_desktop_runtime::webhook_http::{
    WebhookServerConfig, WebhookServerHandle, build_webhook_router, spawn_webhook_server,
};

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::body::{Body, to_bytes};
    use axum::http::{Method, Request, StatusCode};
    use serde_json::json;
    use tower::ServiceExt;
    use vibex_core::{
        AgentSessionSafety, BotAvatar, BotAvatarColor, BotAvatarKind, BotExecutionPolicy, BotId,
        BotLookAroundConfig, BotMemoryConfig, BotRecord, BotReplyStyle, BotTemplateId, ForgeKind,
        ForgeRepoRef, RepoAutomationPolicy, RepoStewardBinding, SessionToolSettings, WorkspaceId,
    };
    use vibex_db::{BotRepository, ForgeStewardRepository, open_database};
    use vibex_desktop_runtime::{
        DesktopRuntime, DesktopRuntimeConfig, DesktopRuntimeFacade, ForgeWebhookSecrets,
        hmac_sha256_hex,
    };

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
                backing_kind: Default::default(),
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
