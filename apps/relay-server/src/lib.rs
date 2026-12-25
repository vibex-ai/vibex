use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{Extensions, HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio::time::timeout;
use tracing::{debug, info, warn};
use vibex_core::{
    CorrelationId, RelayBridgeMessage, RelayConnectionId, RelayControlMessage, RelayEncryptedFrame,
    RelayError, RelayErrorCode, RelayFrameKind, RelayHandshakeHello, RelayHeartbeatAck,
    RelayNotificationProviderKind, RelayOpaqueNotification, RelayPeerId, RelayPeerMessage,
    RelayPeerRole, RelayProtocolVersion, RelayPushDispatchResult, RelayPushRegistration,
    RelayRoomId, RelayTrafficLimitMode, RelayTrafficQuotaStatus, unix_timestamp_ms,
};

pub type RelayServerRouter = Router;
const RELAY_CAPABILITY_WS_PING_V1: &str = "ws_ping_v1";
/// A connection's limit refusals count against its address at most once per
/// this interval, however many of its frames were refused in it.
const CONNECTION_VIOLATION_INTERVAL_MS: i64 = 1_000;
/// A PC hears that the Relay refused one of its frames at most once per this
/// interval.
const SENDER_FEEDBACK_INTERVAL_MS: i64 = 1_000;
/// Longest `retry_after_ms` the Relay suggests for one refused frame.
const MAX_FRAME_RETRY_AFTER_MS: u64 = 60_000;
const UTC_DAY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Clone)]
pub struct RelayServerConfig {
    pub bind_addr: SocketAddr,
    /// The largest WebSocket message the Relay accepts.
    ///
    /// Kept separate from the HTTP body limit: a peer frame carries an E2EE
    /// envelope whose ciphertext is base64 encoded, so the wire message is
    /// roughly a third larger than the JSON page it transports. When this
    /// limit equals the page budget, a legal page becomes an oversized frame
    /// and the Relay closes the PC socket.
    pub max_websocket_frame_bytes: usize,
    pub service_name: String,
    pub server_version: String,
    pub room_ttl_ms: i64,
    pub bridge_timeout_ms: i64,
    pub heartbeat_timeout_ms: i64,
    pub max_rooms: usize,
    pub max_total_connections: usize,
    pub max_pending_per_room: usize,
    pub max_connections_per_room: usize,
    pub max_devices_per_room: usize,
    pub max_body_bytes: usize,
    pub rate_limit_window_ms: i64,
    pub max_requests_per_window_per_room: usize,
    pub max_queue_bytes_per_connection: usize,
    pub max_bandwidth_bytes_per_window: usize,
    pub max_connections_per_ip: usize,
    pub max_connection_attempts_per_ip_per_window: usize,
    pub max_room_creates_per_ip_per_window: usize,
    pub ip_rate_limit_window_ms: i64,
    pub max_tracked_client_ips: usize,
    pub max_push_installations: usize,
    pub max_push_dedup_entries: usize,
    pub push_adapter_timeout_ms: i64,
    pub push_provider: Option<RelayNotificationProviderKind>,
    pub push_auth_token: Option<String>,
    pub push_adapter_url: Option<String>,
    pub push_adapter_auth_token: Option<String>,
    /// Optional cumulative traffic limit in bytes. Disabled (`None`) by default.
    pub max_traffic_bytes: Option<u64>,
    /// Accumulation window when `max_traffic_bytes` is enabled
    /// (`daily`, `weekly`, `monthly`, or `total`).
    pub traffic_limit_mode: RelayTrafficLimitMode,
    /// UTC day of month (`1..=31`, default `1`) when `monthly` traffic quota
    /// resets. Values above a month's length clamp to the last day of that month.
    pub traffic_reset_day: u8,
    /// Optional secondary daily global traffic cap (UTC day). Can be combined
    /// with monthly/weekly/total `max_traffic_bytes` to prevent a single day's
    /// abuse from draining an entire month's budget.
    pub max_daily_traffic_bytes: Option<u64>,
    /// Optional path to persist traffic usage across restarts.
    pub traffic_state_path: Option<PathBuf>,
    /// Optional per-client-IP daily traffic cap (UTC day). Disabled by default.
    pub max_traffic_bytes_per_ip_per_day: Option<u64>,
    /// Optional per-room daily traffic cap (UTC day). Disabled by default.
    pub max_traffic_bytes_per_room_per_day: Option<u64>,
    /// Optional sustained average throughput limit per room (bytes/sec token bucket).
    pub sustained_bytes_per_sec_per_room: Option<u64>,
    /// Optional burst capacity for per-room token bucket. Defaults to
    /// `max(max_websocket_frame_bytes * 2, sustained * 8)` when sustained is set.
    pub burst_bytes_per_room: Option<u64>,
    /// Optional sustained average throughput limit per client IP (bytes/sec token bucket).
    pub sustained_bytes_per_sec_per_ip: Option<u64>,
    /// Optional burst capacity for per-IP token bucket. Defaults to
    /// `max(max_websocket_frame_bytes * 2, sustained * 8)` when sustained is set.
    pub burst_bytes_per_ip: Option<u64>,
    /// Optional violation count within `ip_penalty_window_ms` that triggers a
    /// temporary escalating ban for that client IP. Disabled by default.
    pub ip_penalty_threshold: Option<usize>,
    /// Sliding window for counting per-IP violations before banning (ms).
    pub ip_penalty_window_ms: i64,
    /// First-strike temporary ban duration for abusive IPs (ms).
    pub ip_ban_base_ms: i64,
    /// Maximum temporary ban duration after repeated strikes (ms).
    pub ip_ban_max_ms: i64,
    /// Whether clients are allowed to stream live phone preview frames through
    /// this Relay. Enabled (`true`) by default for self-hosted deployments;
    /// public/official Relays may set this to `false` via
    /// `VIBEX_RELAY_ALLOW_PHONE_LIVE_PREVIEW=false` and advertise it in
    /// `/api/info` (`features.phoneLivePreview`).
    pub allow_phone_live_preview: bool,
}

impl std::fmt::Debug for RelayServerConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RelayServerConfig")
            .field("bind_addr", &self.bind_addr)
            .field("service_name", &self.service_name)
            .field("server_version", &self.server_version)
            .field("room_ttl_ms", &self.room_ttl_ms)
            .field("bridge_timeout_ms", &self.bridge_timeout_ms)
            .field("heartbeat_timeout_ms", &self.heartbeat_timeout_ms)
            .field("max_rooms", &self.max_rooms)
            .field("max_total_connections", &self.max_total_connections)
            .field("max_pending_per_room", &self.max_pending_per_room)
            .field("max_connections_per_room", &self.max_connections_per_room)
            .field("max_devices_per_room", &self.max_devices_per_room)
            .field("max_body_bytes", &self.max_body_bytes)
            .field("max_websocket_frame_bytes", &self.max_websocket_frame_bytes)
            .field("rate_limit_window_ms", &self.rate_limit_window_ms)
            .field(
                "max_requests_per_window_per_room",
                &self.max_requests_per_window_per_room,
            )
            .field(
                "max_queue_bytes_per_connection",
                &self.max_queue_bytes_per_connection,
            )
            .field(
                "max_bandwidth_bytes_per_window",
                &self.max_bandwidth_bytes_per_window,
            )
            .field("max_connections_per_ip", &self.max_connections_per_ip)
            .field(
                "max_connection_attempts_per_ip_per_window",
                &self.max_connection_attempts_per_ip_per_window,
            )
            .field(
                "max_room_creates_per_ip_per_window",
                &self.max_room_creates_per_ip_per_window,
            )
            .field("ip_rate_limit_window_ms", &self.ip_rate_limit_window_ms)
            .field("max_tracked_client_ips", &self.max_tracked_client_ips)
            .field("max_push_installations", &self.max_push_installations)
            .field("max_push_dedup_entries", &self.max_push_dedup_entries)
            .field("push_adapter_timeout_ms", &self.push_adapter_timeout_ms)
            .field("push_provider", &self.push_provider)
            .field("has_push_auth_token", &self.push_auth_token.is_some())
            .field("has_push_adapter_url", &self.push_adapter_url.is_some())
            .field(
                "has_push_adapter_auth_token",
                &self.push_adapter_auth_token.is_some(),
            )
            .field("max_traffic_bytes", &self.max_traffic_bytes)
            .field("traffic_limit_mode", &self.traffic_limit_mode)
            .field("traffic_reset_day", &self.traffic_reset_day)
            .field("max_daily_traffic_bytes", &self.max_daily_traffic_bytes)
            .field("has_traffic_state_path", &self.traffic_state_path.is_some())
            .field(
                "max_traffic_bytes_per_ip_per_day",
                &self.max_traffic_bytes_per_ip_per_day,
            )
            .field(
                "max_traffic_bytes_per_room_per_day",
                &self.max_traffic_bytes_per_room_per_day,
            )
            .field(
                "sustained_bytes_per_sec_per_room",
                &self.sustained_bytes_per_sec_per_room,
            )
            .field("burst_bytes_per_room", &self.burst_bytes_per_room)
            .field(
                "sustained_bytes_per_sec_per_ip",
                &self.sustained_bytes_per_sec_per_ip,
            )
            .field("burst_bytes_per_ip", &self.burst_bytes_per_ip)
            .field("ip_penalty_threshold", &self.ip_penalty_threshold)
            .field("ip_penalty_window_ms", &self.ip_penalty_window_ms)
            .field("ip_ban_base_ms", &self.ip_ban_base_ms)
            .field("ip_ban_max_ms", &self.ip_ban_max_ms)
            .field("allow_phone_live_preview", &self.allow_phone_live_preview)
            .finish()
    }
}

impl RelayServerConfig {
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let mut config = Self::default();
        if let Ok(bind_addr) = std::env::var("VIBEX_RELAY_BIND_ADDR") {
            config.bind_addr = bind_addr.parse()?;
        } else if let Ok(port) = std::env::var("RELAY_PORT") {
            config.bind_addr = format!("127.0.0.1:{port}").parse()?;
        }
        apply_env_i64(&mut config.room_ttl_ms, "VIBEX_RELAY_ROOM_TTL_MS")?;
        apply_env_i64(
            &mut config.bridge_timeout_ms,
            "VIBEX_RELAY_BRIDGE_TIMEOUT_MS",
        )?;
        apply_env_i64(
            &mut config.heartbeat_timeout_ms,
            "VIBEX_RELAY_HEARTBEAT_TIMEOUT_MS",
        )?;
        apply_env_usize(&mut config.max_rooms, "VIBEX_RELAY_MAX_ROOMS")?;
        apply_env_usize(
            &mut config.max_total_connections,
            "VIBEX_RELAY_MAX_TOTAL_CONNECTIONS",
        )?;
        apply_env_usize(
            &mut config.max_pending_per_room,
            "VIBEX_RELAY_MAX_PENDING_PER_ROOM",
        )?;
        apply_env_usize(
            &mut config.max_connections_per_room,
            "VIBEX_RELAY_MAX_CONNECTIONS_PER_ROOM",
        )?;
        apply_env_usize(
            &mut config.max_devices_per_room,
            "VIBEX_RELAY_MAX_DEVICES_PER_ROOM",
        )?;
        apply_env_usize(&mut config.max_body_bytes, "VIBEX_RELAY_MAX_BODY_BYTES")?;
        apply_env_usize(
            &mut config.max_websocket_frame_bytes,
            "VIBEX_RELAY_MAX_WEBSOCKET_FRAME_BYTES",
        )?;
        apply_env_i64(
            &mut config.rate_limit_window_ms,
            "VIBEX_RELAY_RATE_LIMIT_WINDOW_MS",
        )?;
        apply_env_usize(
            &mut config.max_requests_per_window_per_room,
            "VIBEX_RELAY_MAX_REQUESTS_PER_WINDOW_PER_ROOM",
        )?;
        apply_env_usize(
            &mut config.max_queue_bytes_per_connection,
            "VIBEX_RELAY_MAX_QUEUE_BYTES_PER_CONNECTION",
        )?;
        apply_env_usize(
            &mut config.max_bandwidth_bytes_per_window,
            "VIBEX_RELAY_MAX_BANDWIDTH_BYTES_PER_WINDOW",
        )?;
        apply_env_usize(
            &mut config.max_connections_per_ip,
            "VIBEX_RELAY_MAX_CONNECTIONS_PER_IP",
        )?;
        apply_env_usize(
            &mut config.max_connection_attempts_per_ip_per_window,
            "VIBEX_RELAY_MAX_CONNECTION_ATTEMPTS_PER_IP_PER_WINDOW",
        )?;
        apply_env_usize(
            &mut config.max_room_creates_per_ip_per_window,
            "VIBEX_RELAY_MAX_ROOM_CREATES_PER_IP_PER_WINDOW",
        )?;
        apply_env_i64(
            &mut config.ip_rate_limit_window_ms,
            "VIBEX_RELAY_IP_RATE_LIMIT_WINDOW_MS",
        )?;
        apply_env_usize(
            &mut config.max_tracked_client_ips,
            "VIBEX_RELAY_MAX_TRACKED_CLIENT_IPS",
        )?;
        apply_env_usize(
            &mut config.max_push_installations,
            "VIBEX_RELAY_MAX_PUSH_INSTALLATIONS",
        )?;
        apply_env_usize(
            &mut config.max_push_dedup_entries,
            "VIBEX_RELAY_MAX_PUSH_DEDUP_ENTRIES",
        )?;
        apply_env_i64(
            &mut config.push_adapter_timeout_ms,
            "VIBEX_RELAY_PUSH_ADAPTER_TIMEOUT_MS",
        )?;
        config.push_provider = std::env::var("VIBEX_RELAY_PUSH_PROVIDER")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .map(|value| match value.trim().to_ascii_lowercase().as_str() {
                "web_push" | "webpush" => Ok(RelayNotificationProviderKind::WebPush),
                "apns" => Ok(RelayNotificationProviderKind::Apns),
                "fcm" => Ok(RelayNotificationProviderKind::Fcm),
                _ => Err("VIBEX_RELAY_PUSH_PROVIDER must be web_push, apns, or fcm"),
            })
            .transpose()?;
        config.push_auth_token = std::env::var("VIBEX_RELAY_PUSH_AUTH_TOKEN")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        config.push_adapter_url = std::env::var("VIBEX_RELAY_PUSH_ADAPTER_URL")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        config.push_adapter_auth_token = std::env::var("VIBEX_RELAY_PUSH_ADAPTER_AUTH_TOKEN")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        config.max_traffic_bytes = parse_optional_env_bytes("VIBEX_RELAY_MAX_TRAFFIC_BYTES")?;
        if let Some(mode) = std::env::var("VIBEX_RELAY_TRAFFIC_LIMIT_MODE")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
        {
            config.traffic_limit_mode = parse_traffic_limit_mode(&mode)?;
        }
        if let Some(reset_day) = std::env::var("VIBEX_RELAY_TRAFFIC_RESET_DAY")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
        {
            config.traffic_reset_day = parse_traffic_reset_day(&reset_day)?;
        }
        config.max_daily_traffic_bytes =
            parse_optional_env_bytes("VIBEX_RELAY_MAX_DAILY_TRAFFIC_BYTES")?;
        config.traffic_state_path = std::env::var("VIBEX_RELAY_TRAFFIC_STATE_PATH")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        config.max_traffic_bytes_per_ip_per_day =
            parse_optional_env_bytes("VIBEX_RELAY_MAX_TRAFFIC_BYTES_PER_IP_PER_DAY")?;
        config.max_traffic_bytes_per_room_per_day =
            parse_optional_env_bytes("VIBEX_RELAY_MAX_TRAFFIC_BYTES_PER_ROOM_PER_DAY")?;
        config.sustained_bytes_per_sec_per_room =
            parse_optional_env_bytes("VIBEX_RELAY_SUSTAINED_BYTES_PER_SEC_PER_ROOM")?;
        config.burst_bytes_per_room = parse_optional_env_bytes("VIBEX_RELAY_BURST_BYTES_PER_ROOM")?;
        config.sustained_bytes_per_sec_per_ip =
            parse_optional_env_bytes("VIBEX_RELAY_SUSTAINED_BYTES_PER_SEC_PER_IP")?;
        config.burst_bytes_per_ip = parse_optional_env_bytes("VIBEX_RELAY_BURST_BYTES_PER_IP")?;
        config.ip_penalty_threshold = std::env::var("VIBEX_RELAY_IP_PENALTY_THRESHOLD")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .map(|value| {
                value
                    .parse::<usize>()
                    .map_err(|_| "VIBEX_RELAY_IP_PENALTY_THRESHOLD must be a positive integer")
            })
            .transpose()?;
        apply_env_i64(
            &mut config.ip_penalty_window_ms,
            "VIBEX_RELAY_IP_PENALTY_WINDOW_MS",
        )?;
        apply_env_i64(&mut config.ip_ban_base_ms, "VIBEX_RELAY_IP_BAN_BASE_MS")?;
        apply_env_i64(&mut config.ip_ban_max_ms, "VIBEX_RELAY_IP_BAN_MAX_MS")?;
        apply_env_bool(
            &mut config.allow_phone_live_preview,
            "VIBEX_RELAY_ALLOW_PHONE_LIVE_PREVIEW",
        )?;
        config.validate()?;
        Ok(config)
    }

    fn has_global_traffic_limit(&self) -> bool {
        self.max_traffic_bytes.is_some() || self.max_daily_traffic_bytes.is_some()
    }

    fn effective_room_burst_bytes(&self) -> Option<u64> {
        let rate = self.sustained_bytes_per_sec_per_room?;
        Some(self.burst_bytes_per_room.unwrap_or_else(|| {
            (self.max_websocket_frame_bytes as u64)
                .saturating_mul(2)
                .max(rate.saturating_mul(8))
        }))
    }

    fn effective_ip_burst_bytes(&self) -> Option<u64> {
        let rate = self.sustained_bytes_per_sec_per_ip?;
        Some(self.burst_bytes_per_ip.unwrap_or_else(|| {
            (self.max_websocket_frame_bytes as u64)
                .saturating_mul(2)
                .max(rate.saturating_mul(8))
        }))
    }

    fn validate(&self) -> Result<(), Box<dyn std::error::Error>> {
        if self.room_ttl_ms <= 0
            || self.bridge_timeout_ms <= 0
            || self.heartbeat_timeout_ms <= 0
            || self.rate_limit_window_ms <= 0
            || self.max_rooms == 0
            || self.max_total_connections == 0
            || self.max_pending_per_room == 0
            || self.max_connections_per_room == 0
            || self.max_devices_per_room == 0
            || self.max_body_bytes == 0
            || self.max_websocket_frame_bytes == 0
            || self.max_requests_per_window_per_room == 0
            || self.max_queue_bytes_per_connection == 0
            || self.max_bandwidth_bytes_per_window == 0
            || self.max_connections_per_ip == 0
            || self.max_connection_attempts_per_ip_per_window == 0
            || self.max_room_creates_per_ip_per_window == 0
            || self.ip_rate_limit_window_ms <= 0
            || self.max_tracked_client_ips == 0
            || self.max_push_installations == 0
            || self.max_push_dedup_entries == 0
            || self.push_adapter_timeout_ms <= 0
            || self.push_adapter_timeout_ms > 60_000
        {
            return Err("Relay limits must be positive".into());
        }
        if self.max_traffic_bytes == Some(0)
            || self.max_daily_traffic_bytes == Some(0)
            || self.max_traffic_bytes_per_ip_per_day == Some(0)
            || self.max_traffic_bytes_per_room_per_day == Some(0)
            || self.sustained_bytes_per_sec_per_room == Some(0)
            || self.burst_bytes_per_room == Some(0)
            || self.sustained_bytes_per_sec_per_ip == Some(0)
            || self.burst_bytes_per_ip == Some(0)
            || self.ip_penalty_threshold == Some(0)
        {
            return Err("Relay traffic and abuse limits must be positive".into());
        }
        if !(1..=31).contains(&self.traffic_reset_day) {
            return Err("Relay traffic reset day must be between 1 and 31".into());
        }
        if self.ip_penalty_window_ms <= 0
            || self.ip_ban_base_ms <= 0
            || self.ip_ban_max_ms < self.ip_ban_base_ms
        {
            return Err(
                "Relay IP penalty window and ban durations must be positive and valid".into(),
            );
        }
        if self.max_connections_per_room != 1 {
            return Err("Relay supports exactly one authoritative PC per room".into());
        }
        let push_config_values = [
            self.push_provider.is_some(),
            self.push_auth_token.is_some(),
            self.push_adapter_url.is_some(),
            self.push_adapter_auth_token.is_some(),
        ];
        if push_config_values.iter().any(|configured| *configured)
            && !push_config_values.iter().all(|configured| *configured)
        {
            return Err(
                "Relay push configuration requires provider, inbound auth, adapter URL, and adapter auth"
                    .into(),
            );
        }
        if self.push_provider.is_some() {
            if self
                .push_auth_token
                .as_deref()
                .is_none_or(|token| token.len() < 24 || token.len() > 4096)
            {
                return Err(
                    "Relay push provider requires VIBEX_RELAY_PUSH_AUTH_TOKEN with 24-4096 characters"
                        .into(),
                );
            }
            let adapter_url = self
                .push_adapter_url
                .as_deref()
                .ok_or("Relay push provider requires VIBEX_RELAY_PUSH_ADAPTER_URL")?;
            validate_push_adapter_url(adapter_url)?;
            if self
                .push_adapter_auth_token
                .as_deref()
                .is_none_or(|token| token.len() < 24 || token.len() > 4096)
            {
                return Err(
                    "Relay push provider requires VIBEX_RELAY_PUSH_ADAPTER_AUTH_TOKEN with 24-4096 characters"
                        .into(),
                );
            }
        }
        Ok(())
    }

    fn push_adapter_configured(&self) -> bool {
        self.push_provider.is_some()
            && self.push_auth_token.is_some()
            && self.push_adapter_url.is_some()
            && self.push_adapter_auth_token.is_some()
    }
}

fn validate_push_adapter_url(value: &str) -> Result<(), Box<dyn std::error::Error>> {
    let url = reqwest::Url::parse(value)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "Relay push adapter URL must not contain credentials, query, or fragment".into(),
        );
    }
    let secure = url.scheme() == "https";
    let loopback_http = url.scheme() == "http"
        && url.host_str().is_some_and(|host| {
            host.eq_ignore_ascii_case("localhost")
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|address| address.is_loopback())
        });
    if !secure && !loopback_http {
        return Err("Relay push adapter URL requires HTTPS outside loopback development".into());
    }
    Ok(())
}

fn apply_env_usize(target: &mut usize, name: &str) -> Result<(), Box<dyn std::error::Error>> {
    if let Ok(value) = std::env::var(name) {
        *target = value.parse()?;
    }
    Ok(())
}

fn apply_env_i64(target: &mut i64, name: &str) -> Result<(), Box<dyn std::error::Error>> {
    if let Ok(value) = std::env::var(name) {
        *target = value.parse()?;
    }
    Ok(())
}

fn parse_env_bool(value: &str, name: &str) -> Result<bool, Box<dyn std::error::Error>> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(format!("{name} must be a boolean (true/false)").into()),
    }
}

fn apply_env_bool(target: &mut bool, name: &str) -> Result<(), Box<dyn std::error::Error>> {
    if let Ok(value) = std::env::var(name) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            *target = parse_env_bool(trimmed, name)?;
        }
    }
    Ok(())
}

fn default_true() -> bool {
    true
}

pub fn parse_optional_env_bytes(name: &str) -> Result<Option<u64>, Box<dyn std::error::Error>> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(|value| {
            parse_traffic_limit_bytes(&value).map_err(|err| format!("{name}: {err}").into())
        })
        .transpose()
}

fn parse_traffic_limit_bytes(value: &str) -> Result<u64, Box<dyn std::error::Error>> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err("VIBEX_RELAY_MAX_TRAFFIC_BYTES must not be empty".into());
    }
    let split_idx = trimmed
        .find(|ch: char| !ch.is_ascii_digit() && ch != '_')
        .unwrap_or(trimmed.len());
    let number_part: String = trimmed[..split_idx]
        .chars()
        .filter(|ch| *ch != '_')
        .collect();
    if number_part.is_empty() {
        return Err("VIBEX_RELAY_MAX_TRAFFIC_BYTES must start with a positive integer".into());
    }
    let base: u64 = number_part
        .parse()
        .map_err(|_| "VIBEX_RELAY_MAX_TRAFFIC_BYTES is not a valid byte count")?;
    let unit = trimmed[split_idx..].trim().to_ascii_lowercase();
    let multiplier: u64 = match unit.as_str() {
        "" | "b" => 1,
        "k" | "kb" => 1_000,
        "m" | "mb" => 1_000_000,
        "g" | "gb" => 1_000_000_000,
        "t" | "tb" => 1_000_000_000_000,
        "ki" | "kib" => 1_024,
        "mi" | "mib" => 1_024 * 1_024,
        "gi" | "gib" => 1_024 * 1_024 * 1_024,
        "ti" | "tib" => 1_024 * 1_024 * 1_024 * 1_024,
        _ => {
            return Err(
                "VIBEX_RELAY_MAX_TRAFFIC_BYTES unit must be B, KB/MB/GB/TB, or KiB/MiB/GiB/TiB"
                    .into(),
            );
        }
    };
    let bytes = base
        .checked_mul(multiplier)
        .ok_or("VIBEX_RELAY_MAX_TRAFFIC_BYTES overflowed u64")?;
    if bytes == 0 {
        return Err("VIBEX_RELAY_MAX_TRAFFIC_BYTES must be positive".into());
    }
    Ok(bytes)
}

fn parse_traffic_limit_mode(
    value: &str,
) -> Result<RelayTrafficLimitMode, Box<dyn std::error::Error>> {
    match value.trim().to_ascii_lowercase().as_str() {
        "total" => Ok(RelayTrafficLimitMode::Total),
        "daily" => Ok(RelayTrafficLimitMode::Daily),
        "weekly" => Ok(RelayTrafficLimitMode::Weekly),
        "monthly" => Ok(RelayTrafficLimitMode::Monthly),
        _ => Err("VIBEX_RELAY_TRAFFIC_LIMIT_MODE must be total, daily, weekly, or monthly".into()),
    }
}

fn parse_traffic_reset_day(value: &str) -> Result<u8, Box<dyn std::error::Error>> {
    let day = value
        .trim()
        .parse::<u8>()
        .map_err(|_| "VIBEX_RELAY_TRAFFIC_RESET_DAY must be an integer between 1 and 31")?;
    if !(1..=31).contains(&day) {
        return Err("VIBEX_RELAY_TRAFFIC_RESET_DAY must be an integer between 1 and 31".into());
    }
    Ok(day)
}

