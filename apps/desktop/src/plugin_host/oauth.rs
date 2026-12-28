//! Plugin-level OAuth 2.0 / PKCE authorization engine (`vibex.auth.*`).
//!
//! Spawns a short-lived loopback callback listener on `127.0.0.1:0`, opens the
//! system browser to the plugin's declared `contributes.oauth.authorizeUrl`,
//! exchanges the authorization code at `tokenUrl` strictly in Rust (supporting
//! both HTTP Basic and form-body client authentication as well as RFC 7636
//! S256 PKCE), and persists tokens exclusively inside the OS Keychain / host
//! secret store via [`PluginConfigService::store_plugin_oauth_tokens`].

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use url::Url;
use uuid::Uuid;
use vibex_config_switch::PluginConfigService;
use vibex_core::{
    PluginId, PluginOAuthContribution, PluginOAuthGrantFlow, PluginOAuthRedirectMode,
    PluginOAuthStatus, is_valid_plugin_public_https_url, unix_timestamp_ms,
};

use super::http_proxy::{BoundedBodyError, read_bounded_response_text};

const OAUTH_CALLBACK_TIMEOUT: Duration = Duration::from_secs(180);
const OAUTH_CALLBACK_CONN_READ_TIMEOUT: Duration = Duration::from_secs(3);
const OAUTH_HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const OAUTH_HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const OAUTH_MAX_CONCURRENT_CONNECTIONS: usize = 16;
const OAUTH_MAX_HTTP_REQUEST_BYTES: usize = 8 * 1024;
const OAUTH_REFRESH_SKEW_MS: i64 = 60_000;
const MAX_OAUTH_TOKEN_RESPONSE_BYTES: usize = 256 * 1024;

type CustomSchemeWaiterMap =
    StdMutex<HashMap<String, tokio::sync::oneshot::Sender<Result<String, String>>>>;

/// Process-wide waiter registry for `vibex://oauth/callback/<slug>` custom URL
/// scheme callbacks (P0-4).
fn custom_scheme_waiters() -> &'static CustomSchemeWaiterMap {
    static WAITERS: OnceLock<CustomSchemeWaiterMap> = OnceLock::new();
    WAITERS.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn custom_scheme_inbox_path(home_dir: &Path, state: &str) -> PathBuf {
    home_dir
        .join("plugins")
        .join("tmp")
        .join("oauth-callback")
        .join(format!("{state}.url"))
}

/// Persists a `vibex://oauth/callback/...` deep-link URL passed via CLI to a
/// second instance so the primary running desktop process receives it cleanly.
pub fn write_plugin_oauth_deep_link_inbox(home_dir: &Path, raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url.trim()) else {
        return false;
    };
    if parsed.scheme() != "vibex" || parsed.host_str() != Some("oauth") {
        return false;
    }
    let state = parsed
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()));
    let Some(state) = state else {
        return false;
    };
    let path = custom_scheme_inbox_path(home_dir, &state);
    if let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    std::fs::write(path, raw_url.trim().as_bytes()).is_ok()
}

/// Delivers an in-process `vibex://oauth/callback/...` deep link directly to
/// an awaiting OAuth flow (used by macOS `on_open_urls` or tests).
pub fn deliver_plugin_oauth_deep_link(raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url.trim()) else {
        return false;
    };
    if parsed.scheme() != "vibex" || parsed.host_str() != Some("oauth") {
        return false;
    }
    let params: BTreeMap<String, String> = parsed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let Some(state) = params.get("state").filter(|s| !s.is_empty()) else {
        return false;
    };
    let outcome = if let Some(err) = params.get("error") {
        Err(format!("auth/oauth_denied: provider returned `{err}`"))
    } else if let Some(code) = params.get("code").filter(|c| !c.trim().is_empty()) {
        Ok(code.clone())
    } else {
        Err("auth/missing_code: callback lacked authorization code".to_owned())
    };
    let tx = custom_scheme_waiters()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(state);
    if let Some(sender) = tx {
        let _ = sender.send(outcome);
        true
    } else {
        false
    }
}

async fn bind_oauth_loopback_listener(
    oauth: &PluginOAuthContribution,
) -> Result<(TcpListener, String, String), String> {
    let callback_path = oauth
        .redirect_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.starts_with('/'))
        .unwrap_or("/oauth/callback")
        .to_owned();
    match oauth.redirect_mode {
        PluginOAuthRedirectMode::LoopbackFixed => {
            for &port in &oauth.redirect_ports {
                if port < 1024 {
                    continue;
                }
                if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
                    let uri = format!("http://127.0.0.1:{port}{callback_path}");
                    return Ok((listener, uri, callback_path));
                }
            }
            Err(format!(
                "auth/fixed_port_unavailable: none of the declared OAuth loopback ports {:?} are available",
                oauth.redirect_ports
            ))
        }
        PluginOAuthRedirectMode::LoopbackEphemeral | PluginOAuthRedirectMode::CustomScheme => {
            let listener = TcpListener::bind(("127.0.0.1", 0))
                .await
                .map_err(|err| format!("auth/loopback_bind_failed: {err}"))?;
            let port = listener
                .local_addr()
                .map_err(|err| format!("auth/loopback_addr_failed: {err}"))?
                .port();
            let uri = format!("http://127.0.0.1:{port}{callback_path}");
            Ok((listener, uri, callback_path))
        }
    }
}

async fn await_custom_scheme_callback(
    home_dir: Option<&Path>,
    expected_state: &str,
) -> Result<String, String> {
    let (tx, mut rx) = tokio::sync::oneshot::channel::<Result<String, String>>();
    custom_scheme_waiters()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(expected_state.to_owned(), tx);

    let inbox_path = home_dir.map(|dir| custom_scheme_inbox_path(dir, expected_state));
    let deadline = tokio::time::Instant::now() + OAUTH_CALLBACK_TIMEOUT;
    let res = loop {
        if tokio::time::Instant::now() >= deadline {
            break Err(
                "auth/oauth_timeout: custom-scheme OAuth callback timed out after 3 minutes"
                    .to_owned(),
            );
        }
        if let Some(ref path) = inbox_path
            && let Ok(raw) = std::fs::read_to_string(path)
        {
            let _ = std::fs::remove_file(path);
            let _ = deliver_plugin_oauth_deep_link(&raw);
        }
        tokio::select! {
            received = &mut rx => {
                break match received {
                    Ok(inner) => inner,
                    Err(_) => Err("auth/oauth_cancelled: callback channel closed".to_owned()),
                };
            }
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }
    };
    custom_scheme_waiters()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(expected_state);
    res
}

