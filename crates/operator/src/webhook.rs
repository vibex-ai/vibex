//! Optional HMAC-SHA256 signed webhook delivery worker with backoff & circuit breaker.

use std::sync::Arc;
use std::time::Duration;

use hmac::{Hmac, Mac};
use sha2::Sha256;
use tokio::sync::{broadcast, watch};
use vibex_core::{OperatorEvent, unix_timestamp_ms};
use vibex_db::{OperatorWebhookTarget, event_visible_to_principal};

use crate::service::OperatorService;

type HmacSha256 = Hmac<Sha256>;

pub const WEBHOOK_DISABLE_AFTER_FAILURES: u32 = 10;
const RETRY_DELAYS_MS: &[u64] = &[250, 750];
const MAX_CONCURRENT_WEBHOOK_DELIVERIES: usize = 16;

fn build_webhook_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        // Never follow redirects on signed webhook POSTs: a 301/302/307/308
        // target could otherwise bounce requests to internal or loopback hosts.
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

pub fn compute_webhook_signature(secret: &str, timestamp_ms: i64, body: &[u8]) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts arbitrary key length");
    mac.update(timestamp_ms.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    let bytes = mac.finalize().into_bytes();
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256={hex}")
}

async fn wait_for_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    let _ = shutdown_rx.wait_for(|shutdown| *shutdown).await;
}

