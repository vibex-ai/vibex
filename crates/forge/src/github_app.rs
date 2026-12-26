//! GitHub App JWT authentication and short-lived Installation Access Token
//! minting/caching for Repo Steward automation (`<app-slug>[bot]`).
//!
//! Private key PEMs are NEVER persisted here — callers supply PEM material on
//! demand from the host secret store (OS Keychain or headless host secret file)
//! only when verifying an App or minting/refreshing a 1-hour `ghs_` token.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256, RsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD};
use chrono::DateTime;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use vibex_core::{ForgeRepoRef, unix_timestamp_ms};

use crate::error::{ForgeError, ForgeResult};
use crate::redaction::redact_text;

/// GitHub JWT clock-skew grace window (60 seconds in the past).
const JWT_IAT_BACKDATE_SECS: i64 = 60;
/// GitHub App JWT lifetime (9 minutes; GitHub enforces a 10-minute maximum).
const JWT_EXPIRY_SECS: i64 = 9 * 60;
/// Minimum remaining validity required to reuse a cached signed App JWT (2 minutes).
const JWT_CACHE_MIN_REMAINING_SECS: i64 = 120;
/// Maximum number of `(app_id, pem_sha256)` entries kept in the App JWT cache.
const JWT_CACHE_MAX_ENTRIES: usize = 16;
/// Maximum HTTP response body buffered from GitHub App REST endpoints (1 MiB).
const MAX_GITHUB_APP_RESPONSE_BYTES: usize = 1024 * 1024;
/// Maximum size of a `.git` worktree pointer or `commondir` file (8 KiB).
const MAX_GIT_POINTER_FILE_BYTES: u64 = 8 * 1024;
/// Maximum size of a `.git/config` file read when resolving remote URLs (1 MiB).
const MAX_GIT_CONFIG_FILE_BYTES: u64 = 1024 * 1024;
/// Proactively refresh cached 1-hour installation tokens with 5 minutes remaining.
const TOKEN_REFRESH_MARGIN_MS: i64 = 5 * 60 * 1_000;
/// Fallback TTL when GitHub omits `expires_at` (55 minutes).
const DEFAULT_INSTALLATION_TOKEN_TTL_MS: i64 = 55 * 60 * 1_000;
/// HTTP timeout for GitHub App REST endpoints.
const GITHUB_APP_HTTP_TIMEOUT_SECS: u64 = 20;
/// TCP/TLS connect timeout for GitHub App REST endpoints.
const GITHUB_APP_HTTP_CONNECT_TIMEOUT_SECS: u64 = 10;
/// Maximum same-origin HTTP redirect hops allowed for GitHub App REST requests.
const GITHUB_APP_MAX_REDIRECTS: usize = 5;

const GITHUB_API_VERSION_HEADER: &str = "X-GitHub-Api-Version";
const GITHUB_API_VERSION: &str = "2022-11-28";
const VIBEX_USER_AGENT: &str = "vibex-forge/0.2.0";

/// Authoritative GitHub App metadata returned by `GET /app`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubAppMetadata {
    pub app_id: u64,
    pub slug: String,
    pub name: String,
    pub bot_login: String,
    pub html_url: Option<String>,
}

/// Repository installation details returned by `GET /repos/{owner}/{repo}/installation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubAppInstallationInfo {
    pub installation_id: u64,
    pub permissions: BTreeMap<String, String>,
}

/// Short-lived installation access token (`ghs_...`). Redacts token in `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct MintedInstallationToken {
    pub token: String,
    pub expires_at_ms: i64,
}

impl fmt::Debug for MintedInstallationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MintedInstallationToken")
            .field("token", &"[REDACTED]")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// Maps a normalized GitHub host to its REST API base URL.
pub fn github_api_base_url(host: &str) -> String {
    let trimmed = host.trim().trim_end_matches('/').to_ascii_lowercase();
    if trimmed.is_empty() || trimmed == "github.com" {
        "https://api.github.com".to_string()
    } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        format!("{trimmed}/api/v3")
    } else {
        format!("https://{trimmed}/api/v3")
    }
}

/// Decodes a PKCS#1 (`BEGIN RSA PRIVATE KEY`) or PKCS#8 (`BEGIN PRIVATE KEY`)
/// PEM private key into an `aws_lc_rs::signature::RsaKeyPair`.
pub fn decode_pem_rsa_key_pair(pem: &str) -> ForgeResult<RsaKeyPair> {
    let (label, der) = extract_pem_der(pem)?;
    match label.as_str() {
        "RSA PRIVATE KEY" => RsaKeyPair::from_der(&der).map_err(|_| {
            ForgeError::PolicyRejected(
                "invalid PKCS#1 RSA private key PEM; ensure you downloaded the GitHub App private key (.pem)".to_string(),
            )
        }),
        "PRIVATE KEY" => RsaKeyPair::from_pkcs8(&der)
            .or_else(|_| RsaKeyPair::from_der(&der))
            .map_err(|_| {
                ForgeError::PolicyRejected(
                    "invalid PKCS#8 RSA private key PEM; ensure the key is an RSA key".to_string(),
                )
            }),
        other => Err(ForgeError::PolicyRejected(format!(
            "unsupported PEM block '{other}'; expected 'RSA PRIVATE KEY' or 'PRIVATE KEY'"
        ))),
    }
}

fn extract_pem_der(pem: &str) -> ForgeResult<(String, Vec<u8>)> {
    let mut active_label: Option<String> = None;
    let mut b64 = String::new();

    for raw_line in pem.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("-----BEGIN ")
            && let Some(label) = rest.strip_suffix("-----")
        {
            active_label = Some(label.trim().to_string());
            b64.clear();
            continue;
        }
        if let Some(rest) = line.strip_prefix("-----END ")
            && let Some(end_label) = rest.strip_suffix("-----")
            && let Some(ref start_label) = active_label
            && start_label == end_label.trim()
        {
            let der = BASE64_STANDARD.decode(&b64).map_err(|_| {
                ForgeError::PolicyRejected("private key PEM contains invalid base64".to_string())
            })?;
            return Ok((start_label.clone(), der));
        }
        if active_label.is_some() && !line.is_empty() && !line.contains(':') {
            b64.push_str(line);
        }
    }

    Err(ForgeError::PolicyRejected(
        "private key must be a valid PEM block (`-----BEGIN RSA PRIVATE KEY-----` or `-----BEGIN PRIVATE KEY-----`)".to_string(),
    ))
}

/// Signs a GitHub App RS256 JWT valid for 9 minutes (`iss = app_id`).
pub fn sign_github_app_jwt(app_id: u64, pem: &str, now_secs: i64) -> ForgeResult<String> {
    if app_id == 0 {
        return Err(ForgeError::PolicyRejected(
            "GitHub App ID must be a positive integer".to_string(),
        ));
    }
    let key_pair = decode_pem_rsa_key_pair(pem)?;
    let header_json = serde_json::to_vec(&json!({
        "alg": "RS256",
        "typ": "JWT"
    }))
    .map_err(|e| ForgeError::ParseError(format!("failed to encode JWT header: {e}")))?;
    let payload_json = serde_json::to_vec(&json!({
        "iat": now_secs - JWT_IAT_BACKDATE_SECS,
        "exp": now_secs + JWT_EXPIRY_SECS,
        "iss": app_id.to_string(),
    }))
    .map_err(|e| ForgeError::ParseError(format!("failed to encode JWT payload: {e}")))?;

    let header_b64 = URL_SAFE_NO_PAD.encode(header_json);
    let payload_b64 = URL_SAFE_NO_PAD.encode(payload_json);
    let signing_input = format!("{header_b64}.{payload_b64}");

    let rng = SystemRandom::new();
    let mut signature = vec![0u8; key_pair.public_key().modulus_len()];
    key_pair
        .sign(
            &RSA_PKCS1_SHA256,
            &rng,
            signing_input.as_bytes(),
            &mut signature,
        )
        .map_err(|_| {
            ForgeError::PolicyRejected("failed to sign GitHub App RS256 JWT".to_string())
        })?;
    let sig_b64 = URL_SAFE_NO_PAD.encode(&signature);
    Ok(format!("{signing_input}.{sig_b64}"))
}