fn shared_oauth_http_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(OAUTH_HTTP_CONNECT_TIMEOUT)
                .timeout(OAUTH_HTTP_TIMEOUT)
                .user_agent("Vibex-Plugin-OAuth/0.2")
                .build()
                .map_err(|err| format!("auth/http_client_failed: {err}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[cfg(test)]
fn test_loopback_oauth_http_client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(OAUTH_HTTP_CONNECT_TIMEOUT)
                .timeout(OAUTH_HTTP_TIMEOUT)
                .user_agent("Vibex-Plugin-OAuth/0.2")
                .build()
                .map_err(|err| format!("auth/http_client_failed: {err}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn parse_oauth_token_endpoint(
    raw: &str,
    require_public_https: bool,
) -> Result<reqwest::Url, String> {
    if require_public_https && !is_valid_plugin_public_https_url(raw) {
        return Err(
            "validation/oauth_url_invalid: OAuth token endpoint must be a public https:// URL"
                .to_owned(),
        );
    }
    let parsed = reqwest::Url::parse(raw.trim())
        .map_err(|err| format!("validation/oauth_url_invalid: {err}"))?;
    if require_public_https && parsed.scheme() != "https" {
        return Err(
            "validation/oauth_url_invalid: OAuth token endpoint must be a public https:// URL"
                .to_owned(),
        );
    }
    Ok(parsed)
}

type OAuthRefreshLockKey = (PathBuf, String);

fn canonical_home_dir(home_dir: &Path) -> PathBuf {
    std::fs::canonicalize(home_dir).unwrap_or_else(|_| home_dir.to_path_buf())
}

/// Returns the process-wide per-`(canonical home_dir, plugin_id)` async mutex
/// serializing concurrent OAuth token refreshes.
///
/// Entries are held via [`Weak`] references so idle plugins do not retain memory
/// after all in-flight refreshes complete.
fn oauth_refresh_lock_for(home_dir: &Path, plugin_id: &PluginId) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<StdMutex<HashMap<OAuthRefreshLockKey, Weak<tokio::sync::Mutex<()>>>>> =
        OnceLock::new();
    let map = LOCKS.get_or_init(|| StdMutex::new(HashMap::new()));
    let key = (canonical_home_dir(home_dir), plugin_id.as_str().to_owned());
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    guard.retain(|_, weak| weak.strong_count() > 0);
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    guard.insert(key, Arc::downgrade(&lock));
    lock
}

async fn read_oauth_token_response_text(
    response: reqwest::Response,
    max_bytes: usize,
) -> Result<String, String> {
    read_bounded_response_text(response, max_bytes)
        .await
        .map_err(|err| match err {
            BoundedBodyError::TooLarge { max_bytes } => {
                format!("auth/token_read_failed: OAuth token response exceeded {max_bytes} bytes")
            }
            BoundedBodyError::Read(read_err) => format!("auth/token_read_failed: {read_err}"),
        })
}

/// Returns `true` when an OAuth access token with `expires_at_ms` is expired
/// or will expire within the safety skew window (`60 s`).
pub fn oauth_token_needs_refresh(expires_at_ms: Option<i64>, now_ms: i64) -> bool {
    expires_at_ms.is_some_and(|exp| exp <= now_ms.saturating_add(OAUTH_REFRESH_SKEW_MS))
}

/// Ensures the stored OAuth access token for `plugin_id` is still fresh,
/// automatically exchanging the Keychain-held `refresh_token` at `tokenUrl`
/// when near or past expiry.
///
/// Returns `Ok(true)` if a refresh occurred, `Ok(false)` if the current token
/// is still valid (or non-expiring), or an error if refresh fails.
pub async fn ensure_fresh_plugin_oauth_access_token(
    home_dir: &Path,
    plugin_id: &PluginId,
    contribution: &PluginOAuthContribution,
) -> Result<bool, String> {
    ensure_fresh_plugin_oauth_access_token_inner(home_dir, plugin_id, contribution, true).await
}

async fn ensure_fresh_plugin_oauth_access_token_inner(
    home_dir: &Path,
    plugin_id: &PluginId,
    contribution: &PluginOAuthContribution,
    require_public_https: bool,
) -> Result<bool, String> {
    let service = PluginConfigService::new(home_dir, home_dir.join("vibex.db"));
    // Fast-path check: skip locking when disconnected or clearly still fresh.
    let initial_status = service
        .plugin_oauth_status(plugin_id)
        .map_err(|e| format!("auth/status_lookup_failed: {}", e.message))?;
    if !initial_status.connected
        || !oauth_token_needs_refresh(initial_status.expires_at_ms, unix_timestamp_ms())
    {
        return Ok(false);
    }

    // Single-flight synchronization per (canonical home_dir, plugin_id) to prevent
    // concurrent requests from racing on rotating refresh tokens.
    let refresh_lock = oauth_refresh_lock_for(home_dir, plugin_id);
    let _refresh_guard = refresh_lock.lock().await;

    // Re-check freshness after acquiring the lock: if a concurrent caller
    // already completed the refresh while we waited, return Ok(false) immediately.
    let status = service
        .plugin_oauth_status(plugin_id)
        .map_err(|e| format!("auth/status_lookup_failed: {}", e.message))?;
    if !status.connected || !oauth_token_needs_refresh(status.expires_at_ms, unix_timestamp_ms()) {
        return Ok(false);
    }
    let Some(refresh_token) = service
        .resolve_plugin_oauth_refresh_token(plugin_id)
        .map_err(|e| format!("auth/secret_lookup_failed: {}", e.message))?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    else {
        if contribution.grant_flow == PluginOAuthGrantFlow::ClientCredentials {
            let pid = plugin_id.clone();
            let dir = home_dir.to_path_buf();
            tokio::task::spawn_blocking(move || {
                let svc = PluginConfigService::new(&dir, dir.join("vibex.db"));
                svc.connect_plugin_oauth_client_credentials(&pid)
            })
            .await
            .map_err(|err| format!("auth/refresh_join_failed: {err}"))?
            .map_err(|err| format!("{}: {}", err.code, err.message))?;
            return Ok(true);
        }
        return Err(
            "auth/token_expired: OAuth access token expired and no refresh token is available; reconnect the account in plugin settings"
                .to_owned(),
        );
    };

    let endpoint = parse_oauth_token_endpoint(&contribution.token_url, require_public_https)?;

    let client_id = resolve_client_id(&service, plugin_id, contribution)?;
    let client_secret = match contribution.client_secret_setting.as_deref() {
        Some(key) if !key.trim().is_empty() => service
            .resolve_plugin_secret_plaintext(plugin_id, key.trim())
            .map_err(|e| format!("auth/secret_lookup_failed: {}", e.message))?,
        _ => None,
    };

    let client = if require_public_https {
        shared_oauth_http_client()?
    } else {
        #[cfg(test)]
        {
            test_loopback_oauth_http_client()?
        }
        #[cfg(not(test))]
        {
            return Err(
                "validation/oauth_url_invalid: OAuth token endpoint must be a public https:// URL"
                    .to_owned(),
            );
        }
    };

    let use_basic = contribution
        .token_auth_method
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("basic"));

    let mut request = client
        .post(endpoint)
        .header(reqwest::header::ACCEPT, "application/json");

    if use_basic {
        let secret = client_secret.as_deref().ok_or_else(|| {
            "auth/missing_client_secret: configure OAuth Client Secret in plugin settings before refreshing"
                .to_owned()
        })?;
        let basic = BASE64_STANDARD.encode(format!("{client_id}:{secret}"));
        request = request.header(reqwest::header::AUTHORIZATION, format!("Basic {basic}"));
        let mut body = serde_json::Map::new();
        body.insert(
            "grant_type".to_owned(),
            Value::String("refresh_token".to_owned()),
        );
        body.insert(
            "refresh_token".to_owned(),
            Value::String(refresh_token.clone()),
        );
        request = request.json(&Value::Object(body));
    } else {
        let mut form: Vec<(&str, String)> = vec![
            ("grant_type", "refresh_token".to_owned()),
            ("refresh_token", refresh_token.clone()),
            ("client_id", client_id),
        ];
        if let Some(secret) = &client_secret {
            form.push(("client_secret", secret.clone()));
        }
        let encoded_body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form.iter().map(|(k, v)| (*k, v.as_str())))
            .finish();
        request = request
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(encoded_body);
    }

    let response = request
        .send()
        .await
        .map_err(|err| format!("auth/token_refresh_failed: {err}"))?;
    let status_code = response.status();
    if !status_code.is_success() {
        return Err(format!(
            "auth/token_refresh_rejected: provider returned HTTP {}",
            status_code.as_u16()
        ));
    }
    let payload_text =
        read_oauth_token_response_text(response, MAX_OAUTH_TOKEN_RESPONSE_BYTES).await?;

    let token_json: Value = serde_json::from_str(&payload_text)
        .map_err(|err| format!("auth/token_parse_failed: {err}"))?;
    let new_access_token = token_json
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "auth/token_missing: refresh response lacked `access_token`".to_owned())?;
    let next_refresh_token = token_json
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&refresh_token);
    let expires_at_ms = token_json
        .get("expires_in")
        .and_then(Value::as_i64)
        .filter(|secs| *secs > 0)
        .map(|secs| unix_timestamp_ms() + secs.saturating_mul(1_000));
    let account_label = extract_oauth_account_label(&token_json).or(status.account_label);
    let scopes = token_json
        .get("scope")
        .and_then(Value::as_str)
        .map(|s| {
            s.split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<String>>()
        })
        .filter(|list| !list.is_empty())
        .unwrap_or_else(|| {
            if status.scopes.is_empty() {
                contribution.scopes.clone()
            } else {
                status.scopes
            }
        });

    service
        .store_plugin_oauth_tokens(
            plugin_id,
            new_access_token,
            Some(next_refresh_token),
            expires_at_ms,
            account_label.as_deref(),
            scopes,
        )
        .map_err(|err| format!("auth/store_failed: {}", err.message))?;
    Ok(true)
}