pub fn spawn_operator_webhook_worker(
    service: Arc<OperatorService>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    let mut events_rx = service.subscribe_events();
    let client = match build_webhook_client() {
        Ok(client) => client,
        Err(err) => {
            tracing::error!(
                error = %err,
                "failed to build operator webhook HTTP client; webhook worker disabled"
            );
            return tokio::spawn(async {});
        }
    };

    tokio::spawn(async move {
        loop {
            let next_event = tokio::select! {
                biased;
                () = wait_for_shutdown(&mut shutdown_rx) => break,
                recv = events_rx.recv() => recv,
            };
            match next_event {
                Ok(event) => {
                    tokio::select! {
                        biased;
                        () = wait_for_shutdown(&mut shutdown_rx) => break,
                        () = deliver_event_to_webhooks(Arc::clone(&service), &client, event) => {}
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(
                        skipped,
                        "operator webhook worker lagged on live event channel"
                    );
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

async fn deliver_event_to_webhooks(
    service: Arc<OperatorService>,
    client: &reqwest::Client,
    event: OperatorEvent,
) {
    deliver_event_to_webhooks_with_retries(service, client, event, RETRY_DELAYS_MS).await;
}

async fn deliver_event_to_webhooks_with_retries(
    service: Arc<OperatorService>,
    client: &reqwest::Client,
    event: OperatorEvent,
    retry_delays_ms: &'static [u64],
) {
    let now_ms = unix_timestamp_ms();
    let list_service = Arc::clone(&service);
    let targets =
        match tokio::task::spawn_blocking(move || list_service.db().list_webhook_targets(now_ms))
            .await
        {
            Ok(Ok(list)) => list,
            Ok(Err(err)) => {
                tracing::warn!(error = %err, "failed to load operator webhook targets");
                return;
            }
            Err(err) => {
                tracing::warn!(error = %err, "operator webhook targets query task failed");
                return;
            }
        };
    let matching_targets: Vec<OperatorWebhookTarget> = targets
        .into_iter()
        .filter(|target| event_visible_to_principal(&event, &target.principal))
        .collect();
    if matching_targets.is_empty() {
        return;
    }
    let Ok(body) = serde_json::to_vec(&event) else {
        return;
    };
    let body = Arc::<[u8]>::from(body);
    let event_seq = event.seq;

    let mut join_set = tokio::task::JoinSet::new();
    for target in matching_targets {
        if join_set.len() >= MAX_CONCURRENT_WEBHOOK_DELIVERIES
            && let Some(Err(err)) = join_set.join_next().await
        {
            tracing::warn!(error = %err, "operator webhook delivery task failed");
        }
        let service = Arc::clone(&service);
        let client = client.clone();
        let body = Arc::clone(&body);
        join_set.spawn(async move {
            let succeeded = send_with_retries(&client, &target, &body, retry_delays_ms).await;
            let principal_id = target.principal.principal_id.clone();
            match tokio::task::spawn_blocking(move || {
                service.db().record_webhook_delivery_outcome(
                    &principal_id,
                    Some(event_seq),
                    succeeded,
                    WEBHOOK_DISABLE_AFTER_FAILURES,
                )
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    tracing::warn!(
                        error = %err,
                        principal_id = %target.principal.principal_id,
                        "failed to record operator webhook delivery outcome"
                    );
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        principal_id = %target.principal.principal_id,
                        "operator webhook delivery outcome task failed"
                    );
                }
            }
        });
    }

    while let Some(res) = join_set.join_next().await {
        if let Err(err) = res {
            tracing::warn!(error = %err, "operator webhook delivery task failed");
        }
    }
}

async fn send_with_retries(
    client: &reqwest::Client,
    target: &OperatorWebhookTarget,
    body: &[u8],
    retry_delays_ms: &[u64],
) -> bool {
    let total_attempts = retry_delays_ms.len() + 1;
    for attempt in 0..total_attempts {
        let timestamp_ms = unix_timestamp_ms();
        let mut req = client
            .post(&target.webhook_url)
            .header("Content-Type", "application/json")
            .header("User-Agent", "vibex-operator-webhook/1")
            .header("X-Vibex-Timestamp", timestamp_ms.to_string())
            .body(body.to_vec());

        if let Some(ref secret) = target.webhook_secret {
            let sig = compute_webhook_signature(secret, timestamp_ms, body);
            req = req.header("X-Vibex-Signature-256", sig);
        }

        if let Ok(resp) = req.send().await
            && resp.status().is_success()
        {
            return true;
        }

        if let Some(&delay_ms) = retry_delays_ms.get(attempt) {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use axum::Router;
    use axum::body::Bytes;
    use axum::http::{HeaderMap, StatusCode, header};
    use axum::routing::{get, post};
    use tokio::sync::Notify;
    use vibex_core::{OperatorEventKind, OperatorIssueTokenRequest, OperatorPreset, OperatorScope};

    use super::*;

    fn issue_webhook_principal(
        service: &OperatorService,
        name: &str,
        url: String,
        secret: Option<&str>,
    ) -> vibex_core::OperatorPrincipalId {
        service
            .issue_token(&OperatorIssueTokenRequest {
                display_name: name.to_string(),
                preset: OperatorPreset::Observer,
                extra_scopes: vec![OperatorScope::EventsRead],
                custom_scopes: None,
                ttl_days: 7,
                workspace_allowlist: Vec::new(),
                agent_allowlist: Vec::new(),
                approval_policy: None,
                rate_limit_per_minute: None,
                webhook_url: Some(url),
                webhook_secret: secret.map(str::to_string),
            })
            .expect("issue webhook principal")
            .principal
            .principal_id
    }

    #[tokio::test]
    async fn webhook_delivery_does_not_follow_redirects_and_counts_302_as_failure() {
        let (dir, service) = crate::tests::sample_test_service("webhook_no_redirect");

        let redirect_302_hits = Arc::new(AtomicUsize::new(0));
        let redirect_307_hits = Arc::new(AtomicUsize::new(0));
        let internal_target_hits = Arc::new(AtomicUsize::new(0));

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind webhook redirect test server");
        let addr = listener.local_addr().unwrap();
        let target_url = format!("http://{addr}/internal-secret");

        let r302_hits = Arc::clone(&redirect_302_hits);
        let r302_target = target_url.clone();
        let r307_hits = Arc::clone(&redirect_307_hits);
        let r307_target = target_url.clone();
        let tgt_get_hits = Arc::clone(&internal_target_hits);
        let tgt_post_hits = Arc::clone(&internal_target_hits);

        let router = Router::new()
            .route(
                "/redirect-302",
                post(move || {
                    let hits = Arc::clone(&r302_hits);
                    let loc = r302_target.clone();
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        (StatusCode::FOUND, [(header::LOCATION, loc)])
                    }
                }),
            )
            .route(
                "/redirect-307",
                post(move || {
                    let hits = Arc::clone(&r307_hits);
                    let loc = r307_target.clone();
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, loc)])
                    }
                }),
            )
            .route(
                "/internal-secret",
                get(move || {
                    let hits = Arc::clone(&tgt_get_hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                })
                .post(move || {
                    let hits = Arc::clone(&tgt_post_hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }),
            );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let p302 = issue_webhook_principal(
            &service,
            "Redirect 302 Bot",
            format!("http://{addr}/redirect-302"),
            Some("whsec_302"),
        );
        let p307 = issue_webhook_principal(
            &service,
            "Redirect 307 Bot",
            format!("http://{addr}/redirect-307"),
            Some("whsec_307"),
        );

        let event = service
            .emit_event(
                OperatorEventKind::TurnCompleted,
                None,
                None,
                None,
                serde_json::json!({ "status": "ok" }),
            )
            .expect("emit operator event");

        let client = build_webhook_client().expect("build webhook client");
        deliver_event_to_webhooks_with_retries(Arc::clone(&service), &client, event, &[10, 10])
            .await;

        assert_eq!(
            internal_target_hits.load(Ordering::SeqCst),
            0,
            "signed webhook POST must never follow 302/307 redirects"
        );
        assert_eq!(redirect_302_hits.load(Ordering::SeqCst), 3);
        assert_eq!(redirect_307_hits.load(Ordering::SeqCst), 3);

        for principal_id in [&p302, &p307] {
            let principal = service
                .get_principal(principal_id)
                .expect("read principal")
                .expect("principal exists");
            assert_eq!(principal.webhook_failures, 1);
            assert_eq!(principal.last_acked_seq, 0);
        }

        server.abort();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn webhook_delivery_runs_concurrently_without_slow_target_stalling_fast_target() {
        let (dir, service) = crate::tests::sample_test_service("webhook_concurrent");

        let slow_started = Arc::new(Notify::new());
        let release_slow = Arc::new(Notify::new());
        let fast_delivered = Arc::new(Notify::new());
        let fast_signature_valid = Arc::new(AtomicBool::new(false));

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind concurrent webhook test server");
        let addr = listener.local_addr().unwrap();

        let slow_started_tx = Arc::clone(&slow_started);
        let release_slow_rx = Arc::clone(&release_slow);
        let fast_delivered_tx = Arc::clone(&fast_delivered);
        let fast_sig_flag = Arc::clone(&fast_signature_valid);

        let router = Router::new()
            .route(
                "/slow",
                post(move || {
                    let started = Arc::clone(&slow_started_tx);
                    let release = Arc::clone(&release_slow_rx);
                    async move {
                        started.notify_one();
                        release.notified().await;
                        StatusCode::OK
                    }
                }),
            )
            .route(
                "/fast",
                post(move |headers: HeaderMap, body: Bytes| {
                    let delivered = Arc::clone(&fast_delivered_tx);
                    let sig_flag = Arc::clone(&fast_sig_flag);
                    async move {
                        let ts = headers
                            .get("x-vibex-timestamp")
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.parse::<i64>().ok());
                        let sig = headers
                            .get("x-vibex-signature-256")
                            .and_then(|v| v.to_str().ok());
                        if let (Some(ts), Some(sig)) = (ts, sig) {
                            let expected = compute_webhook_signature("whsec_fast", ts, &body);
                            if sig == expected {
                                sig_flag.store(true, Ordering::SeqCst);
                            }
                        }
                        delivered.notify_one();
                        StatusCode::OK
                    }
                }),
            );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let slow_id = issue_webhook_principal(
            &service,
            "Slow Principal",
            format!("http://{addr}/slow"),
            None,
        );
        let fast_id = issue_webhook_principal(
            &service,
            "Fast Principal",
            format!("http://{addr}/fast"),
            Some("whsec_fast"),
        );

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let worker = spawn_operator_webhook_worker(Arc::clone(&service), shutdown_rx);

        let event = service
            .emit_event(
                OperatorEventKind::TurnCompleted,
                None,
                None,
                None,
                serde_json::json!({ "concurrent": true }),
            )
            .expect("emit operator event");

        // Both targets must start concurrently, and the fast target must finish
        // both HTTP delivery and SQLite ack while the slow target is still held.
        tokio::time::timeout(Duration::from_secs(2), slow_started.notified())
            .await
            .expect("slow target should begin in flight");
        tokio::time::timeout(Duration::from_secs(2), fast_delivered.notified())
            .await
            .expect("fast target must not wait for slow target");
        assert!(
            fast_signature_valid.load(Ordering::SeqCst),
            "fast target should receive a valid HMAC-SHA256 signature"
        );

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let fast = service
                .get_principal(&fast_id)
                .expect("load fast principal")
                .expect("fast principal exists");
            if fast.last_acked_seq == event.seq {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "fast target delivery outcome should be persisted while slow target is still stalled"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Now allow the slow target to complete and verify its ack is also recorded.
        release_slow.notify_one();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let slow = service
                .get_principal(&slow_id)
                .expect("load slow principal")
                .expect("slow principal exists");
            if slow.last_acked_seq == event.seq {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "slow target delivery outcome should be recorded once unblocked"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let _ = shutdown_tx.send(true);
        tokio::time::timeout(Duration::from_secs(2), worker)
            .await
            .expect("webhook worker should shut down promptly")
            .expect("webhook worker task should not panic");

        server.abort();
        let _ = std::fs::remove_dir_all(dir);
    }
}