type JwtCacheKey = (u64, [u8; 32]);

#[derive(Clone)]
struct CachedSignedJwt {
    jwt: String,
    issued_at_secs: i64,
    expires_at_secs: i64,
}

struct SignedJwtCache {
    capacity: usize,
    entries: HashMap<JwtCacheKey, CachedSignedJwt>,
    order: VecDeque<JwtCacheKey>,
}

impl SignedJwtCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: HashMap::with_capacity(capacity),
            order: VecDeque::with_capacity(capacity),
        }
    }

    fn is_valid(entry: &CachedSignedJwt, now_secs: i64) -> bool {
        now_secs >= entry.issued_at_secs
            && now_secs.saturating_add(JWT_CACHE_MIN_REMAINING_SECS) <= entry.expires_at_secs
    }

    fn touch(&mut self, key: &JwtCacheKey) {
        if self.order.back() == Some(key) {
            return;
        }
        if let Some(pos) = self.order.iter().position(|existing| existing == key)
            && let Some(moved) = self.order.remove(pos)
        {
            self.order.push_back(moved);
        }
    }

    fn get_valid(&mut self, key: &JwtCacheKey, now_secs: i64) -> Option<String> {
        let valid = self
            .entries
            .get(key)
            .map(|entry| Self::is_valid(entry, now_secs))?;
        if valid {
            let jwt = self.entries.get(key).map(|entry| entry.jwt.clone())?;
            self.touch(key);
            Some(jwt)
        } else {
            self.entries.remove(key);
            if let Some(pos) = self.order.iter().position(|existing| existing == key) {
                self.order.remove(pos);
            }
            None
        }
    }

    fn insert(&mut self, key: JwtCacheKey, entry: CachedSignedJwt, now_secs: i64) {
        if self.capacity == 0 {
            return;
        }
        if let std::collections::hash_map::Entry::Occupied(mut existing) = self.entries.entry(key) {
            existing.insert(entry);
            self.touch(&key);
            return;
        }
        if self.entries.len() >= self.capacity {
            // Reclaim expired entries first before evicting the least recently used entry.
            self.entries
                .retain(|_, cached| Self::is_valid(cached, now_secs));
            self.order.retain(|k| self.entries.contains_key(k));
        }
        while self.entries.len() >= self.capacity {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        self.order.push_back(key);
        self.entries.insert(key, entry);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

fn pem_sha256(pem: &str) -> [u8; 32] {
    let digest = Sha256::digest(pem.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Percent-encodes a single URL path segment using RFC 3986 unreserved bytes
/// (`A-Z`, `a-z`, `0-9`, `-`, `.`, `_`, `~`) and encodes dot-segments `.`/`..`
/// so user-supplied values cannot traverse paths or inject query/fragments.
fn encode_url_path_segment(segment: &str) -> String {
    if segment == "." {
        return "%2E".to_string();
    }
    if segment == ".." {
        return "%2E%2E".to_string();
    }
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

async fn read_bounded_response_text(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> ForgeResult<String> {
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(ForgeError::Io(format!(
            "GitHub App HTTP response exceeded maximum size of {max_bytes} bytes (Content-Length: {len})"
        )));
    }
    let initial_cap = resp
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map(|len| len.min(max_bytes).min(64 * 1024))
        .unwrap_or(0);
    let mut buf = Vec::with_capacity(initial_cap);
    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        ForgeError::Io(redact_text(&format!(
            "failed to read GitHub App HTTP response body: {e}"
        )))
    })? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(ForgeError::Io(format!(
                "GitHub App HTTP response exceeded maximum size of {max_bytes} bytes"
            )));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn format_reqwest_error(prefix: &str, err: &reqwest::Error) -> String {
    use std::error::Error as _;
    let mut detail = format!("{prefix}: {err}");
    let mut source = err.source();
    while let Some(cause) = source {
        detail.push_str(": ");
        detail.push_str(&cause.to_string());
        source = cause.source();
    }
    redact_text(&detail)
}

fn is_same_origin(origin: &reqwest::Url, next: &reqwest::Url) -> bool {
    let Some(origin_host) = origin.host_str() else {
        return false;
    };
    let Some(next_host) = next.host_str() else {
        return false;
    };
    origin.scheme().eq_ignore_ascii_case(next.scheme())
        && origin_host.eq_ignore_ascii_case(next_host)
        && origin.port_or_known_default() == next.port_or_known_default()
}

fn github_app_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > GITHUB_APP_MAX_REDIRECTS {
            return attempt.error("too many GitHub App API redirects");
        }
        let Some(origin) = attempt.previous().first() else {
            return attempt.error("refused cross-origin GitHub App API redirect");
        };
        if is_same_origin(origin, attempt.url()) {
            attempt.follow()
        } else {
            attempt.error("refused cross-origin GitHub App API redirect")
        }
    })
}

/// REST client for GitHub App verification, installation discovery, and token minting.
#[derive(Clone)]
pub struct GitHubAppClient {
    http: reqwest::Client,
    base_url_override: Option<String>,
    jwt_cache: Arc<StdMutex<SignedJwtCache>>,
}

impl Default for GitHubAppClient {
    fn default() -> Self {
        Self::new()
    }
}

impl GitHubAppClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(GITHUB_APP_HTTP_CONNECT_TIMEOUT_SECS))
            .timeout(Duration::from_secs(GITHUB_APP_HTTP_TIMEOUT_SECS))
            .redirect(github_app_redirect_policy())
            .build()
            .expect("failed to build GitHub App HTTP client");
        Self {
            http,
            base_url_override: None,
            jwt_cache: Arc::new(StdMutex::new(SignedJwtCache::new(JWT_CACHE_MAX_ENTRIES))),
        }
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        let mut client = Self::new();
        client.base_url_override = Some(base_url.into().trim_end_matches('/').to_string());
        client
    }

    fn cached_app_jwt(&self, app_id: u64, pem: &str, now_secs: i64) -> ForgeResult<String> {
        let key = (app_id, pem_sha256(pem));
        {
            let mut guard = self
                .jwt_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(jwt) = guard.get_valid(&key, now_secs) {
                return Ok(jwt);
            }
        }
        let jwt = sign_github_app_jwt(app_id, pem, now_secs)?;
        let entry = CachedSignedJwt {
            jwt: jwt.clone(),
            issued_at_secs: now_secs - JWT_IAT_BACKDATE_SECS,
            expires_at_secs: now_secs + JWT_EXPIRY_SECS,
        };
        {
            let mut guard = self
                .jwt_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.insert(key, entry, now_secs);
        }
        Ok(jwt)
    }

    fn api_base(&self, host: &str) -> String {
        self.base_url_override
            .clone()
            .unwrap_or_else(|| github_api_base_url(host))
    }

    fn build_headers(bearer_token: Option<&str>) -> ForgeResult<HeaderMap> {
        let mut headers = HeaderMap::new();
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/vnd.github+json"),
        );
        headers.insert(USER_AGENT, HeaderValue::from_static(VIBEX_USER_AGENT));
        headers.insert(
            GITHUB_API_VERSION_HEADER,
            HeaderValue::from_static(GITHUB_API_VERSION),
        );
        if let Some(token) = bearer_token {
            let val = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
                ForgeError::PolicyRejected("invalid authorization header value".to_string())
            })?;
            headers.insert(AUTHORIZATION, val);
        }
        Ok(headers)
    }

    /// Calls `GET /app` using an App JWT to verify App ID + PEM and fetch the authoritative slug.
    pub async fn fetch_app_info(
        &self,
        host: &str,
        app_id: u64,
        pem: &str,
    ) -> ForgeResult<GitHubAppMetadata> {
        let now_secs = unix_timestamp_ms() / 1_000;
        let jwt = self.cached_app_jwt(app_id, pem, now_secs)?;
        let url = format!("{}/app", self.api_base(host));
        let headers = Self::build_headers(Some(&jwt))?;

        let resp = self
            .http
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ForgeError::Io(format_reqwest_error("GitHub App GET /app failed", &e)))?;
        let status = resp.status();

        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ForgeError::NotAuthenticated {
                host: host.to_string(),
                detail: "GitHub App authentication failed (HTTP 401); check App ID and private key (.pem)"
                    .to_string(),
            });
        }
        let body = read_bounded_response_text(resp, MAX_GITHUB_APP_RESPONSE_BYTES).await?;
        if !status.is_success() {
            return Err(ForgeError::CommandFailed {
                exit_code: Some(i32::from(status.as_u16())),
                message: extract_github_error_message(&body, status.as_u16()),
                definitely_not_executed: true,
            });
        }

        parse_app_metadata(&body, app_id)
    }

    /// Calls `GET /users/{slug}%5Bbot%5D` to look up the bot's numeric user ID
    /// (used for `noreply` git commit emails in Phase 2). Best-effort.
    pub async fn fetch_bot_user_id(&self, host: &str, bot_login: &str) -> Option<u64> {
        let encoded = encode_url_path_segment(bot_login.trim());
        let url = format!("{}/users/{encoded}", self.api_base(host));
        let headers = Self::build_headers(None).ok()?;
        let resp = self.http.get(&url).headers(headers).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body = read_bounded_response_text(resp, MAX_GITHUB_APP_RESPONSE_BYTES)
            .await
            .ok()?;
        let json: Value = serde_json::from_str(&body).ok()?;
        json["id"].as_u64()
    }

    /// Calls `GET /repos/{owner}/{repo}/installation` to auto-discover the App's
    /// installation ID and granted permissions on a repository.
    pub async fn find_repo_installation(
        &self,
        host: &str,
        app_id: u64,
        pem: &str,
        owner: &str,
        repo_name: &str,
    ) -> ForgeResult<GitHubAppInstallationInfo> {
        let now_secs = unix_timestamp_ms() / 1_000;
        let jwt = self.cached_app_jwt(app_id, pem, now_secs)?;
        let encoded_owner = encode_url_path_segment(owner.trim());
        let encoded_repo = encode_url_path_segment(repo_name.trim());
        let url = format!(
            "{}/repos/{encoded_owner}/{encoded_repo}/installation",
            self.api_base(host),
        );
        let headers = Self::build_headers(Some(&jwt))?;

        let resp = self
            .http
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| {
                ForgeError::Io(format_reqwest_error(
                    "GitHub App installation lookup failed",
                    &e,
                ))
            })?;
        let status = resp.status();

        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(ForgeError::CommandFailed {
                exit_code: Some(404),
                message: format!(
                    "GitHub App #{app_id} is not installed on {owner}/{repo_name}; install it on the repository first"
                ),
                definitely_not_executed: true,
            });
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ForgeError::NotAuthenticated {
                host: host.to_string(),
                detail: "GitHub App authentication failed (HTTP 401); check App ID and private key"
                    .to_string(),
            });
        }
        let body = read_bounded_response_text(resp, MAX_GITHUB_APP_RESPONSE_BYTES).await?;
        if !status.is_success() {
            return Err(ForgeError::CommandFailed {
                exit_code: Some(i32::from(status.as_u16())),
                message: extract_github_error_message(&body, status.as_u16()),
                definitely_not_executed: true,
            });
        }

        parse_installation_info(&body)
    }

    /// Calls `POST /app/installations/{installation_id}/access_tokens` to mint a
    /// 1-hour `ghs_` installation access token, optionally scoped to one repository.
    pub async fn mint_installation_token(
        &self,
        host: &str,
        app_id: u64,
        pem: &str,
        installation_id: u64,
        repo_name: Option<&str>,
    ) -> ForgeResult<MintedInstallationToken> {
        let now_secs = unix_timestamp_ms() / 1_000;
        let jwt = self.cached_app_jwt(app_id, pem, now_secs)?;
        let url = format!(
            "{}/app/installations/{installation_id}/access_tokens",
            self.api_base(host)
        );
        let headers = Self::build_headers(Some(&jwt))?;
        let payload = match repo_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(name) => json!({ "repositories": [name] }),
            None => json!({}),
        };

        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&payload)
            .send()
            .await
            .map_err(|e| {
                ForgeError::Io(format_reqwest_error(
                    "GitHub App installation token request failed",
                    &e,
                ))
            })?;
        let status = resp.status();

        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ForgeError::NotAuthenticated {
                host: host.to_string(),
                detail: "GitHub App JWT rejected (HTTP 401); verify App ID, system clock, and private key"
                    .to_string(),
            });
        }
        let body = read_bounded_response_text(resp, MAX_GITHUB_APP_RESPONSE_BYTES).await?;
        if !status.is_success() {
            return Err(ForgeError::CommandFailed {
                exit_code: Some(i32::from(status.as_u16())),
                message: extract_github_error_message(&body, status.as_u16()),
                definitely_not_executed: true,
            });
        }

        parse_minted_token(&body, unix_timestamp_ms())
    }
}