impl Default for RelayServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:9700"
                .parse()
                .expect("default relay bind address is valid"),
            service_name: "Vibex Relay Server".to_string(),
            server_version: env!("CARGO_PKG_VERSION").to_string(),
            room_ttl_ms: 60 * 60 * 1000,
            bridge_timeout_ms: 30 * 1000,
            heartbeat_timeout_ms: 45 * 1000,
            max_rooms: 1024,
            max_total_connections: 4096,
            max_pending_per_room: 64,
            max_connections_per_room: 1,
            max_devices_per_room: 8,
            max_body_bytes: 1024 * 1024,
            // A 1 MiB timeline page becomes a ~1.4 MiB E2EE frame; leave
            // headroom for the envelope while keeping one connection's
            // buffered bytes bounded by the queue limit below.
            max_websocket_frame_bytes: 2 * 1024 * 1024,
            rate_limit_window_ms: 1000,
            max_requests_per_window_per_room: 120,
            max_queue_bytes_per_connection: 4 * 1024 * 1024,
            max_bandwidth_bytes_per_window: 16 * 1024 * 1024,
            // Per-client-address admission. The relay is a public endpoint, so
            // a single address must not be able to occupy the room or
            // connection budget on its own.
            max_connections_per_ip: 32,
            max_connection_attempts_per_ip_per_window: 120,
            max_room_creates_per_ip_per_window: 20,
            ip_rate_limit_window_ms: 60 * 1000,
            max_tracked_client_ips: 65_536,
            max_push_installations: 256,
            max_push_dedup_entries: 4096,
            push_adapter_timeout_ms: 10_000,
            push_provider: None,
            push_auth_token: None,
            push_adapter_url: None,
            push_adapter_auth_token: None,
            max_traffic_bytes: None,
            traffic_limit_mode: RelayTrafficLimitMode::Monthly,
            traffic_reset_day: 1,
            max_daily_traffic_bytes: None,
            traffic_state_path: None,
            max_traffic_bytes_per_ip_per_day: None,
            max_traffic_bytes_per_room_per_day: None,
            sustained_bytes_per_sec_per_room: None,
            burst_bytes_per_room: None,
            sustained_bytes_per_sec_per_ip: None,
            burst_bytes_per_ip: None,
            ip_penalty_threshold: None,
            ip_penalty_window_ms: 5 * 60 * 1000,
            ip_ban_base_ms: 10 * 60 * 1000,
            ip_ban_max_ms: 24 * 60 * 60 * 1000,
            allow_phone_live_preview: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayHealthStatus {
    pub status: RelayServerStatus,
    pub protocol_version: RelayProtocolVersion,
    pub uptime_ms: i64,
    pub active_rooms: usize,
    pub active_connections: usize,
    pub pending_bridge_requests: usize,
    #[serde(default)]
    pub traffic_quota: RelayTrafficQuotaStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayServerStatus {
    Ok,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayServerInfo {
    pub service_name: String,
    pub server_version: String,
    pub protocol_version: RelayProtocolVersion,
    pub features: RelayServerFeatures,
    pub limits: RelayServerLimits,
    #[serde(default)]
    pub traffic_quota: RelayTrafficQuotaStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayServerFeatures {
    pub pc_websocket: bool,
    pub device_websocket: bool,
    pub websocket_frames: bool,
    pub http_pair_bridge: bool,
    pub http_command_bridge: bool,
    pub push_registration: bool,
    pub push_dispatch: bool,
    pub push_provider_configured: bool,
    #[serde(default = "default_true")]
    pub phone_live_preview: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayServerLimits {
    pub room_ttl_ms: i64,
    pub max_websocket_frame_bytes: usize,
    pub bridge_timeout_ms: i64,
    pub heartbeat_timeout_ms: i64,
    pub max_rooms: usize,
    pub max_total_connections: usize,
    pub max_pending_per_room: usize,
    pub max_connections_per_room: usize,
    pub max_devices_per_room: usize,
    pub max_body_bytes: usize,
    pub rate_limit_window_ms: i64,
    pub max_requests_per_window_per_room: usize,
    pub max_queue_bytes_per_connection: usize,
    pub max_bandwidth_bytes_per_window: usize,
    pub max_connections_per_ip: usize,
    pub max_connection_attempts_per_ip_per_window: usize,
    pub max_room_creates_per_ip_per_window: usize,
    pub ip_rate_limit_window_ms: i64,
    pub max_tracked_client_ips: usize,
    pub max_push_installations: usize,
    pub max_push_dedup_entries: usize,
    pub push_adapter_timeout_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_traffic_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traffic_limit_mode: Option<RelayTrafficLimitMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traffic_reset_day: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_daily_traffic_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_traffic_bytes_per_ip_per_day: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_traffic_bytes_per_room_per_day: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sustained_bytes_per_sec_per_room: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burst_bytes_per_room: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sustained_bytes_per_sec_per_ip: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burst_bytes_per_ip: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip_penalty_threshold: Option<usize>,
}

#[derive(Clone)]
pub struct RelayServerState {
    inner: std::sync::Arc<RelayServerInner>,
}

struct WebSocketConnectionGuard {
    state: RelayServerState,
}

impl Drop for WebSocketConnectionGuard {
    fn drop(&mut self) {
        self.state
            .inner
            .active_connections
            .fetch_sub(1, Ordering::AcqRel);
    }
}

/// Admission guard for one client address.
///
/// The per-address counters live behind a synchronous mutex because they are
/// only ever touched for a short, await-free critical section — including from
/// `Drop`, which cannot await a Tokio mutex.
struct ClientIpConnectionGuard {
    state: RelayServerState,
    ip: Option<IpAddr>,
}

impl Drop for ClientIpConnectionGuard {
    fn drop(&mut self) {
        let Some(ip) = self.ip else {
            return;
        };
        let mut limits = self.state.client_ip_limits();
        if let Some(entry) = limits.entries.get_mut(&ip) {
            entry.active_connections = entry.active_connections.saturating_sub(1);
        }
    }
}

#[derive(Default)]
struct ClientIpLimits {
    entries: HashMap<IpAddr, ClientIpLimitEntry>,
    last_pruned_at_ms: i64,
}

#[derive(Debug, Clone)]
struct TokenBucket {
    capacity_bytes: u64,
    rate_bytes_per_sec: u64,
    /// Available tokens scaled by 1000 (milli-bytes) for exact integer
    /// millisecond refill without floating-point drift.
    tokens_milli: u128,
    last_refill_ms: i64,
}

impl TokenBucket {
    fn new(capacity_bytes: u64, rate_bytes_per_sec: u64, now_ms: i64) -> Self {
        Self {
            capacity_bytes,
            rate_bytes_per_sec,
            tokens_milli: (capacity_bytes as u128).saturating_mul(1000),
            last_refill_ms: now_ms,
        }
    }

    fn consume(&mut self, bytes: usize, now_ms: i64) -> bool {
        let elapsed_ms = now_ms.saturating_sub(self.last_refill_ms).max(0) as u128;
        let max_milli = (self.capacity_bytes as u128).saturating_mul(1000);
        // bytes/sec * ms == milli-bytes
        let refill = elapsed_ms.saturating_mul(self.rate_bytes_per_sec as u128);
        self.tokens_milli = self.tokens_milli.saturating_add(refill).min(max_milli);
        self.last_refill_ms = now_ms;
        let cost = (bytes as u128).saturating_mul(1000);
        if self.tokens_milli < cost {
            return false;
        }
        self.tokens_milli -= cost;
        true
    }

    /// Milliseconds until `bytes` tokens are available, right after a
    /// refused `consume` (which refilled the bucket up to that moment).
    fn ms_until_available(&self, bytes: usize) -> u64 {
        if self.rate_bytes_per_sec == 0 {
            return u64::MAX;
        }
        let missing = (bytes as u128)
            .saturating_mul(1000)
            .saturating_sub(self.tokens_milli);
        // milli-bytes / (bytes/sec) == ms
        u64::try_from(missing.div_ceil(self.rate_bytes_per_sec as u128)).unwrap_or(u64::MAX)
    }
}

struct ClientIpLimitEntry {
    active_connections: usize,
    connection_window: RateWindow,
    room_window: RateWindow,
    daily_traffic_period: String,
    daily_traffic_bytes: u64,
    daily_quota_warned: bool,
    sustained_bucket: Option<TokenBucket>,
    penalty_window: RateWindow,
    ban_strikes: u32,
    banned_until_ms: Option<i64>,
    last_ban_expired_at_ms: Option<i64>,
    last_seen_at_ms: i64,
}

impl ClientIpLimitEntry {
    fn new(now: i64, config: &RelayServerConfig) -> Self {
        let sustained_bucket = config
            .sustained_bytes_per_sec_per_ip
            .zip(config.effective_ip_burst_bytes())
            .map(|(rate, burst)| TokenBucket::new(burst, rate, now));
        Self {
            active_connections: 0,
            connection_window: RateWindow {
                started_at_ms: now,
                count: 0,
            },
            room_window: RateWindow {
                started_at_ms: now,
                count: 0,
            },
            daily_traffic_period: utc_year_month_day(now),
            daily_traffic_bytes: 0,
            daily_quota_warned: false,
            sustained_bucket,
            penalty_window: RateWindow {
                started_at_ms: now,
                count: 0,
            },
            ban_strikes: 0,
            banned_until_ms: None,
            last_ban_expired_at_ms: None,
            last_seen_at_ms: now,
        }
    }

    fn refresh_day(&mut self, current_day: &str) {
        if self.daily_traffic_period != current_day {
            self.daily_traffic_period.clear();
            self.daily_traffic_period.push_str(current_day);
            self.daily_traffic_bytes = 0;
            self.daily_quota_warned = false;
        }
    }

    fn is_banned(&self, now: i64) -> bool {
        self.banned_until_ms.is_some_and(|until| now < until)
    }
}

#[derive(Default)]
struct RoomDailyTrafficTable {
    period: String,
    bytes_by_room: HashMap<RelayRoomId, u64>,
}

const TRAFFIC_PERSIST_MIN_BYTES: u64 = 1024 * 1024;
const TRAFFIC_PERSIST_INTERVAL_MS: i64 = 5_000;
const MAX_TRAFFIC_STATE_BYTES: u64 = 16 * 1024 * 1024;

#[cfg(unix)]
const fn unix_o_nofollow_flag() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )
    ))]
    {
        0x8000
    }
    #[cfg(all(target_os = "android", target_arch = "riscv64"))]
    {
        0x0040_0000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "m68k"
        )),
        not(all(target_os = "android", target_arch = "riscv64"))
    ))]
    {
        0x20000
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedTrafficQuotaState {
    version: u32,
    mode: RelayTrafficLimitMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    period: Option<String>,
    used_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    daily_period: Option<String>,
    #[serde(default)]
    daily_used_bytes: u64,
    updated_at_ms: i64,
}

struct TrafficQuotaTracker {
    limit_bytes: Option<u64>,
    mode: RelayTrafficLimitMode,
    reset_day: u8,
    daily_limit_bytes: Option<u64>,
    state_path: Option<PathBuf>,
    used_bytes: u64,
    period: Option<String>,
    daily_used_bytes: u64,
    daily_period: Option<String>,
    last_persisted_bytes: u64,
    last_persisted_daily_bytes: u64,
    last_persisted_at_ms: i64,
    next_persist_seq: u64,
}

impl TrafficQuotaTracker {
    fn new(config: &RelayServerConfig, now_ms: i64) -> Self {
        let current_period = config.max_traffic_bytes.and_then(|_| {
            traffic_period_key(config.traffic_limit_mode, config.traffic_reset_day, now_ms)
        });
        let current_daily_period = config
            .max_daily_traffic_bytes
            .map(|_| utc_year_month_day(now_ms));
        let mut tracker = Self {
            limit_bytes: config.max_traffic_bytes,
            mode: config.traffic_limit_mode,
            reset_day: config.traffic_reset_day,
            daily_limit_bytes: config.max_daily_traffic_bytes,
            state_path: config.traffic_state_path.clone(),
            used_bytes: 0,
            period: current_period.clone(),
            daily_used_bytes: 0,
            daily_period: current_daily_period.clone(),
            last_persisted_bytes: 0,
            last_persisted_daily_bytes: 0,
            last_persisted_at_ms: now_ms,
            next_persist_seq: 0,
        };
        if let Some(path) = config.traffic_state_path.as_deref()
            && let Some(loaded) = load_traffic_state(path)
        {
            if config.max_traffic_bytes.is_some()
                && loaded.mode == config.traffic_limit_mode
                && loaded.period == current_period
            {
                tracker.used_bytes = loaded.used_bytes;
                tracker.last_persisted_bytes = loaded.used_bytes;
                tracker.last_persisted_at_ms = loaded.updated_at_ms;
            }
            if config.max_daily_traffic_bytes.is_some()
                && loaded.daily_period == current_daily_period
            {
                tracker.daily_used_bytes = loaded.daily_used_bytes;
                tracker.last_persisted_daily_bytes = loaded.daily_used_bytes;
                tracker.last_persisted_at_ms = loaded.updated_at_ms;
            }
        }
        tracker
    }

    fn has_any_limit(&self) -> bool {
        self.limit_bytes.is_some() || self.daily_limit_bytes.is_some()
    }

    /// Advances active periods when primary (daily/weekly/monthly) or secondary
    /// daily UTC boundaries roll over.
    /// Returns `(rolled_over, snapshot_to_persist)`.
    fn refresh_period(
        &mut self,
        now_ms: i64,
    ) -> (bool, Option<(u64, PathBuf, PersistedTrafficQuotaState)>) {
        let mut rolled = false;
        if self.limit_bytes.is_some()
            && let Some(current_period) = traffic_period_key(self.mode, self.reset_day, now_ms)
            && self.period.as_deref() != Some(current_period.as_str())
        {
            self.period = Some(current_period);
            self.used_bytes = 0;
            self.last_persisted_bytes = 0;
            rolled = true;
        }
        if self.daily_limit_bytes.is_some() {
            let current_day = utc_year_month_day(now_ms);
            if self.daily_period.as_deref() != Some(current_day.as_str()) {
                self.daily_period = Some(current_day);
                self.daily_used_bytes = 0;
                self.last_persisted_daily_bytes = 0;
                rolled = true;
            }
        }
        if !rolled {
            return (false, None);
        }
        self.last_persisted_at_ms = now_ms;
        let persist = self.snapshot_for_persist(now_ms);
        (true, persist)
    }

    fn is_primary_exceeded(&self) -> bool {
        self.limit_bytes
            .is_some_and(|limit| self.used_bytes >= limit)
    }

    fn is_daily_exceeded(&self) -> bool {
        self.daily_limit_bytes
            .is_some_and(|limit| self.daily_used_bytes >= limit)
    }

    fn is_exceeded(&self) -> bool {
        self.is_primary_exceeded() || self.is_daily_exceeded()
    }

    fn status(&self) -> RelayTrafficQuotaStatus {
        if !self.has_any_limit() {
            return RelayTrafficQuotaStatus::default();
        }
        let daily_exceeded = self.is_daily_exceeded();
        RelayTrafficQuotaStatus {
            enabled: true,
            mode: self.limit_bytes.map(|_| self.mode),
            limit_bytes: self.limit_bytes,
            used_bytes: if self.limit_bytes.is_some() {
                self.used_bytes
            } else {
                self.daily_used_bytes
            },
            exceeded: self.is_exceeded(),
            period: self.period.clone(),
            daily_limit_bytes: self.daily_limit_bytes,
            daily_used_bytes: self.daily_limit_bytes.map(|_| self.daily_used_bytes),
            daily_exceeded,
            daily_period: self.daily_period.clone(),
        }
    }

    fn snapshot_for_persist(
        &mut self,
        now_ms: i64,
    ) -> Option<(u64, PathBuf, PersistedTrafficQuotaState)> {
        let path = self.state_path.clone()?;
        self.next_persist_seq = self.next_persist_seq.saturating_add(1);
        let seq = self.next_persist_seq;
        Some((
            seq,
            path,
            PersistedTrafficQuotaState {
                version: 1,
                mode: self.mode,
                period: self.period.clone(),
                used_bytes: self.used_bytes,
                daily_period: self.daily_period.clone(),
                daily_used_bytes: self.daily_used_bytes,
                updated_at_ms: now_ms,
            },
        ))
    }

    fn maybe_snapshot_for_persist(
        &mut self,
        now_ms: i64,
        force: bool,
    ) -> Option<(u64, PathBuf, PersistedTrafficQuotaState)> {
        self.state_path.as_ref()?;
        let delta_primary = self.used_bytes.saturating_sub(self.last_persisted_bytes);
        let delta_daily = self
            .daily_used_bytes
            .saturating_sub(self.last_persisted_daily_bytes);
        let delta_bytes = delta_primary.max(delta_daily);
        let delta_ms = now_ms.saturating_sub(self.last_persisted_at_ms);
        if !force
            && delta_bytes < TRAFFIC_PERSIST_MIN_BYTES
            && (delta_bytes == 0 || delta_ms < TRAFFIC_PERSIST_INTERVAL_MS)
        {
            return None;
        }
        self.last_persisted_bytes = self.used_bytes;
        self.last_persisted_daily_bytes = self.daily_used_bytes;
        self.last_persisted_at_ms = now_ms;
        self.snapshot_for_persist(now_ms)
    }
}

fn load_traffic_state(path: &FsPath) -> Option<PersistedTrafficQuotaState> {
    load_traffic_state_bounded(path, MAX_TRAFFIC_STATE_BYTES)
}

fn load_traffic_state_bounded(path: &FsPath, max_bytes: u64) -> Option<PersistedTrafficQuotaState> {
    use std::io::Read as _;

    let sym_meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            warn!(error = %err, "relay traffic state file could not be inspected");
            return None;
        }
    };
    if sym_meta.file_type().is_symlink() || !sym_meta.file_type().is_file() {
        warn!("relay traffic state path is not a regular file");
        return None;
    }
    if sym_meta.len() > max_bytes {
        warn!(
            size_bytes = sym_meta.len(),
            max_bytes, "relay traffic state file exceeds size limit"
        );
        return None;
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        let flag = unix_o_nofollow_flag();
        if flag != 0 {
            options.custom_flags(flag);
        }
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            warn!(error = %err, "relay traffic state file could not be read");
            return None;
        }
    };
    let open_meta = match file.metadata() {
        Ok(meta) => meta,
        Err(err) => {
            warn!(error = %err, "relay traffic state handle metadata could not be read");
            return None;
        }
    };
    if !open_meta.is_file() {
        warn!("relay traffic state handle is not a regular file");
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if sym_meta.dev() != open_meta.dev() || sym_meta.ino() != open_meta.ino() {
            warn!("relay traffic state file changed during open");
            return None;
        }
    }
    if open_meta.len() > max_bytes {
        warn!(
            size_bytes = open_meta.len(),
            max_bytes, "relay traffic state file exceeds size limit"
        );
        return None;
    }

    let mut bytes = Vec::with_capacity(usize::try_from(open_meta.len()).unwrap_or(0));
    if let Err(err) = file
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
    {
        warn!(error = %err, "relay traffic state file could not be read");
        return None;
    }
    if bytes.len() as u64 > max_bytes {
        warn!(
            size_bytes = bytes.len(),
            max_bytes, "relay traffic state file grew past size limit while reading"
        );
        return None;
    }

    match serde_json::from_slice::<PersistedTrafficQuotaState>(&bytes) {
        Ok(state) => Some(state),
        Err(err) => {
            warn!(error = %err, "relay traffic state file was invalid JSON; starting fresh");
            None
        }
    }
}

fn persist_traffic_state(path: &FsPath, state: &PersistedTrafficQuotaState, seq: u64) -> bool {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        warn!(error = %err, "relay traffic state directory could not be created");
        return false;
    }
    let Ok(payload) = serde_json::to_vec_pretty(state) else {
        return false;
    };
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .unwrap_or(std::borrow::Cow::Borrowed("traffic-state.json"));
    let tmp_name = format!(".{file_name}.tmp.{}.{seq}", std::process::id());
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(&tmp_name),
        _ => PathBuf::from(&tmp_name),
    };
    let mut open_options = std::fs::OpenOptions::new();
    open_options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_options.mode(0o600);
    }
    let mut file = match open_options.open(&tmp_path) {
        Ok(file) => file,
        Err(err) => {
            warn!(error = %err, "relay traffic state temp file could not be created");
            return false;
        }
    };
    if let Err(err) = std::io::Write::write_all(&mut file, &payload).and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        warn!(error = %err, "relay traffic state temp file could not be written");
        return false;
    }
    drop(file);
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        warn!(error = %err, "relay traffic state file could not be updated");
        return false;
    }
    true
}

fn traffic_period_key(
    mode: RelayTrafficLimitMode,
    reset_day: u8,
    timestamp_ms: i64,
) -> Option<String> {
    match mode {
        RelayTrafficLimitMode::Total => None,
        RelayTrafficLimitMode::Daily => Some(utc_year_month_day(timestamp_ms)),
        RelayTrafficLimitMode::Weekly => Some(utc_iso_week(timestamp_ms)),
        RelayTrafficLimitMode::Monthly => Some(utc_monthly_billing_period(timestamp_ms, reset_day)),
    }
}

fn utc_days_since_epoch(timestamp_ms: i64) -> i64 {
    let secs = timestamp_ms.div_euclid(1000);
    secs.div_euclid(86_400)
}

fn utc_civil_date_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut year = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    (year, month as u32, day as u32)
}

fn days_from_utc_civil_date(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + (day as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

fn utc_days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if is_leap { 29 } else { 28 }
        }
        _ => 30,
    }
}

/// Computes the UTC calendar day string (`YYYY-MM-DD`) for a Unix timestamp in ms.
fn utc_year_month_day(timestamp_ms: i64) -> String {
    let (year, month, day) = utc_civil_date_from_days(utc_days_since_epoch(timestamp_ms));
    format!("{year:04}-{month:02}-{day:02}")
}

/// Computes the ISO-8601 UTC calendar week string (`YYYY-Www`, Monday start)
/// for a Unix timestamp in ms.
fn utc_iso_week(timestamp_ms: i64) -> String {
    let days = utc_days_since_epoch(timestamp_ms);
    // 1970-01-01 was a Thursday (weekday 3 where Monday = 0, Sunday = 6).
    let weekday = (days + 3).rem_euclid(7);
    let thursday_days = days + (3 - weekday);
    let (iso_year, _, _) = utc_civil_date_from_days(thursday_days);
    let jan1_days = days_from_utc_civil_date(iso_year, 1, 1);
    let week = (thursday_days - jan1_days) / 7 + 1;
    format!("{iso_year:04}-W{week:02}")
}

/// Computes the UTC calendar month string (`YYYY-MM`) for a Unix timestamp in ms.
fn utc_year_month(timestamp_ms: i64) -> String {
    let (year, month, _) = utc_civil_date_from_days(utc_days_since_epoch(timestamp_ms));
    format!("{year:04}-{month:02}")
}

/// Computes the active monthly billing cycle key for a Unix timestamp in ms.
///
/// - When `reset_day <= 1`, returns `"YYYY-MM"` (calendar month starting on the 1st).
/// - When `reset_day` is `2..=31`, returns `"YYYY-MM-DD"` for the UTC start date
///   of the active cycle, clamping `reset_day` to the last day of shorter months.
fn utc_monthly_billing_period(timestamp_ms: i64, reset_day: u8) -> String {
    if reset_day <= 1 {
        return utc_year_month(timestamp_ms);
    }
    let (year, month, day) = utc_civil_date_from_days(utc_days_since_epoch(timestamp_ms));
    let effective_this_month = u32::from(reset_day).min(utc_days_in_month(year, month));
    let (cycle_year, cycle_month, cycle_day) = if day >= effective_this_month {
        (year, month, effective_this_month)
    } else {
        let (prev_year, prev_month) = if month == 1 {
            (year - 1, 12)
        } else {
            (year, month - 1)
        };
        let effective_prev_month =
            u32::from(reset_day).min(utc_days_in_month(prev_year, prev_month));
        (prev_year, prev_month, effective_prev_month)
    };
    format!("{cycle_year:04}-{cycle_month:02}-{cycle_day:02}")
}

struct RelayServerInner {
    config: RelayServerConfig,
    started_at_ms: i64,
    active_connections: AtomicUsize,
    rooms: Mutex<HashMap<RelayRoomId, RoomState>>,
    /// Per-client-address admission, daily traffic, sustained bandwidth, and
    /// penalty state. Kept separate from `rooms` so a rejected connection never
    /// has to take the room lock.
    client_ip_limits: std::sync::Mutex<ClientIpLimits>,
    /// Per-room daily traffic counters (UTC day), kept outside `rooms` so
    /// disconnecting and reconnecting the same room does not reset its daily cap.
    room_daily_traffic: std::sync::Mutex<RoomDailyTrafficTable>,
    /// Cumulative traffic quota state (disabled by default).
    traffic_quota: std::sync::Mutex<TrafficQuotaTracker>,
    /// Serializes traffic quota persistence and tracks the highest persisted
    /// sequence number, kept separate from `traffic_quota` so in-memory byte
    /// accounting never blocks on disk fsync.
    traffic_persist_gate: std::sync::Mutex<u64>,
    /// Broadcasts `true` as soon as the configured traffic quota is exceeded,
    /// allowing active sockets to terminate immediately.
    traffic_exhausted_tx: watch::Sender<bool>,
    /// Optional clock offset used only by tests to simulate monthly rollovers.
    clock_offset_ms: AtomicI64,
    push: Mutex<PushState>,
    push_client: reqwest::Client,
}

#[derive(Default)]
struct PushState {
    registrations: HashMap<String, RelayPushRegistration>,
    delivered: HashMap<PushDedupKey, i64>,
    pending: HashMap<PushDedupKey, i64>,
}

type PushDedupKey = (String, String);

/// Server-to-adapter contract. The operator-owned adapter translates this
/// opaque request into WebPush, APNs, or FCM provider protocol calls.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayPushAdapterRequest {
    pub registration: RelayPushRegistration,
    pub notification: RelayOpaqueNotification,
}

struct PcOutboundFrame {
    source_device: Option<(RelayPeerId, RelayConnectionId)>,
    encoded: String,
}

struct PcRoomChannels {
    control_sender: mpsc::Sender<String>,
    data_sender: mpsc::Sender<PcOutboundFrame>,
    queued_bytes: std::sync::Arc<AtomicUsize>,
    active_device_connections:
        std::sync::Arc<std::sync::Mutex<HashMap<RelayPeerId, RelayConnectionId>>>,
}

fn is_priority_peer_control(message: &RelayControlMessage) -> bool {
    matches!(
        message,
        RelayControlMessage::Hello(_)
            | RelayControlMessage::Ready(_)
            | RelayControlMessage::Heartbeat(_)
            | RelayControlMessage::HeartbeatAck(_)
            | RelayControlMessage::Error(_)
    )
}

struct RoomState {
    connection_id: RelayConnectionId,
    pc_peer_id: RelayPeerId,
    pc_control_sender: mpsc::Sender<String>,
    pc_sender: mpsc::Sender<PcOutboundFrame>,
    pc_queued_bytes: std::sync::Arc<AtomicUsize>,
    active_device_connections:
        std::sync::Arc<std::sync::Mutex<HashMap<RelayPeerId, RelayConnectionId>>>,
    disconnect_tx: watch::Sender<bool>,
    peers: HashMap<RelayPeerId, DeviceRoute>,
    created_at_ms: i64,
    last_seen_at_ms: i64,
    pending: HashMap<CorrelationId, PendingBridgeRequest>,
    rate_window: RateWindow,
    bandwidth_window: RateWindow,
    sustained_bucket: Option<TokenBucket>,
}

struct DeviceRoute {
    control_sender: mpsc::Sender<String>,
    sender: mpsc::Sender<String>,
    queued_bytes: std::sync::Arc<AtomicUsize>,
    bandwidth_window: RateWindow,
    connection_id: RelayConnectionId,
    disconnect_tx: watch::Sender<()>,
    last_seen_at_ms: i64,
}

struct PendingBridgeRequest {
    created_at_ms: i64,
    responder: oneshot::Sender<RelayControlMessage>,
}

#[derive(Debug, Clone)]
struct RateWindow {
    started_at_ms: i64,
    count: usize,
}

/// Lets one event through per interval. Clones share the same clock, so a
/// connection's reader and writer tasks draw from one budget.
#[derive(Debug, Clone)]
struct IntervalGate {
    last_ms: std::sync::Arc<AtomicI64>,
    interval_ms: i64,
}

impl IntervalGate {
    fn new(interval_ms: i64) -> Self {
        Self {
            last_ms: std::sync::Arc::new(AtomicI64::new(i64::MIN)),
            interval_ms,
        }
    }

    /// Takes this interval's slot. False when it was already taken.
    fn try_acquire(&self, now_ms: i64) -> bool {
        let mut last = self.last_ms.load(Ordering::Acquire);
        loop {
            if last != i64::MIN && now_ms.saturating_sub(last) < self.interval_ms {
                return false;
            }
            match self.last_ms.compare_exchange_weak(
                last,
                now_ms,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(observed) => last = observed,
            }
        }
    }
}

#[derive(Debug)]
struct RelayServerError {
    status: StatusCode,
    code: RelayErrorCode,
    message: &'static str,
    correlation_id: Option<CorrelationId>,
    retryable: bool,
    /// Sent as `retryAfterMs` and, on HTTP, as `Retry-After` (seconds).
    retry_after_ms: Option<u64>,
    /// Sent as `bannedUntilMs` on address bans.
    banned_until_ms: Option<i64>,
}

pub fn build_router(config: RelayServerConfig) -> RelayServerRouter {
    build_router_with_state(RelayServerState::new(config))
}

pub fn build_router_with_state(state: RelayServerState) -> RelayServerRouter {
    let max_body_bytes = state.config().max_body_bytes;
    Router::new()
        .route("/health", get(health))
        .route("/api/info", get(info))
        .route("/ws", get(ws))
        .route("/api/push/registrations", post(register_push))
        .route("/api/push/dispatch", post(dispatch_push))
        .route("/api/rooms/{room_id}/pair", post(pair))
        .route("/api/rooms/{room_id}/command", post(command))
        .layer(DefaultBodyLimit::max(max_body_bytes))
        .layer(middleware::from_fn(cors))
        .with_state(state)
}

/// Native mobile clients reach the zero-knowledge Relay
/// cross-origin. The Relay carries only E2EE payloads and uses no cookies or
/// ambient credentials, so wildcard non-credentialed CORS does not widen the
/// trust model.
async fn cors(request: axum::extract::Request, next: Next) -> Response {
    let preflight = request.method() == Method::OPTIONS;
    let mut response = if preflight {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("authorization, content-type"),
    );
    headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    response
}

