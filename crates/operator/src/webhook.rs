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

pub fn spawn_operator_webhook_worker(
    service: Arc<OperatorService>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    let mut events_rx = service.subscribe_events();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    tokio::spawn(async move {
        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                recv = events_rx.recv() => {
                    match recv {
                        Ok(event) => {
                            deliver_event_to_webhooks(&service, &client, &event).await;
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            tracing::warn!(skipped, "operator webhook worker lagged on live event channel");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    })
}

async fn deliver_event_to_webhooks(
    service: &OperatorService,
    client: &reqwest::Client,
    event: &OperatorEvent,
) {
    let now_ms = unix_timestamp_ms();
    let targets = match service.db().list_webhook_targets(now_ms) {
        Ok(list) => list,
        Err(err) => {
            tracing::warn!(error = %err, "failed to load operator webhook targets");
            return;
        }
    };
    if targets.is_empty() {
        return;
    }
    let Ok(body) = serde_json::to_vec(event) else {
        return;
    };

    for target in targets {
        if !event_visible_to_principal(event, &target.principal) {
            continue;
        }
        let succeeded = send_with_retries(client, &target, &body).await;
        if let Err(err) = service.db().record_webhook_delivery_outcome(
            &target.principal.principal_id,
            Some(event.seq),
            succeeded,
            WEBHOOK_DISABLE_AFTER_FAILURES,
        ) {
            tracing::warn!(
                error = %err,
                principal_id = %target.principal.principal_id,
                "failed to record operator webhook delivery outcome"
            );
        }
    }
}

async fn send_with_retries(
    client: &reqwest::Client,
    target: &OperatorWebhookTarget,
    body: &[u8],
) -> bool {
    let total_attempts = RETRY_DELAYS_MS.len() + 1;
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

        if let Some(&delay_ms) = RETRY_DELAYS_MS.get(attempt) {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }
    }
    false
}
