//! GitHub App JWT authentication and short-lived Installation Access Token
//! minting/caching for Repo Steward automation (`<app-slug>[bot]`).
//!
//! Private key PEMs are NEVER persisted here — callers supply PEM material on
//! demand from the host secret store (OS Keychain or headless host secret file)
//! only when verifying an App or minting/refreshing a 1-hour `ghs_` token.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD};
use chrono::DateTime;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue, USER_AGENT};
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use vibex_core::unix_timestamp_ms;

use crate::error::{ForgeError, ForgeResult};
use crate::redaction::redact_text;

/// GitHub JWT clock-skew grace window (60 seconds in the past).
const JWT_IAT_BACKDATE_SECS: i64 = 60;
/// GitHub App JWT lifetime (9 minutes; GitHub enforces a 10-minute maximum).
const JWT_EXPIRY_SECS: i64 = 9 * 60;
/// Proactively refresh cached 1-hour installation tokens with 5 minutes remaining.
const TOKEN_REFRESH_MARGIN_MS: i64 = 5 * 60 * 1_000;
/// Fallback TTL when GitHub omits `expires_at` (55 minutes).
const DEFAULT_INSTALLATION_TOKEN_TTL_MS: i64 = 55 * 60 * 1_000;
/// HTTP timeout for GitHub App REST endpoints.
const GITHUB_APP_HTTP_TIMEOUT_SECS: u64 = 20;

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
/// PEM private key into a `ring::signature::RsaKeyPair`.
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
    let mut signature = vec![0u8; key_pair.public().modulus_len()];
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

/// REST client for GitHub App verification, installation discovery, and token minting.
#[derive(Clone)]
pub struct GitHubAppClient {
    http: reqwest::Client,
    base_url_override: Option<String>,
}

impl Default for GitHubAppClient {
    fn default() -> Self {
        Self::new()
    }
}

impl GitHubAppClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(GITHUB_APP_HTTP_TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            http,
            base_url_override: None,
        }
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        let mut client = Self::new();
        client.base_url_override = Some(base_url.into().trim_end_matches('/').to_string());
        client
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
        let jwt = sign_github_app_jwt(app_id, pem, now_secs)?;
        let url = format!("{}/app", self.api_base(host));
        let headers = Self::build_headers(Some(&jwt))?;

        let resp = self
            .http
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| {
                ForgeError::Io(redact_text(&format!("GitHub App GET /app failed: {e}")))
            })?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();

        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ForgeError::NotAuthenticated {
                host: host.to_string(),
                detail: "GitHub App authentication failed (HTTP 401); check App ID and private key (.pem)"
                    .to_string(),
            });
        }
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
        let encoded = bot_login.trim().replace('[', "%5B").replace(']', "%5D");
        let url = format!("{}/users/{encoded}", self.api_base(host));
        let headers = Self::build_headers(None).ok()?;
        let resp = self.http.get(&url).headers(headers).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let json: Value = resp.json().await.ok()?;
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
        let jwt = sign_github_app_jwt(app_id, pem, now_secs)?;
        let url = format!(
            "{}/repos/{}/{}/installation",
            self.api_base(host),
            owner.trim(),
            repo_name.trim()
        );
        let headers = Self::build_headers(Some(&jwt))?;

        let resp = self
            .http
            .get(&url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| {
                ForgeError::Io(redact_text(&format!(
                    "GitHub App installation lookup failed: {e}"
                )))
            })?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();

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
        let jwt = sign_github_app_jwt(app_id, pem, now_secs)?;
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
                ForgeError::Io(redact_text(&format!(
                    "GitHub App installation token request failed: {e}"
                )))
            })?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();

        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ForgeError::NotAuthenticated {
                host: host.to_string(),
                detail: "GitHub App JWT rejected (HTTP 401); verify App ID, system clock, and private key"
                    .to_string(),
            });
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{KeyPair as _, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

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
}