impl RelayServerState {
    pub fn new(config: RelayServerConfig) -> Self {
        let now_ms = unix_timestamp_ms();
        let tracker = TrafficQuotaTracker::new(&config, now_ms);
        let initially_exceeded = tracker.is_exceeded();
        let (traffic_exhausted_tx, _) = watch::channel(initially_exceeded);
        Self {
            inner: std::sync::Arc::new(RelayServerInner {
                config,
                started_at_ms: now_ms,
                active_connections: AtomicUsize::new(0),
                rooms: Mutex::new(HashMap::new()),
                client_ip_limits: std::sync::Mutex::new(ClientIpLimits::default()),
                room_daily_traffic: std::sync::Mutex::new(RoomDailyTrafficTable {
                    period: utc_year_month_day(now_ms),
                    bytes_by_room: HashMap::new(),
                }),
                traffic_quota: std::sync::Mutex::new(tracker),
                traffic_persist_gate: std::sync::Mutex::new(0),
                traffic_exhausted_tx,
                clock_offset_ms: AtomicI64::new(0),
                push: Mutex::new(PushState::default()),
                push_client: reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(10))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .expect("Relay push HTTP client configuration is valid"),
            }),
        }
    }

    fn now_ms(&self) -> i64 {
        unix_timestamp_ms().saturating_add(self.inner.clock_offset_ms.load(Ordering::Acquire))
    }

    fn config(&self) -> &RelayServerConfig {
        &self.inner.config
    }

    fn traffic_quota_locked(&self) -> std::sync::MutexGuard<'_, TrafficQuotaTracker> {
        self.inner
            .traffic_quota
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn subscribe_traffic_exhausted(&self) -> watch::Receiver<bool> {
        self.inner.traffic_exhausted_tx.subscribe()
    }

    fn persist_traffic_snapshot(
        &self,
        seq: u64,
        path: &FsPath,
        state: &PersistedTrafficQuotaState,
    ) {
        let mut last_seq = self
            .inner
            .traffic_persist_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if seq <= *last_seq {
            return;
        }
        if persist_traffic_state(path, state, seq) {
            *last_seq = seq;
        }
    }

    fn traffic_quota_status(&self) -> RelayTrafficQuotaStatus {
        if !self.config().has_global_traffic_limit() {
            return RelayTrafficQuotaStatus::default();
        }
        let now_ms = self.now_ms();
        let (status, persist, exhausted) = {
            let mut tracker = self.traffic_quota_locked();
            let (_, persist) = tracker.refresh_period(now_ms);
            (tracker.status(), persist, tracker.is_exceeded())
        };
        self.sync_traffic_exhausted_signal(exhausted);
        if let Some((seq, path, snapshot)) = persist {
            self.persist_traffic_snapshot(seq, &path, &snapshot);
        }
        status
    }

    fn ensure_traffic_available(&self) -> Result<(), RelayServerError> {
        if !self.config().has_global_traffic_limit() {
            return Ok(());
        }
        let now_ms = self.now_ms();
        let (exceeded, persist) = {
            let mut tracker = self.traffic_quota_locked();
            let (_, persist) = tracker.refresh_period(now_ms);
            (tracker.is_exceeded(), persist)
        };
        self.sync_traffic_exhausted_signal(exceeded);
        if let Some((seq, path, snapshot)) = persist {
            self.persist_traffic_snapshot(seq, &path, &snapshot);
        }
        if exceeded {
            return Err(traffic_limit_exceeded_error());
        }
        Ok(())
    }

    /// Charges `bytes` to the global traffic quota(s) when configured.
    /// Returns `true` when traffic may continue, or `false` once either the
    /// primary quota or the secondary daily cap has been reached.
    fn record_traffic_bytes(&self, bytes: usize) -> bool {
        if !self.config().has_global_traffic_limit() {
            return true;
        }
        let now_ms = self.now_ms();
        let (allowed, newly_exceeded, exceeded, primary_exceeded, daily_exceeded, persist) = {
            let mut tracker = self.traffic_quota_locked();
            let (_, rollover_persist) = tracker.refresh_period(now_ms);
            if tracker.is_exceeded() {
                (
                    false,
                    false,
                    true,
                    tracker.is_primary_exceeded(),
                    tracker.is_daily_exceeded(),
                    rollover_persist,
                )
            } else {
                if tracker.limit_bytes.is_some() {
                    tracker.used_bytes = tracker.used_bytes.saturating_add(bytes as u64);
                }
                if tracker.daily_limit_bytes.is_some() {
                    tracker.daily_used_bytes =
                        tracker.daily_used_bytes.saturating_add(bytes as u64);
                }
                let primary_now = tracker.is_primary_exceeded();
                let daily_now = tracker.is_daily_exceeded();
                let exceeded_now = primary_now || daily_now;
                let persist = tracker
                    .maybe_snapshot_for_persist(now_ms, exceeded_now)
                    .or(rollover_persist);
                (
                    !exceeded_now,
                    exceeded_now,
                    exceeded_now,
                    primary_now,
                    daily_now,
                    persist,
                )
            }
        };
        if let Some((seq, path, snapshot)) = persist {
            self.persist_traffic_snapshot(seq, &path, &snapshot);
        }
        self.sync_traffic_exhausted_signal(exceeded);
        if newly_exceeded {
            warn!(
                limit_bytes = self.config().max_traffic_bytes,
                daily_limit_bytes = self.config().max_daily_traffic_bytes,
                primary_exceeded,
                daily_exceeded,
                mode = ?self.config().traffic_limit_mode,
                "relay traffic limit reached; refusing further service"
            );
        }
        allowed
    }

    fn sync_traffic_exhausted_signal(&self, exhausted: bool) {
        if *self.inner.traffic_exhausted_tx.borrow() != exhausted {
            self.inner.traffic_exhausted_tx.send_replace(exhausted);
        }
    }

    fn reserve_connection(&self) -> Result<WebSocketConnectionGuard, RelayServerError> {
        let limit = self.config().max_total_connections;
        let mut current = self.inner.active_connections.load(Ordering::Acquire);
        loop {
            let Some(next) = current.checked_add(1) else {
                return Err(RelayServerError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    RelayErrorCode::ConnectionLimit,
                    "relay websocket connection capacity is exhausted",
                ));
            };
            if next > limit {
                return Err(RelayServerError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    RelayErrorCode::ConnectionLimit,
                    "relay websocket connection capacity is exhausted",
                ));
            }
            match self.inner.active_connections.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Ok(WebSocketConnectionGuard {
                        state: self.clone(),
                    });
                }
                Err(observed) => current = observed,
            }
        }
    }

    /// Locks the per-client-address table, recovering from a poisoned mutex.
    ///
    /// A panic elsewhere must not turn admission into a hard failure: the
    /// counters are advisory limits, not a source of truth.
    fn client_ip_limits(&self) -> std::sync::MutexGuard<'_, ClientIpLimits> {
        self.inner
            .client_ip_limits
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn room_daily_traffic(&self) -> std::sync::MutexGuard<'_, RoomDailyTrafficTable> {
        self.inner
            .room_daily_traffic
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Drops stale address entries so a long-running public relay cannot grow
    /// the table without bound. Entries with active connections, active bans,
    /// or today's per-IP traffic usage are retained.
    fn prune_client_ip_limits_locked(&self, limits: &mut ClientIpLimits, now: i64) {
        let config = self.config();
        let retention_ms = config
            .ip_rate_limit_window_ms
            .max(config.ip_penalty_window_ms)
            .saturating_mul(2)
            .max(1);
        if now - limits.last_pruned_at_ms < config.ip_rate_limit_window_ms {
            return;
        }
        limits.last_pruned_at_ms = now;
        let current_day = utc_year_month_day(now);
        limits.entries.retain(|_, entry| {
            entry.active_connections > 0
                || entry.is_banned(now)
                || (config.max_traffic_bytes_per_ip_per_day.is_some()
                    && entry.daily_traffic_period == current_day
                    && entry.daily_traffic_bytes > 0)
                || now - entry.last_seen_at_ms <= retention_ms
        });
    }

    /// Counts one violation against `ip`. With a connection's `gate`, only
    /// the first violation that connection causes in each second counts: a
    /// burst of refused frames is one event, not one strike per frame.
    fn record_ip_violation_entry(
        ip: IpAddr,
        entry: &mut ClientIpLimitEntry,
        now: i64,
        config: &RelayServerConfig,
        reason: &'static str,
        gate: Option<&IntervalGate>,
    ) {
        let Some(threshold) = config.ip_penalty_threshold else {
            return;
        };
        if entry.is_banned(now) {
            return;
        }
        if let Some(gate) = gate
            && !gate.try_acquire(now)
        {
            debug!(
                client_ip = %ip,
                reason,
                "relay violation already counted for this connection this second"
            );
            return;
        }
        if let Some(expired_at) = entry.last_ban_expired_at_ms
            && now.saturating_sub(expired_at) >= config.ip_ban_max_ms
        {
            entry.ban_strikes = 0;
            entry.last_ban_expired_at_ms = None;
        }
        if now - entry.penalty_window.started_at_ms >= config.ip_penalty_window_ms {
            entry.penalty_window.started_at_ms = now;
            entry.penalty_window.count = 0;
        }
        entry.penalty_window.count = entry.penalty_window.count.saturating_add(1);
        if entry.penalty_window.count >= threshold {
            entry.penalty_window.count = 0;
            entry.penalty_window.started_at_ms = now;
            entry.ban_strikes = entry.ban_strikes.saturating_add(1);
            let mut duration_ms = config.ip_ban_base_ms;
            for _ in 1..entry.ban_strikes {
                duration_ms = duration_ms.saturating_mul(6).min(config.ip_ban_max_ms);
            }
            duration_ms = duration_ms.min(config.ip_ban_max_ms);
            entry.banned_until_ms = Some(now.saturating_add(duration_ms));
            warn!(
                client_ip = %ip,
                reason,
                ban_strikes = entry.ban_strikes,
                ban_duration_ms = duration_ms,
                "relay client ip temporarily banned"
            );
        }
    }

    fn record_client_ip_violation(&self, ip: Option<IpAddr>, reason: &'static str) {
        self.record_ip_violation(ip, reason, None);
    }

    /// Like `record_client_ip_violation`, but at most once per second for
    /// the connection that owns `gate`.
    fn record_connection_violation(
        &self,
        ip: Option<IpAddr>,
        gate: &IntervalGate,
        reason: &'static str,
    ) {
        self.record_ip_violation(ip, reason, Some(gate));
    }

    fn record_ip_violation(
        &self,
        ip: Option<IpAddr>,
        reason: &'static str,
        gate: Option<&IntervalGate>,
    ) {
        let Some(ip) = ip else {
            return;
        };
        let config = self.config();
        if config.ip_penalty_threshold.is_none() {
            return;
        }
        let now = self.now_ms();
        let mut limits = self.client_ip_limits();
        if !limits.entries.contains_key(&ip)
            && limits.entries.len() >= config.max_tracked_client_ips
        {
            return;
        }
        let entry = limits
            .entries
            .entry(ip)
            .or_insert_with(|| ClientIpLimitEntry::new(now, config));
        entry.last_seen_at_ms = now;
        Self::record_ip_violation_entry(ip, entry, now, config, reason, gate);
    }

    /// Rejects requests from temporarily banned IPs or IPs that have already
    /// exhausted their per-IP daily traffic allowance.
    fn ensure_client_ip_allowed(&self, ip: Option<IpAddr>) -> Result<(), RelayServerError> {
        let Some(ip) = ip else {
            return Ok(());
        };
        let config = self.config();
        let now = self.now_ms();
        let current_day = utc_year_month_day(now);
        let mut limits = self.client_ip_limits();
        if let Some(entry) = limits.entries.get_mut(&ip) {
            if let Some(until) = entry.banned_until_ms {
                if now < until {
                    return Err(ip_temporarily_banned_error(now, until));
                }
                entry.banned_until_ms = None;
                entry.last_ban_expired_at_ms = Some(until);
            }
            entry.refresh_day(&current_day);
            if let Some(daily_limit) = config.max_traffic_bytes_per_ip_per_day
                && entry.daily_traffic_bytes >= daily_limit
            {
                return Err(ip_daily_traffic_limit_error(now));
            }
        }
        Ok(())
    }

    /// Charges `bytes` against per-IP ban status, sustained token bucket, and
    /// per-IP daily traffic quota (when configured).
    fn charge_client_ip_traffic(
        &self,
        ip: Option<IpAddr>,
        bytes: usize,
    ) -> Result<(), RelayServerError> {
        self.charge_ip_traffic(ip, bytes, None)
    }

    /// `charge_client_ip_traffic` for a WebSocket connection: violations it
    /// causes count at most once per second for that connection.
    fn charge_connection_ip_traffic(
        &self,
        ip: Option<IpAddr>,
        bytes: usize,
        gate: &IntervalGate,
    ) -> Result<(), RelayServerError> {
        self.charge_ip_traffic(ip, bytes, Some(gate))
    }

    fn charge_ip_traffic(
        &self,
        ip: Option<IpAddr>,
        bytes: usize,
        gate: Option<&IntervalGate>,
    ) -> Result<(), RelayServerError> {
        let Some(ip) = ip else {
            return Ok(());
        };
        let config = self.config();
        if config.sustained_bytes_per_sec_per_ip.is_none()
            && config.max_traffic_bytes_per_ip_per_day.is_none()
            && config.ip_penalty_threshold.is_none()
        {
            return Ok(());
        }
        let now = self.now_ms();
        let current_day = utc_year_month_day(now);
        let mut limits = self.client_ip_limits();
        if !limits.entries.contains_key(&ip)
            && limits.entries.len() >= config.max_tracked_client_ips
        {
            return Err(RelayServerError::new(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorCode::RateLimit,
                "relay client address table is exhausted",
            ));
        }
        let entry = limits
            .entries
            .entry(ip)
            .or_insert_with(|| ClientIpLimitEntry::new(now, config));
        entry.last_seen_at_ms = now;
        if let Some(until) = entry.banned_until_ms {
            if now < until {
                return Err(ip_temporarily_banned_error(now, until));
            }
            entry.banned_until_ms = None;
            entry.last_ban_expired_at_ms = Some(until);
        }
        entry.refresh_day(&current_day);
        if let Some(daily_limit) = config.max_traffic_bytes_per_ip_per_day {
            if entry.daily_traffic_bytes >= daily_limit {
                Self::record_ip_violation_entry(ip, entry, now, config, "ip_daily_traffic", gate);
                return Err(ip_daily_traffic_limit_error(now));
            }
            let next_total = entry.daily_traffic_bytes.saturating_add(bytes as u64);
            entry.daily_traffic_bytes = next_total;
            if next_total >= daily_limit {
                if !entry.daily_quota_warned {
                    entry.daily_quota_warned = true;
                    warn!(
                        client_ip = %ip,
                        used_bytes = next_total,
                        limit_bytes = daily_limit,
                        period = current_day.as_str(),
                        "relay client ip daily traffic limit reached"
                    );
                }
                Self::record_ip_violation_entry(ip, entry, now, config, "ip_daily_traffic", gate);
                return Err(ip_daily_traffic_limit_error(now));
            }
        }
        if let Some(bucket) = entry.sustained_bucket.as_mut()
            && !bucket.consume(bytes, now)
        {
            let wait_ms = bucket.ms_until_available(bytes);
            Self::record_ip_violation_entry(ip, entry, now, config, "ip_sustained_bandwidth", gate);
            return Err(RelayServerError::new(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorCode::BandwidthLimit,
                "relay sustained bandwidth limit for this address exceeded",
            )
            .retry_after_ms(wait_ms.min(MAX_FRAME_RETRY_AFTER_MS)));
        }
        Ok(())
    }

    /// Charges `bytes` against the per-room daily cumulative traffic cap (UTC
    /// day), when configured.
    ///
    /// Running out is not a violation by the caller's address: a room's
    /// allowance is spent by every peer in it, and counting each refused
    /// retry turned one used-up allowance into a ban for the whole network.
    fn charge_room_daily_traffic(
        &self,
        room_id: &RelayRoomId,
        bytes: usize,
    ) -> Result<(), RelayServerError> {
        let Some(limit) = self.config().max_traffic_bytes_per_room_per_day else {
            return Ok(());
        };
        let max_entries = self.config().max_tracked_client_ips.max(1);
        let now = self.now_ms();
        let current_day = utc_year_month_day(now);
        let exceeded = {
            let mut table = self.room_daily_traffic();
            if table.period != current_day {
                table.period = current_day.clone();
                table.bytes_by_room.clear();
            }
            if !table.bytes_by_room.contains_key(room_id)
                && table.bytes_by_room.len() >= max_entries
            {
                // Keep memory bounded while preferring to retain heavy rooms.
                table.bytes_by_room.retain(|_, used| *used >= limit / 4);
                while table.bytes_by_room.len() >= max_entries {
                    let Some(evict_room) = table
                        .bytes_by_room
                        .iter()
                        .min_by(|(room_a, used_a), (room_b, used_b)| {
                            (**used_a >= limit, **used_a, room_a.as_str()).cmp(&(
                                **used_b >= limit,
                                **used_b,
                                room_b.as_str(),
                            ))
                        })
                        .map(|(room, _)| room.clone())
                    else {
                        break;
                    };
                    table.bytes_by_room.remove(&evict_room);
                }
            }
            let used = table.bytes_by_room.entry(room_id.clone()).or_insert(0);
            if *used >= limit {
                // Already refused earlier today: a client retrying.
                Some((*used, false))
            } else {
                *used = used.saturating_add(bytes as u64);
                (*used >= limit).then_some((*used, true))
            }
        };
        if let Some((used_bytes, just_reached)) = exceeded {
            // Warn once per room per day, when the allowance runs out; older
            // clients retry a refused room every few seconds.
            if just_reached {
                warn!(
                    room_id = room_id.as_str(),
                    used_bytes,
                    limit_bytes = limit,
                    period = current_day.as_str(),
                    "relay room daily traffic limit reached"
                );
            } else {
                debug!(
                    room_id = room_id.as_str(),
                    used_bytes,
                    limit_bytes = limit,
                    period = current_day.as_str(),
                    "relay room daily traffic limit still reached"
                );
            }
            return Err(room_daily_traffic_limit_error(now));
        }
        Ok(())
    }

    /// Charges one connection attempt to `ip` and reserves a concurrent slot.
    ///
    /// `None` means the address could not be attributed — a loopback peer with
    /// no forwarding header, as in-process tests and local tooling use — and is
    /// admitted without per-address accounting.
    fn reserve_client_ip_connection(
        &self,
        ip: Option<IpAddr>,
    ) -> Result<ClientIpConnectionGuard, RelayServerError> {
        let Some(ip) = ip else {
            return Ok(ClientIpConnectionGuard {
                state: self.clone(),
                ip: None,
            });
        };
        let config = self.config();
        let now = self.now_ms();
        let current_day = utc_year_month_day(now);
        let mut limits = self.client_ip_limits();
        self.prune_client_ip_limits_locked(&mut limits, now);
        if !limits.entries.contains_key(&ip)
            && limits.entries.len() >= config.max_tracked_client_ips
        {
            return Err(RelayServerError::new(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorCode::RateLimit,
                "relay client address table is exhausted",
            ));
        }
        let entry = limits
            .entries
            .entry(ip)
            .or_insert_with(|| ClientIpLimitEntry::new(now, config));
        entry.last_seen_at_ms = now;
        if let Some(until) = entry.banned_until_ms {
            if now < until {
                return Err(ip_temporarily_banned_error(now, until));
            }
            entry.banned_until_ms = None;
            entry.last_ban_expired_at_ms = Some(until);
        }
        entry.refresh_day(&current_day);
        if let Some(daily_limit) = config.max_traffic_bytes_per_ip_per_day
            && entry.daily_traffic_bytes >= daily_limit
        {
            return Err(ip_daily_traffic_limit_error(now));
        }
        if !allow_window(
            &mut entry.connection_window,
            now,
            config.ip_rate_limit_window_ms,
            config.max_connection_attempts_per_ip_per_window,
        ) {
            Self::record_ip_violation_entry(ip, entry, now, config, "ip_connection_rate", None);
            return Err(RelayServerError::new(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorCode::RateLimit,
                "relay connection attempts from this address are rate limited",
            )
            .retry_after_ms(rate_window_retry_after_ms(
                &entry.connection_window,
                now,
                config.ip_rate_limit_window_ms,
            )));
        }
        if entry.active_connections >= config.max_connections_per_ip {
            Self::record_ip_violation_entry(ip, entry, now, config, "ip_connection_limit", None);
            return Err(RelayServerError::new(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorCode::ConnectionLimit,
                "relay connection limit for this address is exhausted",
            ));
        }
        entry.active_connections += 1;
        Ok(ClientIpConnectionGuard {
            state: self.clone(),
            ip: Some(ip),
        })
    }

    /// Charges one room creation to `ip`.
    ///
    /// Without this a single address could register rooms until the global
    /// room budget was gone, which is the cheap denial-of-service this guards.
    fn reserve_client_ip_room(&self, ip: Option<IpAddr>) -> Result<(), RelayServerError> {
        let Some(ip) = ip else {
            return Ok(());
        };
        let config = self.config();
        let now = self.now_ms();
        let mut limits = self.client_ip_limits();
        self.prune_client_ip_limits_locked(&mut limits, now);
        let entry = limits
            .entries
            .entry(ip)
            .or_insert_with(|| ClientIpLimitEntry::new(now, config));
        entry.last_seen_at_ms = now;
        if let Some(until) = entry.banned_until_ms {
            if now < until {
                return Err(ip_temporarily_banned_error(now, until));
            }
            entry.banned_until_ms = None;
            entry.last_ban_expired_at_ms = Some(until);
        }
        if !allow_window(
            &mut entry.room_window,
            now,
            config.ip_rate_limit_window_ms,
            config.max_room_creates_per_ip_per_window,
        ) {
            Self::record_ip_violation_entry(ip, entry, now, config, "ip_room_create_rate", None);
            return Err(RelayServerError::new(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorCode::RateLimit,
                "relay room creation from this address is rate limited",
            )
            .retry_after_ms(rate_window_retry_after_ms(
                &entry.room_window,
                now,
                config.ip_rate_limit_window_ms,
            )));
        }
        Ok(())
    }

    async fn health(&self) -> RelayHealthStatus {
        let mut rooms = self.inner.rooms.lock().await;
        self.prune_locked(&mut rooms, self.now_ms());
        let traffic_quota = self.traffic_quota_status();
        RelayHealthStatus {
            status: RelayServerStatus::Ok,
            protocol_version: RelayProtocolVersion::foundation(),
            uptime_ms: unix_timestamp_ms() - self.inner.started_at_ms,
            active_rooms: rooms.len(),
            active_connections: self.inner.active_connections.load(Ordering::Acquire),
            pending_bridge_requests: rooms.values().map(|room| room.pending.len()).sum(),
            traffic_quota,
        }
    }

    fn info(&self) -> RelayServerInfo {
        let config = self.config();
        RelayServerInfo {
            service_name: config.service_name.clone(),
            server_version: config.server_version.clone(),
            protocol_version: RelayProtocolVersion::foundation(),
            features: RelayServerFeatures {
                pc_websocket: true,
                device_websocket: true,
                websocket_frames: true,
                http_pair_bridge: true,
                http_command_bridge: true,
                push_registration: config.push_adapter_configured(),
                push_dispatch: config.push_adapter_configured(),
                push_provider_configured: config.push_adapter_configured(),
                phone_live_preview: config.allow_phone_live_preview,
            },
            limits: RelayServerLimits {
                room_ttl_ms: config.room_ttl_ms,
                max_websocket_frame_bytes: config.max_websocket_frame_bytes,
                bridge_timeout_ms: config.bridge_timeout_ms,
                heartbeat_timeout_ms: config.heartbeat_timeout_ms,
                max_rooms: config.max_rooms,
                max_total_connections: config.max_total_connections,
                max_pending_per_room: config.max_pending_per_room,
                max_connections_per_room: config.max_connections_per_room,
                max_devices_per_room: config.max_devices_per_room,
                max_body_bytes: config.max_body_bytes,
                rate_limit_window_ms: config.rate_limit_window_ms,
                max_requests_per_window_per_room: config.max_requests_per_window_per_room,
                max_queue_bytes_per_connection: config.max_queue_bytes_per_connection,
                max_bandwidth_bytes_per_window: config.max_bandwidth_bytes_per_window,
                max_connections_per_ip: config.max_connections_per_ip,
                max_connection_attempts_per_ip_per_window: config
                    .max_connection_attempts_per_ip_per_window,
                max_room_creates_per_ip_per_window: config.max_room_creates_per_ip_per_window,
                ip_rate_limit_window_ms: config.ip_rate_limit_window_ms,
                max_tracked_client_ips: config.max_tracked_client_ips,
                max_push_installations: config.max_push_installations,
                max_push_dedup_entries: config.max_push_dedup_entries,
                push_adapter_timeout_ms: config.push_adapter_timeout_ms,
                max_traffic_bytes: config.max_traffic_bytes,
                traffic_limit_mode: config.max_traffic_bytes.map(|_| config.traffic_limit_mode),
                traffic_reset_day: (config.max_traffic_bytes.is_some()
                    && config.traffic_limit_mode == RelayTrafficLimitMode::Monthly)
                    .then_some(config.traffic_reset_day),
                max_daily_traffic_bytes: config.max_daily_traffic_bytes,
                max_traffic_bytes_per_ip_per_day: config.max_traffic_bytes_per_ip_per_day,
                max_traffic_bytes_per_room_per_day: config.max_traffic_bytes_per_room_per_day,
                sustained_bytes_per_sec_per_room: config.sustained_bytes_per_sec_per_room,
                burst_bytes_per_room: config.effective_room_burst_bytes(),
                sustained_bytes_per_sec_per_ip: config.sustained_bytes_per_sec_per_ip,
                burst_bytes_per_ip: config.effective_ip_burst_bytes(),
                ip_penalty_threshold: config.ip_penalty_threshold,
            },
            traffic_quota: self.traffic_quota_status(),
        }
    }

    async fn register_room(
        &self,
        room_id: RelayRoomId,
        peer_id: RelayPeerId,
        channels: PcRoomChannels,
        client_ip: Option<IpAddr>,
    ) -> Result<(RelayConnectionId, watch::Receiver<bool>), RelayServerError> {
        // Charge the attempt before looking at the room table so a single
        // address cannot walk the namespace for free.
        self.reserve_client_ip_room(client_ip)?;
        let now = self.now_ms();
        let mut rooms = self.inner.rooms.lock().await;
        self.prune_locked(&mut rooms, now);

        if rooms.contains_key(&room_id) {
            return Err(RelayServerError::new(
                StatusCode::CONFLICT,
                RelayErrorCode::InvalidRoom,
                "relay room already has an active PC connection",
            ));
        }
        if rooms.len() >= self.config().max_rooms {
            return Err(RelayServerError::new(
                StatusCode::CONFLICT,
                RelayErrorCode::InvalidRoom,
                "relay server room capacity is exhausted",
            ));
        }

        let connection_id = RelayConnectionId::new();
        let (disconnect_tx, room_disconnect_rx) = watch::channel(false);
        let sustained_bucket = self
            .config()
            .sustained_bytes_per_sec_per_room
            .zip(self.config().effective_room_burst_bytes())
            .map(|(rate, burst)| TokenBucket::new(burst, rate, now));
        rooms.insert(
            room_id.clone(),
            RoomState {
                connection_id: connection_id.clone(),
                pc_peer_id: peer_id.clone(),
                pc_control_sender: channels.control_sender,
                pc_sender: channels.data_sender,
                pc_queued_bytes: channels.queued_bytes,
                active_device_connections: channels.active_device_connections,
                disconnect_tx,
                peers: HashMap::new(),
                created_at_ms: now,
                last_seen_at_ms: now,
                pending: HashMap::new(),
                rate_window: RateWindow {
                    started_at_ms: now,
                    count: 0,
                },
                bandwidth_window: RateWindow {
                    started_at_ms: now,
                    count: 0,
                },
                sustained_bucket,
            },
        );

        info!(
            room_id = room_id.as_str(),
            connection_id = connection_id.as_str(),
            pc_peer_id = peer_id.as_str(),
            "relay room registered"
        );

        Ok((connection_id, room_disconnect_rx))
    }

    async fn register_device(
        &self,
        room_id: RelayRoomId,
        peer_id: RelayPeerId,
        control_sender: mpsc::Sender<String>,
        sender: mpsc::Sender<String>,
        queued_bytes: std::sync::Arc<AtomicUsize>,
    ) -> Result<
        (
            RelayConnectionId,
            watch::Receiver<bool>,
            watch::Receiver<()>,
        ),
        RelayServerError,
    > {
        let now = self.now_ms();
        let mut rooms = self.inner.rooms.lock().await;
        self.prune_locked(&mut rooms, now);
        let room = rooms.get_mut(&room_id).ok_or_else(|| {
            RelayServerError::new(
                StatusCode::NOT_FOUND,
                RelayErrorCode::InvalidRoom,
                "relay room has no active PC connection",
            )
        })?;
        if peer_id == room.pc_peer_id {
            return Err(RelayServerError::new(
                StatusCode::CONFLICT,
                RelayErrorCode::InvalidRoom,
                "relay peer is already connected to this room",
            ));
        }
        if let Some(previous) = room.peers.remove(&peer_id) {
            let _ = previous.disconnect_tx.send(());
            info!(
                room_id = room_id.as_str(),
                peer_id = peer_id.as_str(),
                previous_connection_id = previous.connection_id.as_str(),
                "relay device connection replaced"
            );
        }
        if room.peers.len() >= self.config().max_devices_per_room {
            return Err(RelayServerError::new(
                StatusCode::CONFLICT,
                RelayErrorCode::ConnectionLimit,
                "relay room device connection capacity is exhausted",
            ));
        }
        let connection_id = RelayConnectionId::new();
        let room_disconnect_rx = room.disconnect_tx.subscribe();
        let (device_disconnect_tx, device_disconnect_rx) = watch::channel(());
        room.peers.insert(
            peer_id.clone(),
            DeviceRoute {
                control_sender,
                sender,
                queued_bytes,
                bandwidth_window: RateWindow {
                    started_at_ms: now,
                    count: 0,
                },
                connection_id: connection_id.clone(),
                disconnect_tx: device_disconnect_tx,
                last_seen_at_ms: now,
            },
        );
        room.active_device_connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(peer_id.clone(), connection_id.clone());
        room.last_seen_at_ms = now;
        info!(
            room_id = room_id.as_str(),
            peer_id = peer_id.as_str(),
            "relay device registered"
        );
        Ok((connection_id, room_disconnect_rx, device_disconnect_rx))
    }

    #[cfg(test)]
    async fn unregister_device(
        &self,
        room_id: &RelayRoomId,
        peer_id: &RelayPeerId,
        connection_id: &RelayConnectionId,
    ) {
        self.unregister_device_with_reason(room_id, peer_id, connection_id, "unregistered")
            .await;
    }

    async fn unregister_device_with_reason(
        &self,
        room_id: &RelayRoomId,
        peer_id: &RelayPeerId,
        connection_id: &RelayConnectionId,
        reason: &str,
    ) {
        let mut rooms = self.inner.rooms.lock().await;
        if let Some(room) = rooms.get_mut(room_id)
            && room
                .peers
                .get(peer_id)
                .is_some_and(|route| &route.connection_id == connection_id)
        {
            room.peers.remove(peer_id);
            let mut active = room
                .active_device_connections
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if active.get(peer_id) == Some(connection_id) {
                active.remove(peer_id);
            }
            room.last_seen_at_ms = self.now_ms();
            info!(
                room_id = room_id.as_str(),
                peer_id = peer_id.as_str(),
                reason,
                "relay device unregistered"
            );
            if let Ok(encoded) = serde_json::to_string(&RelayPeerMessage {
                room_id: room_id.clone(),
                sender_peer_id: peer_id.clone(),
                recipient_peer_id: room.pc_peer_id.clone(),
                message: RelayControlMessage::Error(
                    RelayError::new(
                        RelayErrorCode::PeerNotFound,
                        format!("relay device disconnected ({reason})"),
                    )
                    .retryable(true),
                ),
            }) {
                let _ = room.pc_control_sender.try_send(encoded);
            }
        }
    }

    async fn route_peer_message(&self, message: RelayPeerMessage) -> Result<(), RelayServerError> {
        self.ensure_traffic_available()?;
        let encoded = serde_json::to_string(&message).map_err(|_| {
            RelayServerError::new(
                StatusCode::BAD_REQUEST,
                RelayErrorCode::InvalidFrame,
                "relay peer message could not be serialized",
            )
        })?;
        if encoded.len() > self.config().max_websocket_frame_bytes {
            return Err(RelayServerError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                RelayErrorCode::InvalidFrame,
                "relay peer message exceeds the frame limit",
            ));
        }
        let mut rooms = self.inner.rooms.lock().await;
        let room = rooms.get_mut(&message.room_id).ok_or_else(|| {
            RelayServerError::new(
                StatusCode::NOT_FOUND,
                RelayErrorCode::InvalidRoom,
                "relay room is not connected",
            )
        })?;
        if let RelayControlMessage::Encrypted(frame) = &message.message
            && (frame.room_id != message.room_id
                || frame.sender_peer_id != message.sender_peer_id
                || frame.recipient_peer_id != message.recipient_peer_id)
        {
            return Err(RelayServerError::new(
                StatusCode::BAD_REQUEST,
                RelayErrorCode::InvalidFrame,
                "relay encrypted frame routing metadata did not match its peer envelope",
            ));
        }
        let now = self.now_ms();
        let priority_control = is_priority_peer_control(&message.message);
        if !priority_control
            && let Some(bucket) = room.sustained_bucket.as_mut()
            && !bucket.consume(encoded.len(), now)
        {
            let wait_ms = bucket.ms_until_available(encoded.len());
            return Err(RelayServerError::new(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorCode::BandwidthLimit,
                "relay room sustained bandwidth limit exceeded",
            )
            .retry_after_ms(wait_ms.min(MAX_FRAME_RETRY_AFTER_MS)));
        }
        tracing::debug!(
            target: "vibex_relay_server::route",
            room_id = message.room_id.as_str(),
            sender = message.sender_peer_id.as_str(),
            recipient = message.recipient_peer_id.as_str(),
            pc = room.pc_peer_id.as_str(),
            peers = room.peers.len(),
            bytes = encoded.len(),
            priority_control,
            "routing peer frame"
        );
        if message.sender_peer_id == room.pc_peer_id {
            let route = room
                .peers
                .get_mut(&message.recipient_peer_id)
                .ok_or_else(|| {
                    RelayServerError::new(
                        StatusCode::NOT_FOUND,
                        RelayErrorCode::PeerNotFound,
                        "relay recipient device is not connected",
                    )
                })?;
            if priority_control {
                if route.control_sender.try_send(encoded).is_err() {
                    return Err(RelayServerError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        RelayErrorCode::QueueLimit,
                        "relay device control queue is full",
                    )
                    .retry_after_ms(SENDER_FEEDBACK_INTERVAL_MS as u64));
                }
            } else {
                if !allow_bandwidth(
                    &mut route.bandwidth_window,
                    now,
                    encoded.len(),
                    self.config(),
                ) {
                    return Err(RelayServerError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        RelayErrorCode::BandwidthLimit,
                        "relay device bandwidth limit exceeded",
                    )
                    .retry_after_ms(bandwidth_window_retry_after_ms(
                        &route.bandwidth_window,
                        now,
                        self.config().rate_limit_window_ms,
                    )));
                }
                let size = encoded.len();
                if !reserve_queue_bytes(
                    &route.queued_bytes,
                    size,
                    self.config().max_queue_bytes_per_connection,
                ) {
                    return Err(RelayServerError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        RelayErrorCode::QueueLimit,
                        "relay device queue limit exceeded",
                    )
                    .retry_after_ms(SENDER_FEEDBACK_INTERVAL_MS as u64));
                }
                if route.sender.try_send(encoded).is_err() {
                    release_queue_bytes(&route.queued_bytes, size);
                    return Err(RelayServerError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        RelayErrorCode::QueueLimit,
                        "relay device queue is full",
                    )
                    .retry_after_ms(SENDER_FEEDBACK_INTERVAL_MS as u64));
                }
            }
        } else if message.recipient_peer_id == room.pc_peer_id {
            if priority_control {
                if room.pc_control_sender.try_send(encoded).is_err() {
                    tracing::warn!(
                        target: "vibex_relay_server::route",
                        room_id = message.room_id.as_str(),
                        "relay PC control queue is full; frame dropped"
                    );
                    return Err(RelayServerError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        RelayErrorCode::QueueLimit,
                        "relay PC control queue is full",
                    )
                    .retry_after_ms(SENDER_FEEDBACK_INTERVAL_MS as u64));
                }
            } else {
                if !allow_bandwidth(
                    &mut room.bandwidth_window,
                    now,
                    encoded.len(),
                    self.config(),
                ) {
                    return Err(RelayServerError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        RelayErrorCode::BandwidthLimit,
                        "relay PC bandwidth limit exceeded",
                    )
                    .retry_after_ms(bandwidth_window_retry_after_ms(
                        &room.bandwidth_window,
                        now,
                        self.config().rate_limit_window_ms,
                    )));
                }
                let size = encoded.len();
                if !reserve_queue_bytes(
                    &room.pc_queued_bytes,
                    size,
                    self.config().max_queue_bytes_per_connection,
                ) {
                    tracing::warn!(
                        target: "vibex_relay_server::route",
                        room_id = message.room_id.as_str(),
                        bytes = size,
                        "relay PC queue limit exceeded; frame dropped"
                    );
                    return Err(RelayServerError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        RelayErrorCode::QueueLimit,
                        "relay PC queue limit exceeded",
                    )
                    .retry_after_ms(SENDER_FEEDBACK_INTERVAL_MS as u64));
                }
                let source_device = room
                    .peers
                    .get(&message.sender_peer_id)
                    .map(|route| (message.sender_peer_id.clone(), route.connection_id.clone()));
                if room
                    .pc_sender
                    .try_send(PcOutboundFrame {
                        source_device,
                        encoded,
                    })
                    .is_err()
                {
                    release_queue_bytes(&room.pc_queued_bytes, size);
                    tracing::warn!(
                        target: "vibex_relay_server::route",
                        room_id = message.room_id.as_str(),
                        "relay PC queue is full; frame dropped"
                    );
                    return Err(RelayServerError::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        RelayErrorCode::QueueLimit,
                        "relay PC queue is full",
                    )
                    .retry_after_ms(SENDER_FEEDBACK_INTERVAL_MS as u64));
                }
            }
        } else {
            return Err(RelayServerError::new(
                StatusCode::BAD_REQUEST,
                RelayErrorCode::InvalidFrame,
                "relay peer message sender or recipient is not registered",
            ));
        }
        if message.recipient_peer_id == room.pc_peer_id
            && let Some(route) = room.peers.get_mut(&message.sender_peer_id)
        {
            route.last_seen_at_ms = now;
        }
        room.last_seen_at_ms = now;
        Ok(())
    }

    async fn unregister_room(&self, room_id: &RelayRoomId, connection_id: &RelayConnectionId) {
        let mut rooms = self.inner.rooms.lock().await;
        if rooms
            .get(room_id)
            .is_some_and(|room| &room.connection_id == connection_id)
        {
            rooms.remove(room_id);
            info!(
                room_id = room_id.as_str(),
                connection_id = connection_id.as_str(),
                "relay room unregistered"
            );
        }
    }

    async fn touch_room(&self, room_id: &RelayRoomId, connection_id: &RelayConnectionId) -> bool {
        let mut rooms = self.inner.rooms.lock().await;
        if let Some(room) = rooms.get_mut(room_id)
            && &room.connection_id == connection_id
        {
            room.last_seen_at_ms = self.now_ms();
            return true;
        }
        false
    }

    async fn touch_device(
        &self,
        room_id: &RelayRoomId,
        peer_id: &RelayPeerId,
        connection_id: &RelayConnectionId,
    ) {
        let mut rooms = self.inner.rooms.lock().await;
        if let Some(room) = rooms.get_mut(room_id)
            && let Some(route) = room.peers.get_mut(peer_id)
            && &route.connection_id == connection_id
        {
            route.last_seen_at_ms = self.now_ms();
        }
    }

    async fn is_pc_connection(
        &self,
        room_id: &RelayRoomId,
        connection_id: &RelayConnectionId,
    ) -> bool {
        self.inner
            .rooms
            .lock()
            .await
            .get(room_id)
            .is_some_and(|room| &room.connection_id == connection_id)
    }

    async fn is_pc_peer(&self, room_id: &RelayRoomId, peer_id: &RelayPeerId) -> bool {
        self.inner
            .rooms
            .lock()
            .await
            .get(room_id)
            .is_some_and(|room| &room.pc_peer_id == peer_id)
    }

    async fn bridge(
        &self,
        room_id: RelayRoomId,
        correlation_id: CorrelationId,
        kind: RelayFrameKind,
        message: RelayControlMessage,
    ) -> Result<RelayControlMessage, RelayServerError> {
        self.ensure_traffic_available()?;
        let (response_rx, timeout_ms) = {
            let now = self.now_ms();
            let mut rooms = self.inner.rooms.lock().await;
            self.prune_locked(&mut rooms, now);
            let config = self.config();
            let room = rooms.get_mut(&room_id).ok_or_else(|| {
                RelayServerError::new(
                    StatusCode::NOT_FOUND,
                    RelayErrorCode::InvalidRoom,
                    "relay room is not connected",
                )
            })?;

            if !room.accept_rate(now, config) {
                return Err(RelayServerError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    RelayErrorCode::InvalidCorrelation,
                    "relay room request rate limit exceeded",
                )
                .with_correlation_id(correlation_id));
            }

            if room.pending.len() >= config.max_pending_per_room {
                return Err(RelayServerError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    RelayErrorCode::InvalidCorrelation,
                    "relay room pending bridge limit exceeded",
                )
                .with_correlation_id(correlation_id));
            }

            let outbound = RelayBridgeMessage {
                correlation_id: correlation_id.clone(),
                room_id: room_id.clone(),
                message,
            };
            let encoded = serde_json::to_string(&outbound).map_err(|_| {
                RelayServerError::new(
                    StatusCode::BAD_REQUEST,
                    RelayErrorCode::InvalidFrame,
                    "relay bridge message could not be serialized",
                )
            })?;
            let (response_tx, response_rx) = oneshot::channel();
            room.pending.insert(
                correlation_id.clone(),
                PendingBridgeRequest {
                    created_at_ms: now,
                    responder: response_tx,
                },
            );
            room.last_seen_at_ms = now;

            let size = encoded.len();
            if let Some(bucket) = room.sustained_bucket.as_mut()
                && !bucket.consume(size, now)
            {
                let wait_ms = bucket.ms_until_available(size);
                room.pending.remove(&correlation_id);
                return Err(RelayServerError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    RelayErrorCode::BandwidthLimit,
                    "relay room sustained bandwidth limit exceeded",
                )
                .retry_after_ms(wait_ms.min(MAX_FRAME_RETRY_AFTER_MS))
                .with_correlation_id(correlation_id));
            }
            if !reserve_queue_bytes(
                &room.pc_queued_bytes,
                size,
                config.max_queue_bytes_per_connection,
            ) {
                room.pending.remove(&correlation_id);
                return Err(RelayServerError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    RelayErrorCode::QueueLimit,
                    "relay PC queue byte limit exceeded",
                )
                .retry_after_ms(SENDER_FEEDBACK_INTERVAL_MS as u64)
                .with_correlation_id(correlation_id));
            }
            if room
                .pc_sender
                .try_send(PcOutboundFrame {
                    source_device: None,
                    encoded,
                })
                .is_err()
            {
                release_queue_bytes(&room.pc_queued_bytes, size);
                room.pending.remove(&correlation_id);
                return Err(RelayServerError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    RelayErrorCode::QueueLimit,
                    "relay PC queue is full or closed",
                )
                .retry_after_ms(SENDER_FEEDBACK_INTERVAL_MS as u64)
                .with_correlation_id(correlation_id));
            }

            debug!(
                room_id = room_id.as_str(),
                correlation_id = correlation_id.as_str(),
                kind = ?kind,
                "relay bridge request forwarded"
            );
            (response_rx, config.bridge_timeout_ms)
        };

        match timeout(Duration::from_millis(timeout_ms.max(1) as u64), response_rx).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(_)) => Err(RelayServerError::new(
                StatusCode::GATEWAY_TIMEOUT,
                RelayErrorCode::InvalidCorrelation,
                "relay bridge response channel closed before a response arrived",
            )
            .retryable(true)
            .with_correlation_id(correlation_id)),
            Err(_) => {
                self.remove_pending(&room_id, &correlation_id).await;
                Err(RelayServerError::new(
                    StatusCode::GATEWAY_TIMEOUT,
                    RelayErrorCode::InvalidCorrelation,
                    "relay bridge timed out waiting for PC response",
                )
                .retryable(true)
                .with_correlation_id(correlation_id))
            }
        }
    }

    async fn resolve_bridge_response(&self, bridge: RelayBridgeMessage) {
        if !message_matches_correlation(&bridge.message, &bridge.correlation_id) {
            warn!(
                room_id = bridge.room_id.as_str(),
                correlation_id = bridge.correlation_id.as_str(),
                "relay bridge response ignored because inner correlation did not match"
            );
            return;
        }
        self.resolve_response(&bridge.room_id, &bridge.correlation_id, bridge.message)
            .await;
    }

    async fn resolve_response(
        &self,
        room_id: &RelayRoomId,
        correlation_id: &CorrelationId,
        message: RelayControlMessage,
    ) {
        let mut rooms = self.inner.rooms.lock().await;
        let Some(room) = rooms.get_mut(room_id) else {
            warn!(
                room_id = room_id.as_str(),
                correlation_id = correlation_id.as_str(),
                "relay bridge response ignored for unknown room"
            );
            return;
        };
        if !message_room_matches(&message, room_id) {
            warn!(
                room_id = room_id.as_str(),
                correlation_id = correlation_id.as_str(),
                "relay bridge response ignored because inner room did not match"
            );
            return;
        }
        let Some(pending) = room.pending.remove(correlation_id) else {
            warn!(
                room_id = room_id.as_str(),
                correlation_id = correlation_id.as_str(),
                "relay bridge response ignored for unknown correlation"
            );
            return;
        };
        room.last_seen_at_ms = self.now_ms();
        let _ = pending.responder.send(message);
    }

    async fn remove_pending(&self, room_id: &RelayRoomId, correlation_id: &CorrelationId) {
        let mut rooms = self.inner.rooms.lock().await;
        if let Some(room) = rooms.get_mut(room_id) {
            room.pending.remove(correlation_id);
        }
    }

    fn prune_locked(&self, rooms: &mut HashMap<RelayRoomId, RoomState>, now: i64) {
        let config = self.config();
        let device_idle_timeout_ms = (config.heartbeat_timeout_ms > 0)
            .then(|| config.heartbeat_timeout_ms.saturating_mul(2));
        rooms.retain(|room_id, room| {
            room.prune_pending(now, config.bridge_timeout_ms);
            if let Some(device_timeout_ms) = device_idle_timeout_ms {
                room.peers.retain(|peer_id, route| {
                    let alive = now - route.last_seen_at_ms <= device_timeout_ms;
                    if !alive {
                        let _ = route.disconnect_tx.send(());
                        info!(
                            room_id = room_id.as_str(),
                            peer_id = peer_id.as_str(),
                            "relay device expired"
                        );
                    }
                    alive
                });
            }
            // Persistent PC rooms stay registered as long as the PC remains
            // active (heartbeats, bridge responses, and peer traffic refresh
            // `last_seen_at_ms`). Using `created_at_ms` here evicted live
            // desktop connections after `room_ttl_ms` (default 1h) even while
            // heartbeating, leaving the PC socket alive without a room entry.
            let idle_ms = now.saturating_sub(room.last_seen_at_ms);
            let ttl_expired = config.room_ttl_ms > 0 && idle_ms > config.room_ttl_ms;
            let heartbeat_expired =
                config.heartbeat_timeout_ms > 0 && idle_ms > config.heartbeat_timeout_ms;
            let keep = !ttl_expired && !heartbeat_expired;
            if !keep {
                let _ = room.disconnect_tx.send(true);
                info!(
                    room_id = room_id.as_str(),
                    age_ms = now.saturating_sub(room.created_at_ms),
                    idle_ms,
                    ttl_expired,
                    heartbeat_expired,
                    "relay room expired"
                );
            }
            keep
        });
    }
}