fn extract_github_error_message(body: &str, status_code: u16) -> String {
    if let Ok(json) = serde_json::from_str::<Value>(body)
        && let Some(msg) = json["message"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return redact_text(&format!("GitHub API HTTP {status_code}: {msg}"));
    }
    let snippet = body.trim();
    if snippet.is_empty() {
        format!("GitHub API HTTP {status_code}")
    } else {
        redact_text(&format!(
            "GitHub API HTTP {status_code}: {}",
            &snippet[..snippet.len().min(240)]
        ))
    }
}

fn parse_app_metadata(body: &str, fallback_app_id: u64) -> ForgeResult<GitHubAppMetadata> {
    let json: Value = serde_json::from_str(body)
        .map_err(|e| ForgeError::ParseError(format!("invalid /app JSON response: {e}")))?;
    let slug = json["slug"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ForgeError::ParseError("GitHub /app response missing slug".to_string()))?
        .to_string();
    let app_id = json["id"].as_u64().unwrap_or(fallback_app_id);
    let name = json["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&slug)
        .to_string();
    let html_url = json["html_url"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let bot_login = if slug.to_ascii_lowercase().ends_with("[bot]") {
        slug.clone()
    } else {
        format!("{slug}[bot]")
    };
    Ok(GitHubAppMetadata {
        app_id,
        slug,
        name,
        bot_login,
        html_url,
    })
}

fn parse_installation_info(body: &str) -> ForgeResult<GitHubAppInstallationInfo> {
    let json: Value = serde_json::from_str(body)
        .map_err(|e| ForgeError::ParseError(format!("invalid installation JSON: {e}")))?;
    let installation_id = json["id"].as_u64().ok_or_else(|| {
        ForgeError::ParseError("GitHub installation response missing id".to_string())
    })?;
    let mut permissions = BTreeMap::new();
    if let Some(obj) = json["permissions"].as_object() {
        for (k, v) in obj {
            if let Some(level) = v.as_str() {
                permissions.insert(k.clone(), level.to_string());
            }
        }
    }
    Ok(GitHubAppInstallationInfo {
        installation_id,
        permissions,
    })
}

fn parse_minted_token(body: &str, now_ms: i64) -> ForgeResult<MintedInstallationToken> {
    let json: Value = serde_json::from_str(body)
        .map_err(|e| ForgeError::ParseError(format!("invalid access_tokens JSON: {e}")))?;
    let token = json["token"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ForgeError::ParseError("access_tokens response missing token".to_string()))?
        .to_string();
    let expires_at_ms = json["expires_at"]
        .as_str()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or_else(|| now_ms + DEFAULT_INSTALLATION_TOKEN_TTL_MS);
    Ok(MintedInstallationToken {
        token,
        expires_at_ms,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TokenCacheKey {
    app_profile_id: String,
    installation_id: u64,
    repo_scope: String,
}

/// Process-local in-memory cache for minted GitHub App installation tokens.
/// Tokens are never written to disk and refresh proactively 5 minutes before expiry.
#[derive(Default)]
pub struct GitHubAppTokenCache {
    entries: Mutex<HashMap<TokenCacheKey, MintedInstallationToken>>,
}

impl GitHubAppTokenCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn get_valid(
        &self,
        app_profile_id: &str,
        installation_id: u64,
        repo_scope: Option<&str>,
        now_ms: i64,
    ) -> Option<MintedInstallationToken> {
        let key = TokenCacheKey {
            app_profile_id: app_profile_id.to_string(),
            installation_id,
            repo_scope: repo_scope
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default(),
        };
        let guard = self.entries.lock().await;
        let cached = guard.get(&key)?;
        if now_ms + TOKEN_REFRESH_MARGIN_MS < cached.expires_at_ms {
            Some(cached.clone())
        } else {
            None
        }
    }

    pub async fn put(
        &self,
        app_profile_id: &str,
        installation_id: u64,
        repo_scope: Option<&str>,
        token: MintedInstallationToken,
    ) {
        let key = TokenCacheKey {
            app_profile_id: app_profile_id.to_string(),
            installation_id,
            repo_scope: repo_scope
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default(),
        };
        let mut guard = self.entries.lock().await;
        guard.insert(key, token);
    }

    pub async fn invalidate_profile(&self, app_profile_id: &str) {
        let mut guard = self.entries.lock().await;
        guard.retain(|k, _| k.app_profile_id != app_profile_id);
    }

    pub async fn invalidate_installation(&self, app_profile_id: &str, installation_id: u64) {
        let mut guard = self.entries.lock().await;
        guard.retain(|k, _| {
            !(k.app_profile_id == app_profile_id && k.installation_id == installation_id)
        });
    }
}

// ---------------------------------------------------------------------------
// Phase 2: Ephemeral Git Commit & Push Identity Environment for Bot Workers
// ---------------------------------------------------------------------------

/// Builds GitHub's canonical noreply commit email for a GitHub App bot user so
/// GitHub links commits directly to the App's `[bot]` avatar and profile.
pub fn github_app_noreply_email(bot_login: &str, bot_user_id: Option<u64>) -> String {
    let login = bot_login.trim();
    match bot_user_id.filter(|id| *id > 0) {
        Some(id) => format!("{id}+{login}@users.noreply.github.com"),
        None => format!("{login}@users.noreply.github.com"),
    }
}

/// Formats a Git `credential.helper` `!` shell command invoking `exe_path` with
/// `--forge-git-credential`. Uses POSIX single-quoting (compatible with Unix
/// `/bin/sh` and Git for Windows MSYS `sh`) and converts Windows backslashes.
pub fn format_git_credential_helper_command(exe_path: &Path) -> Option<String> {
    let raw = exe_path.to_str()?.trim();
    if raw.is_empty() || raw.contains('\0') || raw.contains('\n') || raw.contains('\r') {
        return None;
    }
    #[cfg(windows)]
    let normalized = raw.replace('\\', "/");
    #[cfg(not(windows))]
    let normalized = raw.to_string();

    let escaped = normalized.replace('\'', "'\\''");
    Some(format!("!'{escaped}' --forge-git-credential"))
}

/// Parses a Git credential `path` attribute (e.g. `vibex-ai/vibex.git` or
/// `/vibex-ai/vibex`) into canonical `(owner, repo_name)`.
pub fn parse_github_credential_repo_path(path: &str) -> Option<(String, String)> {
    let trimmed = path.trim().trim_matches('/');
    if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('\0') {
        return None;
    }
    let mut segments = trimmed.split('/');
    let owner = segments.next()?.trim();
    let raw_repo = segments.next()?.trim();
    if segments.next().is_some() || owner.is_empty() || raw_repo.is_empty() {
        return None;
    }
    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo).trim();
    if repo.is_empty() {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

/// Reads a regular non-symlink UTF-8 Git metadata file up to `max_bytes`,
/// verifying `(dev, ino)` identity on Unix and rejecting FIFOs/devices/oversized files.
fn read_bounded_regular_git_text(path: &Path, max_bytes: u64) -> Option<String> {
    let lstat = std::fs::symlink_metadata(path).ok()?;
    if lstat.file_type().is_symlink() || !lstat.file_type().is_file() || lstat.len() > max_bytes {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let fstat = file.metadata().ok()?;
    if !fstat.file_type().is_file() || fstat.len() > max_bytes {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return None;
        }
    }
    let initial_cap = usize::try_from(fstat.len().min(64 * 1024)).unwrap_or(0);
    let mut buf = Vec::with_capacity(initial_cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > max_bytes {
        return None;
    }
    String::from_utf8(buf).ok()
}

/// Reads the configured URL of `remote_name` directly from a workspace's Git
/// config file (resolving worktree `.git` pointer files and `commondir` without
/// spawning a subprocess).
pub fn read_git_remote_url_from_workspace(
    workspace_root: &Path,
    remote_name: &str,
) -> Option<String> {
    let git_dir = resolve_git_common_dir(workspace_root)?;
    let config_text =
        read_bounded_regular_git_text(&git_dir.join("config"), MAX_GIT_CONFIG_FILE_BYTES)?;
    extract_remote_url_from_git_config(&config_text, remote_name)
}

fn resolve_git_common_dir(workspace_root: &Path) -> Option<PathBuf> {
    let dot_git = workspace_root.join(".git");
    let dot_git_meta = std::fs::symlink_metadata(&dot_git).ok()?;
    if dot_git_meta.file_type().is_symlink() {
        return None;
    }
    if dot_git_meta.file_type().is_dir() {
        return Some(dot_git);
    }
    if !dot_git_meta.file_type().is_file() {
        return None;
    }
    let pointer = read_bounded_regular_git_text(&dot_git, MAX_GIT_POINTER_FILE_BYTES)?;
    let raw_dir = pointer
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))?
        .trim();
    if raw_dir.is_empty() {
        return None;
    }
    let git_dir = {
        let candidate = PathBuf::from(raw_dir);
        if candidate.is_absolute() {
            candidate
        } else {
            workspace_root.join(candidate)
        }
    };
    let commondir_file = git_dir.join("commondir");
    if let Some(common_raw) =
        read_bounded_regular_git_text(&commondir_file, MAX_GIT_POINTER_FILE_BYTES)
    {
        let trimmed = common_raw.trim();
        if !trimmed.is_empty() {
            let common = PathBuf::from(trimmed);
            return Some(if common.is_absolute() {
                common
            } else {
                git_dir.join(common)
            });
        }
    }
    Some(git_dir)
}

fn extract_remote_url_from_git_config(config_text: &str, remote_name: &str) -> Option<String> {
    let target_header = format!("[remote \"{}\"]", remote_name.trim());
    let mut in_section = false;
    for raw_line in config_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            in_section = line.eq_ignore_ascii_case(&target_header);
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            let url = value.trim().trim_matches('"').trim();
            if !url.is_empty() {
                return Some(url.to_string());
            }
        }
    }
    None
}

/// Parameters required to synthesize zero-disk-footprint Git commit & push
/// attribution environment variables for a Steward Bot coding worker session.
#[derive(Debug, Clone)]
pub struct StewardGitEnvSpec {
    pub repo: ForgeRepoRef,
    pub bot_login: String,
    pub bot_user_id: Option<u64>,
    pub extra_rewrite_urls: Vec<String>,
    pub credential_helper_cmd: String,
}

/// Builds process-scoped `GIT_AUTHOR_*`, `GIT_COMMITTER_*`, and `GIT_CONFIG_*`
/// environment variables so a Bot coding worker commits and pushes as
/// `<slug>[bot]` without modifying `.git/config` or persisting any token.
pub fn build_steward_git_identity_env(spec: &StewardGitEnvSpec) -> Vec<(String, String)> {
    let host = spec.repo.host.trim().to_ascii_lowercase();
    let owner = spec.repo.owner.trim();
    let name = spec.repo.name.trim();
    let bot_login = spec.bot_login.trim();
    if host.is_empty() || owner.is_empty() || name.is_empty() || bot_login.is_empty() {
        return Vec::new();
    }

    let noreply_email = github_app_noreply_email(bot_login, spec.bot_user_id);
    let https_with_git = format!("https://{host}/{owner}/{name}.git");
    let https_without_git = format!("https://{host}/{owner}/{name}");

    let mut env = vec![
        ("GIT_AUTHOR_NAME".to_string(), bot_login.to_string()),
        ("GIT_AUTHOR_EMAIL".to_string(), noreply_email.clone()),
        ("GIT_COMMITTER_NAME".to_string(), bot_login.to_string()),
        ("GIT_COMMITTER_EMAIL".to_string(), noreply_email.clone()),
        ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
    ];

    let mut git_configs: Vec<(String, String)> = vec![
        ("user.name".to_string(), bot_login.to_string()),
        ("user.email".to_string(), noreply_email),
        ("commit.gpgsign".to_string(), "false".to_string()),
        ("tag.gpgsign".to_string(), "false".to_string()),
        (
            format!("credential.https://{host}.useHttpPath"),
            "true".to_string(),
        ),
        // Reset any global/host credential helper (e.g. osxkeychain / gh CLI)
        // strictly for this single repository before registering Vibex's helper.
        (format!("credential.{https_with_git}.helper"), String::new()),
        (
            format!("credential.{https_with_git}.helper"),
            spec.credential_helper_cmd.clone(),
        ),
        (
            format!("credential.{https_without_git}.helper"),
            String::new(),
        ),
        (
            format!("credential.{https_without_git}.helper"),
            spec.credential_helper_cmd.clone(),
        ),
    ];

    // Transparently rewrite exact SSH URLs for this repository to HTTPS so
    // `git push` authenticates via the ephemeral GitHub App credential helper
    // instead of the human user's ~/.ssh key. Also include an identity rewrite
    // for `https_with_git` itself (both `insteadOf` and `pushInsteadOf`) so a
    // user's global `url.git@github.com:.insteadOf=https://github.com/` rule
    // cannot bounce this repository back to SSH.
    let mut rewrite_sources = vec![
        https_with_git.clone(),
        format!("git@{host}:{owner}/{name}.git"),
        format!("ssh://git@{host}/{owner}/{name}.git"),
        format!("ssh://git@{host}:22/{owner}/{name}.git"),
    ];
    for raw in &spec.extra_rewrite_urls {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case(&https_with_git)
            || trimmed.eq_ignore_ascii_case(&https_without_git)
            || rewrite_sources
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(trimmed))
        {
            continue;
        }
        // Only rewrite non-canonical SSH / credentialed HTTPS URLs that refer
        // explicitly to this repository so sibling repos (e.g. `vibex-docs`) are
        // never rewritten accidentally.
        let lower = trimmed.to_ascii_lowercase();
        let expected_suffix = format!(
            "/{}/{}",
            owner.to_ascii_lowercase(),
            name.to_ascii_lowercase()
        );
        let expected_suffix_git = format!("{expected_suffix}.git");
        let expected_scp_suffix = format!(
            ":{}/{}",
            owner.to_ascii_lowercase(),
            name.to_ascii_lowercase()
        );
        let expected_scp_suffix_git = format!("{expected_scp_suffix}.git");
        if lower.ends_with(&expected_suffix_git)
            || lower.ends_with(&expected_suffix)
            || lower.ends_with(&expected_scp_suffix_git)
            || lower.ends_with(&expected_scp_suffix)
        {
            rewrite_sources.push(trimmed.to_string());
        }
    }

    let instead_of_key = format!("url.{https_with_git}.insteadOf");
    let push_instead_of_key = format!("url.{https_with_git}.pushInsteadOf");
    for src in rewrite_sources {
        git_configs.push((instead_of_key.clone(), src.clone()));
        git_configs.push((push_instead_of_key.clone(), src));
    }

    env.push((
        "GIT_CONFIG_COUNT".to_string(),
        git_configs.len().to_string(),
    ));
    for (idx, (key, value)) in git_configs.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{idx}"), key));
        env.push((format!("GIT_CONFIG_VALUE_{idx}"), value));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

    /// Generates an ephemeral 2048-bit PKCS#1 RSA PEM via `openssl` when available
    /// so no static key material is checked into the repository.
    fn generate_test_rsa_pem() -> Option<String> {
        let output = std::process::Command::new("openssl")
            .args(["genrsa", "2048"])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    }

    #[test]
    fn github_api_base_url_handles_dotcom_and_ghes() {
        assert_eq!(github_api_base_url("github.com"), "https://api.github.com");
        assert_eq!(github_api_base_url("GITHUB.COM/"), "https://api.github.com");
        assert_eq!(
            github_api_base_url("ghe.internal.example"),
            "https://ghe.internal.example/api/v3"
        );
    }

    #[test]
    fn parses_app_metadata_and_installation_responses() {
        let meta = parse_app_metadata(
            r#"{"id":123456,"slug":"vibex-ai","name":"Vibex AI","html_url":"https://github.com/apps/vibex-ai"}"#,
            123456,
        )
        .unwrap();
        assert_eq!(meta.app_id, 123456);
        assert_eq!(meta.slug, "vibex-ai");
        assert_eq!(meta.bot_login, "vibex-ai[bot]");

        let inst = parse_installation_info(
            r#"{"id":998877,"permissions":{"issues":"write","pull_requests":"write","contents":"write"}}"#,
        )
        .unwrap();
        assert_eq!(inst.installation_id, 998877);
        assert_eq!(
            inst.permissions.get("pull_requests").map(String::as_str),
            Some("write")
        );

        let minted = parse_minted_token(
            r#"{"token":"ghs_exampletoken1234567890abcdef","expires_at":"2026-12-25T17:00:00Z"}"#,
            0,
        )
        .unwrap();
        assert_eq!(minted.token, "ghs_exampletoken1234567890abcdef");
        assert!(minted.expires_at_ms > 0);
        let debug_out = format!("{minted:?}");
        assert!(!debug_out.contains("ghs_exampletoken"));
        assert!(debug_out.contains("[REDACTED]"));
    }

    #[test]
    fn rejects_malformed_pem_cleanly() {
        let err = sign_github_app_jwt(42, "not-a-pem", 1_700_000_000).unwrap_err();
        assert!(err.to_string().contains("PEM"));
    }

    #[test]
    fn signs_and_verifies_rs256_jwt_from_pkcs1_pem() {
        let Some(pem) = generate_test_rsa_pem() else {
            return;
        };
        let now = 1_766_640_000_i64;
        let jwt = sign_github_app_jwt(987654, &pem, now).unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);

        let header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header["alg"], "RS256");
        assert_eq!(header["typ"], "JWT");

        let payload: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(payload["iss"], "987654");
        assert_eq!(payload["iat"], now - JWT_IAT_BACKDATE_SECS);
        assert_eq!(payload["exp"], now + JWT_EXPIRY_SECS);

        let kp = decode_pem_rsa_key_pair(&pem).unwrap();
        let pub_key = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, kp.public_key().as_ref());
        let signing_input = format!("{}.{}", parts[0], parts[1]);
        let sig = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        pub_key.verify(signing_input.as_bytes(), &sig).unwrap();
    }

    #[tokio::test]
    async fn token_cache_respects_refresh_margin_and_invalidation() {
        let cache = GitHubAppTokenCache::new();
        let now = 1_000_000_i64;
        cache
            .put(
                "ghapp_1",
                555,
                Some("vibex"),
                MintedInstallationToken {
                    token: "ghs_fresh_token".to_string(),
                    expires_at_ms: now + 60 * 60 * 1_000,
                },
            )
            .await;

        assert_eq!(
            cache
                .get_valid("ghapp_1", 555, Some("vibex"), now + 10_000)
                .await
                .map(|t| t.token),
            Some("ghs_fresh_token".to_string())
        );

        // Within 5-minute refresh margin => cache miss to trigger proactive refresh.
        assert!(
            cache
                .get_valid("ghapp_1", 555, Some("vibex"), now + 56 * 60 * 1_000)
                .await
                .is_none()
        );

        cache.invalidate_profile("ghapp_1").await;
        assert!(
            cache
                .get_valid("ghapp_1", 555, Some("vibex"), now + 10_000)
                .await
                .is_none()
        );
    }

    #[test]
    fn noreply_email_and_credential_helper_formatting_are_safe() {
        assert_eq!(
            github_app_noreply_email("vibex-ai[bot]", Some(98765432)),
            "98765432+vibex-ai[bot]@users.noreply.github.com"
        );
        assert_eq!(
            github_app_noreply_email("vibex-ai[bot]", None),
            "vibex-ai[bot]@users.noreply.github.com"
        );
        assert_eq!(
            format_git_credential_helper_command(Path::new(
                "/Applications/Vibex App/vibex-desktop"
            ))
            .as_deref(),
            Some("!'/Applications/Vibex App/vibex-desktop' --forge-git-credential")
        );
        assert_eq!(
            format_git_credential_helper_command(Path::new("/tmp/it's/vibex")).as_deref(),
            Some("!'/tmp/it'\\''s/vibex' --forge-git-credential")
        );
        assert!(format_git_credential_helper_command(Path::new("bad\npath")).is_none());

        assert_eq!(
            parse_github_credential_repo_path("vibex-ai/vibex.git"),
            Some(("vibex-ai".to_string(), "vibex".to_string()))
        );
        assert_eq!(
            parse_github_credential_repo_path("/vibex-ai/vibex/"),
            Some(("vibex-ai".to_string(), "vibex".to_string()))
        );
        assert!(parse_github_credential_repo_path("../etc/passwd").is_none());
        assert!(parse_github_credential_repo_path("vibex-ai/vibex/extra").is_none());
    }

    #[test]
    fn steward_git_identity_env_configures_real_git_author_and_ssh_rewrite() {
        let repo = ForgeRepoRef {
            kind: vibex_core::ForgeKind::GitHub,
            host: "github.com".to_string(),
            owner: "vibex-ai".to_string(),
            name: "vibex".to_string(),
            remote_name: "origin".to_string(),
        };
        let env = build_steward_git_identity_env(&StewardGitEnvSpec {
            repo,
            bot_login: "vibex-ai[bot]".to_string(),
            bot_user_id: Some(777777),
            extra_rewrite_urls: vec!["git@gh-alias:vibex-ai/vibex.git".to_string()],
            credential_helper_cmd: "!'/usr/bin/vibex-desktop' --forge-git-credential".to_string(),
        });

        let get_env = |k: &str| env.iter().find(|(ek, _)| ek == k).map(|(_, v)| v.as_str());
        assert_eq!(get_env("GIT_AUTHOR_NAME"), Some("vibex-ai[bot]"));
        assert_eq!(
            get_env("GIT_AUTHOR_EMAIL"),
            Some("777777+vibex-ai[bot]@users.noreply.github.com")
        );
        assert_eq!(get_env("GIT_COMMITTER_NAME"), Some("vibex-ai[bot]"));
        assert_eq!(get_env("GIT_TERMINAL_PROMPT"), Some("0"));

        // Verify with real `git` if available on PATH.
        let mut cmd = std::process::Command::new("git");
        cmd.args([
            "ls-remote",
            "--get-url",
            "git@github.com:vibex-ai/vibex.git",
        ]);
        for (k, v) in &env {
            cmd.env(k, v);
        }
        if let Ok(out) = cmd.output()
            && out.status.success()
        {
            let resolved = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert_eq!(resolved, "https://github.com/vibex-ai/vibex.git");
        }

        // Verify sibling repo `vibex-docs` is NOT rewritten!
        let mut sibling = std::process::Command::new("git");
        sibling.args([
            "ls-remote",
            "--get-url",
            "git@github.com:vibex-ai/vibex-docs.git",
        ]);
        for (k, v) in &env {
            sibling.env(k, v);
        }
        if let Ok(out) = sibling.output()
            && out.status.success()
        {
            let resolved = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert_eq!(resolved, "git@github.com:vibex-ai/vibex-docs.git");
        }

        // Verify a user's global `url.git@github.com:.insteadOf=https://github.com/`
        // rule does NOT bounce the stewarded repo back to SSH!
        let mut override_global = std::process::Command::new("git");
        override_global.args([
            "-c",
            "url.git@github.com:.insteadOf=https://github.com/",
            "ls-remote",
            "--get-url",
            "https://github.com/vibex-ai/vibex.git",
        ]);
        for (k, v) in &env {
            override_global.env(k, v);
        }
        if let Ok(out) = override_global.output()
            && out.status.success()
        {
            let resolved = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert_eq!(resolved, "https://github.com/vibex-ai/vibex.git");
        }
    }

    #[test]
    fn extracts_remote_url_from_git_config_text() {
        let cfg = r#"
[core]
    repositoryformatversion = 0
[remote "cnb"]
    url = https://cnb.cool/vibex-ai/vibex.git
[remote "origin"]
    url = git@github.com:vibex-ai/vibex.git
    fetch = +refs/heads/*:refs/remotes/origin/*
"#;
        assert_eq!(
            extract_remote_url_from_git_config(cfg, "origin").as_deref(),
            Some("git@github.com:vibex-ai/vibex.git")
        );
        assert_eq!(
            extract_remote_url_from_git_config(cfg, "cnb").as_deref(),
            Some("https://cnb.cool/vibex-ai/vibex.git")
        );
        assert!(extract_remote_url_from_git_config(cfg, "upstream").is_none());
    }

    #[test]
    fn path_segment_encoder_escapes_delimiters_and_special_chars() {
        assert_eq!(encode_url_path_segment("vibex-ai"), "vibex-ai");
        assert_eq!(encode_url_path_segment("my_repo.rs~1"), "my_repo.rs~1");
        assert_eq!(
            encode_url_path_segment("vibex-ai[bot]"),
            "vibex-ai%5Bbot%5D"
        );
        assert_eq!(
            encode_url_path_segment("org/name?a=1#frag%20 space"),
            "org%2Fname%3Fa%3D1%23frag%2520%20space"
        );
        assert_eq!(encode_url_path_segment("."), "%2E");
        assert_eq!(encode_url_path_segment(".."), "%2E%2E");
        assert_eq!(encode_url_path_segment("a\rb\n\0"), "a%0Db%0A%00");
        assert_eq!(encode_url_path_segment("中文"), "%E4%B8%AD%E6%96%87");
    }

    fn spawn_single_response_server(
        raw_response: Vec<u8>,
    ) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept connection");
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
            String::from_utf8_lossy(&req_buf).into_owned()
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn github_app_client_encodes_path_segments_and_preserves_404_label() {
        let Some(pem) = generate_test_rsa_pem() else {
            return;
        };

        // 1. find_repo_installation encodes owner & repo in URL while keeping readable 404 text.
        let not_found_resp =
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_vec();
        let (base_url, handle) = spawn_single_response_server(not_found_resp);
        let client = GitHubAppClient::with_base_url(base_url);
        let err = client
            .find_repo_installation(
                "github.com",
                42,
                &pem,
                "org/bad?x=1#frag",
                "repo name%2F[1]",
            )
            .await
            .expect_err("expected 404 error");
        let raw_request = handle.join().expect("server thread");
        let first_line = raw_request.lines().next().unwrap_or("");
        assert_eq!(
            first_line,
            "GET /repos/org%2Fbad%3Fx%3D1%23frag/repo%20name%252F%5B1%5D/installation HTTP/1.1"
        );
        assert!(
            err.to_string().contains("org/bad?x=1#frag/repo name%2F[1]"),
            "human-facing 404 message should keep readable owner/repo, got: {err}"
        );

        // 2. fetch_bot_user_id encodes slashes, queries, fragments, spaces, and brackets.
        let ok_user_resp =
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{\"id\":321}"
                .to_vec();
        let (base_url, handle) = spawn_single_response_server(ok_user_resp);
        let client = GitHubAppClient::with_base_url(base_url);
        let user_id = client
            .fetch_bot_user_id("github.com", "my bot[bot]/x?y#z")
            .await;
        assert_eq!(user_id, Some(321));
        let raw_request = handle.join().expect("server thread");
        let first_line = raw_request.lines().next().unwrap_or("");
        assert_eq!(
            first_line,
            "GET /users/my%20bot%5Bbot%5D%2Fx%3Fy%23z HTTP/1.1"
        );
    }

    #[tokio::test]
    async fn github_app_client_rejects_oversized_responses() {
        let Some(pem) = generate_test_rsa_pem() else {
            return;
        };

        // 1. Oversized Content-Length rejected immediately before buffering body.
        let oversized_len = MAX_GITHUB_APP_RESPONSE_BYTES + 1;
        let header_only = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {oversized_len}\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
        let (base_url, handle) = spawn_single_response_server(header_only);
        let client = GitHubAppClient::with_base_url(base_url);
        let err = client
            .fetch_app_info("github.com", 42, &pem)
            .await
            .expect_err("oversized Content-Length must fail");
        let _ = handle.join();
        assert!(
            err.to_string().contains("exceeded maximum size"),
            "unexpected error: {err}"
        );

        // 2. Oversized chunked response (no Content-Length) rejected while streaming chunks.
        let chunk_size = 64 * 1024;
        let mut chunked_resp =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
        let chunk_header = format!("{chunk_size:x}\r\n");
        let chunk_body = vec![b'a'; chunk_size];
        // 17 * 64 KiB = 1 MiB + 64 KiB > MAX_GITHUB_APP_RESPONSE_BYTES
        for _ in 0..17 {
            chunked_resp.extend_from_slice(chunk_header.as_bytes());
            chunked_resp.extend_from_slice(&chunk_body);
            chunked_resp.extend_from_slice(b"\r\n");
        }
        chunked_resp.extend_from_slice(b"0\r\n\r\n");

        let (base_url, handle) = spawn_single_response_server(chunked_resp);
        let client = GitHubAppClient::with_base_url(base_url);
        let err = client
            .fetch_app_info("github.com", 42, &pem)
            .await
            .expect_err("oversized chunked body must fail");
        let _ = handle.join();
        assert!(
            err.to_string().contains("exceeded maximum size"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn github_app_jwt_cache_reuses_valid_tokens_respects_expiry_rotation_and_bound() {
        // 1. Direct cache unit checks (unconditional, independent of openssl).
        let mut cache = SignedJwtCache::new(JWT_CACHE_MAX_ENTRIES);
        let t0 = 1_766_640_000_i64;
        for id in 0..(JWT_CACHE_MAX_ENTRIES as u64 + 4) {
            cache.insert(
                (id, [id as u8; 32]),
                CachedSignedJwt {
                    jwt: format!("jwt-{id}"),
                    issued_at_secs: t0 - JWT_IAT_BACKDATE_SECS,
                    expires_at_secs: t0 + JWT_EXPIRY_SECS,
                },
                t0,
            );
        }
        assert_eq!(cache.len(), JWT_CACHE_MAX_ENTRIES);

        let Some(pem1) = generate_test_rsa_pem() else {
            return;
        };
        let Some(pem2) = generate_test_rsa_pem() else {
            return;
        };

        let client = GitHubAppClient::new();
        let jwt1 = client.cached_app_jwt(101, &pem1, t0).unwrap();
        // Still >= 120s remaining -> exact cache hit.
        assert_eq!(
            client
                .cached_app_jwt(
                    101,
                    &pem1,
                    t0 + JWT_EXPIRY_SECS - JWT_CACHE_MIN_REMAINING_SECS
                )
                .unwrap(),
            jwt1
        );
        // 119s remaining (< 120s) -> must re-sign fresh JWT.
        let jwt_refreshed = client
            .cached_app_jwt(
                101,
                &pem1,
                t0 + JWT_EXPIRY_SECS - JWT_CACHE_MIN_REMAINING_SECS + 1,
            )
            .unwrap();
        assert_ne!(jwt_refreshed, jwt1);
        // Rotated PEM for the same app_id -> distinct cache key, fresh JWT.
        let jwt_rotated = client.cached_app_jwt(101, &pem2, t0 + 10).unwrap();
        assert_ne!(jwt_rotated, jwt1);
        assert_ne!(jwt_rotated, jwt_refreshed);
        // Different app_id with same PEM -> distinct cache key.
        let jwt_other_app = client.cached_app_jwt(202, &pem1, t0 + 10).unwrap();
        assert_ne!(jwt_other_app, jwt1);

        // Back-to-back fetch_app_info -> find_repo_installation -> mint_installation_token reuse JWT.
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let server_handle = std::thread::spawn(move || {
            let responses = [
                r#"{"id":101,"slug":"vibex-ai","name":"Vibex AI"}"#,
                r#"{"id":555,"permissions":{"contents":"write"}}"#,
                r#"{"token":"ghs_test_token","expires_at":"2026-12-25T17:00:00Z"}"#,
            ];
            let mut auth_headers = Vec::new();
            for body in responses {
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
                let req_str = String::from_utf8_lossy(&req_buf);
                let auth = req_str
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("authorization")
                            .then(|| v.trim().to_string())
                    })
                    .unwrap_or_default();
                auth_headers.push(auth);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            auth_headers
        });

        let http_client = GitHubAppClient::with_base_url(format!("http://{addr}"));
        let meta = http_client
            .fetch_app_info("github.com", 101, &pem1)
            .await
            .expect("fetch_app_info");
        assert_eq!(meta.slug, "vibex-ai");
        let inst = http_client
            .find_repo_installation("github.com", 101, &pem1, "vibex-ai", "vibex")
            .await
            .expect("find_repo_installation");
        assert_eq!(inst.installation_id, 555);
        let token = http_client
            .mint_installation_token(
                "github.com",
                101,
                &pem1,
                inst.installation_id,
                Some("vibex"),
            )
            .await
            .expect("mint_installation_token");
        assert_eq!(token.token, "ghs_test_token");

        let auth_headers = server_handle.join().expect("server thread");
        assert_eq!(auth_headers.len(), 3);
        assert!(auth_headers[0].starts_with("Bearer "));
        assert_eq!(auth_headers[0], auth_headers[1]);
        assert_eq!(auth_headers[1], auth_headers[2]);
    }

    #[test]
    fn same_origin_check_allows_matching_origin_and_refuses_downgrades_or_cross_origin() {
        let origin = reqwest::Url::parse("https://api.github.com/repos/old/repo/installation")
            .expect("origin url");
        assert!(is_same_origin(
            &origin,
            &reqwest::Url::parse("https://API.GITHUB.COM:443/repositories/42/installation")
                .unwrap()
        ));
        // HTTPS -> HTTP downgrade must be refused.
        assert!(!is_same_origin(
            &origin,
            &reqwest::Url::parse("http://api.github.com/repositories/42/installation").unwrap()
        ));
        // Cross-host redirect must be refused.
        assert!(!is_same_origin(
            &origin,
            &reqwest::Url::parse("https://evil.example/repositories/42/installation").unwrap()
        ));
        // Port change must be refused.
        assert!(!is_same_origin(
            &origin,
            &reqwest::Url::parse("https://api.github.com:8443/repositories/42/installation")
                .unwrap()
        ));
    }

    #[tokio::test]
    async fn github_app_client_follows_same_origin_307_and_enforces_hop_cap() {
        use std::io::{Read as _, Write as _};

        let Some(pem) = generate_test_rsa_pem() else {
            return;
        };

        // 1. Single same-origin 307 redirect on find_repo_installation succeeds.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let server_handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for step in 0..2 {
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
                requests.push(String::from_utf8_lossy(&req_buf).into_owned());
                let resp = if step == 0 {
                    format!(
                        "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{addr}/repositories/777/installation\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                } else {
                    let body = r#"{"id":888,"permissions":{"contents":"write"}}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                };
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            requests
        });

        let client = GitHubAppClient::with_base_url(format!("http://{addr}"));
        let info = client
            .find_repo_installation("github.com", 42, &pem, "old-org", "old-repo")
            .await
            .expect("same-origin 307 redirect must succeed");
        assert_eq!(info.installation_id, 888);
        let requests = server_handle.join().expect("server thread");
        assert_eq!(requests.len(), 2);
        assert!(
            requests[1]
                .lines()
                .next()
                .unwrap_or("")
                .starts_with("GET /repositories/777/installation ")
        );

        // 2. Up to 5 same-origin hops succeed; 6th hop is refused.
        for (hops, should_succeed) in [(5usize, true), (6usize, false)] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback");
            let addr = listener.local_addr().expect("local addr");
            let server_handle = std::thread::spawn(move || {
                let expected_conns = if should_succeed { hops + 1 } else { hops };
                for step in 0..expected_conns {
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
                    let resp = if step < hops {
                        format!(
                            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{addr}/hop/{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            step + 1
                        )
                    } else {
                        let body = r#"{"id":999,"permissions":{}}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                    };
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
            });

            let client = GitHubAppClient::with_base_url(format!("http://{addr}"));
            let res = client
                .find_repo_installation("github.com", 42, &pem, "org", "repo")
                .await;
            let _ = server_handle.join();
            if should_succeed {
                assert_eq!(res.expect("5 hops must succeed").installation_id, 999);
            } else {
                let err = res.expect_err("6th hop must be rejected");
                assert!(
                    err.to_string()
                        .contains("too many GitHub App API redirects"),
                    "unexpected hop-limit error: {err}"
                );
            }
        }
    }

    #[tokio::test]
    async fn github_app_client_refuses_cross_origin_redirects_without_contacting_target() {
        let Some(pem) = generate_test_rsa_pem() else {
            return;
        };

        for (status_line, code) in [("302 Found", 302u16), ("307 Temporary Redirect", 307u16)] {
            let evil_listener =
                std::net::TcpListener::bind("127.0.0.1:0").expect("bind evil loopback");
            let evil_addr = evil_listener.local_addr().expect("evil local addr");
            evil_listener
                .set_nonblocking(true)
                .expect("set nonblocking");

            let redirect_resp = format!(
                "HTTP/1.1 {status_line}\r\nLocation: http://{evil_addr}/steal-jwt\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .into_bytes();
            let (base_url, handle) = spawn_single_response_server(redirect_resp);

            let client = GitHubAppClient::with_base_url(base_url);
            let err = client
                .find_repo_installation("github.com", 42, &pem, "vibex-ai", "vibex")
                .await
                .expect_err(&format!("cross-origin {code} redirect must be refused"));
            let _ = handle.join();

            assert!(
                err.to_string()
                    .contains("refused cross-origin GitHub App API redirect"),
                "unexpected error for cross-origin {code}: {err}"
            );
            assert!(
                matches!(
                    evil_listener.accept(),
                    Err(ref io_err) if io_err.kind() == std::io::ErrorKind::WouldBlock
                ),
                "second origin must never be contacted or receive Authorization on cross-origin {code}"
            );
        }
    }

    #[test]
    fn github_app_jwt_cache_recovers_after_mutex_poisoning() {
        let Some(pem) = generate_test_rsa_pem() else {
            return;
        };

        let client = GitHubAppClient::new();
        let cache_to_poison = Arc::clone(&client.jwt_cache);
        let poison_res = std::thread::spawn(move || {
            let _guard = cache_to_poison.lock().expect("lock before panic");
            panic!("simulated jwt_cache panic");
        })
        .join();
        assert!(poison_res.is_err());
        assert!(client.jwt_cache.is_poisoned());

        let t0 = 1_766_640_000_i64;
        let first = client
            .cached_app_jwt(404, &pem, t0)
            .expect("cached_app_jwt must recover poisoned mutex");
        // Calling 10s later should hit the recovered cache and return the exact same JWT
        // (re-signing at t0 + 10 would produce a different `iat`/`exp` and different token).
        let second = client
            .cached_app_jwt(404, &pem, t0 + 10)
            .expect("cached_app_jwt must keep caching after poison recovery");
        assert_eq!(first, second);
    }

    struct TempGitDir(PathBuf);

    impl TempGitDir {
        fn new(label: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "vibex-forge-ghapp-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp git test dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempGitDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn read_git_remote_url_bounds_pointers_and_config_and_rejects_symlinks() {
        let valid_cfg = "[remote \"origin\"]\n\turl = https://github.com/vibex-ai/vibex.git\n";

        // 1. Standard `.git/config` workspace works.
        let standard = TempGitDir::new("standard");
        std::fs::create_dir_all(standard.path().join(".git")).unwrap();
        std::fs::write(standard.path().join(".git").join("config"), valid_cfg).unwrap();
        assert_eq!(
            read_git_remote_url_from_workspace(standard.path(), "origin").as_deref(),
            Some("https://github.com/vibex-ai/vibex.git")
        );

        // 2. Worktree `.git` pointer + `commondir` resolves common `.git/config`.
        let worktree_root = TempGitDir::new("worktree");
        let common_git = worktree_root.path().join("common.git");
        let wt_git = common_git.join("worktrees").join("wt1");
        let wt_checkout = worktree_root.path().join("checkout");
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::create_dir_all(&wt_checkout).unwrap();
        std::fs::write(common_git.join("config"), valid_cfg).unwrap();
        std::fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            wt_checkout.join(".git"),
            format!("gitdir: {}\n", wt_git.display()),
        )
        .unwrap();
        assert_eq!(
            read_git_remote_url_from_workspace(&wt_checkout, "origin").as_deref(),
            Some("https://github.com/vibex-ai/vibex.git")
        );

        // 3. Oversized `.git/config` (> 1 MiB) is rejected cleanly.
        let huge_cfg = TempGitDir::new("huge-config");
        std::fs::create_dir_all(huge_cfg.path().join(".git")).unwrap();
        let mut huge_bytes = valid_cfg.as_bytes().to_vec();
        huge_bytes.resize((MAX_GIT_CONFIG_FILE_BYTES as usize) + 1, b'\n');
        std::fs::write(huge_cfg.path().join(".git").join("config"), huge_bytes).unwrap();
        assert!(read_git_remote_url_from_workspace(huge_cfg.path(), "origin").is_none());

        // 4. Oversized `.git` pointer (> 8 KiB) is rejected cleanly.
        let huge_ptr = TempGitDir::new("huge-pointer");
        let mut ptr_bytes = format!("gitdir: {}\n", wt_git.display()).into_bytes();
        ptr_bytes.resize((MAX_GIT_POINTER_FILE_BYTES as usize) + 1, b' ');
        std::fs::write(huge_ptr.path().join(".git"), ptr_bytes).unwrap();
        assert!(read_git_remote_url_from_workspace(huge_ptr.path(), "origin").is_none());

        // 5. Oversized `commondir` (> 8 KiB) is ignored safely.
        let huge_common = TempGitDir::new("huge-commondir");
        let hc_git = huge_common.path().join("gitdir");
        std::fs::create_dir_all(&hc_git).unwrap();
        let mut common_bytes = b"../..\n".to_vec();
        common_bytes.resize((MAX_GIT_POINTER_FILE_BYTES as usize) + 1, b' ');
        std::fs::write(hc_git.join("commondir"), common_bytes).unwrap();
        std::fs::write(
            huge_common.path().join(".git"),
            format!("gitdir: {}\n", hc_git.display()),
        )
        .unwrap();
        assert!(read_git_remote_url_from_workspace(huge_common.path(), "origin").is_none());

        // 6. Symlinked `.git` directory or file inside workspace_root is rejected.
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;

            let sym_dir_ws = TempGitDir::new("symlink-dotgit-dir");
            symlink(standard.path().join(".git"), sym_dir_ws.path().join(".git")).unwrap();
            assert!(
                read_git_remote_url_from_workspace(sym_dir_ws.path(), "origin").is_none(),
                "symlinked .git directory must be rejected"
            );

            let sym_file_ws = TempGitDir::new("symlink-dotgit-file");
            symlink(wt_checkout.join(".git"), sym_file_ws.path().join(".git")).unwrap();
            assert!(
                read_git_remote_url_from_workspace(sym_file_ws.path(), "origin").is_none(),
                "symlinked .git pointer file must be rejected"
            );
        }
    }
}