/// Runs a full OAuth 2.0 flow (`authorization_code` with ephemeral loopback,
/// fixed loopback ports, or `vibex://` custom URL scheme; or
/// `client_credentials`) for a connector plugin and stores exchanged tokens
/// strictly in the host Keychain.
pub async fn run_plugin_oauth_connect(
    home_dir: &Path,
    plugin_id: &PluginId,
    contribution: &PluginOAuthContribution,
) -> Result<PluginOAuthStatus, String> {
    if contribution.grant_flow == PluginOAuthGrantFlow::ClientCredentials {
        let dir = home_dir.to_path_buf();
        let pid = plugin_id.clone();
        return tokio::task::spawn_blocking(move || {
            let svc = PluginConfigService::new(&dir, dir.join("vibex.db"));
            svc.connect_plugin_oauth_client_credentials(&pid)
        })
        .await
        .map_err(|err| format!("auth/join_failed: {err}"))?
        .map_err(|err| format!("{}: {}", err.code, err.message));
    }
    if contribution.grant_flow == PluginOAuthGrantFlow::DeviceCode {
        return Err(
            "auth/device_code_requires_settings_ui: connect this plugin from Config Center -> Plugins -> Settings to display the one-time device verification code"
                .to_owned(),
        );
    }

    if !is_valid_plugin_public_https_url(&contribution.authorize_url) {
        return Err(
            "validation/oauth_url_invalid: OAuth endpoints must be public https:// URLs".to_owned(),
        );
    }
    let endpoint = parse_oauth_token_endpoint(&contribution.token_url, true)?;

    let service = PluginConfigService::new(home_dir, home_dir.join("vibex.db"));

    // Resolve client_id (user setting > manifest defaultClientId).
    let client_id = resolve_client_id(&service, plugin_id, contribution)?;
    let client_secret = match contribution.client_secret_setting.as_deref() {
        Some(key) if !key.trim().is_empty() => service
            .resolve_plugin_secret_plaintext(plugin_id, key.trim())
            .map_err(|e| format!("auth/secret_lookup_failed: {}", e.message))?,
        _ => None,
    };

    let (listener_opt, redirect_uri, callback_path) = match contribution.redirect_mode {
        PluginOAuthRedirectMode::CustomScheme => (
            None,
            format!("vibex://oauth/callback/{}", plugin_id.slug()),
            "/oauth/callback".to_owned(),
        ),
        PluginOAuthRedirectMode::LoopbackEphemeral | PluginOAuthRedirectMode::LoopbackFixed => {
            let (listener, uri, path) = bind_oauth_loopback_listener(contribution).await?;
            (Some(listener), uri, path)
        }
    };

    let state = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let pkce_verifier = contribution
        .pkce
        .then(|| format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()));
    let pkce_challenge = pkce_verifier.as_deref().map(|verifier| {
        let digest = Sha256::digest(verifier.as_bytes());
        URL_SAFE_NO_PAD.encode(digest)
    });

    let mut auth_url = Url::parse(&contribution.authorize_url)
        .map_err(|err| format!("validation/oauth_url_invalid: {err}"))?;
    {
        let mut qp = auth_url.query_pairs_mut();
        qp.append_pair("response_type", "code");
        qp.append_pair("client_id", &client_id);
        qp.append_pair("redirect_uri", &redirect_uri);
        qp.append_pair("state", &state);
        if !contribution.scopes.is_empty() {
            qp.append_pair("scope", &contribution.scopes.join(" "));
        }
        if let Some(challenge) = &pkce_challenge {
            qp.append_pair("code_challenge", challenge);
            qp.append_pair("code_challenge_method", "S256");
        }
        for (k, v) in &contribution.extra_authorize_params {
            if !k.trim().is_empty() {
                qp.append_pair(k.trim(), v.trim());
            }
        }
    }

    crate::platform::open_external_url(auth_url.as_str())
        .map_err(|err| format!("auth/browser_open_failed: {err}"))?;

    let code = match listener_opt {
        Some(listener) => {
            await_loopback_callback_on_path(
                listener,
                &state,
                &contribution.provider_name,
                &callback_path,
            )
            .await?
        }
        None => await_custom_scheme_callback(Some(home_dir), &state).await?,
    };

    // Exchange authorization code for access/refresh tokens.
    let client = shared_oauth_http_client()?;

    let use_basic = contribution
        .token_auth_method
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("basic"));

    let mut request = client
        .post(endpoint)
        .header(reqwest::header::ACCEPT, "application/json");

    if use_basic {
        let secret = client_secret.as_deref().ok_or_else(|| {
            "auth/missing_client_secret: configure OAuth Client Secret in plugin settings before connecting"
                .to_owned()
        })?;
        let basic = BASE64_STANDARD.encode(format!("{client_id}:{secret}"));
        request = request.header(reqwest::header::AUTHORIZATION, format!("Basic {basic}"));
        let mut body = serde_json::Map::new();
        body.insert(
            "grant_type".to_owned(),
            Value::String("authorization_code".to_owned()),
        );
        body.insert("code".to_owned(), Value::String(code));
        body.insert("redirect_uri".to_owned(), Value::String(redirect_uri));
        if let Some(verifier) = &pkce_verifier {
            body.insert("code_verifier".to_owned(), Value::String(verifier.clone()));
        }
        request = request.json(&Value::Object(body));
    } else {
        let mut form: Vec<(&str, String)> = vec![
            ("grant_type", "authorization_code".to_owned()),
            ("code", code),
            ("redirect_uri", redirect_uri),
            ("client_id", client_id),
        ];
        if let Some(secret) = &client_secret {
            form.push(("client_secret", secret.clone()));
        }
        if let Some(verifier) = &pkce_verifier {
            form.push(("code_verifier", verifier.clone()));
        }
        let encoded_body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(form.iter().map(|(k, v)| (*k, v.as_str())))
            .finish();
        request = request
            .header(
                reqwest::header::CONTENT_TYPE,
                "application/x-www-form-urlencoded",
            )
            .body(encoded_body);
    }

    let response = request
        .send()
        .await
        .map_err(|err| format!("auth/token_exchange_failed: {err}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "auth/token_exchange_rejected: provider returned HTTP {}",
            status.as_u16()
        ));
    }
    let payload_text =
        read_oauth_token_response_text(response, MAX_OAUTH_TOKEN_RESPONSE_BYTES).await?;

    let token_json: Value = serde_json::from_str(&payload_text)
        .map_err(|err| format!("auth/token_parse_failed: {err}"))?;
    let access_token = token_json
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "auth/token_missing: provider response lacked `access_token`".to_owned())?;
    let refresh_token = token_json
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let expires_at_ms = token_json
        .get("expires_in")
        .and_then(Value::as_i64)
        .filter(|secs| *secs > 0)
        .map(|secs| unix_timestamp_ms() + secs.saturating_mul(1_000));
    let account_label = extract_oauth_account_label(&token_json);
    let scopes = token_json
        .get("scope")
        .and_then(Value::as_str)
        .map(|s| {
            s.split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<String>>()
        })
        .filter(|list| !list.is_empty())
        .unwrap_or_else(|| contribution.scopes.clone());

    service
        .store_plugin_oauth_tokens(
            plugin_id,
            access_token,
            refresh_token,
            expires_at_ms,
            account_label.as_deref(),
            scopes,
        )
        .map_err(|err| format!("auth/store_failed: {}", err.message))
}