impl RoomState {
    fn accept_rate(&mut self, now: i64, config: &RelayServerConfig) -> bool {
        allow_window(
            &mut self.rate_window,
            now,
            config.rate_limit_window_ms,
            config.max_requests_per_window_per_room,
        )
    }

    fn prune_pending(&mut self, now: i64, timeout_ms: i64) {
        self.pending
            .retain(|_, pending| now - pending.created_at_ms <= timeout_ms);
    }
}

/// Charges one event to a fixed-window counter.
///
/// A non-positive window or a zero limit disables the check, which keeps the
/// "limits must be positive" invariant enforceable at configuration time
/// rather than silently here.
fn allow_window(window: &mut RateWindow, now: i64, window_ms: i64, limit: usize) -> bool {
    if window_ms <= 0 || limit == 0 {
        return true;
    }
    if now - window.started_at_ms >= window_ms {
        window.started_at_ms = now;
        window.count = 0;
    }
    if window.count >= limit {
        return false;
    }
    window.count += 1;
    true
}

fn allow_bandwidth(
    window: &mut RateWindow,
    now: i64,
    bytes: usize,
    config: &RelayServerConfig,
) -> bool {
    if config.rate_limit_window_ms <= 0 || config.max_bandwidth_bytes_per_window == 0 {
        return true;
    }
    if now - window.started_at_ms >= config.rate_limit_window_ms {
        window.started_at_ms = now;
        window.count = 0;
    }
    if window.count.saturating_add(bytes) > config.max_bandwidth_bytes_per_window {
        return false;
    }
    window.count = window.count.saturating_add(bytes);
    true
}

fn reserve_queue_bytes(counter: &AtomicUsize, size: usize, limit: usize) -> bool {
    let mut current = counter.load(Ordering::Acquire);
    loop {
        let Some(next) = current.checked_add(size) else {
            return false;
        };
        if next > limit {
            return false;
        }
        match counter.compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(observed) => current = observed,
        }
    }
}

fn release_queue_bytes(counter: &AtomicUsize, size: usize) {
    let _ = counter.try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
        Some(current.saturating_sub(size))
    });
}

impl RelayServerError {
    const fn new(status: StatusCode, code: RelayErrorCode, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
            correlation_id: None,
            retryable: false,
            retry_after_ms: None,
            banned_until_ms: None,
        }
    }

    const fn retry_after_ms(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    const fn banned_until_ms(mut self, banned_until_ms: i64) -> Self {
        self.banned_until_ms = Some(banned_until_ms);
        self
    }

    fn with_correlation_id(mut self, correlation_id: CorrelationId) -> Self {
        self.correlation_id = Some(correlation_id);
        self
    }

    const fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    fn relay_error(&self) -> RelayError {
        let mut error = RelayError::new(self.code, self.message)
            .retryable(self.retryable)
            .with_retry_after_ms(self.retry_after_ms)
            .with_banned_until_ms(self.banned_until_ms);
        if let Some(correlation_id) = self.correlation_id.clone() {
            error = error.with_correlation_id(correlation_id);
        }
        error
    }
}

impl IntoResponse for RelayServerError {
    fn into_response(self) -> Response {
        let retry_after_secs = self.retry_after_ms.map(|ms| ms.div_ceil(1000).max(1));
        let mut response = (self.status, Json(self.relay_error())).into_response();
        if let Some(seconds) = retry_after_secs {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from(seconds));
        }
        response
    }
}

const fn traffic_limit_exceeded_error() -> RelayServerError {
    RelayServerError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        RelayErrorCode::TrafficLimitExceeded,
        "relay traffic limit has been reached",
    )
}

fn ip_temporarily_banned_error(now: i64, banned_until_ms: i64) -> RelayServerError {
    RelayServerError::new(
        StatusCode::TOO_MANY_REQUESTS,
        RelayErrorCode::RateLimit,
        vibex_core::RELAY_ADDRESS_BANNED_MESSAGE,
    )
    .retry_after_ms(u64::try_from(banned_until_ms.saturating_sub(now)).unwrap_or(0))
    .banned_until_ms(banned_until_ms)
}

fn ip_daily_traffic_limit_error(now: i64) -> RelayServerError {
    RelayServerError::new(
        StatusCode::TOO_MANY_REQUESTS,
        RelayErrorCode::BandwidthLimit,
        vibex_core::RELAY_ADDRESS_DAILY_TRAFFIC_EXHAUSTED_MESSAGE,
    )
    .retry_after_ms(ms_until_next_utc_day(now))
}

fn room_daily_traffic_limit_error(now: i64) -> RelayServerError {
    RelayServerError::new(
        StatusCode::TOO_MANY_REQUESTS,
        RelayErrorCode::BandwidthLimit,
        vibex_core::RELAY_ROOM_DAILY_TRAFFIC_EXCEEDED_MESSAGE,
    )
    .retry_after_ms(ms_until_next_utc_day(now))
}

/// Daily allowances reset at 00:00 UTC.
fn ms_until_next_utc_day(now: i64) -> u64 {
    let next = now
        .div_euclid(UTC_DAY_MS)
        .saturating_add(1)
        .saturating_mul(UTC_DAY_MS);
    u64::try_from(next.saturating_sub(now)).unwrap_or(0)
}

/// Time left in a fixed bandwidth window that refused a frame.
fn bandwidth_window_retry_after_ms(window: &RateWindow, now: i64, window_ms: i64) -> u64 {
    rate_window_retry_after_ms(window, now, window_ms).min(MAX_FRAME_RETRY_AFTER_MS)
}

/// Time left in a fixed rate window that refused an event (at least 1 ms).
fn rate_window_retry_after_ms(window: &RateWindow, now: i64, window_ms: i64) -> u64 {
    let ends_at = window.started_at_ms.saturating_add(window_ms);
    u64::try_from(ends_at.saturating_sub(now))
        .unwrap_or(0)
        .max(1)
}

const fn room_expired_error() -> RelayServerError {
    RelayServerError::new(
        StatusCode::GONE,
        RelayErrorCode::InvalidRoom,
        "relay room expired",
    )
    .retryable(true)
}

async fn wait_until_traffic_exhausted(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

async fn wait_until_room_expired(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow_and_update() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow_and_update() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

async fn health(State(state): State<RelayServerState>) -> Json<RelayHealthStatus> {
    Json(state.health().await)
}

async fn info(State(state): State<RelayServerState>) -> Json<RelayServerInfo> {
    Json(state.info())
}

async fn register_push(
    State(state): State<RelayServerState>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Result<Json<RelayPushRegistration>, JsonRejection>,
) -> Response {
    if let Err(error) = state.ensure_traffic_available() {
        return error.into_response();
    }
    let client_ip = client_ip_from_extensions(&extensions, &headers);
    if let Err(error) = state.ensure_client_ip_allowed(client_ip) {
        return error.into_response();
    }
    if let Err(error) = require_push_provider_and_auth(&state, &headers) {
        return error.into_response();
    }
    let registration = match decode_json_body(body) {
        Ok(registration) => registration,
        Err(error) => return error.into_response(),
    };
    if !valid_opaque_id(&registration.installation_id, 256)
        || registration.provider_token.trim().is_empty()
        || registration.provider_token.len() > 4096
    {
        return RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::InvalidFrame,
            "push registration is invalid",
        )
        .into_response();
    }
    if state
        .config()
        .push_provider
        .is_some_and(|provider| provider != registration.provider)
    {
        return RelayServerError::new(
            StatusCode::CONFLICT,
            RelayErrorCode::UnsupportedProtocol,
            "push registration provider does not match the configured adapter",
        )
        .into_response();
    }
    let mut push = state.inner.push.lock().await;
    if !push
        .registrations
        .contains_key(&registration.installation_id)
        && push.registrations.len() >= state.config().max_push_installations
    {
        return RelayServerError::new(
            StatusCode::TOO_MANY_REQUESTS,
            RelayErrorCode::ConnectionLimit,
            "push installation limit was reached",
        )
        .into_response();
    }
    push.registrations
        .insert(registration.installation_id.clone(), registration);
    Json(serde_json::json!({
        "registered": true,
        "providerConfigured": state.config().push_adapter_configured(),
    }))
    .into_response()
}

struct PendingPushGuard(Option<(std::sync::Arc<RelayServerInner>, PushDedupKey)>);

impl PendingPushGuard {
    fn new(inner: std::sync::Arc<RelayServerInner>, key: PushDedupKey) -> Self {
        Self(Some((inner, key)))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for PendingPushGuard {
    fn drop(&mut self) {
        let Some((inner, key)) = self.0.take() else {
            return;
        };
        if let Ok(mut push) = inner.push.try_lock() {
            push.pending.remove(&key);
        } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                inner.push.lock().await.pending.remove(&key);
            });
        }
    }
}

async fn dispatch_push(
    State(state): State<RelayServerState>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Result<Json<RelayOpaqueNotification>, JsonRejection>,
) -> Response {
    if let Err(error) = state.ensure_traffic_available() {
        return error.into_response();
    }
    let client_ip = client_ip_from_extensions(&extensions, &headers);
    if let Err(error) = state.ensure_client_ip_allowed(client_ip) {
        return error.into_response();
    }
    if let Err(error) = require_push_provider_and_auth(&state, &headers) {
        return error.into_response();
    }
    let notification = match decode_json_body(body) {
        Ok(notification) => notification,
        Err(error) => return error.into_response(),
    };
    let now = unix_timestamp_ms();
    if !valid_opaque_id(&notification.notification_id, 256)
        || !valid_opaque_id(&notification.installation_id, 256)
        || !valid_opaque_id(&notification.opaque_locator, 512)
        || notification.expires_at_ms <= now
        || notification.expires_at_ms > now + 24 * 60 * 60 * 1000
        || notification
            .ciphertext
            .as_ref()
            .is_some_and(|value| value.len() > 4096)
    {
        return RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::InvalidFrame,
            "opaque push notification is invalid or expired",
        )
        .into_response();
    }
    let provider_configured = state.config().push_adapter_configured();
    let notification_id = notification.notification_id.clone();
    let dedup_key = (
        notification.installation_id.clone(),
        notification_id.clone(),
    );
    let expires_at_ms = notification.expires_at_ms;
    let (registration, duplicate) = {
        let mut push = state.inner.push.lock().await;
        push.delivered
            .retain(|_, expires_at_ms| *expires_at_ms > now);
        push.pending.retain(|_, expires_at_ms| *expires_at_ms > now);
        let duplicate =
            push.delivered.contains_key(&dedup_key) || push.pending.contains_key(&dedup_key);
        let registration = push
            .registrations
            .get(&notification.installation_id)
            .cloned();
        if !duplicate && registration.is_some() {
            if push.delivered.len().saturating_add(push.pending.len())
                >= state.config().max_push_dedup_entries
            {
                return RelayServerError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    RelayErrorCode::QueueLimit,
                    "push deduplication limit was reached",
                )
                .into_response();
            }
            push.pending.insert(dedup_key.clone(), expires_at_ms);
        }
        (registration, duplicate)
    };
    if duplicate {
        return Json(RelayPushDispatchResult {
            accepted: provider_configured && registration.is_some(),
            provider_configured,
            duplicate,
            expires_at_ms,
        })
        .into_response();
    }
    let Some(registration) = registration else {
        return Json(RelayPushDispatchResult {
            accepted: false,
            provider_configured,
            duplicate: false,
            expires_at_ms,
        })
        .into_response();
    };
    let mut pending_guard =
        PendingPushGuard::new(std::sync::Arc::clone(&state.inner), dedup_key.clone());
    let delivery = dispatch_to_push_adapter(&state, registration, notification).await;
    let mut push = state.inner.push.lock().await;
    pending_guard.disarm();
    push.pending.remove(&dedup_key);
    match delivery {
        Ok(()) => {
            push.delivered.insert(dedup_key, expires_at_ms);
            Json(RelayPushDispatchResult {
                accepted: true,
                provider_configured,
                duplicate: false,
                expires_at_ms,
            })
            .into_response()
        }
        Err(error) => error.into_response(),
    }
}

async fn dispatch_to_push_adapter(
    state: &RelayServerState,
    registration: RelayPushRegistration,
    notification: RelayOpaqueNotification,
) -> Result<(), RelayServerError> {
    let config = state.config();
    let adapter_url = config.push_adapter_url.as_deref().ok_or_else(|| {
        RelayServerError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            RelayErrorCode::PushProviderUnavailable,
            "relay push adapter is not configured",
        )
    })?;
    let adapter_auth_token = config.push_adapter_auth_token.as_deref().ok_or_else(|| {
        RelayServerError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            RelayErrorCode::PushProviderUnavailable,
            "relay push adapter authentication is not configured",
        )
    })?;
    let request = RelayPushAdapterRequest {
        registration,
        notification,
    };
    let timeout_ms = u64::try_from(config.push_adapter_timeout_ms).unwrap_or(60_000);
    let response = timeout(
        Duration::from_millis(timeout_ms),
        state
            .inner
            .push_client
            .post(adapter_url)
            .bearer_auth(adapter_auth_token)
            .json(&request)
            .send(),
    )
    .await
    .map_err(|_| {
        RelayServerError::new(
            StatusCode::BAD_GATEWAY,
            RelayErrorCode::PushProviderUnavailable,
            "relay push adapter timed out",
        )
        .retryable(true)
    })?
    .map_err(|_| {
        RelayServerError::new(
            StatusCode::BAD_GATEWAY,
            RelayErrorCode::PushProviderUnavailable,
            "relay push adapter is unreachable",
        )
        .retryable(true)
    })?;
    if !response.status().is_success() {
        return Err(RelayServerError::new(
            StatusCode::BAD_GATEWAY,
            RelayErrorCode::PushProviderUnavailable,
            "relay push adapter rejected the notification",
        )
        .retryable(response.status().is_server_error()));
    }
    Ok(())
}

fn require_push_provider_and_auth(
    state: &RelayServerState,
    headers: &HeaderMap,
) -> Result<(), RelayServerError> {
    let config = state.config();
    if !config.push_adapter_configured() {
        return Err(RelayServerError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            RelayErrorCode::PushProviderUnavailable,
            "relay push provider adapter is not configured",
        )
        .retryable(false));
    }
    let Some(expected) = config.push_auth_token.as_deref() else {
        return Err(RelayServerError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            RelayErrorCode::PushProviderUnavailable,
            "relay push authentication is not configured",
        ));
    };
    let supplied = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    if !constant_time_eq(supplied.as_bytes(), expected.as_bytes()) {
        return Err(RelayServerError::new(
            StatusCode::UNAUTHORIZED,
            RelayErrorCode::PushAuthenticationRequired,
            "relay push endpoint requires a valid bearer token",
        ));
    }
    Ok(())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0_u8, |acc, (left, right)| acc | (left ^ right))
        == 0
}

fn valid_opaque_id(value: &str, max_len: usize) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && trimmed == value
        && value.len() <= max_len
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// Resolves the address the per-address limits are charged to.
///
/// The relay is meant to sit behind a loopback-bound reverse proxy, and only
/// then is `X-Forwarded-For` trustworthy. A direct peer is charged to its own
/// address and its forwarding header is ignored, so it cannot spoof its way
/// around the limits. Within the header the right-most entry is the one the
/// immediate proxy wrote, which is the address that actually connected to it —
/// true whether the proxy replaces or appends.
fn client_ip_from_request(peer: SocketAddr, headers: &HeaderMap) -> Option<IpAddr> {
    if !peer.ip().is_loopback() {
        return Some(peer.ip());
    }
    forwarded_client_ip(headers)
}

fn client_ip_from_extensions(extensions: &Extensions, headers: &HeaderMap) -> Option<IpAddr> {
    if let Some(ConnectInfo(peer)) = extensions.get::<ConnectInfo<SocketAddr>>() {
        return client_ip_from_request(*peer, headers);
    }
    forwarded_client_ip(headers)
}

fn forwarded_client_ip(headers: &HeaderMap) -> Option<IpAddr> {
    // `HeaderMap::get_all` preserves header order; iterate from last to first
    // and right to left across comma-separated tokens so the immediate reverse
    // proxy's appended hop always wins over any client-injected leading header.
    let values: Vec<_> = headers.get_all("x-forwarded-for").iter().collect();
    for value in values.into_iter().rev() {
        let raw = value.to_str().ok()?;
        if let Some(entry) = raw
            .rsplit(',')
            .map(str::trim)
            .find(|token| !token.is_empty())
        {
            return parse_forwarded_entry(entry);
        }
    }
    None
}

fn parse_forwarded_entry(value: &str) -> Option<IpAddr> {
    let value = value.trim();
    if value.is_empty() || value.len() > 64 {
        return None;
    }
    if let Ok(ip) = value.parse::<IpAddr>() {
        return Some(ip);
    }
    // Some proxies emit bracketed IPv6 literals without a port (e.g. `[2001:db8::1]`).
    if let Some(bracketed) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        return bracketed.parse::<std::net::Ipv6Addr>().ok().map(IpAddr::V6);
    }
    // `host:port` is not what the header is specified to carry, but a proxy
    // that emits it should not silently disable the limit for that request.
    value.parse::<SocketAddr>().ok().map(|addr| addr.ip())
}

async fn ws(
    State(state): State<RelayServerState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if let Err(error) = state.ensure_traffic_available() {
        return error.into_response();
    }
    let client_ip = client_ip_from_request(peer, &headers);
    let guard = match state.reserve_connection() {
        Ok(guard) => guard,
        Err(error) => return error.into_response(),
    };
    let ip_guard = match state.reserve_client_ip_connection(client_ip) {
        Ok(guard) => guard,
        Err(error) => return error.into_response(),
    };
    let max_message_bytes = state.config().max_websocket_frame_bytes;
    upgrade
        .max_message_size(max_message_bytes)
        .max_frame_size(max_message_bytes)
        .on_upgrade(move |socket| async move {
            let _guard = guard;
            let _ip_guard = ip_guard;
            handle_socket(socket, state, client_ip).await;
        })
        .into_response()
}

async fn pair(
    State(state): State<RelayServerState>,
    extensions: Extensions,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    body: Result<Json<RelayControlMessage>, JsonRejection>,
) -> Response {
    if let Err(error) = state.ensure_traffic_available() {
        return error.into_response();
    }
    let client_ip = client_ip_from_extensions(&extensions, &headers);
    if let Err(error) = state.ensure_client_ip_allowed(client_ip) {
        return error.into_response();
    }
    let room_id = match parse_room_path(room_id) {
        Ok(room_id) => room_id,
        Err(err) => {
            state.record_client_ip_violation(client_ip, "http_invalid_room");
            return err.into_response();
        }
    };
    let message = match decode_json_body(body) {
        Ok(message) => message,
        Err(err) => {
            state.record_client_ip_violation(client_ip, "http_invalid_body");
            return err.into_response();
        }
    };
    let RelayControlMessage::Hello(hello) = message else {
        state.record_client_ip_violation(client_ip, "http_invalid_frame");
        return RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::InvalidFrame,
            "relay pair endpoint requires a hello message",
        )
        .into_response();
    };
    if hello.protocol_version != RelayProtocolVersion::foundation() {
        return RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::UnsupportedProtocol,
            "unsupported relay protocol version",
        )
        .into_response();
    }
    if hello.room_id != room_id {
        state.record_client_ip_violation(client_ip, "http_room_mismatch");
        return RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::InvalidRoom,
            "relay pair request room does not match the path room",
        )
        .into_response();
    }

    let request_bytes = serde_json::to_vec(&hello).map(|v| v.len()).unwrap_or(0);
    if let Err(err) = state.charge_client_ip_traffic(client_ip, request_bytes) {
        return err.into_response();
    }
    if let Err(err) = state.charge_room_daily_traffic(&room_id, request_bytes) {
        return err.into_response();
    }
    if !state.record_traffic_bytes(request_bytes) {
        return traffic_limit_exceeded_error().into_response();
    }
    let bridge_correlation_id = CorrelationId::new();
    match state
        .bridge(
            room_id.clone(),
            bridge_correlation_id,
            RelayFrameKind::PairRequest,
            RelayControlMessage::Hello(hello),
        )
        .await
    {
        Ok(response) => {
            let response_bytes = serde_json::to_vec(&response).map(|v| v.len()).unwrap_or(0);
            if let Err(err) = state.charge_client_ip_traffic(client_ip, response_bytes) {
                return err.into_response();
            }
            if let Err(err) = state.charge_room_daily_traffic(&room_id, response_bytes) {
                return err.into_response();
            }
            if !state.record_traffic_bytes(response_bytes) {
                return traffic_limit_exceeded_error().into_response();
            }
            Json(response).into_response()
        }
        Err(err) => {
            if matches!(
                err.code,
                RelayErrorCode::BandwidthLimit
                    | RelayErrorCode::RateLimit
                    | RelayErrorCode::QueueLimit
            ) || err.status == StatusCode::TOO_MANY_REQUESTS
            {
                state.record_client_ip_violation(client_ip, err.code.as_str());
            }
            err.into_response()
        }
    }
}

async fn command(
    State(state): State<RelayServerState>,
    extensions: Extensions,
    headers: HeaderMap,
    Path(room_id): Path<String>,
    body: Result<Json<RelayEncryptedFrame>, JsonRejection>,
) -> Response {
    if let Err(error) = state.ensure_traffic_available() {
        return error.into_response();
    }
    let client_ip = client_ip_from_extensions(&extensions, &headers);
    if let Err(error) = state.ensure_client_ip_allowed(client_ip) {
        return error.into_response();
    }
    let room_id = match parse_room_path(room_id) {
        Ok(room_id) => room_id,
        Err(err) => {
            state.record_client_ip_violation(client_ip, "http_invalid_room");
            return err.into_response();
        }
    };
    let frame = match decode_json_body(body) {
        Ok(frame) => frame,
        Err(err) => {
            state.record_client_ip_violation(client_ip, "http_invalid_body");
            return err.into_response();
        }
    };
    let Some(correlation_id) = frame.correlation_id.clone() else {
        state.record_client_ip_violation(client_ip, "http_invalid_correlation");
        return RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::InvalidCorrelation,
            "relay command frame requires a correlation id",
        )
        .into_response();
    };
    if frame.protocol_version != RelayProtocolVersion::foundation() {
        return RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::UnsupportedProtocol,
            "unsupported relay protocol version",
        )
        .with_correlation_id(correlation_id)
        .into_response();
    }
    if frame.room_id != room_id {
        state.record_client_ip_violation(client_ip, "http_room_mismatch");
        return RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::InvalidRoom,
            "relay command frame room does not match the path room",
        )
        .with_correlation_id(correlation_id)
        .into_response();
    }
    if !matches!(
        frame.kind,
        RelayFrameKind::Command | RelayFrameKind::PairRequest
    ) {
        state.record_client_ip_violation(client_ip, "http_invalid_frame");
        return RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::InvalidFrame,
            "relay command endpoint requires a command or pairing frame",
        )
        .with_correlation_id(correlation_id)
        .into_response();
    }

    let request_bytes = serde_json::to_vec(&frame).map(|v| v.len()).unwrap_or(0);
    if let Err(err) = state.charge_client_ip_traffic(client_ip, request_bytes) {
        return err.into_response();
    }
    if let Err(err) = state.charge_room_daily_traffic(&room_id, request_bytes) {
        return err.into_response();
    }
    if !state.record_traffic_bytes(request_bytes) {
        return traffic_limit_exceeded_error().into_response();
    }
    match state
        .bridge(
            room_id.clone(),
            correlation_id,
            frame.kind,
            RelayControlMessage::Encrypted(frame),
        )
        .await
    {
        Ok(response) => {
            let response_bytes = serde_json::to_vec(&response).map(|v| v.len()).unwrap_or(0);
            if let Err(err) = state.charge_client_ip_traffic(client_ip, response_bytes) {
                return err.into_response();
            }
            if let Err(err) = state.charge_room_daily_traffic(&room_id, response_bytes) {
                return err.into_response();
            }
            if !state.record_traffic_bytes(response_bytes) {
                return traffic_limit_exceeded_error().into_response();
            }
            Json(response).into_response()
        }
        Err(err) => {
            if matches!(
                err.code,
                RelayErrorCode::BandwidthLimit
                    | RelayErrorCode::RateLimit
                    | RelayErrorCode::QueueLimit
            ) || err.status == StatusCode::TOO_MANY_REQUESTS
            {
                state.record_client_ip_violation(client_ip, err.code.as_str());
            }
            err.into_response()
        }
    }
}