/// Runs the browser + loopback callback half of an OAuth 2.0 / PKCE flow using
/// non-secret [`vibex_core::PluginOAuthConnectParams`] fetched from a local or
/// remote authority, returning the callback code payload so the authority can
/// perform the token exchange with its Keychain-stored `client_secret`.
pub async fn run_remote_plugin_oauth_connect(
    params: vibex_core::PluginOAuthConnectParams,
) -> Result<vibex_core::PluginOAuthCodeExchangeRequest, String> {
    let oauth = &params.oauth;
    if !is_valid_plugin_public_https_url(&oauth.authorize_url)
        || !is_valid_plugin_public_https_url(&oauth.token_url)
    {
        return Err(
            "validation/oauth_url_invalid: OAuth endpoints must be public https:// URLs".to_owned(),
        );
    }

    let (listener_opt, redirect_uri, callback_path) = match oauth.redirect_mode {
        PluginOAuthRedirectMode::CustomScheme => (
            None,
            format!("vibex://oauth/callback/{}", params.plugin_id.slug()),
            "/oauth/callback".to_owned(),
        ),
        PluginOAuthRedirectMode::LoopbackEphemeral | PluginOAuthRedirectMode::LoopbackFixed => {
            let (listener, uri, path) = bind_oauth_loopback_listener(oauth).await?;
            (Some(listener), uri, path)
        }
    };

    let state = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let pkce_verifier = oauth
        .pkce
        .then(|| format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple()));
    let pkce_challenge = pkce_verifier.as_deref().map(|verifier| {
        let digest = Sha256::digest(verifier.as_bytes());
        URL_SAFE_NO_PAD.encode(digest)
    });

    let mut auth_url = Url::parse(&oauth.authorize_url)
        .map_err(|err| format!("validation/oauth_url_invalid: {err}"))?;
    {
        let mut qp = auth_url.query_pairs_mut();
        qp.append_pair("response_type", "code");
        qp.append_pair("client_id", &params.client_id);
        qp.append_pair("redirect_uri", &redirect_uri);
        qp.append_pair("state", &state);
        if !oauth.scopes.is_empty() {
            qp.append_pair("scope", &oauth.scopes.join(" "));
        }
        if let Some(challenge) = &pkce_challenge {
            qp.append_pair("code_challenge", challenge);
            qp.append_pair("code_challenge_method", "S256");
        }
        for (k, v) in &oauth.extra_authorize_params {
            if !k.trim().is_empty() {
                qp.append_pair(k.trim(), v.trim());
            }
        }
    }

    crate::platform::open_external_url(auth_url.as_str())
        .map_err(|err| format!("auth/browser_open_failed: {err}"))?;

    let code = match listener_opt {
        Some(listener) => {
            await_loopback_callback_on_path(listener, &state, &oauth.provider_name, &callback_path)
                .await?
        }
        None => await_custom_scheme_callback(None, &state).await?,
    };
    Ok(vibex_core::PluginOAuthCodeExchangeRequest {
        plugin_id: params.plugin_id,
        code,
        redirect_uri,
        pkce_verifier,
    })
}

fn resolve_client_id(
    service: &PluginConfigService,
    plugin_id: &PluginId,
    oauth: &PluginOAuthContribution,
) -> Result<String, String> {
    if let Some(key) = oauth
        .client_id_setting
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Ok(val) =
            service.resolve_plugin_template_string(plugin_id, &format!("${{setting:{key}}}"))
        && !val.trim().is_empty()
    {
        return Ok(val.trim().to_owned());
    }
    if let Some(default_id) = oauth
        .default_client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Ok(default_id.to_owned());
    }
    Err(format!(
        "auth/missing_client_id: configure {} OAuth Client ID in plugin settings first",
        oauth.provider_name
    ))
}