async fn handle_socket(socket: WebSocket, state: RelayServerState, client_ip: Option<IpAddr>) {
    let (mut ws_sender, mut ws_receiver) = socket.split();
    // Shared by this connection's reader and writer: however many of its
    // frames hit a limit, it costs its address at most one violation a second.
    let violations = IntervalGate::new(CONNECTION_VIOLATION_INTERVAL_MS);
    let first_frame = match timeout(
        Duration::from_millis(state.config().bridge_timeout_ms.max(1) as u64),
        ws_receiver.next(),
    )
    .await
    {
        Ok(Some(Ok(first_frame))) => first_frame,
        Ok(Some(Err(_))) | Ok(None) => return,
        Err(_) => {
            send_error_and_close(
                &mut ws_sender,
                RelayServerError::new(
                    StatusCode::REQUEST_TIMEOUT,
                    RelayErrorCode::InvalidFrame,
                    "relay websocket registration timed out",
                ),
            )
            .await;
            return;
        }
    };
    let first_text = match frame_text(first_frame) {
        Ok(text) => text,
        Err(err) => {
            send_error_and_close(&mut ws_sender, err).await;
            return;
        }
    };
    if let Err(err) = state.charge_connection_ip_traffic(client_ip, first_text.len(), &violations) {
        send_error_and_close(&mut ws_sender, err).await;
        return;
    }
    if !state.record_traffic_bytes(first_text.len()) {
        send_error_and_close(&mut ws_sender, traffic_limit_exceeded_error()).await;
        return;
    }
    let registration = match parse_registration(&first_text) {
        Ok(registration) => registration,
        Err(err) => {
            state.record_connection_violation(client_ip, &violations, "ws_invalid_registration");
            send_error_and_close(&mut ws_sender, err).await;
            return;
        }
    };
    let (room_id, peer_id, role, hello) = registration;
    // Only a PC that asked for refusal notices gets them; see
    // `RELAY_CAPABILITY_SENDER_FEEDBACK_V1`.
    let wants_sender_feedback = hello
        .capabilities
        .iter()
        .any(|cap| cap == vibex_core::RELAY_CAPABILITY_SENDER_FEEDBACK_V1);
    if let Err(err) = state.charge_room_daily_traffic(&room_id, first_text.len()) {
        send_error_and_close(&mut ws_sender, err).await;
        return;
    }
    if role == RelayPeerRole::Device {
        handle_device_socket_parts(
            ws_sender,
            ws_receiver,
            state,
            room_id,
            peer_id,
            hello,
            ConnectionAccounting {
                client_ip,
                violations,
            },
        )
        .await;
        return;
    }
    let (control_tx, mut control_rx) = mpsc::channel::<String>(64);
    let (outbound_tx, mut outbound_rx) = mpsc::channel::<PcOutboundFrame>(128);
    let queued_bytes = std::sync::Arc::new(AtomicUsize::new(0));
    let active_device_connections = std::sync::Arc::new(std::sync::Mutex::new(HashMap::<
        RelayPeerId,
        RelayConnectionId,
    >::new()));
    let (connection_id, mut room_disconnect) = match state
        .register_room(
            room_id.clone(),
            peer_id,
            PcRoomChannels {
                control_sender: control_tx.clone(),
                data_sender: outbound_tx.clone(),
                queued_bytes: queued_bytes.clone(),
                active_device_connections: active_device_connections.clone(),
            },
            client_ip,
        )
        .await
    {
        Ok(registered) => registered,
        Err(err) => {
            send_error_and_close(&mut ws_sender, err).await;
            return;
        }
    };

    let heartbeat_timeout_ms = state.config().heartbeat_timeout_ms;
    // Fallback eviction for half-open PC sockets when no HTTP request or other
    // room event triggers `prune_locked`. 3x `heartbeat_timeout_ms` gives
    // generous headroom over normal heartbeats while reclaiming zombie sockets.
    let pc_idle_timeout = (heartbeat_timeout_ms > 0)
        .then(|| Duration::from_millis(heartbeat_timeout_ms.saturating_mul(3).max(50) as u64));
    let ws_write_timeout = Duration::from_secs(15);

    let (writer_done_tx, mut writer_done_rx) = oneshot::channel::<()>();
    let writer_state = state.clone();
    let writer_room_id = room_id.clone();
    let mut writer_exhausted = state.subscribe_traffic_exhausted();
    let mut writer_room_disconnect = room_disconnect.clone();
    let writer_active_devices = active_device_connections.clone();
    let writer_violations = violations.clone();
    let mut writer = tokio::spawn(async move {
        let _done_signal = writer_done_tx;
        let drain_data_queue =
            |rx: &mut mpsc::Receiver<PcOutboundFrame>, queued: &std::sync::Arc<AtomicUsize>| {
                rx.close();
                while let Ok(pending) = rx.try_recv() {
                    release_queue_bytes(queued, pending.encoded.len());
                }
            };
        loop {
            tokio::select! {
                biased;
                _ = wait_until_traffic_exhausted(&mut writer_exhausted) => {
                    control_rx.close();
                    drain_data_queue(&mut outbound_rx, &queued_bytes);
                    send_error_and_close(&mut ws_sender, traffic_limit_exceeded_error()).await;
                    break;
                }
                _ = wait_until_room_expired(&mut writer_room_disconnect) => {
                    control_rx.close();
                    drain_data_queue(&mut outbound_rx, &queued_bytes);
                    send_error_and_close(&mut ws_sender, room_expired_error()).await;
                    break;
                }
                maybe_control = control_rx.recv() => {
                    let Some(encoded) = maybe_control else {
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        let _ = timeout(Duration::from_millis(150), ws_sender.close()).await;
                        break;
                    };
                    let bytes = encoded.len();
                    if let Err(err) = writer_state
                        .charge_connection_ip_traffic(client_ip, bytes, &writer_violations)
                        .and_then(|()| {
                            writer_state.charge_room_daily_traffic(&writer_room_id, bytes)
                        })
                    {
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        send_error_and_close(&mut ws_sender, err).await;
                        break;
                    }
                    if !writer_state.record_traffic_bytes(bytes) {
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        send_error_and_close(&mut ws_sender, traffic_limit_exceeded_error()).await;
                        break;
                    }
                    if !matches!(
                        timeout(ws_write_timeout, ws_sender.send(Message::Text(encoded.into()))).await,
                        Ok(Ok(()))
                    ) {
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        break;
                    }
                }
                maybe_frame = outbound_rx.recv() => {
                    let Some(frame) = maybe_frame else {
                        control_rx.close();
                        let _ = timeout(Duration::from_millis(150), ws_sender.close()).await;
                        break;
                    };
                    let bytes = frame.encoded.len();
                    if let Some((source_peer, source_conn)) = frame.source_device.as_ref() {
                        let still_active = {
                            let active = writer_active_devices
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            active.get(source_peer) == Some(source_conn)
                        };
                        if !still_active {
                            // The device that queued this frame has disconnected
                            // or reconnected on a newer socket; drop stale data
                            // in memory instead of draining it over the PC link.
                            release_queue_bytes(&queued_bytes, bytes);
                            continue;
                        }
                    }
                    if let Err(err) = writer_state
                        .charge_connection_ip_traffic(client_ip, bytes, &writer_violations)
                        .and_then(|()| {
                            writer_state.charge_room_daily_traffic(&writer_room_id, bytes)
                        })
                    {
                        release_queue_bytes(&queued_bytes, bytes);
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        send_error_and_close(&mut ws_sender, err).await;
                        break;
                    }
                    if !writer_state.record_traffic_bytes(bytes) {
                        release_queue_bytes(&queued_bytes, bytes);
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        send_error_and_close(&mut ws_sender, traffic_limit_exceeded_error()).await;
                        break;
                    }
                    if !matches!(
                        timeout(ws_write_timeout, ws_sender.send(Message::Text(frame.encoded.into()))).await,
                        Ok(Ok(()))
                    ) {
                        // The frame was reserved but never written. Release it, and
                        // release everything still queued behind it: a leaked
                        // reservation is never reclaimed and eventually pins the
                        // counter at the limit, which makes the room reject every
                        // later frame with relay_queue_limit.
                        release_queue_bytes(&queued_bytes, bytes);
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        break;
                    }
                    release_queue_bytes(&queued_bytes, bytes);
                }
            }
        }
    });

    let mut reader_exhausted = state.subscribe_traffic_exhausted();
    let feedback = wants_sender_feedback.then(|| IntervalGate::new(SENDER_FEEDBACK_INTERVAL_MS));
    let mut idle_sleep = pc_idle_timeout.map(|period| Box::pin(tokio::time::sleep(period)));
    loop {
        tokio::select! {
            biased;
            _ = wait_until_traffic_exhausted(&mut reader_exhausted) => break,
            _ = wait_until_room_expired(&mut room_disconnect) => break,
            _ = &mut writer_done_rx => break,
            _ = async {
                match idle_sleep.as_mut() {
                    Some(sleep) => sleep.as_mut().await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                info!(
                    room_id = room_id.as_str(),
                    connection_id = connection_id.as_str(),
                    "relay PC idle timeout exceeded"
                );
                break;
            }
            frame = ws_receiver.next() => {
                let Some(frame) = frame else {
                    break;
                };
                match frame {
                    Ok(Message::Close(_)) => break,
                    Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {
                        if let (Some(sleep), Some(period)) =
                            (idle_sleep.as_mut(), pc_idle_timeout)
                        {
                            sleep.as_mut().reset(tokio::time::Instant::now() + period);
                        }
                        if !state.touch_room(&room_id, &connection_id).await {
                            break;
                        }
                    }
                    Ok(frame) => {
                        if let (Some(sleep), Some(period)) =
                            (idle_sleep.as_mut(), pc_idle_timeout)
                        {
                            sleep.as_mut().reset(tokio::time::Instant::now() + period);
                        }
                        if let Ok(text) = frame_text(frame) {
                            if let Err(err) = state
                                .charge_connection_ip_traffic(client_ip, text.len(), &violations)
                                .and_then(|()| {
                                    state.charge_room_daily_traffic(&room_id, text.len())
                                })
                            {
                                if let Ok(encoded) = serde_json::to_string(
                                    &RelayControlMessage::Error(err.relay_error()),
                                ) {
                                    let _ = control_tx.try_send(encoded);
                                }
                                break;
                            }
                            if !state.record_traffic_bytes(text.len()) {
                                break;
                            }
                            if !handle_pc_text(
                                &state,
                                &room_id,
                                &connection_id,
                                &control_tx,
                                text.as_str(),
                                PcSenderContext {
                                    client_ip,
                                    violations: &violations,
                                    feedback: feedback.as_ref(),
                                },
                            )
                            .await
                            {
                                break;
                            }
                        } else {
                            state.record_connection_violation(
                                client_ip,
                                &violations,
                                "ws_invalid_frame",
                            );
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    }

    state.unregister_room(&room_id, &connection_id).await;
    drop(control_tx);
    drop(outbound_tx);
    if timeout(Duration::from_millis(200), &mut writer)
        .await
        .is_err()
    {
        writer.abort();
        debug!(
            room_id = room_id.as_str(),
            "relay PC writer timed out while closing"
        );
    }
}

async fn handle_device_socket_parts(
    mut ws_sender: futures_util::stream::SplitSink<WebSocket, Message>,
    mut ws_receiver: futures_util::stream::SplitStream<WebSocket>,
    state: RelayServerState,
    room_id: RelayRoomId,
    peer_id: RelayPeerId,
    hello: RelayHandshakeHello,
    connection: ConnectionAccounting,
) {
    let ConnectionAccounting {
        client_ip,
        violations,
    } = connection;
    let (control_tx, mut control_rx) = mpsc::channel::<String>(64);
    let (outbound_tx, mut outbound_rx) = mpsc::channel::<String>(128);
    let queued_bytes = std::sync::Arc::new(AtomicUsize::new(0));
    let (connection_id, mut room_disconnect, mut device_disconnect) = match state
        .register_device(
            room_id.clone(),
            peer_id.clone(),
            control_tx.clone(),
            outbound_tx.clone(),
            queued_bytes.clone(),
        )
        .await
    {
        Ok(registered) => registered,
        Err(err) => {
            send_error_and_close(&mut ws_sender, err).await;
            return;
        }
    };
    let Some(pc_peer_id) = pc_peer_for_room(&state, &room_id).await else {
        state
            .unregister_device_with_reason(&room_id, &peer_id, &connection_id, "pc_missing")
            .await;
        return;
    };
    let supports_ws_ping = hello
        .capabilities
        .iter()
        .any(|cap| cap == RELAY_CAPABILITY_WS_PING_V1);
    let heartbeat_timeout_ms = state.config().heartbeat_timeout_ms;
    // Only send server-initiated WebSocket Ping frames to devices that
    // advertise `ws_ping_v1`: older clients treated inbound WS Ping frames as
    // `WireMessage::Closed`. Older mobile clients still refresh
    // `last_seen_at_ms` via their 15s E2EE heartbeats, while dead half-open
    // sockets are evicted once `device_idle_timeout` elapses.
    let device_ping_period = (supports_ws_ping && heartbeat_timeout_ms > 0)
        .then(|| Duration::from_millis((heartbeat_timeout_ms / 2).max(25) as u64));
    let device_idle_timeout = (heartbeat_timeout_ms > 0)
        .then(|| Duration::from_millis(heartbeat_timeout_ms.saturating_mul(2).max(50) as u64));
    let ws_write_timeout = Duration::from_secs(15);

    let (writer_done_tx, mut writer_done_rx) = oneshot::channel::<()>();
    let writer_state = state.clone();
    let mut writer_exhausted = state.subscribe_traffic_exhausted();
    let mut writer_device_disconnect = device_disconnect.clone();
    let writer_room_id = room_id.clone();
    let writer_pc_peer_id = pc_peer_id.clone();
    let writer_peer_id = peer_id.clone();
    let writer_violations = violations.clone();
    let mut writer = tokio::spawn(async move {
        let _done_signal = writer_done_tx;
        let drain_data_queue =
            |rx: &mut mpsc::Receiver<String>, queued: &std::sync::Arc<AtomicUsize>| {
                rx.close();
                while let Ok(pending) = rx.try_recv() {
                    release_queue_bytes(queued, pending.len());
                }
            };
        let mut ping_interval = device_ping_period.map(|period| {
            let mut interval =
                tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval
        });
        loop {
            tokio::select! {
                biased;
                _ = wait_until_traffic_exhausted(&mut writer_exhausted) => {
                    control_rx.close();
                    drain_data_queue(&mut outbound_rx, &queued_bytes);
                    send_peer_error_and_close(
                        &mut ws_sender,
                        writer_room_id.clone(),
                        writer_pc_peer_id.clone(),
                        writer_peer_id.clone(),
                        traffic_limit_exceeded_error(),
                    )
                    .await;
                    break;
                }
                _ = writer_device_disconnect.changed() => {
                    control_rx.close();
                    drain_data_queue(&mut outbound_rx, &queued_bytes);
                    let _ = timeout(Duration::from_millis(200), ws_sender.close()).await;
                    break;
                }
                _ = async {
                    match ping_interval.as_mut() {
                        Some(interval) => {
                            interval.tick().await;
                        }
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    if !matches!(
                        timeout(ws_write_timeout, ws_sender.send(Message::Ping(Vec::new().into()))).await,
                        Ok(Ok(()))
                    ) {
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        break;
                    }
                }
                maybe_control = control_rx.recv() => {
                    let Some(encoded) = maybe_control else {
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        break;
                    };
                    let bytes = encoded.len();
                    if let Err(err) = writer_state
                        .charge_connection_ip_traffic(client_ip, bytes, &writer_violations)
                        .and_then(|()| {
                            writer_state.charge_room_daily_traffic(&writer_room_id, bytes)
                        })
                    {
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        send_peer_error_and_close(
                            &mut ws_sender,
                            writer_room_id.clone(),
                            writer_pc_peer_id.clone(),
                            writer_peer_id.clone(),
                            err,
                        )
                        .await;
                        break;
                    }
                    if !writer_state.record_traffic_bytes(bytes) {
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        send_peer_error_and_close(
                            &mut ws_sender,
                            writer_room_id.clone(),
                            writer_pc_peer_id.clone(),
                            writer_peer_id.clone(),
                            traffic_limit_exceeded_error(),
                        )
                        .await;
                        break;
                    }
                    if !matches!(
                        timeout(ws_write_timeout, ws_sender.send(Message::Text(encoded.into()))).await,
                        Ok(Ok(()))
                    ) {
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        break;
                    }
                }
                maybe_encoded = outbound_rx.recv() => {
                    let Some(encoded) = maybe_encoded else {
                        control_rx.close();
                        break;
                    };
                    let bytes = encoded.len();
                    if let Err(err) = writer_state
                        .charge_connection_ip_traffic(client_ip, bytes, &writer_violations)
                        .and_then(|()| {
                            writer_state.charge_room_daily_traffic(&writer_room_id, bytes)
                        })
                    {
                        release_queue_bytes(&queued_bytes, bytes);
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        send_peer_error_and_close(
                            &mut ws_sender,
                            writer_room_id.clone(),
                            writer_pc_peer_id.clone(),
                            writer_peer_id.clone(),
                            err,
                        )
                        .await;
                        break;
                    }
                    if !writer_state.record_traffic_bytes(bytes) {
                        release_queue_bytes(&queued_bytes, bytes);
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        send_peer_error_and_close(
                            &mut ws_sender,
                            writer_room_id.clone(),
                            writer_pc_peer_id.clone(),
                            writer_peer_id.clone(),
                            traffic_limit_exceeded_error(),
                        )
                        .await;
                        break;
                    }
                    if !matches!(
                        timeout(ws_write_timeout, ws_sender.send(Message::Text(encoded.into()))).await,
                        Ok(Ok(()))
                    ) {
                        // The frame was reserved but never written. Release it, and
                        // release everything still queued behind it: a leaked
                        // reservation is never reclaimed and eventually pins the
                        // counter at the limit, which makes the room reject every
                        // later frame with relay_queue_limit.
                        release_queue_bytes(&queued_bytes, bytes);
                        control_rx.close();
                        drain_data_queue(&mut outbound_rx, &queued_bytes);
                        break;
                    }
                    release_queue_bytes(&queued_bytes, bytes);
                }
            }
        }
    });
    // Forward the registration as an opaque peer message; the PC owns the
    // actual pairing/session decision and returns Ready over this same route.
    let registration = RelayPeerMessage {
        room_id: room_id.clone(),
        sender_peer_id: peer_id.clone(),
        recipient_peer_id: pc_peer_id.clone(),
        message: RelayControlMessage::Hello(hello),
    };
    if state.route_peer_message(registration).await.is_err() {
        drop(control_tx);
        drop(outbound_tx);
        if timeout(Duration::from_millis(200), &mut writer)
            .await
            .is_err()
        {
            writer.abort();
        }
        state
            .unregister_device_with_reason(&room_id, &peer_id, &connection_id, "hello_route_failed")
            .await;
        return;
    }
    let mut reader_exhausted = state.subscribe_traffic_exhausted();
    let mut idle_sleep = device_idle_timeout.map(|period| Box::pin(tokio::time::sleep(period)));
    let disconnect_reason = loop {
        tokio::select! {
            biased;
            _ = wait_until_traffic_exhausted(&mut reader_exhausted) => {
                break "traffic_exhausted";
            }
            _ = room_disconnect.changed() => {
                break "room_disconnected";
            }
            _ = device_disconnect.changed() => {
                break "replaced";
            }
            _ = &mut writer_done_rx => {
                break "writer_closed";
            }
            _ = async {
                match idle_sleep.as_mut() {
                    Some(sleep) => sleep.as_mut().await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                info!(
                    room_id = room_id.as_str(),
                    peer_id = peer_id.as_str(),
                    "relay device idle timeout exceeded"
                );
                break "idle_timeout";
            }
            frame = ws_receiver.next() => {
                let Some(frame) = frame else {
                    break "stream_eof";
                };
                match frame {
                    Ok(Message::Text(text)) => {
                        if let (Some(sleep), Some(period)) =
                            (idle_sleep.as_mut(), device_idle_timeout)
                        {
                            sleep.as_mut().reset(tokio::time::Instant::now() + period);
                        }
                        if let Err(err) = state
                            .charge_connection_ip_traffic(client_ip, text.len(), &violations)
                            .and_then(|()| {
                                state.charge_room_daily_traffic(&room_id, text.len())
                            })
                        {
                            if let Ok(encoded) = serde_json::to_string(&RelayPeerMessage {
                                room_id: room_id.clone(),
                                sender_peer_id: pc_peer_for_room(&state, &room_id)
                                    .await
                                    .unwrap_or_default(),
                                recipient_peer_id: peer_id.clone(),
                                message: RelayControlMessage::Error(err.relay_error()),
                            }) {
                                let _ = control_tx.try_send(encoded);
                            }
                            break "traffic_limit";
                        }
                        if !state.record_traffic_bytes(text.len()) {
                            break "traffic_limit";
                        }
                        if let Ok(message) = serde_json::from_str::<RelayPeerMessage>(text.as_str())
                            && message.room_id == room_id
                            && message.sender_peer_id == peer_id
                        {
                            if let Err(error) = state.route_peer_message(message.clone()).await {
                                if matches!(
                                    error.code,
                                    RelayErrorCode::BandwidthLimit
                                        | RelayErrorCode::RateLimit
                                        | RelayErrorCode::QueueLimit
                                ) {
                                    state.record_connection_violation(
                                        client_ip,
                                        &violations,
                                        error.code.as_str(),
                                    );
                                }
                                warn!(
                                    code = error.code.as_str(),
                                    message = error.message,
                                    "relay device frame routing failed"
                                );
                                if let Ok(encoded) = serde_json::to_string(&RelayPeerMessage {
                                    room_id: room_id.clone(),
                                    sender_peer_id: pc_peer_for_room(&state, &room_id)
                                        .await
                                        .unwrap_or_default(),
                                    recipient_peer_id: peer_id.clone(),
                                    message: RelayControlMessage::Error(error.relay_error()),
                                }) {
                                    let _ = control_tx.try_send(encoded);
                                }
                                break "route_failed";
                            }
                        } else {
                            state.record_connection_violation(
                                client_ip,
                                &violations,
                                "ws_invalid_peer_frame",
                            );
                        }
                    }
                    Ok(Message::Binary(bytes)) => {
                        if let (Some(sleep), Some(period)) =
                            (idle_sleep.as_mut(), device_idle_timeout)
                        {
                            sleep.as_mut().reset(tokio::time::Instant::now() + period);
                        }
                        state.touch_device(&room_id, &peer_id, &connection_id).await;
                        if bytes.len() > state.config().max_body_bytes
                            || state
                                .charge_connection_ip_traffic(client_ip, bytes.len(), &violations)
                                .is_err()
                            || state
                                .charge_room_daily_traffic(&room_id, bytes.len())
                                .is_err()
                            || !state.record_traffic_bytes(bytes.len())
                        {
                            break "traffic_limit";
                        }
                    }
                    Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {
                        if let (Some(sleep), Some(period)) =
                            (idle_sleep.as_mut(), device_idle_timeout)
                        {
                            sleep.as_mut().reset(tokio::time::Instant::now() + period);
                        }
                        state.touch_device(&room_id, &peer_id, &connection_id).await;
                    }
                    Ok(Message::Close(_)) => {
                        break "close_frame";
                    }
                    Err(_) => {
                        break "ws_error";
                    }
                }
            }
        }
    };
    drop(control_tx);
    drop(outbound_tx);
    if timeout(Duration::from_millis(200), &mut writer)
        .await
        .is_err()
    {
        writer.abort();
        debug!(
            room_id = room_id.as_str(),
            "relay device writer timed out while closing"
        );
    }
    state
        .unregister_device_with_reason(&room_id, &peer_id, &connection_id, disconnect_reason)
        .await;
}

async fn pc_peer_for_room(state: &RelayServerState, room_id: &RelayRoomId) -> Option<RelayPeerId> {
    state
        .inner
        .rooms
        .lock()
        .await
        .get(room_id)
        .map(|room| room.pc_peer_id.clone())
}

/// Whose address a WebSocket connection's traffic and violations are charged
/// to, and the gate that limits those violations to one a second.
struct ConnectionAccounting {
    client_ip: Option<IpAddr>,
    violations: IntervalGate,
}

/// What `handle_pc_text` needs to account for and answer the PC's refused
/// frames.
struct PcSenderContext<'a> {
    client_ip: Option<IpAddr>,
    /// At most one violation a second for this connection.
    violations: &'a IntervalGate,
    /// At most one refusal notice a second for this connection; `None` when
    /// the PC did not advertise `RELAY_CAPABILITY_SENDER_FEEDBACK_V1`.
    feedback: Option<&'a IntervalGate>,
}

/// A refusal that a slower sender could avoid. It is the sender's frame that
/// was refused, so it is the sender (never the receiver) that is told and
/// whose address it counts against.
fn is_sender_limit(code: RelayErrorCode) -> bool {
    matches!(
        code,
        RelayErrorCode::BandwidthLimit | RelayErrorCode::RateLimit | RelayErrorCode::QueueLimit
    )
}

/// Tells the PC that the Relay refused a frame it sent to `device_peer_id`,
/// at most once per `SENDER_FEEDBACK_INTERVAL_MS`.
///
/// The notice is a peer message from that device, like `peer_not_found`,
/// because a bare `Error` frame ends a desktop's Relay connection. It goes
/// only to PCs that advertise `RELAY_CAPABILITY_SENDER_FEEDBACK_V1`: older
/// desktops answer a peer `Error` with an `InvalidFrame` error addressed to
/// the device, and a device ends its session on any `Error` frame.
fn send_pc_sender_feedback(
    state: &RelayServerState,
    room_id: &RelayRoomId,
    device_peer_id: &RelayPeerId,
    pc_peer_id: &RelayPeerId,
    control_tx: &mpsc::Sender<String>,
    feedback: &IntervalGate,
    error: &RelayServerError,
) {
    if !feedback.try_acquire(state.now_ms()) {
        return;
    }
    warn!(
        room_id = room_id.as_str(),
        recipient_peer_id = device_peer_id.as_str(),
        code = error.code.as_str(),
        retry_after_ms = error.retry_after_ms,
        "relay refused a PC frame; telling the PC"
    );
    if let Ok(encoded) = serde_json::to_string(&RelayPeerMessage {
        room_id: room_id.clone(),
        sender_peer_id: device_peer_id.clone(),
        recipient_peer_id: pc_peer_id.clone(),
        message: RelayControlMessage::Error(error.relay_error().retryable(true)),
    }) {
        let _ = control_tx.try_send(encoded);
    }
}

async fn handle_pc_text(
    state: &RelayServerState,
    room_id: &RelayRoomId,
    connection_id: &RelayConnectionId,
    control_tx: &mpsc::Sender<String>,
    text: &str,
    sender: PcSenderContext<'_>,
) -> bool {
    let client_ip = sender.client_ip;
    if let Ok(peer_message) = serde_json::from_str::<RelayPeerMessage>(text) {
        if peer_message.room_id == *room_id {
            if !state.is_pc_connection(room_id, connection_id).await {
                if let Ok(encoded) = serde_json::to_string(&RelayControlMessage::Error(
                    room_expired_error().relay_error(),
                )) {
                    let _ = control_tx.try_send(encoded);
                }
                return false;
            }
            let sender_peer_id = peer_message.sender_peer_id.clone();
            let recipient_peer_id = peer_message.recipient_peer_id.clone();
            let is_error_frame = matches!(peer_message.message, RelayControlMessage::Error(_));
            if state.is_pc_peer(room_id, &sender_peer_id).await
                && let Err(error) = state.route_peer_message(peer_message).await
            {
                if is_sender_limit(error.code) {
                    // The frame is dropped. A PC that asked is told, at most
                    // once a second, so it can slow down. The receiving
                    // device's address is never charged: a sender could
                    // otherwise get an innocent receiver's network banned.
                    state.record_connection_violation(
                        client_ip,
                        sender.violations,
                        error.code.as_str(),
                    );
                    debug!(
                        room_id = room_id.as_str(),
                        recipient_peer_id = recipient_peer_id.as_str(),
                        code = error.code.as_str(),
                        "relay PC frame refused at a limit"
                    );
                    if !is_error_frame && let Some(feedback) = sender.feedback {
                        send_pc_sender_feedback(
                            state,
                            room_id,
                            &recipient_peer_id,
                            &sender_peer_id,
                            control_tx,
                            feedback,
                            &error,
                        );
                    }
                    return true;
                }
                if error.code == RelayErrorCode::PeerNotFound {
                    if is_error_frame {
                        debug!(
                            room_id = room_id.as_str(),
                            recipient_peer_id = recipient_peer_id.as_str(),
                            "relay PC error frame dropped for absent peer"
                        );
                    } else {
                        warn!(
                            room_id = room_id.as_str(),
                            recipient_peer_id = recipient_peer_id.as_str(),
                            code = error.code.as_str(),
                            "relay PC frame routing failed"
                        );
                        if let Ok(encoded) = serde_json::to_string(&RelayPeerMessage {
                            room_id: room_id.clone(),
                            sender_peer_id: recipient_peer_id,
                            recipient_peer_id: sender_peer_id,
                            message: RelayControlMessage::Error(error.relay_error()),
                        }) {
                            let _ = control_tx.try_send(encoded);
                        }
                    }
                    return true;
                }
                warn!(code = error.code.as_str(), "relay PC frame routing failed");
                if error.code == RelayErrorCode::InvalidRoom {
                    if let Ok(encoded) = serde_json::to_string(&RelayControlMessage::Error(
                        room_expired_error().relay_error(),
                    )) {
                        let _ = control_tx.try_send(encoded);
                    }
                    return false;
                }
            }
        }
        return true;
    }
    if let Ok(bridge) = serde_json::from_str::<RelayBridgeMessage>(text) {
        state.resolve_bridge_response(bridge).await;
        return true;
    }

    let Ok(message) = serde_json::from_str::<RelayControlMessage>(text) else {
        state.record_connection_violation(client_ip, sender.violations, "ws_invalid_json");
        warn!(
            room_id = room_id.as_str(),
            "relay websocket ignored invalid JSON frame"
        );
        return true;
    };

    match message {
        RelayControlMessage::Heartbeat(heartbeat) if heartbeat.room_id == *room_id => {
            if !state.touch_room(room_id, connection_id).await {
                if let Ok(encoded) = serde_json::to_string(&RelayControlMessage::Error(
                    room_expired_error().relay_error(),
                )) {
                    let _ = control_tx.try_send(encoded);
                }
                return false;
            }
            let ack = RelayControlMessage::HeartbeatAck(RelayHeartbeatAck {
                room_id: room_id.clone(),
                peer_id: heartbeat.peer_id,
                connection_id: heartbeat
                    .connection_id
                    .or_else(|| Some(connection_id.clone())),
                sequence: heartbeat.sequence,
                acknowledged_at_ms: unix_timestamp_ms(),
            });
            if let Ok(encoded) = serde_json::to_string(&ack) {
                let _ = control_tx.try_send(encoded);
            }
        }
        RelayControlMessage::Encrypted(frame) => {
            if frame.room_id == *room_id
                && let Some(correlation_id) = frame.correlation_id.clone()
            {
                state
                    .resolve_response(
                        room_id,
                        &correlation_id,
                        RelayControlMessage::Encrypted(frame),
                    )
                    .await;
            }
        }
        RelayControlMessage::Error(error) => {
            if let Some(correlation_id) = error.correlation_id.clone() {
                state
                    .resolve_response(room_id, &correlation_id, RelayControlMessage::Error(error))
                    .await;
            }
        }
        _ => {
            debug!(
                room_id = room_id.as_str(),
                "relay websocket ignored unhandled control message"
            );
        }
    }
    true
}

async fn send_error_and_close(
    ws_sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    err: RelayServerError,
) {
    let message = RelayControlMessage::Error(err.relay_error());
    if let Ok(encoded) = serde_json::to_string(&message) {
        let _ = timeout(
            Duration::from_millis(500),
            ws_sender.send(Message::Text(encoded.into())),
        )
        .await;
    }
    let _ = timeout(
        Duration::from_millis(500),
        ws_sender.send(Message::Close(None)),
    )
    .await;
}

async fn send_peer_error_and_close(
    ws_sender: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    room_id: RelayRoomId,
    sender_peer_id: RelayPeerId,
    recipient_peer_id: RelayPeerId,
    err: RelayServerError,
) {
    let message = RelayPeerMessage {
        room_id,
        sender_peer_id,
        recipient_peer_id,
        message: RelayControlMessage::Error(err.relay_error()),
    };
    if let Ok(encoded) = serde_json::to_string(&message) {
        let _ = timeout(
            Duration::from_millis(500),
            ws_sender.send(Message::Text(encoded.into())),
        )
        .await;
    }
    let _ = timeout(
        Duration::from_millis(500),
        ws_sender.send(Message::Close(None)),
    )
    .await;
}

fn parse_registration(
    text: &str,
) -> Result<(RelayRoomId, RelayPeerId, RelayPeerRole, RelayHandshakeHello), RelayServerError> {
    match serde_json::from_str::<RelayControlMessage>(text) {
        Ok(RelayControlMessage::Hello(hello)) => {
            if hello.protocol_version != RelayProtocolVersion::foundation() {
                return Err(RelayServerError::new(
                    StatusCode::BAD_REQUEST,
                    RelayErrorCode::UnsupportedProtocol,
                    "unsupported relay protocol version",
                ));
            }
            if matches!(hello.role, RelayPeerRole::Unknown) {
                return Err(RelayServerError::new(
                    StatusCode::BAD_REQUEST,
                    RelayErrorCode::InvalidFrame,
                    "relay websocket registration role is unknown",
                ));
            }
            let role = hello.role;
            Ok((hello.room_id.clone(), hello.peer_id.clone(), role, hello))
        }
        _ => Err(RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::InvalidFrame,
            "relay websocket registration requires a hello message",
        )),
    }
}

fn parse_room_path(room_id: String) -> Result<RelayRoomId, RelayServerError> {
    RelayRoomId::parse(room_id).map_err(|_| {
        RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::InvalidRoom,
            "relay room id is invalid",
        )
    })
}

fn decode_json_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, RelayServerError> {
    body.map(|Json(value)| value).map_err(|rejection| {
        let status = if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            StatusCode::PAYLOAD_TOO_LARGE
        } else {
            StatusCode::BAD_REQUEST
        };
        RelayServerError::new(
            status,
            RelayErrorCode::InvalidFrame,
            "relay request body is invalid",
        )
    })
}

fn frame_text(frame: Message) -> Result<String, RelayServerError> {
    match frame {
        Message::Text(text) => Ok(text.to_string()),
        Message::Binary(bytes) => std::str::from_utf8(&bytes)
            .map(|text| text.to_string())
            .map_err(|_| {
                RelayServerError::new(
                    StatusCode::BAD_REQUEST,
                    RelayErrorCode::InvalidFrame,
                    "relay websocket binary frame was not valid UTF-8",
                )
            }),
        _ => Err(RelayServerError::new(
            StatusCode::BAD_REQUEST,
            RelayErrorCode::InvalidFrame,
            "relay websocket frame type is unsupported",
        )),
    }
}

fn message_matches_correlation(
    message: &RelayControlMessage,
    correlation_id: &CorrelationId,
) -> bool {
    match message {
        RelayControlMessage::Encrypted(frame) => {
            frame.correlation_id.as_ref() == Some(correlation_id)
        }
        RelayControlMessage::Error(error) => error
            .correlation_id
            .as_ref()
            .is_none_or(|inner| inner == correlation_id),
        RelayControlMessage::Ready(_) => true,
        _ => false,
    }
}

fn message_room_matches(message: &RelayControlMessage, room_id: &RelayRoomId) -> bool {
    match message {
        RelayControlMessage::Hello(hello) => &hello.room_id == room_id,
        RelayControlMessage::Ready(ready) => &ready.room_id == room_id,
        RelayControlMessage::Encrypted(frame) => &frame.room_id == room_id,
        RelayControlMessage::Heartbeat(heartbeat) => &heartbeat.room_id == room_id,
        RelayControlMessage::HeartbeatAck(ack) => &ack.room_id == room_id,
        RelayControlMessage::Error(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use tokio::net::TcpListener;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::Message as ClientMessage;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tower::ServiceExt;
    use vibex_core::{
        RelayFrameId, RelayHandshakeHello, RelayHandshakeReady, RelayHeartbeat, RelaySessionId,
    };

    #[tokio::test]
    async fn health_and_info_report_protocol_counts_and_limits() {
        let router = build_router(test_config());

        let health_response = router
            .clone()
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(health_response.status(), StatusCode::OK);
        let health: RelayHealthStatus = json_body(health_response).await;
        assert_eq!(health.status, RelayServerStatus::Ok);
        assert_eq!(health.protocol_version, RelayProtocolVersion::foundation());
        assert_eq!(health.active_rooms, 0);

        let info_response = router
            .oneshot(Request::get("/api/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(info_response.status(), StatusCode::OK);
        let info: RelayServerInfo = json_body(info_response).await;
        assert!(info.features.pc_websocket);
        assert!(info.features.http_pair_bridge);
        assert!(info.features.http_command_bridge);
        assert_eq!(info.limits.max_connections_per_room, 1);
        assert_eq!(
            info.limits.max_total_connections,
            test_config().max_total_connections
        );
        // The per-address admission limits are part of the public contract.
        assert_eq!(
            info.limits.max_connections_per_ip,
            test_config().max_connections_per_ip
        );
        assert_eq!(
            info.limits.max_room_creates_per_ip_per_window,
            test_config().max_room_creates_per_ip_per_window
        );
        assert_eq!(
            info.limits.ip_rate_limit_window_ms,
            test_config().ip_rate_limit_window_ms
        );
    }

    #[tokio::test]
    async fn unregistering_pc_room_notifies_connected_devices() {
        let state = RelayServerState::new(test_config());
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let (pc_control_sender, _) = mpsc::channel(1);
        let (pc_sender, _) = mpsc::channel(1);
        let active_devices = std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));
        let (pc_connection, _room_disconnect) = state
            .register_room(
                room_id.clone(),
                pc_peer_id,
                PcRoomChannels {
                    control_sender: pc_control_sender,
                    data_sender: pc_sender,
                    queued_bytes: std::sync::Arc::new(AtomicUsize::new(0)),
                    active_device_connections: active_devices,
                },
                None,
            )
            .await
            .unwrap();
        let (device_control_sender, _) = mpsc::channel(1);
        let (device_sender, _) = mpsc::channel(1);
        let (_, mut disconnect, _device_disconnect) = state
            .register_device(
                room_id.clone(),
                RelayPeerId::new(),
                device_control_sender,
                device_sender,
                std::sync::Arc::new(AtomicUsize::new(0)),
            )
            .await
            .unwrap();

        state.unregister_room(&room_id, &pc_connection).await;

        assert!(
            timeout(Duration::from_secs(1), disconnect.changed())
                .await
                .unwrap()
                .is_err()
        );
    }

    #[tokio::test]
    async fn priority_control_bypasses_full_pc_data_queue_and_tracks_device_connection_churn() {
        let state = RelayServerState::new(test_config());
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let device_peer_id = RelayPeerId::new();
        let (pc_control_tx, mut pc_control_rx) = mpsc::channel(4);
        let (pc_data_tx, mut pc_data_rx) = mpsc::channel(1);
        let pc_queued_bytes = std::sync::Arc::new(AtomicUsize::new(0));
        let active_devices = std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));
        let (pc_connection, _room_disconnect) = state
            .register_room(
                room_id.clone(),
                pc_peer_id.clone(),
                PcRoomChannels {
                    control_sender: pc_control_tx.clone(),
                    data_sender: pc_data_tx,
                    queued_bytes: pc_queued_bytes,
                    active_device_connections: active_devices.clone(),
                },
                None,
            )
            .await
            .unwrap();

        let (dev_ctrl_1, _) = mpsc::channel(4);
        let (dev_data_1, _) = mpsc::channel(4);
        let (dev_conn_1, _, _) = state
            .register_device(
                room_id.clone(),
                device_peer_id.clone(),
                dev_ctrl_1,
                dev_data_1,
                std::sync::Arc::new(AtomicUsize::new(0)),
            )
            .await
            .unwrap();

        // Fill the 1-slot PC data queue with an encrypted payload from device connection #1.
        let data_frame = RelayPeerMessage {
            room_id: room_id.clone(),
            sender_peer_id: device_peer_id.clone(),
            recipient_peer_id: pc_peer_id.clone(),
            message: RelayControlMessage::Encrypted(RelayEncryptedFrame {
                sender_peer_id: device_peer_id.clone(),
                recipient_peer_id: pc_peer_id.clone(),
                correlation_id: None,
                ..encrypted_frame(room_id.clone(), RelayFrameKind::Event, "Y2lwaGVy")
            }),
        };
        state.route_peer_message(data_frame.clone()).await.unwrap();
        // Second data frame is rejected while the data channel is full.
        assert_eq!(
            state.route_peer_message(data_frame).await.unwrap_err().code,
            RelayErrorCode::QueueLimit
        );

        // Even while the PC data queue is completely full, a PC HeartbeatAck and
        // a reconnecting device's Hello MUST still enqueue on the priority control channel.
        let hb_text = serde_json::to_string(&RelayControlMessage::Heartbeat(RelayHeartbeat {
            room_id: room_id.clone(),
            peer_id: pc_peer_id.clone(),
            connection_id: Some(pc_connection.clone()),
            sequence: 7,
            sent_at_ms: unix_timestamp_ms(),
        }))
        .unwrap();
        assert!(
            handle_pc_text(
                &state,
                &room_id,
                &pc_connection,
                &pc_control_tx,
                &hb_text,
                PcSenderContext {
                    client_ip: None,
                    violations: &IntervalGate::new(CONNECTION_VIOLATION_INTERVAL_MS),
                    feedback: None,
                },
            )
            .await
        );
        let ack_raw = pc_control_rx
            .try_recv()
            .expect("HeartbeatAck must bypass full PC data queue");
        assert!(matches!(
            serde_json::from_str::<RelayControlMessage>(&ack_raw).unwrap(),
            RelayControlMessage::HeartbeatAck(ack) if ack.sequence == 7
        ));

        let hello_msg = RelayPeerMessage {
            room_id: room_id.clone(),
            sender_peer_id: device_peer_id.clone(),
            recipient_peer_id: pc_peer_id.clone(),
            message: RelayControlMessage::Hello(RelayHandshakeHello {
                role: RelayPeerRole::Device,
                ..RelayHandshakeHello::new(room_id.clone(), device_peer_id.clone(), "device-public")
            }),
        };
        state.route_peer_message(hello_msg).await.unwrap();
        let hello_raw = pc_control_rx
            .try_recv()
            .expect("device Hello must bypass full PC data queue");
        assert!(matches!(
            serde_json::from_str::<RelayPeerMessage>(&hello_raw)
                .unwrap()
                .message,
            RelayControlMessage::Hello(_)
        ));

        // When the queued data frame is inspected after the device reconnects on a new
        // connection_id, its source_device no longer matches active_device_connections.
        let queued = pc_data_rx.try_recv().expect("queued data frame");
        assert_eq!(
            queued.source_device,
            Some((device_peer_id.clone(), dev_conn_1.clone()))
        );
        let (dev_ctrl_2, _) = mpsc::channel(4);
        let (dev_data_2, _) = mpsc::channel(4);
        let (dev_conn_2, _, _) = state
            .register_device(
                room_id.clone(),
                device_peer_id.clone(),
                dev_ctrl_2,
                dev_data_2,
                std::sync::Arc::new(AtomicUsize::new(0)),
            )
            .await
            .unwrap();
        assert_ne!(dev_conn_1, dev_conn_2);
        assert_eq!(
            active_devices.lock().unwrap().get(&device_peer_id),
            Some(&dev_conn_2)
        );

        state
            .unregister_device(&room_id, &device_peer_id, &dev_conn_2)
            .await;
        assert!(!active_devices.lock().unwrap().contains_key(&device_peer_id));
    }

    #[tokio::test]
    async fn websocket_connections_and_frames_use_global_hard_limits() {
        let mut config = test_config();
        config.max_total_connections = 1;
        config.max_body_bytes = 1024;
        config.max_websocket_frame_bytes = 1024;
        let router = build_router(config);
        let url = spawn_ws_server(router.clone()).await;
        let (mut first, _) = connect_async(url.clone()).await.unwrap();

        let second = connect_async(url.clone()).await;
        assert!(
            second.is_err(),
            "global websocket connection limit was bypassed"
        );

        let room_id = RelayRoomId::new();
        first
            .send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Hello(RelayHandshakeHello::new(
                    room_id.clone(),
                    RelayPeerId::new(),
                    "pc-public",
                )))
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;
        first
            .send(ClientMessage::Text("x".repeat(2048).into()))
            .await
            .unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(1), first.next())
            .await
            .expect("oversized websocket frame was not rejected");
        // Depending on the tungstenite version and where the frame-size
        // violation is observed, the peer may receive a protocol read error
        // instead of a decoded Close frame. Both are a bounded rejection; a
        // normal data frame would indicate that the hard limit was bypassed.
        assert!(matches!(
            closed,
            None | Some(Ok(ClientMessage::Close(_))) | Some(Err(_))
        ));
        wait_for_active_rooms(router, 0).await;
    }

    #[tokio::test]
    async fn websocket_frames_use_the_websocket_limit_not_the_http_body_limit() {
        let mut config = test_config();
        config.max_body_bytes = 1024;
        config.max_websocket_frame_bytes = 4096;
        let router = build_router(config);
        let url = spawn_ws_server(router.clone()).await;
        let (mut pc, _) = connect_async(url).await.unwrap();

        let room_id = RelayRoomId::new();
        let peer_id = RelayPeerId::new();
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(RelayHandshakeHello::new(
                room_id.clone(),
                peer_id.clone(),
                "pc-public",
            )))
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        // Larger than the HTTP body limit, still a legal peer frame. The PC
        // must stay registered: closing here is what made a phone reconnect
        // into an empty room while the desktop was still running.
        pc.send(ClientMessage::Text("x".repeat(2048).into()))
            .await
            .unwrap();
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Heartbeat(RelayHeartbeat {
                room_id: room_id.clone(),
                peer_id: peer_id.clone(),
                connection_id: None,
                sequence: 1,
                sent_at_ms: unix_timestamp_ms(),
            }))
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
        let ack = tokio::time::timeout(Duration::from_secs(1), pc.next())
            .await
            .expect("the PC socket was closed by a frame under the websocket limit")
            .expect("the PC socket ended while waiting for its heartbeat ack")
            .expect("the heartbeat ack frame was invalid");
        assert!(matches!(
            ack,
            ClientMessage::Text(text) if text.contains("heartbeat_ack")
        ));
        wait_for_active_rooms(router.clone(), 1).await;

        // The websocket limit still bounds the frame.
        pc.send(ClientMessage::Text("x".repeat(8192).into()))
            .await
            .unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(1), pc.next())
            .await
            .expect("oversized websocket frame was not rejected");
        assert!(matches!(
            closed,
            None | Some(Ok(ClientMessage::Close(_))) | Some(Err(_))
        ));
        wait_for_active_rooms(router, 0).await;
    }

    #[test]
    fn websocket_registration_rejects_unknown_peer_roles() {
        let hello = RelayHandshakeHello {
            role: RelayPeerRole::Unknown,
            ..RelayHandshakeHello::new(RelayRoomId::new(), RelayPeerId::new(), "public")
        };
        let error =
            parse_registration(&serde_json::to_string(&RelayControlMessage::Hello(hello)).unwrap())
                .unwrap_err();
        assert_eq!(error.code, RelayErrorCode::InvalidFrame);
    }

    #[tokio::test]
    async fn pair_request_bridges_http_to_pc_websocket_by_correlation() {
        let router = build_router(test_config());
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let (mut pc, _) = connect_async(url).await.unwrap();
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(RelayHandshakeHello::new(
                room_id.clone(),
                pc_peer_id.clone(),
                "pc-public",
            )))
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        let mobile_hello = RelayControlMessage::Hello(RelayHandshakeHello::new(
            room_id.clone(),
            RelayPeerId::new(),
            "phone-public",
        ));
        let http_task = tokio::spawn(post_pair(router, room_id.clone(), mobile_hello));

        let bridge = next_bridge_message(&mut pc).await;
        assert_eq!(bridge.room_id, room_id);
        assert!(matches!(bridge.message, RelayControlMessage::Hello(_)));

        let ready = RelayControlMessage::Ready(RelayHandshakeReady::new(
            room_id.clone(),
            RelaySessionId::new(),
            pc_peer_id,
            "pc-public",
        ));
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayBridgeMessage {
                correlation_id: bridge.correlation_id,
                room_id,
                message: ready.clone(),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();

        let response = http_task.await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let returned: RelayControlMessage = json_body(response).await;
        assert_eq!(returned, ready);
    }

    #[tokio::test]
    async fn command_request_forwards_opaque_encrypted_frame_and_response() {
        let router = build_router(test_config());
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let (mut pc, _) = connect_async(url).await.unwrap();
        register_pc(&mut pc, room_id.clone()).await;
        wait_for_active_rooms(router.clone(), 1).await;

        let request_frame =
            encrypted_frame(room_id.clone(), RelayFrameKind::Command, "ciphertext-only");
        let correlation_id = request_frame.correlation_id.clone().unwrap();
        let http_task = tokio::spawn(post_command(router, room_id.clone(), request_frame.clone()));

        let bridge = next_bridge_message(&mut pc).await;
        let RelayControlMessage::Encrypted(forwarded) = bridge.message else {
            panic!("expected encrypted bridge message");
        };
        assert_eq!(forwarded, request_frame);
        assert_eq!(forwarded.correlation_id, Some(correlation_id.clone()));
        let forwarded_json = serde_json::to_string(&forwarded).unwrap();
        assert!(!forwarded_json.contains("sample prompt body"));
        assert!(!forwarded_json.contains("secret-auth-token"));

        let response_frame = encrypted_response_frame(
            room_id.clone(),
            correlation_id.clone(),
            "response-ciphertext",
        );
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayBridgeMessage {
                correlation_id,
                room_id,
                message: RelayControlMessage::Encrypted(response_frame.clone()),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();

        let response = http_task.await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let returned: RelayControlMessage = json_body(response).await;
        assert_eq!(returned, RelayControlMessage::Encrypted(response_frame));
    }

    #[tokio::test]
    async fn rejects_missing_room_duplicate_room_invalid_correlation_and_room_mismatch() {
        let router = build_router(test_config());
        let room_id = RelayRoomId::new();

        let missing = post_command(
            router.clone(),
            room_id.clone(),
            encrypted_frame(room_id.clone(), RelayFrameKind::Command, "ciphertext"),
        )
        .await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
        let missing_error: RelayError = json_body(missing).await;
        assert_eq!(missing_error.code, RelayErrorCode::InvalidRoom);

        let url = spawn_ws_server(router.clone()).await;
        let (mut pc, _) = connect_async(url.clone()).await.unwrap();
        register_pc(&mut pc, room_id.clone()).await;
        wait_for_active_rooms(router.clone(), 1).await;
        let (mut duplicate, _) = connect_async(url).await.unwrap();
        duplicate
            .send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Hello(RelayHandshakeHello::new(
                    room_id.clone(),
                    RelayPeerId::new(),
                    "duplicate-public",
                )))
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();
        let duplicate_error: RelayControlMessage = serde_json::from_str(
            duplicate
                .next()
                .await
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        assert!(matches!(duplicate_error, RelayControlMessage::Error(_)));

        let mut no_correlation =
            encrypted_frame(room_id.clone(), RelayFrameKind::Command, "ciphertext");
        no_correlation.correlation_id = None;
        let missing_correlation =
            post_command(router.clone(), room_id.clone(), no_correlation).await;
        assert_eq!(missing_correlation.status(), StatusCode::BAD_REQUEST);
        let error: RelayError = json_body(missing_correlation).await;
        assert_eq!(error.code, RelayErrorCode::InvalidCorrelation);

        let wrong_room_frame =
            encrypted_frame(RelayRoomId::new(), RelayFrameKind::Command, "ciphertext");
        let room_mismatch = post_command(router, room_id, wrong_room_frame).await;
        assert_eq!(room_mismatch.status(), StatusCode::BAD_REQUEST);
        let error: RelayError = json_body(room_mismatch).await;
        assert_eq!(error.code, RelayErrorCode::InvalidRoom);
    }

    #[tokio::test]
    async fn bridge_timeout_body_limit_pending_limit_and_rate_limit_are_structured() {
        let mut timeout_config = test_config();
        timeout_config.bridge_timeout_ms = 10;
        let timeout_router = build_router(timeout_config);
        let timeout_room = RelayRoomId::new();
        let url = spawn_ws_server(timeout_router.clone()).await;
        let (mut pc, _) = connect_async(url).await.unwrap();
        register_pc(&mut pc, timeout_room.clone()).await;
        wait_for_active_rooms(timeout_router.clone(), 1).await;
        let timeout_response = post_command(
            timeout_router,
            timeout_room.clone(),
            encrypted_frame(timeout_room, RelayFrameKind::Command, "ciphertext"),
        )
        .await;
        assert_eq!(timeout_response.status(), StatusCode::GATEWAY_TIMEOUT);

        let mut body_config = test_config();
        body_config.max_body_bytes = 8;
        let body_router = build_router(body_config);
        let body_response = body_router
            .oneshot(
                Request::post(format!(
                    "/api/rooms/{}/command",
                    RelayRoomId::new().as_str()
                ))
                .header("content-type", "application/json")
                .body(Body::from("{\"tooLarge\":true}"))
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(body_response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let body_error: RelayError = json_body(body_response).await;
        assert_eq!(body_error.code, RelayErrorCode::InvalidFrame);

        let mut pending_config = test_config();
        pending_config.max_pending_per_room = 1;
        pending_config.bridge_timeout_ms = 50;
        let pending_router = build_router(pending_config);
        let pending_room = RelayRoomId::new();
        let url = spawn_ws_server(pending_router.clone()).await;
        let (mut pc, _) = connect_async(url).await.unwrap();
        register_pc(&mut pc, pending_room.clone()).await;
        wait_for_active_rooms(pending_router.clone(), 1).await;
        let first = tokio::spawn(post_command(
            pending_router.clone(),
            pending_room.clone(),
            encrypted_frame(pending_room.clone(), RelayFrameKind::Command, "first"),
        ));
        let _ = next_bridge_message(&mut pc).await;
        let second = post_command(
            pending_router,
            pending_room.clone(),
            encrypted_frame(pending_room, RelayFrameKind::Command, "second"),
        )
        .await;
        assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);
        let second_error: RelayError = json_body(second).await;
        assert_eq!(second_error.code, RelayErrorCode::InvalidCorrelation);
        assert_eq!(first.await.unwrap().status(), StatusCode::GATEWAY_TIMEOUT);

        let mut rate_config = test_config();
        rate_config.max_requests_per_window_per_room = 1;
        rate_config.rate_limit_window_ms = 60_000;
        let rate_router = build_router(rate_config);
        let rate_room = RelayRoomId::new();
        let url = spawn_ws_server(rate_router.clone()).await;
        let (mut pc, _) = connect_async(url).await.unwrap();
        register_pc(&mut pc, rate_room.clone()).await;
        wait_for_active_rooms(rate_router.clone(), 1).await;
        let first = tokio::spawn(post_command(
            rate_router.clone(),
            rate_room.clone(),
            encrypted_frame(rate_room.clone(), RelayFrameKind::Command, "first"),
        ));
        let bridge = next_bridge_message(&mut pc).await;
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayBridgeMessage {
                correlation_id: bridge.correlation_id.clone(),
                room_id: rate_room.clone(),
                message: RelayControlMessage::Encrypted(encrypted_response_frame(
                    rate_room.clone(),
                    bridge.correlation_id,
                    "ok",
                )),
            })
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
        assert_eq!(first.await.unwrap().status(), StatusCode::OK);
        let rate_limited = post_command(
            rate_router,
            rate_room.clone(),
            encrypted_frame(rate_room, RelayFrameKind::Command, "second"),
        )
        .await;
        assert_eq!(rate_limited.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn heartbeat_acknowledges_and_stale_room_stops_accepting_requests() {
        let mut config = test_config();
        config.heartbeat_timeout_ms = 100;
        let router = build_router(config);
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let (mut pc, _) = connect_async(url).await.unwrap();
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(RelayHandshakeHello::new(
                room_id.clone(),
                pc_peer_id.clone(),
                "pc-public",
            )))
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Heartbeat(RelayHeartbeat {
                room_id: room_id.clone(),
                peer_id: pc_peer_id,
                connection_id: None,
                sequence: 7,
                sent_at_ms: unix_timestamp_ms(),
            }))
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
        let ack: RelayControlMessage = serde_json::from_str(
            pc.next()
                .await
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        assert!(matches!(ack, RelayControlMessage::HeartbeatAck(_)));

        tokio::time::sleep(Duration::from_millis(120)).await;
        let stale = post_command(
            router,
            room_id.clone(),
            encrypted_frame(room_id, RelayFrameKind::Command, "ciphertext"),
        )
        .await;
        assert_eq!(stale.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn push_registration_and_dispatch_require_provider_and_bearer_auth() {
        let disabled = build_router(test_config());
        let disabled_response = post_push_registration(
            disabled,
            None,
            RelayPushRegistration {
                installation_id: "install-a".to_string(),
                provider: RelayNotificationProviderKind::WebPush,
                provider_token: "provider-token".to_string(),
            },
        )
        .await;
        assert_eq!(disabled_response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let disabled_error: RelayError = json_body(disabled_response).await;
        assert_eq!(disabled_error.code, RelayErrorCode::PushProviderUnavailable);

        let mut config = test_config();
        let (adapter_url, mut adapter_requests) = spawn_push_adapter(StatusCode::NO_CONTENT).await;
        config.push_provider = Some(RelayNotificationProviderKind::WebPush);
        config.push_auth_token = Some("operator-token-at-least-24-bytes".to_string());
        config.push_adapter_url = Some(adapter_url);
        config.push_adapter_auth_token = Some("adapter-token-at-least-24-bytes".to_string());
        let router = build_router(config);

        let unauthorized = post_push_registration(
            router.clone(),
            None,
            RelayPushRegistration {
                installation_id: "install-a".to_string(),
                provider: RelayNotificationProviderKind::WebPush,
                provider_token: "provider-token".to_string(),
            },
        )
        .await;
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);
        let unauthorized_error: RelayError = json_body(unauthorized).await;
        assert_eq!(
            unauthorized_error.code,
            RelayErrorCode::PushAuthenticationRequired
        );

        let registered = post_push_registration(
            router.clone(),
            Some("operator-token-at-least-24-bytes"),
            RelayPushRegistration {
                installation_id: "install-a".to_string(),
                provider: RelayNotificationProviderKind::WebPush,
                provider_token: "provider-token".to_string(),
            },
        )
        .await;
        assert_eq!(registered.status(), StatusCode::OK);
        let registered_json: serde_json::Value = json_body(registered).await;
        assert_eq!(registered_json["registered"], true);
        assert_eq!(registered_json["providerConfigured"], true);
        let config_debug = format!(
            "{:?}",
            RelayServerConfig {
                push_provider: Some(RelayNotificationProviderKind::WebPush),
                push_auth_token: Some("operator-token-at-least-24-bytes".to_string()),
                push_adapter_url: Some("http://127.0.0.1:1/push".to_string()),
                push_adapter_auth_token: Some("adapter-token-at-least-24-bytes".to_string()),
                ..test_config()
            }
        );
        assert!(!config_debug.contains("operator-token-at-least-24-bytes"));
        assert!(!config_debug.contains("adapter-token-at-least-24-bytes"));
        assert!(!config_debug.contains("127.0.0.1:1"));

        let notification = RelayOpaqueNotification {
            notification_id: "notification-a".to_string(),
            installation_id: "install-a".to_string(),
            opaque_locator: "opaque-session-ref".to_string(),
            expires_at_ms: unix_timestamp_ms() + 60_000,
            ciphertext: Some("opaque-ciphertext".to_string()),
        };
        let dispatched = post_push_dispatch(
            router.clone(),
            Some("operator-token-at-least-24-bytes"),
            notification.clone(),
        )
        .await;
        assert_eq!(dispatched.status(), StatusCode::OK);
        let result: RelayPushDispatchResult = json_body(dispatched).await;
        assert!(result.accepted);
        assert!(!result.duplicate);
        let adapter_request = tokio::time::timeout(Duration::from_secs(1), adapter_requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            adapter_request.authorization,
            "Bearer adapter-token-at-least-24-bytes"
        );
        assert_eq!(
            adapter_request.request.registration.provider_token,
            "provider-token"
        );
        assert_eq!(
            adapter_request.request.notification.opaque_locator,
            "opaque-session-ref"
        );

        let second_registration = post_push_registration(
            router.clone(),
            Some("operator-token-at-least-24-bytes"),
            RelayPushRegistration {
                installation_id: "install-b".to_string(),
                provider: RelayNotificationProviderKind::WebPush,
                provider_token: "provider-token-b".to_string(),
            },
        )
        .await;
        assert_eq!(second_registration.status(), StatusCode::OK);
        let second_installation = RelayOpaqueNotification {
            installation_id: "install-b".to_string(),
            ..notification.clone()
        };
        let second_dispatch = post_push_dispatch(
            router.clone(),
            Some("operator-token-at-least-24-bytes"),
            second_installation,
        )
        .await;
        assert_eq!(second_dispatch.status(), StatusCode::OK);
        let second_dispatch: RelayPushDispatchResult = json_body(second_dispatch).await;
        assert!(second_dispatch.accepted);
        assert!(!second_dispatch.duplicate);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), adapter_requests.recv())
                .await
                .unwrap()
                .is_some()
        );

        let duplicate = post_push_dispatch(
            router,
            Some("operator-token-at-least-24-bytes"),
            notification,
        )
        .await;
        assert_eq!(duplicate.status(), StatusCode::OK);
        let duplicate: RelayPushDispatchResult = json_body(duplicate).await;
        assert!(duplicate.duplicate);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), adapter_requests.recv())
                .await
                .is_err()
        );
    }

    #[test]
    fn push_adapter_config_requires_complete_secrets_and_secure_url() {
        let mut config = test_config();
        config.push_provider = Some(RelayNotificationProviderKind::Apns);
        config.push_auth_token = Some("operator-token-at-least-24-bytes".to_string());
        config.push_adapter_auth_token = Some("adapter-token-at-least-24-bytes".to_string());
        config.push_adapter_url = Some("http://adapter.example.test/push".to_string());
        assert!(config.validate().is_err());

        config.push_adapter_url = Some("http://127.0.0.1:8080/push".to_string());
        assert!(config.validate().is_ok());
        config.push_adapter_auth_token = None;
        assert!(config.validate().is_err());

        let mut partial_without_provider = test_config();
        partial_without_provider.push_auth_token =
            Some("operator-token-at-least-24-bytes".to_string());
        assert!(partial_without_provider.validate().is_err());
    }

    #[tokio::test]
    async fn push_adapter_failure_is_retryable_and_not_deduplicated() {
        let (adapter_url, mut adapter_requests) =
            spawn_push_adapter(StatusCode::SERVICE_UNAVAILABLE).await;
        let mut config = test_config();
        config.push_provider = Some(RelayNotificationProviderKind::Fcm);
        config.push_auth_token = Some("operator-token-at-least-24-bytes".to_string());
        config.push_adapter_url = Some(adapter_url);
        config.push_adapter_auth_token = Some("adapter-token-at-least-24-bytes".to_string());
        let router = build_router(config);
        let registration = RelayPushRegistration {
            installation_id: "install-retry".to_string(),
            provider: RelayNotificationProviderKind::Fcm,
            provider_token: "provider-token-retry".to_string(),
        };
        let registered = post_push_registration(
            router.clone(),
            Some("operator-token-at-least-24-bytes"),
            registration,
        )
        .await;
        assert_eq!(registered.status(), StatusCode::OK);
        let notification = RelayOpaqueNotification {
            notification_id: "notification-retry".to_string(),
            installation_id: "install-retry".to_string(),
            opaque_locator: "opaque-retry-ref".to_string(),
            expires_at_ms: unix_timestamp_ms() + 60_000,
            ciphertext: None,
        };

        for _ in 0..2 {
            let response = post_push_dispatch(
                router.clone(),
                Some("operator-token-at-least-24-bytes"),
                notification.clone(),
            )
            .await;
            assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
            let error: RelayError = json_body(response).await;
            assert_eq!(error.code, RelayErrorCode::PushProviderUnavailable);
            assert!(error.retryable);
        }
        assert!(adapter_requests.recv().await.is_some());
        assert!(adapter_requests.recv().await.is_some());
    }

    fn test_config() -> RelayServerConfig {
        RelayServerConfig {
            bridge_timeout_ms: 250,
            heartbeat_timeout_ms: 60_000,
            max_rooms: 8,
            max_pending_per_room: 4,
            max_body_bytes: 64 * 1024,
            rate_limit_window_ms: 1000,
            max_requests_per_window_per_room: 100,
            ..RelayServerConfig::default()
        }
    }

    struct ObservedPushAdapterRequest {
        authorization: String,
        request: RelayPushAdapterRequest,
    }

    async fn spawn_push_adapter(
        response_status: StatusCode,
    ) -> (String, mpsc::Receiver<ObservedPushAdapterRequest>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (sender, receiver) = mpsc::channel(4);
        let router = Router::new().route(
            "/push",
            post(
                move |headers: HeaderMap, Json(request): Json<RelayPushAdapterRequest>| {
                    let sender = sender.clone();
                    async move {
                        let authorization = headers
                            .get(AUTHORIZATION)
                            .and_then(|value| value.to_str().ok())
                            .unwrap_or_default()
                            .to_string();
                        let _ = sender
                            .send(ObservedPushAdapterRequest {
                                authorization,
                                request,
                            })
                            .await;
                        response_status
                    }
                },
            ),
        );
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        (format!("http://{address}/push"), receiver)
    }

    async fn spawn_ws_server(router: RelayServerRouter) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        });
        format!("ws://{addr}/ws")
    }

    async fn register_pc(
        pc: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        room_id: RelayRoomId,
    ) {
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(RelayHandshakeHello::new(
                room_id,
                RelayPeerId::new(),
                "pc-public",
            )))
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
    }

    async fn health_status(router: RelayServerRouter) -> RelayHealthStatus {
        let response = router
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        json_body(response).await
    }

    async fn wait_for_active_rooms(router: RelayServerRouter, expected: usize) {
        for _ in 0..50 {
            let health = health_status(router.clone()).await;
            if health.active_rooms == expected {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("relay room registration did not reach expected count");
    }

    async fn next_bridge_message(
        pc: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) -> RelayBridgeMessage {
        let message = tokio::time::timeout(Duration::from_secs(2), pc.next())
            .await
            .expect("timed out waiting for relay bridge websocket message")
            .unwrap()
            .unwrap();
        serde_json::from_str(message.into_text().unwrap().as_ref()).unwrap()
    }

    async fn post_pair(
        router: RelayServerRouter,
        room_id: RelayRoomId,
        message: RelayControlMessage,
    ) -> axum::response::Response {
        router
            .oneshot(
                Request::post(format!("/api/rooms/{}/pair", room_id.as_str()))
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&message).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn post_command(
        router: RelayServerRouter,
        room_id: RelayRoomId,
        frame: RelayEncryptedFrame,
    ) -> axum::response::Response {
        router
            .oneshot(
                Request::post(format!("/api/rooms/{}/command", room_id.as_str()))
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&frame).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn post_push_registration(
        router: RelayServerRouter,
        token: Option<&str>,
        registration: RelayPushRegistration,
    ) -> axum::response::Response {
        let mut request =
            Request::post("/api/push/registrations").header("content-type", "application/json");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        router
            .oneshot(
                request
                    .body(Body::from(serde_json::to_vec(&registration).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn post_push_dispatch(
        router: RelayServerRouter,
        token: Option<&str>,
        notification: RelayOpaqueNotification,
    ) -> axum::response::Response {
        let mut request =
            Request::post("/api/push/dispatch").header("content-type", "application/json");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        router
            .oneshot(
                request
                    .body(Body::from(serde_json::to_vec(&notification).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn json_body<T: serde::de::DeserializeOwned>(response: axum::response::Response) -> T {
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    fn encrypted_frame(
        room_id: RelayRoomId,
        kind: RelayFrameKind,
        ciphertext: &str,
    ) -> RelayEncryptedFrame {
        RelayEncryptedFrame {
            protocol_version: RelayProtocolVersion::foundation(),
            room_id,
            session_id: RelaySessionId::new(),
            frame_id: RelayFrameId::new(),
            sender_peer_id: RelayPeerId::new(),
            recipient_peer_id: RelayPeerId::new(),
            correlation_id: Some(CorrelationId::new()),
            kind,
            nonce: "nonce-redacted-in-debug".to_string(),
            ciphertext: ciphertext.to_string(),
            counter: 1,
            created_at_ms: unix_timestamp_ms(),
        }
    }

    fn encrypted_response_frame(
        room_id: RelayRoomId,
        correlation_id: CorrelationId,
        ciphertext: &str,
    ) -> RelayEncryptedFrame {
        RelayEncryptedFrame {
            correlation_id: Some(correlation_id),
            kind: RelayFrameKind::Response,
            ciphertext: ciphertext.to_string(),
            ..encrypted_frame(room_id, RelayFrameKind::Response, ciphertext)
        }
    }

    #[test]
    fn forwarded_client_ip_prefers_the_address_the_proxy_observed() {
        // Only the immediate proxy's own entry is trustworthy, and that is the
        // right-most one whether the proxy appends or replaces.
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.9, 203.0.113.7"),
        );
        assert_eq!(
            client_ip_from_request("127.0.0.1:5000".parse().unwrap(), &headers),
            Some("203.0.113.7".parse().unwrap())
        );
        assert_eq!(
            client_ip_from_request("[::1]:5000".parse().unwrap(), &headers),
            Some("203.0.113.7".parse().unwrap())
        );

        // A direct peer keeps its own address; a header it sent is ignored so
        // it cannot claim someone else's budget.
        assert_eq!(
            client_ip_from_request("203.0.113.200:5000".parse().unwrap(), &headers),
            Some("203.0.113.200".parse().unwrap())
        );

        // Nothing to attribute means no per-address accounting, which is how
        // in-process callers and local tooling reach the relay.
        assert_eq!(
            client_ip_from_request("127.0.0.1:5000".parse().unwrap(), &HeaderMap::new()),
            None
        );

        let mut malformed = HeaderMap::new();
        malformed.insert(
            "x-forwarded-for",
            HeaderValue::from_static("not-an-address"),
        );
        assert_eq!(
            client_ip_from_request("127.0.0.1:5000".parse().unwrap(), &malformed),
            None
        );

        let mut with_port = HeaderMap::new();
        with_port.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.7:443"),
        );
        assert_eq!(
            client_ip_from_request("127.0.0.1:5000".parse().unwrap(), &with_port),
            Some("203.0.113.7".parse().unwrap())
        );

        // Multiple X-Forwarded-For headers: attacker header first, proxy header second.
        let mut multi_header = HeaderMap::new();
        multi_header.append("x-forwarded-for", HeaderValue::from_static("198.51.100.9"));
        multi_header.append("x-forwarded-for", HeaderValue::from_static("203.0.113.7"));
        assert_eq!(
            client_ip_from_request("127.0.0.1:5000".parse().unwrap(), &multi_header),
            Some("203.0.113.7".parse().unwrap())
        );

        // A malformed rightmost header must not fall back to an earlier spoofed header.
        let mut multi_header_bad_last = HeaderMap::new();
        multi_header_bad_last.append("x-forwarded-for", HeaderValue::from_static("198.51.100.9"));
        multi_header_bad_last.append(
            "x-forwarded-for",
            HeaderValue::from_static("not-an-address"),
        );
        assert_eq!(
            client_ip_from_request("127.0.0.1:5000".parse().unwrap(), &multi_header_bad_last),
            None
        );

        // Trailing empty commas are skipped to reach the rightmost non-empty entry.
        let mut trailing_commas = HeaderMap::new();
        trailing_commas.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.9, 203.0.113.7, , "),
        );
        assert_eq!(
            client_ip_from_request("127.0.0.1:5000".parse().unwrap(), &trailing_commas),
            Some("203.0.113.7".parse().unwrap())
        );

        // Bracketed IPv6 with port and without port.
        let mut ipv6_with_port = HeaderMap::new();
        ipv6_with_port.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.9, [2001:db8::1]:443"),
        );
        assert_eq!(
            client_ip_from_request("127.0.0.1:5000".parse().unwrap(), &ipv6_with_port),
            Some("2001:db8::1".parse().unwrap())
        );

        let mut bare_bracketed_ipv6 = HeaderMap::new();
        bare_bracketed_ipv6.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.9, [2001:db8::1]"),
        );
        assert_eq!(
            client_ip_from_request("127.0.0.1:5000".parse().unwrap(), &bare_bracketed_ipv6),
            Some("2001:db8::1".parse().unwrap())
        );

        let mut bracketed_ipv4 = HeaderMap::new();
        bracketed_ipv4.insert("x-forwarded-for", HeaderValue::from_static("[203.0.113.7]"));
        assert_eq!(
            client_ip_from_request("127.0.0.1:5000".parse().unwrap(), &bracketed_ipv4),
            None
        );
    }

    #[tokio::test]
    async fn per_address_connection_budget_is_released_when_the_guard_drops() {
        let mut config = test_config();
        config.max_connections_per_ip = 1;
        config.max_connection_attempts_per_ip_per_window = 10;
        let state = RelayServerState::new(config);
        let ip: IpAddr = "203.0.113.7".parse().unwrap();

        let guard = state.reserve_client_ip_connection(Some(ip)).unwrap();
        let refused = expect_refused(state.reserve_client_ip_connection(Some(ip)));
        assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(refused.code, RelayErrorCode::ConnectionLimit);

        drop(guard);
        state
            .reserve_client_ip_connection(Some(ip))
            .expect("dropping the guard must return the slot");

        // An unattributed peer is admitted without accounting.
        state.reserve_client_ip_connection(None).unwrap();
        state.reserve_client_ip_connection(None).unwrap();
    }

    #[tokio::test]
    async fn per_address_connection_attempts_are_rate_limited() {
        let mut config = test_config();
        config.max_connections_per_ip = 64;
        config.max_connection_attempts_per_ip_per_window = 2;
        config.ip_rate_limit_window_ms = 60_000;
        let state = RelayServerState::new(config);
        let ip: IpAddr = "203.0.113.7".parse().unwrap();

        let _first = state.reserve_client_ip_connection(Some(ip)).unwrap();
        let _second = state.reserve_client_ip_connection(Some(ip)).unwrap();
        let refused = expect_refused(state.reserve_client_ip_connection(Some(ip)));
        assert_eq!(refused.code, RelayErrorCode::RateLimit);
        // The refusal names the rest of the attempt window.
        assert!(
            refused
                .retry_after_ms
                .is_some_and(|ms| (1..=60_000).contains(&ms))
        );

        // The attempt window is per address.
        state
            .reserve_client_ip_connection(Some("203.0.113.8".parse().unwrap()))
            .unwrap();
    }

    #[tokio::test]
    async fn per_address_room_creation_is_rate_limited() {
        let mut config = test_config();
        config.max_room_creates_per_ip_per_window = 1;
        config.ip_rate_limit_window_ms = 60_000;
        let state = RelayServerState::new(config);
        let ip: IpAddr = "203.0.113.7".parse().unwrap();

        state.reserve_client_ip_room(Some(ip)).unwrap();
        let refused = state.reserve_client_ip_room(Some(ip)).unwrap_err();
        assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(refused.code, RelayErrorCode::RateLimit);
        assert!(
            refused
                .retry_after_ms
                .is_some_and(|ms| (1..=60_000).contains(&ms))
        );

        state
            .reserve_client_ip_room(Some("203.0.113.8".parse().unwrap()))
            .unwrap();
        state.reserve_client_ip_room(None).unwrap();
        state.reserve_client_ip_room(None).unwrap();
    }

    #[tokio::test]
    async fn address_table_cap_refuses_new_addresses_but_keeps_known_ones() {
        let mut config = test_config();
        config.max_tracked_client_ips = 1;
        config.ip_rate_limit_window_ms = 60_000;
        let state = RelayServerState::new(config);

        state
            .reserve_client_ip_connection(Some("203.0.113.7".parse().unwrap()))
            .unwrap();
        let refused = expect_refused(
            state.reserve_client_ip_connection(Some("203.0.113.8".parse().unwrap())),
        );
        assert_eq!(refused.code, RelayErrorCode::RateLimit);

        // The address already in the table keeps working.
        state
            .reserve_client_ip_connection(Some("203.0.113.7".parse().unwrap()))
            .unwrap();
    }

    /// The guard type deliberately carries no `Debug`, so tests assert the
    /// refusal by pattern rather than `unwrap_err`.
    fn expect_refused(
        result: Result<ClientIpConnectionGuard, RelayServerError>,
    ) -> RelayServerError {
        match result {
            Ok(_) => panic!("the client address should have been refused"),
            Err(error) => error,
        }
    }

    async fn connect_forwarded(
        url: &str,
        forwarded_for: &str,
    ) -> tokio_tungstenite::tungstenite::Result<(
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        axum::http::Response<Option<Vec<u8>>>,
    )> {
        let mut request = url.into_client_request().unwrap();
        request.headers_mut().insert(
            "x-forwarded-for",
            forwarded_for
                .parse()
                .expect("test address is a valid header"),
        );
        connect_async(request).await
    }

    #[tokio::test]
    async fn websocket_admission_charges_the_forwarded_address() {
        let mut config = test_config();
        config.max_connections_per_ip = 1;
        config.max_connection_attempts_per_ip_per_window = 64;
        let router = build_router(config);
        let url = spawn_ws_server(router).await;

        let (mut pc, _) = connect_forwarded(&url, "203.0.113.7").await.unwrap();
        register_pc(&mut pc, RelayRoomId::new()).await;

        let refused = connect_forwarded(&url, "203.0.113.7").await;
        assert!(
            refused.is_err(),
            "a second websocket from the same forwarded address must be refused"
        );

        // A different forwarded address still gets its own budget.
        let (mut other, _) = connect_forwarded(&url, "203.0.113.8").await.unwrap();
        register_pc(&mut other, RelayRoomId::new()).await;
    }

    #[test]
    fn traffic_limit_parser_supports_bytes_and_units_and_rejects_zero() {
        assert_eq!(parse_traffic_limit_bytes("1024").unwrap(), 1024);
        assert_eq!(parse_traffic_limit_bytes("10_000").unwrap(), 10_000);
        assert_eq!(parse_traffic_limit_bytes("5KB").unwrap(), 5_000);
        assert_eq!(parse_traffic_limit_bytes("5KiB").unwrap(), 5 * 1024);
        assert_eq!(parse_traffic_limit_bytes("2 MB").unwrap(), 2_000_000);
        assert_eq!(parse_traffic_limit_bytes("2MiB").unwrap(), 2 * 1024 * 1024);
        assert_eq!(parse_traffic_limit_bytes("100GB").unwrap(), 100_000_000_000);
        assert_eq!(
            parse_traffic_limit_bytes("100GiB").unwrap(),
            100 * 1024 * 1024 * 1024
        );
        assert_eq!(parse_traffic_limit_bytes("1TB").unwrap(), 1_000_000_000_000);
        assert!(parse_traffic_limit_bytes("0").is_err());
        assert!(parse_traffic_limit_bytes("0GB").is_err());
        assert!(parse_traffic_limit_bytes("-10").is_err());
        assert!(parse_traffic_limit_bytes("10XB").is_err());
        assert!(parse_traffic_limit_bytes("").is_err());
    }

    #[test]
    fn traffic_limit_mode_parser_supports_daily_weekly_monthly_and_total() {
        assert_eq!(
            parse_traffic_limit_mode("total").unwrap(),
            RelayTrafficLimitMode::Total
        );
        assert_eq!(
            parse_traffic_limit_mode("DAILY").unwrap(),
            RelayTrafficLimitMode::Daily
        );
        assert_eq!(
            parse_traffic_limit_mode(" weekly ").unwrap(),
            RelayTrafficLimitMode::Weekly
        );
        assert_eq!(
            parse_traffic_limit_mode("Monthly").unwrap(),
            RelayTrafficLimitMode::Monthly
        );
        assert!(parse_traffic_limit_mode("yearly").is_err());
        assert!(parse_traffic_limit_mode("").is_err());
    }

    #[test]
    fn utc_period_helpers_handle_epoch_leap_year_and_iso_week_boundaries() {
        assert_eq!(utc_year_month(0), "1970-01");
        assert_eq!(utc_year_month_day(0), "1970-01-01");
        assert_eq!(utc_iso_week(0), "1970-W01");
        // 2024-02-29T23:59:59Z -> 2024-03-01T00:00:00Z
        assert_eq!(utc_year_month(1_709_251_199_000), "2024-02");
        assert_eq!(utc_year_month_day(1_709_251_199_000), "2024-02-29");
        assert_eq!(utc_year_month(1_709_251_200_000), "2024-03");
        assert_eq!(utc_year_month_day(1_709_251_200_000), "2024-03-01");
        // 2026-12-31T23:59:59Z -> 2027-01-01T00:00:00Z
        assert_eq!(utc_year_month(1_798_761_599_000), "2026-12");
        assert_eq!(utc_year_month(1_798_761_600_000), "2027-01");
        // ISO-8601 week-year boundary checks:
        // 2019-12-30 (Monday) belongs to 2020-W01
        let ms = |y, m, d| days_from_utc_civil_date(y, m, d) * 86_400 * 1000;
        assert_eq!(utc_iso_week(ms(2019, 12, 29)), "2019-W52");
        assert_eq!(utc_iso_week(ms(2019, 12, 30)), "2020-W01");
        // 2020 has 53 ISO weeks; 2021-01-03 (Sunday) is still 2020-W53, 2021-01-04 (Monday) is 2021-W01
        assert_eq!(utc_iso_week(ms(2020, 12, 31)), "2020-W53");
        assert_eq!(utc_iso_week(ms(2021, 1, 3)), "2020-W53");
        assert_eq!(utc_iso_week(ms(2021, 1, 4)), "2021-W01");
        // Sunday -> Monday rollover in 2026
        assert_eq!(utc_iso_week(ms(2026, 11, 29)), "2026-W48");
        assert_eq!(utc_iso_week(ms(2026, 11, 30)), "2026-W49");
    }

    #[tokio::test]
    async fn traffic_quota_disabled_by_default_reports_disabled_in_info() {
        let config = RelayServerConfig::default();
        assert_eq!(config.max_traffic_bytes, None);
        let router = build_router(config);

        let info_response = router
            .oneshot(Request::get("/api/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(info_response.status(), StatusCode::OK);
        let info: RelayServerInfo = json_body(info_response).await;
        assert!(!info.traffic_quota.enabled);
        assert!(!info.traffic_quota.exceeded);
        assert_eq!(info.limits.max_traffic_bytes, None);
        assert_eq!(info.limits.traffic_limit_mode, None);
    }

    #[tokio::test]
    async fn total_traffic_quota_blocks_ws_and_http_bridge_and_persists_across_restart() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("traffic-state.json");

        let mut config = test_config();
        config.max_traffic_bytes = Some(1_000);
        config.traffic_limit_mode = RelayTrafficLimitMode::Total;
        config.traffic_state_path = Some(state_path.clone());

        let state = RelayServerState::new(config.clone());
        let router = build_router_with_state(state.clone());
        let url = spawn_ws_server(router.clone()).await;

        let (mut pc, _) = connect_async(url.clone()).await.unwrap();
        let room_id = RelayRoomId::new();
        register_pc(&mut pc, room_id.clone()).await;

        // Exhaust the remaining quota.
        assert!(!state.record_traffic_bytes(2_000));

        // Active PC socket receives a TrafficLimitExceeded error and closes.
        let frame = timeout(Duration::from_secs(2), pc.next())
            .await
            .expect("pc socket must be notified when quota is reached")
            .unwrap()
            .unwrap();
        let ClientMessage::Text(text) = frame else {
            panic!("expected error text frame before close");
        };
        let control: RelayControlMessage = serde_json::from_str(text.as_str()).unwrap();
        let RelayControlMessage::Error(error) = control else {
            panic!("expected RelayControlMessage::Error");
        };
        assert_eq!(error.code, RelayErrorCode::TrafficLimitExceeded);

        // /api/info and /health stay 200 OK and report exceeded = true.
        let info_response = router
            .clone()
            .oneshot(Request::get("/api/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(info_response.status(), StatusCode::OK);
        let info: RelayServerInfo = json_body(info_response).await;
        assert!(info.traffic_quota.enabled);
        assert_eq!(info.traffic_quota.mode, Some(RelayTrafficLimitMode::Total));
        assert_eq!(info.traffic_quota.limit_bytes, Some(1_000));
        assert!(info.traffic_quota.exceeded);
        assert_eq!(info.traffic_quota.period, None);

        // New WebSocket connections are rejected with HTTP 503.
        let ws_err = connect_async(url).await.unwrap_err();
        let tokio_tungstenite::tungstenite::Error::Http(resp) = ws_err else {
            panic!("expected HTTP rejection on /ws when quota exceeded, got {ws_err:?}");
        };
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body_bytes = resp.body().as_deref().unwrap_or_default();
        let ws_relay_error: RelayError = serde_json::from_slice(body_bytes).unwrap();
        assert_eq!(ws_relay_error.code, RelayErrorCode::TrafficLimitExceeded);

        // HTTP pair bridge is also rejected with HTTP 503 TrafficLimitExceeded.
        let pair_req = RelayControlMessage::Hello(RelayHandshakeHello::new(
            room_id.clone(),
            RelayPeerId::new(),
            "device-pub",
        ));
        let pair_response = router
            .oneshot(
                Request::post(format!("/api/rooms/{}/pair", room_id.as_str()))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::to_vec(&pair_req).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(pair_response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let pair_error: RelayError = json_body(pair_response).await;
        assert_eq!(pair_error.code, RelayErrorCode::TrafficLimitExceeded);

        // Restarting with the same state file preserves exhausted state.
        let restarted = RelayServerState::new(config);
        let restarted_status = restarted.traffic_quota_status();
        assert!(restarted_status.exceeded);
        assert!(restarted.ensure_traffic_available().is_err());
    }

    #[tokio::test]
    async fn monthly_traffic_quota_resets_automatically_on_new_utc_month() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("monthly-traffic.json");

        let mut config = test_config();
        config.max_traffic_bytes = Some(500);
        config.traffic_limit_mode = RelayTrafficLimitMode::Monthly;
        config.traffic_state_path = Some(state_path.clone());

        let state = RelayServerState::new(config);
        let initial_period = state.traffic_quota_status().period.clone().unwrap();
        assert!(!state.record_traffic_bytes(600));
        assert!(state.traffic_quota_status().exceeded);
        assert!(state.ensure_traffic_available().is_err());

        // Advance clock by 35 days into the next UTC calendar month.
        state
            .inner
            .clock_offset_ms
            .store(35 * 24 * 60 * 60 * 1000, Ordering::Release);
        let rolled = state.traffic_quota_status();
        assert!(rolled.enabled);
        assert!(!rolled.exceeded);
        assert_eq!(rolled.used_bytes, 0);
        assert_ne!(rolled.period.as_deref(), Some(initial_period.as_str()));
        assert!(state.ensure_traffic_available().is_ok());
    }

    #[test]
    fn traffic_reset_day_parser_and_monthly_billing_period_boundaries() {
        assert_eq!(parse_traffic_reset_day("1").unwrap(), 1);
        assert_eq!(parse_traffic_reset_day(" 11 ").unwrap(), 11);
        assert_eq!(parse_traffic_reset_day("31").unwrap(), 31);
        assert!(parse_traffic_reset_day("0").is_err());
        assert!(parse_traffic_reset_day("32").is_err());
        assert!(parse_traffic_reset_day("-1").is_err());
        assert!(parse_traffic_reset_day("abc").is_err());

        let ms = |y, m, d| days_from_utc_civil_date(y, m, d) * 86_400 * 1000;
        // reset_day = 1 preserves legacy YYYY-MM format.
        assert_eq!(utc_monthly_billing_period(ms(2026, 11, 30), 1), "2026-11");
        assert_eq!(utc_monthly_billing_period(ms(2026, 12, 1), 1), "2026-12");

        // reset_day = 11: Dec 1 stays in 2026-11-11 cycle; Dec 11 rolls to 2026-12-11.
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 11, 10), 11),
            "2026-10-11"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 11, 11), 11),
            "2026-11-11"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 11, 30), 11),
            "2026-11-11"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 12, 1), 11),
            "2026-11-11"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 12, 11) - 1000, 11),
            "2026-11-11"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 12, 11), 11),
            "2026-12-11"
        );
        // Cross-year rollover.
        assert_eq!(
            utc_monthly_billing_period(ms(2027, 1, 10), 11),
            "2026-12-11"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2027, 1, 11), 11),
            "2027-01-11"
        );

        // reset_day = 31 clamps cleanly on shorter months (leap and non-leap February).
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 1, 31), 31),
            "2026-01-31"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 2, 27), 31),
            "2026-01-31"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 2, 28), 31),
            "2026-02-28"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 3, 30), 31),
            "2026-02-28"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2026, 3, 31), 31),
            "2026-03-31"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2024, 2, 28), 31),
            "2024-01-31"
        );
        assert_eq!(
            utc_monthly_billing_period(ms(2024, 2, 29), 31),
            "2024-02-29"
        );
    }

    #[tokio::test]
    async fn monthly_traffic_quota_with_custom_reset_day_resets_on_billing_day() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("monthly-reset-day.json");

        let mut config = test_config();
        config.max_traffic_bytes = Some(500);
        config.traffic_limit_mode = RelayTrafficLimitMode::Monthly;
        config.traffic_reset_day = 11;
        config.traffic_state_path = Some(state_path);

        let state = RelayServerState::new(config);
        // Pin virtual clock to 2026-11-30T12:00:00Z via clock_offset_ms.
        let now_real = unix_timestamp_ms();
        let target_nov30 =
            days_from_utc_civil_date(2026, 11, 30) * 86_400 * 1000 + 12 * 3_600 * 1000;
        state
            .inner
            .clock_offset_ms
            .store(target_nov30 - now_real, Ordering::Release);

        let nov_status = state.traffic_quota_status();
        assert_eq!(nov_status.period.as_deref(), Some("2026-11-11"));
        assert!(!state.record_traffic_bytes(600));
        assert!(state.traffic_quota_status().exceeded);

        // Dec 1 is still inside the 2026-11-11 cycle: must NOT reset yet.
        let target_dec01 =
            days_from_utc_civil_date(2026, 12, 1) * 86_400 * 1000 + 12 * 3_600 * 1000;
        state
            .inner
            .clock_offset_ms
            .store(target_dec01 - now_real, Ordering::Release);
        let dec1_status = state.traffic_quota_status();
        assert_eq!(dec1_status.period.as_deref(), Some("2026-11-11"));
        assert!(dec1_status.exceeded);
        assert_eq!(dec1_status.used_bytes, 600);
        assert!(state.ensure_traffic_available().is_err());

        // Dec 11 rolls into 2026-12-11 and resets usage to 0.
        let target_dec11 = days_from_utc_civil_date(2026, 12, 11) * 86_400 * 1000 + 60 * 1000;
        state
            .inner
            .clock_offset_ms
            .store(target_dec11 - now_real, Ordering::Release);
        let dec11_status = state.traffic_quota_status();
        assert_eq!(dec11_status.period.as_deref(), Some("2026-12-11"));
        assert!(!dec11_status.exceeded);
        assert_eq!(dec11_status.used_bytes, 0);
        assert!(state.ensure_traffic_available().is_ok());

        // Info endpoint exposes traffic_reset_day = 11.
        let info = state.info();
        assert_eq!(info.limits.traffic_reset_day, Some(11));
    }

    #[tokio::test]
    async fn daily_and_weekly_traffic_quotas_reset_automatically_on_rollover() {
        let dir = tempfile::tempdir().unwrap();

        // Daily mode resets on the next UTC day.
        let mut daily_config = test_config();
        daily_config.max_traffic_bytes = Some(400);
        daily_config.traffic_limit_mode = RelayTrafficLimitMode::Daily;
        daily_config.traffic_state_path = Some(dir.path().join("daily-traffic.json"));

        let daily_state = RelayServerState::new(daily_config);
        let initial_day = daily_state.traffic_quota_status().period.clone().unwrap();
        assert_eq!(initial_day.len(), 10);
        assert!(!daily_state.record_traffic_bytes(500));
        assert!(daily_state.traffic_quota_status().exceeded);
        assert!(daily_state.ensure_traffic_available().is_err());

        daily_state
            .inner
            .clock_offset_ms
            .store(24 * 60 * 60 * 1000, Ordering::Release);
        let rolled_day = daily_state.traffic_quota_status();
        assert_eq!(rolled_day.mode, Some(RelayTrafficLimitMode::Daily));
        assert!(!rolled_day.exceeded);
        assert_eq!(rolled_day.used_bytes, 0);
        assert_ne!(rolled_day.period.as_deref(), Some(initial_day.as_str()));
        assert!(daily_state.ensure_traffic_available().is_ok());

        // Weekly mode resets on the next ISO-8601 UTC week.
        let mut weekly_config = test_config();
        weekly_config.max_traffic_bytes = Some(400);
        weekly_config.traffic_limit_mode = RelayTrafficLimitMode::Weekly;
        weekly_config.traffic_state_path = Some(dir.path().join("weekly-traffic.json"));

        let weekly_state = RelayServerState::new(weekly_config);
        let initial_week = weekly_state.traffic_quota_status().period.clone().unwrap();
        assert!(initial_week.contains("-W"));
        assert!(!weekly_state.record_traffic_bytes(500));
        assert!(weekly_state.traffic_quota_status().exceeded);
        assert!(weekly_state.ensure_traffic_available().is_err());

        weekly_state
            .inner
            .clock_offset_ms
            .store(7 * 24 * 60 * 60 * 1000, Ordering::Release);
        let rolled_week = weekly_state.traffic_quota_status();
        assert_eq!(rolled_week.mode, Some(RelayTrafficLimitMode::Weekly));
        assert!(!rolled_week.exceeded);
        assert_eq!(rolled_week.used_bytes, 0);
        assert_ne!(rolled_week.period.as_deref(), Some(initial_week.as_str()));
        assert!(weekly_state.ensure_traffic_available().is_ok());
    }

    #[tokio::test]
    async fn dual_layer_monthly_plus_daily_quota_resets_daily_while_preserving_monthly() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("dual-quota.json");

        let mut config = test_config();
        config.max_traffic_bytes = Some(1_000);
        config.traffic_limit_mode = RelayTrafficLimitMode::Monthly;
        config.max_daily_traffic_bytes = Some(300);
        config.traffic_state_path = Some(state_path);

        let state = RelayServerState::new(config.clone());
        assert!(!state.record_traffic_bytes(350));
        let status = state.traffic_quota_status();
        assert!(status.enabled);
        assert!(status.exceeded);
        assert!(status.daily_exceeded);
        assert_eq!(status.used_bytes, 350);
        assert_eq!(status.daily_used_bytes, Some(350));
        assert!(state.ensure_traffic_available().is_err());

        // Persisting and restarting retains both monthly and daily usage.
        let restarted = RelayServerState::new(config);
        let restarted_status = restarted.traffic_quota_status();
        assert!(restarted_status.exceeded);
        assert!(restarted_status.daily_exceeded);
        assert_eq!(restarted_status.used_bytes, 350);
        assert_eq!(restarted_status.daily_used_bytes, Some(350));

        // Next UTC day resets daily usage and re-opens service while keeping monthly usage.
        restarted
            .inner
            .clock_offset_ms
            .store(24 * 60 * 60 * 1000, Ordering::Release);
        let next_day = restarted.traffic_quota_status();
        assert!(!next_day.exceeded);
        assert!(!next_day.daily_exceeded);
        assert_eq!(next_day.daily_used_bytes, Some(0));
        assert!(restarted.ensure_traffic_available().is_ok());
    }

    #[test]
    fn token_bucket_allows_burst_and_caps_sustained_rate() {
        let mut bucket = TokenBucket::new(1_000, 100, 10_000);
        // Initial burst of 1_000 bytes succeeds immediately.
        assert!(bucket.consume(600, 10_000));
        assert!(bucket.consume(400, 10_000));
        // Bucket is now empty; immediate send is rejected.
        assert!(!bucket.consume(1, 10_000));
        // After 500ms at 100 B/s, 50 bytes refilled.
        assert!(!bucket.consume(51, 10_500));
        assert!(bucket.consume(50, 10_500));
        assert!(!bucket.consume(1, 10_500));
    }

    #[tokio::test]
    async fn per_ip_and_per_room_daily_quotas_isolate_abusers_without_blocking_others() {
        let mut config = test_config();
        config.max_traffic_bytes_per_ip_per_day = Some(500);
        config.max_traffic_bytes_per_room_per_day = Some(400);
        let state = RelayServerState::new(config);

        let abuser_ip: IpAddr = "198.51.100.42".parse().unwrap();
        let good_ip: IpAddr = "203.0.113.9".parse().unwrap();
        let abuser_room = RelayRoomId::new();
        let good_room = RelayRoomId::new();

        // Abuser IP hits per-IP daily quota.
        assert!(state.charge_client_ip_traffic(Some(abuser_ip), 250).is_ok());
        let err = state
            .charge_client_ip_traffic(Some(abuser_ip), 300)
            .unwrap_err();
        assert_eq!(err.code, RelayErrorCode::BandwidthLimit);
        assert!(state.ensure_client_ip_allowed(Some(abuser_ip)).is_err());

        // Good IP is completely unaffected.
        assert!(state.ensure_client_ip_allowed(Some(good_ip)).is_ok());
        assert!(state.charge_client_ip_traffic(Some(good_ip), 200).is_ok());

        // Abuser room hits per-room daily quota, while good room is unaffected.
        assert!(state.charge_room_daily_traffic(&abuser_room, 200).is_ok());
        let room_err = state
            .charge_room_daily_traffic(&abuser_room, 250)
            .unwrap_err();
        assert_eq!(room_err.code, RelayErrorCode::BandwidthLimit);
        assert!(state.charge_room_daily_traffic(&good_room, 200).is_ok());

        // Next UTC day resets both per-IP and per-room counters.
        state
            .inner
            .clock_offset_ms
            .store(24 * 60 * 60 * 1000, Ordering::Release);
        assert!(state.ensure_client_ip_allowed(Some(abuser_ip)).is_ok());
        assert!(state.charge_room_daily_traffic(&abuser_room, 100).is_ok());
    }

    #[tokio::test]
    async fn ip_penalty_box_escalates_temporary_bans_and_expires() {
        let mut config = test_config();
        config.ip_penalty_threshold = Some(3);
        config.ip_penalty_window_ms = 60_000;
        config.ip_ban_base_ms = 10_000;
        config.ip_ban_max_ms = 100_000;
        let state = RelayServerState::new(config);

        let abuser_ip: IpAddr = "198.51.100.77".parse().unwrap();
        let innocent_ip: IpAddr = "203.0.113.77".parse().unwrap();

        // Two violations do not ban yet; third triggers strike 1 (10s ban).
        state.record_client_ip_violation(Some(abuser_ip), "test_violation");
        state.record_client_ip_violation(Some(abuser_ip), "test_violation");
        assert!(state.ensure_client_ip_allowed(Some(abuser_ip)).is_ok());

        state.record_client_ip_violation(Some(abuser_ip), "test_violation");
        let err = state.ensure_client_ip_allowed(Some(abuser_ip)).unwrap_err();
        assert_eq!(err.code, RelayErrorCode::RateLimit);
        assert!(state.ensure_client_ip_allowed(Some(innocent_ip)).is_ok());

        // After 10s, first ban expires.
        state.inner.clock_offset_ms.store(10_001, Ordering::Release);
        assert!(state.ensure_client_ip_allowed(Some(abuser_ip)).is_ok());

        // Another 3 violations triggers strike 2 (6x = 60s ban).
        for _ in 0..3 {
            state.record_client_ip_violation(Some(abuser_ip), "test_violation");
        }
        assert!(state.ensure_client_ip_allowed(Some(abuser_ip)).is_err());

        // Still banned after 30s; unbanned after 61s.
        state.inner.clock_offset_ms.store(40_001, Ordering::Release);
        assert!(state.ensure_client_ip_allowed(Some(abuser_ip)).is_err());
        state.inner.clock_offset_ms.store(71_001, Ordering::Release);
        assert!(state.ensure_client_ip_allowed(Some(abuser_ip)).is_ok());
    }

    #[tokio::test]
    async fn device_reconnect_with_same_peer_id_replaces_stale_connection_even_at_capacity() {
        let mut config = test_config();
        config.max_devices_per_room = 1;
        let router = build_router(config);
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let device_peer_id = RelayPeerId::new();

        let (mut pc, _) = connect_async(&url).await.unwrap();
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(RelayHandshakeHello::new(
                room_id.clone(),
                pc_peer_id.clone(),
                "pc-public",
            )))
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        let make_device_hello = || {
            let mut hello =
                RelayHandshakeHello::new(room_id.clone(), device_peer_id.clone(), "device-public");
            hello.role = RelayPeerRole::Device;
            serde_json::to_string(&RelayControlMessage::Hello(hello)).unwrap()
        };

        // First device connection occupies the only slot in the room.
        let (mut stale_device, _) = connect_async(&url).await.unwrap();
        stale_device
            .send(ClientMessage::Text(make_device_hello().into()))
            .await
            .unwrap();
        let first_hello: RelayPeerMessage = serde_json::from_str(
            pc.next()
                .await
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        assert_eq!(first_hello.sender_peer_id, device_peer_id);

        // Leave `stale_device` open (simulating a half-open proxy socket) and
        // reconnect with the exact same `peer_id`.
        let (mut fresh_device, _) = connect_async(&url).await.unwrap();
        fresh_device
            .send(ClientMessage::Text(make_device_hello().into()))
            .await
            .unwrap();
        let second_hello: RelayPeerMessage = serde_json::from_str(
            timeout(Duration::from_secs(2), pc.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        assert_eq!(second_hello.sender_peer_id, device_peer_id);

        // The superseded socket must observe closure cleanly without
        // unregistering the replacement route.
        let closed = timeout(Duration::from_secs(2), async {
            while let Some(frame) = stale_device.next().await {
                if matches!(frame, Ok(ClientMessage::Close(_)) | Err(_)) {
                    return true;
                }
            }
            true
        })
        .await
        .unwrap();
        assert!(closed);
        drop(stale_device);
        tokio::time::sleep(Duration::from_millis(50)).await;

        // PC frames sent to `device_peer_id` must now arrive on `fresh_device`.
        let mut frame = encrypted_frame(room_id.clone(), RelayFrameKind::Command, "after-takeover");
        frame.sender_peer_id = pc_peer_id.clone();
        frame.recipient_peer_id = device_peer_id.clone();
        let reply = RelayPeerMessage {
            room_id: room_id.clone(),
            sender_peer_id: pc_peer_id.clone(),
            recipient_peer_id: device_peer_id.clone(),
            message: RelayControlMessage::Encrypted(frame),
        };
        pc.send(ClientMessage::Text(
            serde_json::to_string(&reply).unwrap().into(),
        ))
        .await
        .unwrap();
        let delivered = timeout(Duration::from_secs(2), async {
            loop {
                match fresh_device.next().await.unwrap().unwrap() {
                    ClientMessage::Text(text) => {
                        return serde_json::from_str::<RelayPeerMessage>(text.as_ref()).unwrap();
                    }
                    ClientMessage::Ping(_) | ClientMessage::Pong(_) => continue,
                    other => panic!("unexpected frame on fresh device: {other:?}"),
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(delivered.recipient_peer_id, device_peer_id);
    }

    #[tokio::test]
    async fn idle_half_open_device_socket_is_evicted_and_frees_room_slot() {
        let mut config = test_config();
        config.heartbeat_timeout_ms = 100;
        config.max_devices_per_room = 1;
        let router = build_router(config);
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();

        let (mut pc, _) = connect_async(&url).await.unwrap();
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(RelayHandshakeHello::new(
                room_id.clone(),
                pc_peer_id.clone(),
                "pc-public",
            )))
            .unwrap()
            .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        // Connect a device and then never poll it (so it never answers pings or
        // sends frames, mimicking a half-open proxy TCP connection).
        let ghost_peer_id = RelayPeerId::new();
        let (mut ghost_device, _) = connect_async(&url).await.unwrap();
        let mut ghost_hello =
            RelayHandshakeHello::new(room_id.clone(), ghost_peer_id.clone(), "ghost-public");
        ghost_hello.role = RelayPeerRole::Device;
        ghost_device
            .send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Hello(ghost_hello))
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
        let _ = timeout(Duration::from_secs(2), pc.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();

        // Keep the PC room alive while the ghost device exceeds the idle
        // timeout (2 * 100ms = 200ms).
        for seq in 1..=6u64 {
            tokio::time::sleep(Duration::from_millis(55)).await;
            pc.send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Heartbeat(RelayHeartbeat {
                    room_id: room_id.clone(),
                    peer_id: pc_peer_id.clone(),
                    connection_id: None,
                    sequence: seq,
                    sent_at_ms: unix_timestamp_ms(),
                }))
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();
            let _ = timeout(Duration::from_secs(1), pc.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
        }

        // Now a brand-new peer ID must be able to claim the single device slot
        // even though `ghost_device` has still not been dropped locally.
        let replacement_peer_id = RelayPeerId::new();
        let (mut replacement_device, _) = connect_async(&url).await.unwrap();
        let mut replacement_hello = RelayHandshakeHello::new(
            room_id.clone(),
            replacement_peer_id.clone(),
            "replacement-public",
        );
        replacement_hello.role = RelayPeerRole::Device;
        replacement_device
            .send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Hello(replacement_hello))
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
        let received: RelayPeerMessage = serde_json::from_str(
            timeout(Duration::from_secs(2), pc.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        assert_eq!(received.sender_peer_id, replacement_peer_id);
        drop(ghost_device);
    }

    #[tokio::test]
    async fn ws_ping_is_only_sent_to_devices_advertising_ws_ping_v1() {
        let mut config = test_config();
        config.heartbeat_timeout_ms = 120;
        let router = build_router(config);
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();

        let (mut pc, _) = connect_async(&url).await.unwrap();
        let mut pc_hello = RelayHandshakeHello::new(room_id.clone(), pc_peer_id.clone(), "pc-pub");
        pc_hello.role = RelayPeerRole::Pc;
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(pc_hello))
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        // Legacy device without `ws_ping_v1` must not receive server WS Ping frames.
        let (mut legacy_device, _) = connect_async(&url).await.unwrap();
        let mut legacy_hello =
            RelayHandshakeHello::new(room_id.clone(), RelayPeerId::new(), "legacy-pub");
        legacy_hello.role = RelayPeerRole::Device;
        legacy_device
            .send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Hello(legacy_hello))
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
        let _ = timeout(Duration::from_secs(2), pc.next()).await.unwrap();

        // Modern device advertising `ws_ping_v1` must receive server WS Ping frames.
        let (mut modern_device, _) = connect_async(&url).await.unwrap();
        let mut modern_hello =
            RelayHandshakeHello::new(room_id.clone(), RelayPeerId::new(), "modern-pub");
        modern_hello.role = RelayPeerRole::Device;
        modern_hello.capabilities = vec![RELAY_CAPABILITY_WS_PING_V1.to_string()];
        modern_device
            .send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Hello(modern_hello))
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
        let _ = timeout(Duration::from_secs(2), pc.next()).await.unwrap();

        let modern_msg = timeout(Duration::from_secs(2), modern_device.next())
            .await
            .expect("modern device should receive a server WS Ping")
            .unwrap()
            .unwrap();
        assert!(
            matches!(modern_msg, ClientMessage::Ping(_)),
            "expected WS Ping on modern device, got {modern_msg:?}"
        );

        let legacy_wait = timeout(Duration::from_millis(140), legacy_device.next()).await;
        assert!(
            legacy_wait.is_err(),
            "legacy device without ws_ping_v1 should not receive unsolicited WS Ping frames, got {legacy_wait:?}"
        );
    }

    #[tokio::test]
    async fn active_heartbeating_room_survives_past_room_ttl_ms() {
        let mut config = test_config();
        config.room_ttl_ms = 120;
        config.heartbeat_timeout_ms = 200;
        let router = build_router(config);
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();

        let (mut pc, _) = connect_async(&url).await.unwrap();
        let mut pc_hello = RelayHandshakeHello::new(room_id.clone(), pc_peer_id.clone(), "pc-pub");
        pc_hello.role = RelayPeerRole::Pc;
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(pc_hello))
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        // Keep heartbeating well beyond `room_ttl_ms` (5 * 45ms = 225ms > 120ms)
        // while triggering `prune_locked` via `/health` on every tick.
        for seq in 1..=5u64 {
            tokio::time::sleep(Duration::from_millis(45)).await;
            pc.send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Heartbeat(RelayHeartbeat {
                    room_id: room_id.clone(),
                    peer_id: pc_peer_id.clone(),
                    connection_id: None,
                    sequence: seq,
                    sent_at_ms: unix_timestamp_ms(),
                }))
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();
            let ack_text = timeout(Duration::from_secs(2), pc.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap();
            let ack: RelayControlMessage = serde_json::from_str(ack_text.as_ref()).unwrap();
            assert!(matches!(ack, RelayControlMessage::HeartbeatAck(_)));

            let health = health_status(router.clone()).await;
            assert_eq!(health.active_rooms, 1, "room must stay alive on beat {seq}");
        }

        // A mobile device connecting after `room_ttl_ms` must still find the room.
        let device_peer_id = RelayPeerId::new();
        let (mut device, _) = connect_async(&url).await.unwrap();
        let mut device_hello =
            RelayHandshakeHello::new(room_id.clone(), device_peer_id.clone(), "device-pub");
        device_hello.role = RelayPeerRole::Device;
        device
            .send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Hello(device_hello))
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
        let forwarded: RelayPeerMessage = serde_json::from_str(
            timeout(Duration::from_secs(2), pc.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap()
                .as_ref(),
        )
        .unwrap();
        assert_eq!(forwarded.sender_peer_id, device_peer_id);
    }

    #[tokio::test]
    async fn expired_room_disconnects_pc_with_invalid_room_and_frees_connection() {
        let mut config = test_config();
        config.heartbeat_timeout_ms = 80;
        let router = build_router(config);
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();

        let (mut pc, _) = connect_async(&url).await.unwrap();
        let mut pc_hello = RelayHandshakeHello::new(room_id.clone(), pc_peer_id.clone(), "pc-pub");
        pc_hello.role = RelayPeerRole::Pc;
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(pc_hello))
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        tokio::time::sleep(Duration::from_millis(110)).await;
        let health = health_status(router.clone()).await;
        assert_eq!(health.active_rooms, 0);

        let frame = timeout(Duration::from_secs(2), pc.next())
            .await
            .expect("expired PC socket should receive an error frame")
            .unwrap()
            .unwrap();
        let control: RelayControlMessage =
            serde_json::from_str(frame.into_text().unwrap().as_ref()).unwrap();
        match control {
            RelayControlMessage::Error(err) => {
                assert_eq!(err.code, RelayErrorCode::InvalidRoom);
            }
            other => panic!("expected InvalidRoom error on expiry, got {other:?}"),
        }

        // Socket must close immediately after the error frame so no zombie
        // connection leaks in `active_connections`.
        let next_frame = timeout(Duration::from_secs(2), pc.next())
            .await
            .expect("expired PC socket should close");
        assert!(
            matches!(next_frame, None | Some(Ok(ClientMessage::Close(_)))),
            "expected close after expiry error, got {next_frame:?}"
        );
        drop(pc);

        timeout(Duration::from_secs(2), async {
            loop {
                if health_status(router.clone()).await.active_connections == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("expired PC socket should release its active connection guard");
    }

    #[tokio::test]
    async fn idle_half_open_pc_socket_is_evicted_without_external_prune() {
        let mut config = test_config();
        config.heartbeat_timeout_ms = 60;
        let router = build_router(config);
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();

        let (mut pc, _) = connect_async(&url).await.unwrap();
        let mut pc_hello = RelayHandshakeHello::new(room_id.clone(), pc_peer_id.clone(), "pc-pub");
        pc_hello.role = RelayPeerRole::Pc;
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(pc_hello))
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        // Do not call `/health` or send any frames; the PC socket's own idle
        // timeout (3 * 60ms = 180ms) must close the socket and unregister the room.
        let closed = timeout(Duration::from_secs(2), pc.next())
            .await
            .expect("idle PC socket should close on pc_idle_timeout");
        assert!(
            matches!(closed, None | Some(Ok(ClientMessage::Close(_)))),
            "expected close on idle timeout, got {closed:?}"
        );
        drop(pc);

        timeout(Duration::from_secs(2), async {
            loop {
                let status = health_status(router.clone()).await;
                if status.active_rooms == 0 && status.active_connections == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("idle PC socket should unregister room and release connection guard");
    }

    #[test]
    fn parse_env_bool_accepts_common_spellings_and_rejects_invalid() {
        for truthy in ["true", "TRUE", "1", "yes", "on", "  True  "] {
            assert!(
                parse_env_bool(truthy, "VIBEX_RELAY_ALLOW_PHONE_LIVE_PREVIEW").unwrap(),
                "expected truthy for {truthy:?}"
            );
        }
        for falsy in ["false", "FALSE", "0", "no", "off", "  False  "] {
            assert!(
                !parse_env_bool(falsy, "VIBEX_RELAY_ALLOW_PHONE_LIVE_PREVIEW").unwrap(),
                "expected falsy for {falsy:?}"
            );
        }
        assert!(parse_env_bool("maybe", "VIBEX_RELAY_ALLOW_PHONE_LIVE_PREVIEW").is_err());
    }

    #[tokio::test]
    async fn api_info_reports_phone_live_preview_feature_policy() {
        let default_router = build_router(test_config());
        let response = default_router
            .oneshot(Request::get("/api/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let default_info: RelayServerInfo = json_body(response).await;
        assert!(default_info.features.phone_live_preview);

        let mut restricted = test_config();
        restricted.allow_phone_live_preview = false;
        let restricted_router = build_router(restricted);
        let response = restricted_router
            .oneshot(Request::get("/api/info").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let restricted_info: RelayServerInfo = json_body(response).await;
        assert!(!restricted_info.features.phone_live_preview);
    }

    #[tokio::test]
    async fn device_disconnect_notifies_pc_with_peer_not_found() {
        let router = build_router(test_config());
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let device_peer_id = RelayPeerId::new();

        let (mut pc, _) = connect_async(&url).await.unwrap();
        let mut pc_hello = RelayHandshakeHello::new(room_id.clone(), pc_peer_id.clone(), "pc-pub");
        pc_hello.role = RelayPeerRole::Pc;
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(pc_hello))
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        let (mut device, _) = connect_async(&url).await.unwrap();
        let mut device_hello =
            RelayHandshakeHello::new(room_id.clone(), device_peer_id.clone(), "device-pub");
        device_hello.role = RelayPeerRole::Device;
        device
            .send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Hello(device_hello))
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();

        let hello_frame = timeout(Duration::from_secs(2), pc.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let ClientMessage::Text(hello_text) = hello_frame else {
            panic!("expected text frame for device hello");
        };
        let hello_peer: RelayPeerMessage = serde_json::from_str(&hello_text).unwrap();
        assert_eq!(hello_peer.sender_peer_id, device_peer_id);
        assert!(matches!(hello_peer.message, RelayControlMessage::Hello(_)));

        // Close the device socket; Relay must immediately inform PC with PeerNotFound.
        let _ = device.close(None).await;
        drop(device);

        let disconnect_frame = timeout(Duration::from_secs(2), pc.next())
            .await
            .expect("PC should immediately receive PeerNotFound when device disconnects")
            .unwrap()
            .unwrap();
        let ClientMessage::Text(disconnect_text) = disconnect_frame else {
            panic!("expected text frame for disconnect notification");
        };
        let disconnect_peer: RelayPeerMessage = serde_json::from_str(&disconnect_text).unwrap();
        assert_eq!(disconnect_peer.room_id, room_id);
        assert_eq!(disconnect_peer.sender_peer_id, device_peer_id);
        assert_eq!(disconnect_peer.recipient_peer_id, pc_peer_id);
        match disconnect_peer.message {
            RelayControlMessage::Error(error) => {
                assert_eq!(error.code, RelayErrorCode::PeerNotFound);
                assert!(error.retryable);
            }
            other => panic!("expected PeerNotFound error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn pc_routing_to_absent_peer_returns_peer_not_found_except_for_error_frames() {
        let router = build_router(test_config());
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let absent_device_peer_id = RelayPeerId::new();

        let (mut pc, _) = connect_async(&url).await.unwrap();
        let mut pc_hello = RelayHandshakeHello::new(room_id.clone(), pc_peer_id.clone(), "pc-pub");
        pc_hello.role = RelayPeerRole::Pc;
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(pc_hello))
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        // Sending a regular peer message to an offline device must return PeerNotFound.
        let regular_msg = RelayPeerMessage {
            room_id: room_id.clone(),
            sender_peer_id: pc_peer_id.clone(),
            recipient_peer_id: absent_device_peer_id.clone(),
            message: RelayControlMessage::Hello(RelayHandshakeHello::new(
                room_id.clone(),
                pc_peer_id.clone(),
                "pc-pub",
            )),
        };
        pc.send(ClientMessage::Text(
            serde_json::to_string(&regular_msg).unwrap().into(),
        ))
        .await
        .unwrap();

        let reply_frame = timeout(Duration::from_secs(2), pc.next())
            .await
            .expect("PC should receive PeerNotFound reply")
            .unwrap()
            .unwrap();
        let ClientMessage::Text(reply_text) = reply_frame else {
            panic!("expected text frame for PeerNotFound reply");
        };
        let reply: RelayPeerMessage = serde_json::from_str(&reply_text).unwrap();
        assert_eq!(reply.sender_peer_id, absent_device_peer_id);
        assert_eq!(reply.recipient_peer_id, pc_peer_id);
        assert!(matches!(
            reply.message,
            RelayControlMessage::Error(ref err) if err.code == RelayErrorCode::PeerNotFound
        ));

        // Sending an Error frame to an offline device must NOT echo another PeerNotFound
        // (protects legacy PC clients that echo InvalidFrame on PeerNotFound from looping).
        let error_msg = RelayPeerMessage {
            room_id: room_id.clone(),
            sender_peer_id: pc_peer_id.clone(),
            recipient_peer_id: absent_device_peer_id,
            message: RelayControlMessage::Error(RelayError::new(
                RelayErrorCode::InvalidFrame,
                "legacy echo",
            )),
        };
        pc.send(ClientMessage::Text(
            serde_json::to_string(&error_msg).unwrap().into(),
        ))
        .await
        .unwrap();

        let unexpected = timeout(Duration::from_millis(150), pc.next()).await;
        assert!(
            unexpected.is_err(),
            "Relay must not reply to PC Error frame targeting absent peer, got {unexpected:?}"
        );
    }

    fn penalty_count(state: &RelayServerState, ip: IpAddr) -> usize {
        state
            .client_ip_limits()
            .entries
            .get(&ip)
            .map_or(0, |entry| entry.penalty_window.count)
    }

    async fn next_text(
        socket: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        wait: Duration,
    ) -> Option<String> {
        match timeout(wait, socket.next()).await {
            Ok(Some(Ok(ClientMessage::Text(text)))) => Some(text.to_string()),
            _ => None,
        }
    }

    #[test]
    fn interval_gate_lets_one_event_through_per_interval() {
        let gate = IntervalGate::new(1_000);
        let shared = gate.clone();
        assert!(gate.try_acquire(10_000));
        assert!(!shared.try_acquire(10_000), "clones share one budget");
        assert!(!gate.try_acquire(10_999));
        assert!(shared.try_acquire(11_000));
        assert!(!gate.try_acquire(11_500));
    }

    /// A room's daily allowance is spent by every peer in it. Refusing the
    /// PC's hello once it is used up must not count against the PC's
    /// address, or a desktop that retries talks its whole network into a ban.
    #[tokio::test]
    async fn room_daily_allowance_refusals_are_not_address_violations() {
        let mut config = test_config();
        config.max_traffic_bytes_per_room_per_day = Some(1);
        config.ip_penalty_threshold = Some(2);
        config.max_connection_attempts_per_ip_per_window = 64;
        let state = RelayServerState::new(config);
        let url = spawn_ws_server(build_router_with_state(state.clone())).await;
        let room_id = RelayRoomId::new();
        let desktop_ip = "203.0.113.30";

        for attempt in 0..5 {
            let (mut pc, _) = connect_forwarded(&url, desktop_ip)
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "attempt {attempt}: a used-up room allowance banned the address: {error}"
                    )
                });
            register_pc(&mut pc, room_id.clone()).await;
            let text = next_text(&mut pc, Duration::from_secs(2))
                .await
                .expect("the hello must be refused with an Error frame");
            let RelayControlMessage::Error(error) = serde_json::from_str(&text).unwrap() else {
                panic!("expected an Error frame, got {text}");
            };
            assert_eq!(error.code, RelayErrorCode::BandwidthLimit);
            assert_eq!(
                error.refusal(),
                vibex_core::RelayRefusal::DailyAllowanceExhausted
            );
            let retry_after_ms = error.retry_after_ms.expect("the refusal names the reset");
            assert!(retry_after_ms > 0 && retry_after_ms <= UTC_DAY_MS as u64);
            assert_eq!(error.banned_until_ms, None);
        }

        let desktop_ip: IpAddr = desktop_ip.parse().unwrap();
        assert_eq!(penalty_count(&state, desktop_ip), 0);
        assert!(state.ensure_client_ip_allowed(Some(desktop_ip)).is_ok());
    }

    #[tokio::test]
    async fn ban_and_daily_allowance_429s_carry_retry_hints() {
        let mut config = test_config();
        config.ip_penalty_threshold = Some(1);
        config.ip_ban_base_ms = 600_000;
        config.max_traffic_bytes_per_room_per_day = Some(1);
        let state = RelayServerState::new(config);
        let router = build_router_with_state(state.clone());
        let url = spawn_ws_server(router.clone()).await;

        // Ban: the refused upgrade carries Retry-After and both hints.
        let banned_ip = "198.51.100.20";
        state.record_client_ip_violation(Some(banned_ip.parse().unwrap()), "test_violation");
        let Err(tokio_tungstenite::tungstenite::Error::Http(response)) =
            connect_forwarded(&url, banned_ip).await
        else {
            panic!("a banned address must be refused at the upgrade");
        };
        assert_eq!(response.status().as_u16(), 429);
        let retry_after: u64 = response
            .headers()
            .get("retry-after")
            .expect("a ban carries Retry-After")
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!((590..=600).contains(&retry_after), "{retry_after}");
        let body: RelayError = serde_json::from_slice(response.body().as_ref().unwrap()).unwrap();
        assert_eq!(body.refusal(), vibex_core::RelayRefusal::NetworkBlocked);
        let retry_after_ms = body.retry_after_ms.expect("retryAfterMs on a ban");
        assert!(
            (590_000..=600_000).contains(&retry_after_ms),
            "{retry_after_ms}"
        );
        let banned_until_ms = body.banned_until_ms.expect("bannedUntilMs on a ban");
        assert!((banned_until_ms - body.created_at_ms - retry_after_ms as i64).abs() < 1_000);

        // Address daily allowance: Retry-After and retryAfterMs name the
        // 00:00 UTC reset; no ban fields. (Running out of an address's own
        // allowance still counts as a violation, so this uses a Relay
        // without a penalty box to see the daily refusal rather than a ban.)
        let mut daily_config = test_config();
        daily_config.max_traffic_bytes_per_ip_per_day = Some(100);
        let daily_state = RelayServerState::new(daily_config);
        let daily_ip: IpAddr = "198.51.100.21".parse().unwrap();
        assert!(
            daily_state
                .charge_client_ip_traffic(Some(daily_ip), 200)
                .is_err()
        );
        let refused = daily_state
            .ensure_client_ip_allowed(Some(daily_ip))
            .unwrap_err()
            .into_response();
        assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
        let header_secs: u64 = refused.headers()[header::RETRY_AFTER]
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        let body: serde_json::Value = json_body(refused).await;
        let retry_after_ms = body["retryAfterMs"].as_u64().unwrap();
        assert!(retry_after_ms > 0 && retry_after_ms <= UTC_DAY_MS as u64);
        assert_eq!(header_secs, retry_after_ms.div_ceil(1000).max(1));
        assert!(body.get("bannedUntilMs").is_none());

        // Room daily allowance over the HTTP bridge: same hints.
        let room_id = RelayRoomId::new();
        let refused = post_pair(
            router,
            room_id.clone(),
            RelayControlMessage::Hello(RelayHandshakeHello::new(
                room_id,
                RelayPeerId::new(),
                "device-public",
            )),
        )
        .await;
        assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(refused.headers().contains_key(header::RETRY_AFTER));
        let body: RelayError = json_body(refused).await;
        assert_eq!(
            body.refusal(),
            vibex_core::RelayRefusal::DailyAllowanceExhausted
        );
        assert!(
            body.retry_after_ms
                .is_some_and(|ms| ms <= UTC_DAY_MS as u64)
        );
        assert_eq!(body.banned_until_ms, None);
    }

    /// A PC whose frames hit a full device queue is told at most once a
    /// second, and that connection's refusals count against its address at
    /// most once a second, however many frames were refused.
    #[tokio::test]
    async fn refused_pc_frames_are_reported_and_counted_at_most_once_per_second() {
        let mut config = test_config();
        // Every encrypted frame is larger than this, so each one overflows.
        config.max_queue_bytes_per_connection = 16;
        config.ip_penalty_threshold = Some(10);
        config.ip_penalty_window_ms = 60_000;
        let state = RelayServerState::new(config);
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let device_peer_id = RelayPeerId::new();
        let (pc_control_tx, mut pc_control_rx) = mpsc::channel(64);
        let (pc_data_tx, _pc_data_rx) = mpsc::channel(4);
        let (pc_connection, _room_disconnect) = state
            .register_room(
                room_id.clone(),
                pc_peer_id.clone(),
                PcRoomChannels {
                    control_sender: pc_control_tx.clone(),
                    data_sender: pc_data_tx,
                    queued_bytes: std::sync::Arc::new(AtomicUsize::new(0)),
                    active_device_connections: std::sync::Arc::new(std::sync::Mutex::new(
                        HashMap::new(),
                    )),
                },
                None,
            )
            .await
            .unwrap();
        let (device_control_tx, _device_control_rx) = mpsc::channel(4);
        let (device_data_tx, mut device_data_rx) = mpsc::channel(4);
        state
            .register_device(
                room_id.clone(),
                device_peer_id.clone(),
                device_control_tx,
                device_data_tx,
                std::sync::Arc::new(AtomicUsize::new(0)),
            )
            .await
            .unwrap();
        let frame_text = serde_json::to_string(&RelayPeerMessage {
            room_id: room_id.clone(),
            sender_peer_id: pc_peer_id.clone(),
            recipient_peer_id: device_peer_id.clone(),
            message: RelayControlMessage::Encrypted(RelayEncryptedFrame {
                sender_peer_id: pc_peer_id.clone(),
                recipient_peer_id: device_peer_id.clone(),
                ..encrypted_frame(room_id.clone(), RelayFrameKind::Event, "Y2lwaGVy")
            }),
        })
        .unwrap();
        let desktop_ip: IpAddr = "203.0.113.40".parse().unwrap();
        let violations = IntervalGate::new(CONNECTION_VIOLATION_INTERVAL_MS);
        let feedback = IntervalGate::new(SENDER_FEEDBACK_INTERVAL_MS);
        let mut notices = Vec::new();

        for second in 0..2_i64 {
            state
                .inner
                .clock_offset_ms
                .store(second * 1_001, Ordering::Release);
            for _ in 0..20 {
                assert!(
                    handle_pc_text(
                        &state,
                        &room_id,
                        &pc_connection,
                        &pc_control_tx,
                        &frame_text,
                        PcSenderContext {
                            client_ip: Some(desktop_ip),
                            violations: &violations,
                            feedback: Some(&feedback),
                        },
                    )
                    .await,
                    "a refused frame must not end the PC connection"
                );
            }
            while let Ok(raw) = pc_control_rx.try_recv() {
                notices.push(serde_json::from_str::<RelayPeerMessage>(&raw).unwrap());
            }
            assert_eq!(notices.len(), second as usize + 1, "one notice per second");
            assert_eq!(
                penalty_count(&state, desktop_ip),
                second as usize + 1,
                "one violation per connection per second"
            );
        }

        for notice in &notices {
            // Addressed from the device, so an old desktop treats it as a
            // peer error rather than a refusal of its own connection.
            assert_eq!(notice.room_id, room_id);
            assert_eq!(notice.sender_peer_id, device_peer_id);
            assert_eq!(notice.recipient_peer_id, pc_peer_id);
            let RelayControlMessage::Error(error) = &notice.message else {
                panic!("expected an Error notice, got {:?}", notice.message);
            };
            assert_eq!(error.code, RelayErrorCode::QueueLimit);
            assert_eq!(
                error.retry_after_ms,
                Some(SENDER_FEEDBACK_INTERVAL_MS as u64)
            );
            assert!(error.retryable);
        }
        assert!(
            device_data_rx.try_recv().is_err(),
            "refused frames are dropped"
        );
        assert!(state.ensure_client_ip_allowed(Some(desktop_ip)).is_ok());

        // A PC that did not advertise the capability gets no notice, but its
        // refusals are deduplicated the same way.
        let legacy_violations = IntervalGate::new(CONNECTION_VIOLATION_INTERVAL_MS);
        for _ in 0..20 {
            assert!(
                handle_pc_text(
                    &state,
                    &room_id,
                    &pc_connection,
                    &pc_control_tx,
                    &frame_text,
                    PcSenderContext {
                        client_ip: Some(desktop_ip),
                        violations: &legacy_violations,
                        feedback: None,
                    },
                )
                .await
            );
        }
        assert!(pc_control_rx.try_recv().is_err());
        assert_eq!(penalty_count(&state, desktop_ip), 3);
    }

    /// Queue overflow is charged to the connection whose frame was refused,
    /// never to the slow receiver's address. The receiver keeps its
    /// connection (backpressure only); a device whose frame overflows the
    /// PC's queue is still told `queue_limit` and disconnected, as before.
    #[tokio::test]
    async fn queue_overflow_never_charges_the_receiver_address() {
        let mut config = test_config();
        config.max_queue_bytes_per_connection = 16;
        config.ip_penalty_threshold = Some(5);
        config.ip_penalty_window_ms = 60_000;
        let state = RelayServerState::new(config);
        let router = build_router_with_state(state.clone());
        let url = spawn_ws_server(router.clone()).await;
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let device_peer_id = RelayPeerId::new();
        let desktop_ip: IpAddr = "203.0.113.50".parse().unwrap();
        let phone_ip: IpAddr = "203.0.113.60".parse().unwrap();

        let (mut pc, _) = connect_forwarded(&url, "203.0.113.50").await.unwrap();
        let mut pc_hello = RelayHandshakeHello::new(room_id.clone(), pc_peer_id.clone(), "pc-pub");
        pc_hello.role = RelayPeerRole::Pc;
        pc_hello.capabilities = vec![vibex_core::RELAY_CAPABILITY_SENDER_FEEDBACK_V1.to_string()];
        pc.send(ClientMessage::Text(
            serde_json::to_string(&RelayControlMessage::Hello(pc_hello))
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
        wait_for_active_rooms(router.clone(), 1).await;

        let (mut device, _) = connect_forwarded(&url, "203.0.113.60").await.unwrap();
        let mut device_hello =
            RelayHandshakeHello::new(room_id.clone(), device_peer_id.clone(), "device-pub");
        device_hello.role = RelayPeerRole::Device;
        device
            .send(ClientMessage::Text(
                serde_json::to_string(&RelayControlMessage::Hello(device_hello))
                    .unwrap()
                    .into(),
            ))
            .await
            .unwrap();
        let hello = next_text(&mut pc, Duration::from_secs(2))
            .await
            .expect("the device hello reaches the PC");
        assert!(matches!(
            serde_json::from_str::<RelayPeerMessage>(&hello)
                .unwrap()
                .message,
            RelayControlMessage::Hello(_)
        ));

        // PC -> device overflows the device queue.
        let to_device = RelayPeerMessage {
            room_id: room_id.clone(),
            sender_peer_id: pc_peer_id.clone(),
            recipient_peer_id: device_peer_id.clone(),
            message: RelayControlMessage::Encrypted(RelayEncryptedFrame {
                sender_peer_id: pc_peer_id.clone(),
                recipient_peer_id: device_peer_id.clone(),
                ..encrypted_frame(room_id.clone(), RelayFrameKind::Event, "Y2lwaGVy")
            }),
        };
        for _ in 0..5 {
            pc.send(ClientMessage::Text(
                serde_json::to_string(&to_device).unwrap().into(),
            ))
            .await
            .unwrap();
        }
        let notice = next_text(&mut pc, Duration::from_secs(2))
            .await
            .expect("the PC is told its frame was refused");
        let notice: RelayPeerMessage = serde_json::from_str(&notice).unwrap();
        assert_eq!(notice.sender_peer_id, device_peer_id);
        assert!(matches!(
            notice.message,
            RelayControlMessage::Error(ref error) if error.code == RelayErrorCode::QueueLimit
        ));
        assert_eq!(penalty_count(&state, desktop_ip), 1);
        assert_eq!(
            penalty_count(&state, phone_ip),
            0,
            "the receiver is never charged"
        );
        assert!(
            timeout(Duration::from_millis(150), device.next())
                .await
                .is_err(),
            "the slow receiver keeps its connection; its frames are refused upstream"
        );

        // Device -> PC overflows the PC queue: the device (the sender) is told
        // queue_limit and disconnected, as before; the PC is not charged.
        let to_pc = RelayPeerMessage {
            room_id: room_id.clone(),
            sender_peer_id: device_peer_id.clone(),
            recipient_peer_id: pc_peer_id.clone(),
            message: RelayControlMessage::Encrypted(RelayEncryptedFrame {
                sender_peer_id: device_peer_id.clone(),
                recipient_peer_id: pc_peer_id.clone(),
                ..encrypted_frame(room_id.clone(), RelayFrameKind::Command, "Y2lwaGVy")
            }),
        };
        device
            .send(ClientMessage::Text(
                serde_json::to_string(&to_pc).unwrap().into(),
            ))
            .await
            .unwrap();
        let refusal = next_text(&mut device, Duration::from_secs(2))
            .await
            .expect("the device is told its frame was refused");
        let refusal: RelayPeerMessage = serde_json::from_str(&refusal).unwrap();
        let RelayControlMessage::Error(error) = refusal.message else {
            panic!("expected a queue_limit Error");
        };
        assert_eq!(error.code, RelayErrorCode::QueueLimit);
        assert!(error.retry_after_ms.is_some());
        let closed = timeout(Duration::from_secs(2), async {
            loop {
                match device.next().await {
                    Some(Ok(ClientMessage::Close(_))) | Some(Err(_)) | None => return,
                    Some(Ok(_)) => {}
                }
            }
        })
        .await;
        assert!(
            closed.is_ok(),
            "the overflowing device connection is closed"
        );
        assert_eq!(penalty_count(&state, phone_ip), 1);
        assert_eq!(
            penalty_count(&state, desktop_ip),
            1,
            "the receiving PC is not charged"
        );
    }

    #[test]
    fn persist_traffic_snapshot_skips_stale_out_of_order_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("traffic.json");

        let mut config = test_config();
        config.max_traffic_bytes = Some(100_000_000);
        config.traffic_limit_mode = RelayTrafficLimitMode::Monthly;
        config.traffic_state_path = Some(state_path.clone());
        let state = RelayServerState::new(config);

        let snapshot = |used_bytes: u64, updated_at_ms: i64| PersistedTrafficQuotaState {
            version: 1,
            mode: RelayTrafficLimitMode::Monthly,
            period: Some("2026-12".to_string()),
            used_bytes,
            daily_period: None,
            daily_used_bytes: 0,
            updated_at_ms,
        };

        // Persist a newer snapshot first, then deliver stale and duplicate
        // sequence numbers out of order.
        state.persist_traffic_snapshot(5, &state_path, &snapshot(5_000_000, 5_000));
        state.persist_traffic_snapshot(3, &state_path, &snapshot(3_000_000, 3_000));
        state.persist_traffic_snapshot(5, &state_path, &snapshot(123, 5_001));

        let loaded = load_traffic_state(&state_path).expect("state file must contain valid JSON");
        assert_eq!(loaded.used_bytes, 5_000_000);
        assert_eq!(loaded.updated_at_ms, 5_000);

        // A strictly newer snapshot (e.g. post-rollover reset to 0) succeeds.
        state.persist_traffic_snapshot(6, &state_path, &snapshot(0, 6_000));
        let loaded = load_traffic_state(&state_path).expect("rolled state must be valid JSON");
        assert_eq!(loaded.used_bytes, 0);
        assert_eq!(loaded.updated_at_ms, 6_000);

        let entries: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["traffic.json".to_string()]);
    }

    #[test]
    fn concurrent_traffic_snapshot_persists_keep_highest_seq_0600_mode_and_no_tmp_files() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("traffic.json");

        let mut config = test_config();
        config.max_traffic_bytes = Some(100_000_000);
        config.traffic_limit_mode = RelayTrafficLimitMode::Total;
        config.traffic_state_path = Some(state_path.clone());
        let state = RelayServerState::new(config);

        const THREADS: usize = 8;
        const ROUNDS: usize = 6;
        const MAX_SEQ: u64 = (THREADS * ROUNDS) as u64;
        let barrier = std::sync::Barrier::new(THREADS);

        std::thread::scope(|scope| {
            for thread_idx in 0..THREADS {
                let state = state.clone();
                let state_path = state_path.clone();
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    for round in 0..ROUNDS {
                        // Interleave sequence numbers across threads so writes
                        // contend heavily and arrive out of order.
                        let seq = (round * THREADS + (THREADS - 1 - thread_idx) + 1) as u64;
                        let snapshot = PersistedTrafficQuotaState {
                            version: 1,
                            mode: RelayTrafficLimitMode::Total,
                            period: None,
                            used_bytes: seq * 1_024,
                            daily_period: None,
                            daily_used_bytes: 0,
                            updated_at_ms: seq as i64 * 100,
                        };
                        state.persist_traffic_snapshot(seq, &state_path, &snapshot);
                    }
                });
            }
        });

        let loaded = load_traffic_state(&state_path).expect("state file must contain valid JSON");
        assert_eq!(loaded.used_bytes, MAX_SEQ * 1_024);
        assert_eq!(loaded.updated_at_ms, MAX_SEQ as i64 * 100);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&state_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let entries: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["traffic.json".to_string()]);

        // Also verify concurrent end-to-end record_traffic_bytes flushes leave
        // valid JSON matching the final cumulative total and no temp files.
        let dir2 = tempfile::tempdir().unwrap();
        let state_path2 = dir2.path().join("traffic.json");
        let mut config2 = test_config();
        config2.max_traffic_bytes = Some(100 * TRAFFIC_PERSIST_MIN_BYTES);
        config2.traffic_limit_mode = RelayTrafficLimitMode::Total;
        config2.traffic_state_path = Some(state_path2.clone());
        let state2 = RelayServerState::new(config2);
        let barrier2 = std::sync::Barrier::new(THREADS);

        std::thread::scope(|scope| {
            for _ in 0..THREADS {
                let state = state2.clone();
                let barrier = &barrier2;
                scope.spawn(move || {
                    barrier.wait();
                    for _ in 0..3 {
                        assert!(state.record_traffic_bytes(TRAFFIC_PERSIST_MIN_BYTES as usize));
                    }
                });
            }
        });

        let loaded2 =
            load_traffic_state(&state_path2).expect("concurrent record_traffic_bytes valid JSON");
        assert_eq!(
            loaded2.used_bytes,
            (THREADS * 3) as u64 * TRAFFIC_PERSIST_MIN_BYTES
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&state_path2)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let entries2: Vec<String> = std::fs::read_dir(dir2.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries2, vec!["traffic.json".to_string()]);
    }

    #[tokio::test]
    async fn dispatch_push_cleans_up_pending_on_cancellation_allowing_retry() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let attempts = std::sync::Arc::new(AtomicUsize::new(0));
        let first_started = std::sync::Arc::new(tokio::sync::Notify::new());
        let release_first = std::sync::Arc::new(tokio::sync::Notify::new());

        let attempts_handler = std::sync::Arc::clone(&attempts);
        let first_started_handler = std::sync::Arc::clone(&first_started);
        let release_first_handler = std::sync::Arc::clone(&release_first);
        let adapter_router = Router::new().route(
            "/push",
            post(move |Json(_request): Json<RelayPushAdapterRequest>| {
                let attempts = std::sync::Arc::clone(&attempts_handler);
                let first_started = std::sync::Arc::clone(&first_started_handler);
                let release_first = std::sync::Arc::clone(&release_first_handler);
                async move {
                    let call = attempts.fetch_add(1, Ordering::SeqCst);
                    if call == 0 {
                        first_started.notify_one();
                        release_first.notified().await;
                    }
                    StatusCode::OK
                }
            }),
        );
        let adapter_task = tokio::spawn(async move {
            axum::serve(listener, adapter_router).await.unwrap();
        });

        let mut config = test_config();
        config.push_provider = Some(RelayNotificationProviderKind::Fcm);
        config.push_auth_token = Some("operator-token-at-least-24-bytes".to_string());
        config.push_adapter_url = Some(format!("http://{address}/push"));
        config.push_adapter_auth_token = Some("adapter-token-at-least-24-bytes".to_string());
        let state = RelayServerState::new(config);
        let router = build_router_with_state(state.clone());

        let registration = RelayPushRegistration {
            installation_id: "install-cancel".to_string(),
            provider: RelayNotificationProviderKind::Fcm,
            provider_token: "provider-token-cancel".to_string(),
        };
        let registered = post_push_registration(
            router.clone(),
            Some("operator-token-at-least-24-bytes"),
            registration,
        )
        .await;
        assert_eq!(registered.status(), StatusCode::OK);

        let notification = RelayOpaqueNotification {
            notification_id: "notification-cancel".to_string(),
            installation_id: "install-cancel".to_string(),
            opaque_locator: "opaque-cancel-ref".to_string(),
            expires_at_ms: unix_timestamp_ms() + 60_000,
            ciphertext: None,
        };

        let in_flight = tokio::spawn(post_push_dispatch(
            router.clone(),
            Some("operator-token-at-least-24-bytes"),
            notification.clone(),
        ));
        tokio::time::timeout(Duration::from_secs(2), first_started.notified())
            .await
            .expect("first push dispatch should reach slow adapter");
        assert_eq!(
            state.inner.push.lock().await.pending.len(),
            1,
            "dedup key should be recorded as pending while adapter call is in flight"
        );

        in_flight.abort();
        let _ = in_flight.await;
        tokio::task::yield_now().await;

        assert!(
            state.inner.push.lock().await.pending.is_empty(),
            "dropping cancelled dispatch_push future must clean up push.pending"
        );

        let retry = post_push_dispatch(
            router.clone(),
            Some("operator-token-at-least-24-bytes"),
            notification,
        )
        .await;
        assert_eq!(retry.status(), StatusCode::OK);
        let result: RelayPushDispatchResult = json_body(retry).await;
        assert!(result.accepted);
        assert!(!result.duplicate);
        assert_eq!(attempts.load(Ordering::SeqCst), 2);

        release_first.notify_waiters();
        adapter_task.abort();
    }

    #[test]
    fn charge_room_daily_traffic_enforces_hard_entry_bound_and_preserves_exhausted_rooms() {
        let mut config = test_config();
        config.max_tracked_client_ips = 3;
        config.max_traffic_bytes_per_room_per_day = Some(400);
        let state = RelayServerState::new(config);

        let exhausted_room = RelayRoomId::new();
        let mid_room = RelayRoomId::new();
        let light_heavy_room = RelayRoomId::new();

        // Exhaust one room and charge two others above limit / 4 (= 100).
        let err = state
            .charge_room_daily_traffic(&exhausted_room, 400)
            .unwrap_err();
        assert_eq!(err.code, RelayErrorCode::BandwidthLimit);
        assert!(state.charge_room_daily_traffic(&mid_room, 250).is_ok());
        assert!(
            state
                .charge_room_daily_traffic(&light_heavy_room, 120)
                .is_ok()
        );
        assert_eq!(state.room_daily_traffic().bytes_by_room.len(), 3);

        // Additional rooms consuming >= limit / 4 must never grow the table past max_tracked_client_ips.
        for _ in 0..6 {
            let next_room = RelayRoomId::new();
            assert!(state.charge_room_daily_traffic(&next_room, 150).is_ok());
            assert!(
                state.room_daily_traffic().bytes_by_room.len() <= 3,
                "room_daily_traffic exceeded hard cap"
            );
        }

        assert_eq!(state.room_daily_traffic().bytes_by_room.len(), 3);
        // The exhausted room must remain enforced ahead of non-exhausted rooms.
        assert!(
            state
                .room_daily_traffic()
                .bytes_by_room
                .contains_key(&exhausted_room),
            "exhausted room should be preserved over non-exhausted rooms"
        );
        let retry_err = state
            .charge_room_daily_traffic(&exhausted_room, 1)
            .unwrap_err();
        assert_eq!(retry_err.code, RelayErrorCode::BandwidthLimit);

        // Zero max_tracked_client_ips clamps to 1 and stays strictly bounded.
        let mut min_config = test_config();
        min_config.max_tracked_client_ips = 0;
        min_config.max_traffic_bytes_per_room_per_day = Some(400);
        let min_state = RelayServerState::new(min_config);
        for _ in 0..4 {
            let room = RelayRoomId::new();
            assert!(min_state.charge_room_daily_traffic(&room, 200).is_ok());
            assert_eq!(min_state.room_daily_traffic().bytes_by_room.len(), 1);
        }
    }

    #[test]
    fn load_traffic_state_rejects_symlinks_dirs_and_oversized_files() {
        let dir = std::env::temp_dir().join(format!(
            "vibex-relay-traffic-state-test-{}",
            RelayRoomId::new().as_str()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // Missing file silently returns None.
        let missing = dir.join("missing.json");
        assert!(load_traffic_state(&missing).is_none());

        // Valid regular state file loads cleanly.
        let valid_state = PersistedTrafficQuotaState {
            version: 1,
            mode: RelayTrafficLimitMode::Monthly,
            period: Some("2026-12".to_string()),
            used_bytes: 12345,
            daily_period: Some("2026-12-26".to_string()),
            daily_used_bytes: 678,
            updated_at_ms: 1_700_000_000_000,
        };
        let valid_path = dir.join("traffic-state.json");
        let valid_bytes = serde_json::to_vec(&valid_state).unwrap();
        std::fs::write(&valid_path, &valid_bytes).unwrap();
        let loaded = load_traffic_state(&valid_path).expect("valid state must load");
        assert_eq!(loaded.used_bytes, 12345);
        assert_eq!(loaded.daily_used_bytes, 678);

        // Oversized file exceeding 16 MiB is rejected without reading unbounded bytes.
        let oversized = dir.join("oversized.json");
        {
            let file = std::fs::File::create(&oversized).unwrap();
            file.set_len(MAX_TRAFFIC_STATE_BYTES + 1).unwrap();
        }
        assert!(load_traffic_state(&oversized).is_none());

        // Exact small bound also rejects files exceeding max_bytes.
        assert!(load_traffic_state_bounded(&valid_path, (valid_bytes.len() as u64) - 1).is_none());

        // Directory at state path is rejected.
        let dir_path = dir.join("dir-state.json");
        std::fs::create_dir(&dir_path).unwrap();
        assert!(load_traffic_state(&dir_path).is_none());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let link_path = dir.join("symlink-state.json");
            symlink(&valid_path, &link_path).unwrap();
            assert!(
                load_traffic_state(&link_path).is_none(),
                "symlinked traffic state file must be rejected"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn active_device_connections_mutex_recovers_after_poison() {
        let state = RelayServerState::new(test_config());
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let device_peer_id = RelayPeerId::new();
        let (pc_control_tx, _pc_control_rx) = mpsc::channel(4);
        let (pc_data_tx, _pc_data_rx) = mpsc::channel(4);
        let pc_queued_bytes = std::sync::Arc::new(AtomicUsize::new(0));
        let active_devices = std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));

        let _ = state
            .register_room(
                room_id.clone(),
                pc_peer_id.clone(),
                PcRoomChannels {
                    control_sender: pc_control_tx,
                    data_sender: pc_data_tx,
                    queued_bytes: pc_queued_bytes,
                    active_device_connections: active_devices.clone(),
                },
                None,
            )
            .await
            .unwrap();

        // Poison the active_device_connections mutex.
        let poison_target = active_devices.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poison_target.lock().unwrap();
            panic!("intentional active_device_connections poison");
        })
        .join();
        assert!(active_devices.is_poisoned());

        // register_device must recover from poison and record the device connection.
        let (dev_ctrl, _) = mpsc::channel(4);
        let (dev_data, _) = mpsc::channel(4);
        let (dev_conn, _, _) = state
            .register_device(
                room_id.clone(),
                device_peer_id.clone(),
                dev_ctrl,
                dev_data,
                std::sync::Arc::new(AtomicUsize::new(0)),
            )
            .await
            .unwrap();
        assert_eq!(
            active_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&device_peer_id),
            Some(&dev_conn)
        );

        // unregister_device must recover from poison and remove the device connection.
        state
            .unregister_device(&room_id, &device_peer_id, &dev_conn)
            .await;
        assert!(
            !active_devices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&device_peer_id)
        );
    }
}