fn extract_oauth_account_label(json: &Value) -> Option<String> {
    for key in [
        "workspace_name",
        "team_name",
        "account_name",
        "email",
        "login",
    ] {
        if let Some(s) = json
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s.to_owned());
        }
    }
    if let Some(name) = json
        .pointer("/owner/user/name")
        .or_else(|| json.pointer("/owner/user/person/email"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(name.to_owned());
    }
    None
}

enum LoopbackConnectionOutcome {
    Ignore,
    Done(Result<String, String>),
}

/// Reads an HTTP request header block from an accepted loopback socket under
/// `read_timeout`, looping until `\r\n\r\n`, EOF, or `OAUTH_MAX_HTTP_REQUEST_BYTES`.
///
/// Returns `None` for idle browser preconnect sockets that time out before
/// sending a complete request line (`\r\n`), empty EOF connections, or peers
/// that reset before delivering a request line.
async fn read_loopback_http_request(
    stream: &mut tokio::net::TcpStream,
    read_timeout: Duration,
) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];

    let _ = tokio::time::timeout(read_timeout, async {
        loop {
            let remaining = OAUTH_MAX_HTTP_REQUEST_BYTES.saturating_sub(buf.len());
            if remaining == 0 {
                break;
            }
            let to_read = remaining.min(chunk.len());
            match stream.read(&mut chunk[..to_read]).await {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    })
    .await;

    if buf.is_empty() || !buf.windows(2).any(|w| w == b"\r\n") {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

async fn handle_loopback_connection(
    mut stream: tokio::net::TcpStream,
    expected_state: &str,
    provider_name: &str,
    expected_path: &str,
    conn_read_timeout: Duration,
) -> LoopbackConnectionOutcome {
    let Some(req_text) = read_loopback_http_request(&mut stream, conn_read_timeout).await else {
        return LoopbackConnectionOutcome::Ignore;
    };
    let first_line = req_text.lines().next().unwrap_or_default();
    let path = first_line.split_whitespace().nth(1).unwrap_or("/");
    if !path.starts_with(expected_path) {
        let _ = tokio::time::timeout(
            conn_read_timeout,
            write_http_html(
                &mut stream,
                "404 Not Found",
                "<h3>Vibex OAuth Callback</h3><p>Waiting for authorization callback...</p>",
            ),
        )
        .await;
        return LoopbackConnectionOutcome::Ignore;
    }
    let parsed = match Url::parse(&format!("http://127.0.0.1{path}")) {
        Ok(url) => url,
        Err(err) => {
            return LoopbackConnectionOutcome::Done(Err(format!(
                "auth/callback_parse_failed: {err}"
            )));
        }
    };
    let params: BTreeMap<String, String> = parsed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    if let Some(error) = params.get("error") {
        let _ = tokio::time::timeout(
            conn_read_timeout,
            write_http_html(
                &mut stream,
                "400 Bad Request",
                "<h2>Authorization cancelled</h2><p>You can close this tab and return to Vibex.</p>",
            ),
        )
        .await;
        return LoopbackConnectionOutcome::Done(Err(format!(
            "auth/oauth_denied: provider returned `{error}`"
        )));
    }
    let returned_state = params.get("state").map(String::as_str).unwrap_or_default();
    if returned_state != expected_state {
        let _ = tokio::time::timeout(
            conn_read_timeout,
            write_http_html(
                &mut stream,
                "400 Bad Request",
                "<h2>Invalid OAuth state</h2><p>CSRF verification failed. Please retry from Vibex.</p>",
            ),
        )
        .await;
        return LoopbackConnectionOutcome::Done(Err(
            "auth/state_mismatch: OAuth CSRF state check failed".to_owned(),
        ));
    }
    let Some(code) = params.get("code").filter(|c| !c.trim().is_empty()).cloned() else {
        let _ = tokio::time::timeout(
            conn_read_timeout,
            write_http_html(
                &mut stream,
                "400 Bad Request",
                "<h2>Missing code</h2><p>No authorization code was returned.</p>",
            ),
        )
        .await;
        return LoopbackConnectionOutcome::Done(Err(
            "auth/missing_code: callback lacked authorization code".to_owned(),
        ));
    };
    let escaped = provider_name
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let html = format!(
        "<!doctype html><html><body style=\"font-family:system-ui,sans-serif;padding:40px;background:#0b1220;color:#e8f3fb;text-align:center\"><h2>Connected to {escaped}</h2><p>Authorization succeeded. You may close this tab and return to Vibex.</p></body></html>"
    );
    let _ = tokio::time::timeout(
        conn_read_timeout,
        write_http_html(&mut stream, "200 OK", &html),
    )
    .await;
    LoopbackConnectionOutcome::Done(Ok(code))
}

async fn await_loopback_callback_on_path(
    listener: TcpListener,
    expected_state: &str,
    provider_name: &str,
    expected_path: &str,
) -> Result<String, String> {
    await_loopback_callback_with_timeouts_on_path(
        listener,
        expected_state,
        provider_name,
        expected_path,
        OAUTH_CALLBACK_TIMEOUT,
        OAUTH_CALLBACK_CONN_READ_TIMEOUT,
    )
    .await
}

async fn await_loopback_callback_with_timeouts_on_path(
    listener: TcpListener,
    expected_state: &str,
    provider_name: &str,
    expected_path: &str,
    total_timeout: Duration,
    conn_read_timeout: Duration,
) -> Result<String, String> {
    let accept_result = tokio::time::timeout(total_timeout, async {
        let mut tasks: tokio::task::JoinSet<LoopbackConnectionOutcome> =
            tokio::task::JoinSet::new();
        loop {
            if tasks.len() >= OAUTH_MAX_CONCURRENT_CONNECTIONS {
                if let Some(Ok(LoopbackConnectionOutcome::Done(result))) = tasks.join_next().await {
                    return result;
                }
                continue;
            }

            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = accepted
                        .map_err(|err| format!("auth/callback_accept_failed: {err}"))?;
                    let state = expected_state.to_owned();
                    let provider = provider_name.to_owned();
                    let path = expected_path.to_owned();
                    tasks.spawn(async move {
                        handle_loopback_connection(stream, &state, &provider, &path, conn_read_timeout)
                            .await
                    });
                }
                Some(joined) = tasks.join_next(), if !tasks.is_empty() => {
                    if let Ok(LoopbackConnectionOutcome::Done(result)) = joined {
                        return result;
                    }
                }
            }
        }
    })
    .await;

    match accept_result {
        Ok(inner) => inner,
        Err(_) => Err("auth/oauth_timeout: authorization timed out after 3 minutes".to_owned()),
    }
}

async fn write_http_html(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    body: &str,
) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vibex_core::{
        InstalledPlugin, PLUGIN_MANIFEST_SCHEMA_VERSION, PluginAutoUpdatePolicy,
        PluginCapabilities, PluginCategory, PluginContributes, PluginLifecycleState,
        PluginManifest, PluginSourceKind, PluginTrustTier,
    };

    fn ensure_test_host_secret_store() {
        static SECRET_ROOT: OnceLock<tempfile::TempDir> = OnceLock::new();
        let dir = SECRET_ROOT.get_or_init(|| tempfile::tempdir().expect("oauth test secret dir"));
        vibex_config_switch::secrets::configure_provider_secret_store(
            vibex_config_switch::secrets::ProviderSecretStoreConfig::host_file(dir.path()),
        );
    }

    fn seed_oauth_plugin(
        home_dir: &Path,
        plugin_id: &PluginId,
        oauth: &PluginOAuthContribution,
    ) -> PluginConfigService {
        ensure_test_host_secret_store();
        let db_path = home_dir.join("vibex.db");
        let mut conn = vibex_db::open_database(&db_path).expect("open test db");
        vibex_db::apply_migrations(&mut conn).expect("migrate test db");
        let manifest = PluginManifest {
            schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
            api_version: Some("1".to_owned()),
            id: plugin_id.clone(),
            slug: plugin_id.slug().to_owned(),
            name: "OAuth Test Plugin".to_owned(),
            name_locales: BTreeMap::new(),
            version: "1.0.0".to_owned(),
            min_vibex_version: "0.2.0".to_owned(),
            nsh_runtime_version: Some("0.11.0".to_owned()),
            publisher: "acme".to_owned(),
            license: "MIT".to_owned(),
            description: "OAuth refresh test plugin".to_owned(),
            description_locales: BTreeMap::new(),
            readme_locales: BTreeMap::new(),
            screenshots: Vec::new(),
            category: PluginCategory::NativeUi,
            tags: Vec::new(),
            icon: None,
            icon_light: None,
            icon_dark: None,
            homepage: None,
            repository: None,
            contributes: PluginContributes {
                oauth: Some(oauth.clone()),
                ..Default::default()
            },
            capabilities: PluginCapabilities::default(),
        };
        let installed = InstalledPlugin {
            plugin_id: plugin_id.clone(),
            slug: manifest.slug.clone(),
            display_name: manifest.name.clone(),
            source_kind: PluginSourceKind::LocalDirectory,
            trust_tier: PluginTrustTier::LocalDev,
            category: PluginCategory::NativeUi,
            lifecycle_state: PluginLifecycleState::Enabled,
            installed_version: manifest.version.clone(),
            pinned_version: None,
            auto_update_policy: PluginAutoUpdatePolicy::Manual,
            expose_tools_to_agents: false,
            idle_keep_forever: false,
            source_uri: None,
            created_by_session_id: None,
            active_content_sha256: "0".repeat(64),
            manifest,
            last_used_at_ms: None,
            last_error_code: None,
            last_error_message: None,
            installed_at_ms: 0,
            updated_at_ms: 0,
        };
        vibex_db::PluginRepository::upsert_plugin(&conn, &installed).expect("seed plugin");
        drop(conn);
        PluginConfigService::new(home_dir, db_path)
    }

    #[test]
    fn oauth_token_needs_refresh_respects_expiry_and_skew_window() {
        let now = 1_000_000;
        assert!(!oauth_token_needs_refresh(None, now));
        assert!(!oauth_token_needs_refresh(Some(now + 120_000), now));
        assert!(oauth_token_needs_refresh(Some(now + 60_000), now));
        assert!(oauth_token_needs_refresh(Some(now + 10_000), now));
        assert!(oauth_token_needs_refresh(Some(now - 5_000), now));
    }

    #[tokio::test]
    async fn oauth_token_response_aborts_oversized_chunked_stream_immediately() {
        let hold = Arc::new(tokio::sync::Notify::new());
        let hold_server = hold.clone();
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind test oauth server");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut req_buf = [0u8; 2048];
            let _ = stream.read(&mut req_buf).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n\r\n",
                )
                .await;
            let chunk = vec![b' '; 16 * 1024];
            let chunks_needed = (MAX_OAUTH_TOKEN_RESPONSE_BYTES / chunk.len()) + 2;
            for _ in 0..chunks_needed {
                let header = format!("{:x}\r\n", chunk.len());
                if stream.write_all(header.as_bytes()).await.is_err()
                    || stream.write_all(&chunk).await.is_err()
                    || stream.write_all(b"\r\n").await.is_err()
                    || stream.flush().await.is_err()
                {
                    break;
                }
            }
            // Hold stream open without terminating chunk to prove we abort without waiting for EOF.
            hold_server.notified().await;
        });

        let client = reqwest::Client::new();
        let resp = client
            .post(format!("http://{addr}/oauth/token"))
            .send()
            .await
            .expect("send request");
        assert_eq!(resp.content_length(), None);

        let err = tokio::time::timeout(
            Duration::from_secs(3),
            read_oauth_token_response_text(resp, MAX_OAUTH_TOKEN_RESPONSE_BYTES),
        )
        .await
        .expect("oversized OAuth response must abort immediately")
        .expect_err("oversized OAuth response must be rejected");
        hold.notify_one();
        assert!(
            err.starts_with("auth/token_read_failed:"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn concurrent_oauth_refresh_single_flight_performs_only_one_exchange() {
        let dir = tempfile::tempdir().expect("oauth home tempdir");
        let plugin_id = PluginId::parse("acme.oauth-singleflight").expect("valid plugin id");

        let hits = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));

        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind oauth token server");
        let addr = listener.local_addr().expect("addr");

        let hits_srv = hits.clone();
        let in_flight_srv = in_flight.clone();
        let max_concurrent_srv = max_concurrent.clone();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let hits = hits_srv.clone();
                let in_flight = in_flight_srv.clone();
                let max_concurrent = max_concurrent_srv.clone();
                tokio::spawn(async move {
                    let current = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    max_concurrent.fetch_max(current, Ordering::SeqCst);
                    let call_no = hits.fetch_add(1, Ordering::SeqCst) + 1;

                    // Read full HTTP request (headers + Content-Length body) to avoid
                    // flakiness if TCP splits headers and POST body across packets.
                    let mut raw_req = Vec::with_capacity(2048);
                    let mut tmp = [0u8; 1024];
                    let mut expected_total: Option<usize> = None;
                    while let Ok(n) = stream.read(&mut tmp).await {
                        if n == 0 {
                            break;
                        }
                        raw_req.extend_from_slice(&tmp[..n]);
                        if expected_total.is_none()
                            && let Some(header_end) =
                                raw_req.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let body_start = header_end + 4;
                            let headers_str = String::from_utf8_lossy(&raw_req[..header_end]);
                            let content_len = headers_str
                                .lines()
                                .find_map(|line| {
                                    let (k, v) = line.split_once(':')?;
                                    k.trim()
                                        .eq_ignore_ascii_case("content-length")
                                        .then(|| v.trim().parse::<usize>().ok())
                                        .flatten()
                                })
                                .unwrap_or(0);
                            expected_total = Some(body_start + content_len);
                        }
                        if expected_total.is_some_and(|total| raw_req.len() >= total)
                            || raw_req.len() >= 16 * 1024
                        {
                            break;
                        }
                    }
                    let req_text = String::from_utf8_lossy(&raw_req);

                    // Keep the refresh in-flight long enough for all concurrent
                    // callers to block on the per-plugin mutex.
                    tokio::time::sleep(Duration::from_millis(80)).await;

                    let (status, body) = if call_no == 1
                        && req_text.contains("refresh_token=refresh-v1")
                    {
                        (
                            "200 OK",
                            r#"{"access_token":"access-v2","refresh_token":"refresh-v2","expires_in":3600,"scope":"read write"}"#,
                        )
                    } else {
                        // Simulate strict OAuth refresh-token rotation replay rejection.
                        ("400 Bad Request", r#"{"error":"invalid_grant"}"#)
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.flush().await;
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });

        let oauth = PluginOAuthContribution {
            provider_name: "TestOAuth".to_owned(),
            authorize_url: "https://auth.example.com/authorize".to_owned(),
            token_url: format!("http://{addr}/oauth/token"),
            device_authorize_url: None,
            grant_flow: PluginOAuthGrantFlow::AuthorizationCode,
            redirect_mode: PluginOAuthRedirectMode::LoopbackEphemeral,
            redirect_ports: Vec::new(),
            redirect_path: None,
            scopes: vec!["read".to_owned()],
            pkce: true,
            client_id_setting: None,
            client_secret_setting: None,
            default_client_id: Some("test-client-id".to_owned()),
            token_auth_method: None,
            extra_authorize_params: BTreeMap::new(),
        };

        let service = seed_oauth_plugin(dir.path(), &plugin_id, &oauth);
        service
            .store_plugin_oauth_tokens(
                &plugin_id,
                "access-v1",
                Some("refresh-v1"),
                Some(unix_timestamp_ms() - 30_000),
                Some("test@example.com"),
                vec!["read".to_owned()],
            )
            .expect("store expired initial tokens");

        let caller_count = 8usize;
        let barrier = Arc::new(tokio::sync::Barrier::new(caller_count));
        let mut handles = Vec::with_capacity(caller_count);
        for idx in 0..caller_count {
            let home = if idx % 2 == 0 {
                dir.path().to_path_buf()
            } else {
                // Verify non-canonical spelling resolves to the same single-flight lock.
                dir.path().join(".")
            };
            let pid = plugin_id.clone();
            let oauth_cfg = oauth.clone();
            let b = barrier.clone();
            handles.push(tokio::spawn(async move {
                b.wait().await;
                ensure_fresh_plugin_oauth_access_token_inner(&home, &pid, &oauth_cfg, false).await
            }));
        }

        let mut refreshed_count = 0usize;
        let mut skipped_count = 0usize;
        for handle in handles {
            let outcome = handle.await.expect("task join").expect("refresh succeeds");
            if outcome {
                refreshed_count += 1;
            } else {
                skipped_count += 1;
            }
        }
        server_task.abort();

        assert_eq!(
            refreshed_count, 1,
            "exactly one concurrent caller should execute the token refresh"
        );
        assert_eq!(
            skipped_count,
            caller_count - 1,
            "all waiting callers should observe the refreshed token and return Ok(false)"
        );
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "tokenUrl must only be hit once across concurrent callers"
        );
        assert_eq!(max_concurrent.load(Ordering::SeqCst), 1);

        assert_eq!(
            service
                .resolve_plugin_oauth_access_token(&plugin_id)
                .expect("read access token")
                .as_deref(),
            Some("access-v2")
        );
        assert_eq!(
            service
                .resolve_plugin_oauth_refresh_token(&plugin_id)
                .expect("read refresh token")
                .as_deref(),
            Some("refresh-v2")
        );
        let status = service
            .plugin_oauth_status(&plugin_id)
            .expect("oauth status");
        assert!(status.connected);
        assert!(!oauth_token_needs_refresh(
            status.expires_at_ms,
            unix_timestamp_ms()
        ));
    }

    #[tokio::test]
    async fn oauth_refresh_aborts_on_oversized_chunked_token_response() {
        let dir = tempfile::tempdir().expect("oauth oversized home tempdir");
        let plugin_id = PluginId::parse("acme.oauth-oversized").expect("valid plugin id");

        let hold = Arc::new(tokio::sync::Notify::new());
        let hold_server = hold.clone();
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind oversized oauth server");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut req_buf = [0u8; 4096];
            let _ = stream.read(&mut req_buf).await;
            let _ = stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n\r\n",
                )
                .await;
            let chunk = vec![b'x'; 16 * 1024];
            let chunks_needed = (MAX_OAUTH_TOKEN_RESPONSE_BYTES / chunk.len()) + 2;
            for _ in 0..chunks_needed {
                let header = format!("{:x}\r\n", chunk.len());
                if stream.write_all(header.as_bytes()).await.is_err()
                    || stream.write_all(&chunk).await.is_err()
                    || stream.write_all(b"\r\n").await.is_err()
                    || stream.flush().await.is_err()
                {
                    break;
                }
            }
            hold_server.notified().await;
        });

        let oauth = PluginOAuthContribution {
            provider_name: "TestOAuth".to_owned(),
            authorize_url: "https://auth.example.com/authorize".to_owned(),
            token_url: format!("http://{addr}/oauth/token"),
            device_authorize_url: None,
            grant_flow: PluginOAuthGrantFlow::AuthorizationCode,
            redirect_mode: PluginOAuthRedirectMode::LoopbackEphemeral,
            redirect_ports: Vec::new(),
            redirect_path: None,
            scopes: vec!["read".to_owned()],
            pkce: true,
            client_id_setting: None,
            client_secret_setting: None,
            default_client_id: Some("test-client-id".to_owned()),
            token_auth_method: None,
            extra_authorize_params: BTreeMap::new(),
        };

        let service = seed_oauth_plugin(dir.path(), &plugin_id, &oauth);
        service
            .store_plugin_oauth_tokens(
                &plugin_id,
                "access-v1",
                Some("refresh-v1"),
                Some(unix_timestamp_ms() - 30_000),
                None,
                vec!["read".to_owned()],
            )
            .expect("store expired tokens");

        let err = tokio::time::timeout(
            Duration::from_secs(3),
            ensure_fresh_plugin_oauth_access_token_inner(dir.path(), &plugin_id, &oauth, false),
        )
        .await
        .expect("oversized refresh response must abort immediately")
        .expect_err("oversized refresh response must fail");
        hold.notify_one();
        assert!(
            err.starts_with("auth/token_read_failed:"),
            "unexpected error: {err}"
        );
    }

    #[tokio::test]
    async fn loopback_callback_ignores_idle_preconnect_and_empty_eof_sockets() {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind oauth callback listener");
        let addr = listener.local_addr().expect("listener addr");

        let server = tokio::spawn(async move {
            await_loopback_callback_on_path(
                listener,
                "expected-state-123",
                "TestProvider",
                "/oauth/callback",
            )
            .await
        });

        // 1. Browser speculative idle preconnect socket held open without sending any bytes.
        let _idle_preconnect = tokio::net::TcpStream::connect(addr)
            .await
            .expect("connect idle preconnect socket");

        // 2. Empty EOF socket that connects and closes immediately.
        {
            let eof_stream = tokio::net::TcpStream::connect(addr)
                .await
                .expect("connect empty EOF socket");
            drop(eof_stream);
        }

        // Brief pause so the listener has accepted the idle + EOF sockets before the real callback.
        tokio::time::sleep(Duration::from_millis(50)).await;

        // 3. Valid callback connection must succeed promptly without waiting on the idle socket.
        let mut valid = tokio::net::TcpStream::connect(addr)
            .await
            .expect("connect valid callback socket");
        valid
            .write_all(
                b"GET /oauth/callback?code=auth-code-ok&state=expected-state-123 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            )
            .await
            .expect("write valid callback request");
        valid.flush().await.expect("flush valid callback request");

        let mut resp_buf = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(2), valid.read_to_end(&mut resp_buf))
            .await
            .expect("read callback response");
        let resp_text = String::from_utf8_lossy(&resp_buf);
        assert!(
            resp_text.starts_with("HTTP/1.1 200 OK\r\n"),
            "expected 200 OK callback response, got: {resp_text}"
        );

        let code = tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .expect("callback must succeed promptly despite idle preconnect")
            .expect("server join")
            .expect("callback code");
        assert_eq!(code, "auth-code-ok");
    }

    #[tokio::test]
    async fn loopback_callback_parses_fragmented_tcp_writes_cleanly() {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind oauth callback listener");
        let addr = listener.local_addr().expect("listener addr");

        let server = tokio::spawn(async move {
            await_loopback_callback_on_path(
                listener,
                "split-state-456",
                "SplitProvider",
                "/oauth/callback",
            )
            .await
        });

        let mut stream = tokio::net::TcpStream::connect(addr)
            .await
            .expect("connect split callback socket");
        stream.set_nodelay(true).expect("set nodelay");

        for fragment in [
            &b"GET /oauth/"[..],
            &b"callback?code=split-code-"[..],
            &b"789&state=split-state-456 HTTP/1.1\r\n"[..],
            &b"Host: 127.0.0.1\r\n"[..],
            &b"User-Agent: test\r\n\r\n"[..],
        ] {
            stream
                .write_all(fragment)
                .await
                .expect("write request fragment");
            stream.flush().await.expect("flush request fragment");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let mut resp_buf = Vec::new();
        let _ = tokio::time::timeout(Duration::from_secs(2), stream.read_to_end(&mut resp_buf))
            .await
            .expect("read fragmented callback response");
        assert!(
            String::from_utf8_lossy(&resp_buf).starts_with("HTTP/1.1 200 OK\r\n"),
            "expected 200 OK"
        );

        let code = tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .expect("fragmented callback must complete promptly")
            .expect("server join")
            .expect("callback code");
        assert_eq!(code, "split-code-789");
    }

    #[tokio::test]
    async fn loopback_reader_times_out_idle_preconnect_socket_under_per_connection_deadline() {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind reader timeout listener");
        let addr = listener.local_addr().expect("listener addr");

        let _idle_client = tokio::net::TcpStream::connect(addr)
            .await
            .expect("connect idle client");
        let (mut server_stream, _) = listener.accept().await.expect("accept idle client");

        let started = std::time::Instant::now();
        let req = read_loopback_http_request(&mut server_stream, Duration::from_millis(120)).await;
        assert!(req.is_none(), "idle socket must yield None on timeout");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "per-connection timeout must fire promptly"
        );
    }

    #[tokio::test]
    async fn shared_oauth_http_client_reuses_single_pooled_https_only_instance() {
        let first = shared_oauth_http_client().expect("build pooled oauth client");
        let second = shared_oauth_http_client().expect("reuse pooled oauth client");
        assert!(
            std::ptr::eq(first, second),
            "OAuth token exchange and refresh flows must share one pooled OnceLock reqwest::Client"
        );
        let err = first
            .post("http://127.0.0.1:9/oauth/token")
            .send()
            .await
            .expect_err("production OAuth HTTP client must reject cleartext http:// URLs");
        assert!(
            err.to_string().to_ascii_lowercase().contains("https")
                || err.is_builder()
                || err.is_request(),
            "unexpected error for cleartext http URL: {err}"
        );
    }

    #[tokio::test]
    async fn custom_scheme_deep_link_and_fixed_port_listener_deliver_code() {
        let dir = tempfile::tempdir().expect("oauth deep link dir");
        let state = "fixedStateToken987654";
        let home = dir.path().to_path_buf();
        let waiter =
            tokio::spawn(async move { await_custom_scheme_callback(Some(&home), state).await });

        tokio::time::sleep(Duration::from_millis(40)).await;
        let deep_link = format!("vibex://oauth/callback/slack?code=deep-code-42&state={state}");
        assert!(write_plugin_oauth_deep_link_inbox(dir.path(), &deep_link));

        let received = tokio::time::timeout(Duration::from_secs(3), waiter)
            .await
            .expect("custom scheme callback timed out")
            .expect("join waiter")
            .expect("callback code");
        assert_eq!(received, "deep-code-42");

        // Verify LoopbackFixed binds a configured port and custom path.
        let probe = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("allocate free port");
        let free_port = probe.local_addr().expect("addr").port();
        drop(probe);
        let fixed_oauth = PluginOAuthContribution {
            provider_name: "FixedPortProvider".to_owned(),
            authorize_url: "https://auth.example.com/authorize".to_owned(),
            token_url: "https://auth.example.com/token".to_owned(),
            device_authorize_url: None,
            grant_flow: PluginOAuthGrantFlow::AuthorizationCode,
            redirect_mode: PluginOAuthRedirectMode::LoopbackFixed,
            redirect_ports: vec![free_port],
            redirect_path: Some("/custom/cb".to_owned()),
            scopes: vec!["read".to_owned()],
            pkce: true,
            client_id_setting: None,
            client_secret_setting: None,
            default_client_id: Some("cid".to_owned()),
            token_auth_method: None,
            extra_authorize_params: BTreeMap::new(),
        };
        let (listener, uri, path) = bind_oauth_loopback_listener(&fixed_oauth)
            .await
            .expect("bind fixed loopback port");
        assert_eq!(uri, format!("http://127.0.0.1:{free_port}/custom/cb"));
        assert_eq!(path, "/custom/cb");
        drop(listener);
    }
}
