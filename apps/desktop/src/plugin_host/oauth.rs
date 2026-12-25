//! Plugin-level OAuth 2.0 / PKCE authorization engine (`vibex.auth.*`).
//!
//! Spawns a short-lived loopback callback listener on `127.0.0.1:0`, opens the
//! system browser to the plugin's declared `contributes.oauth.authorizeUrl`,
//! exchanges the authorization code at `tokenUrl` strictly in Rust (supporting
//! both HTTP Basic and form-body client authentication as well as RFC 7636
//! S256 PKCE), and persists tokens exclusively inside the OS Keychain / host
//! secret store via [`PluginConfigService::store_plugin_oauth_tokens`].

use std::collections::BTreeMap;
use std::path::Path;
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
    PluginId, PluginOAuthContribution, PluginOAuthStatus, is_valid_plugin_public_https_url,
    unix_timestamp_ms,
};

const OAUTH_CALLBACK_TIMEOUT: Duration = Duration::from_secs(180);
const OAUTH_MAX_HTTP_REQUEST_BYTES: usize = 8 * 1024;
const OAUTH_REFRESH_SKEW_MS: i64 = 60_000;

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
    oauth: &PluginOAuthContribution,
) -> Result<bool, String> {
    let service = PluginConfigService::new(home_dir, home_dir.join("vibex.db"));
    let status = service
        .plugin_oauth_status(plugin_id)
        .map_err(|e| format!("auth/status_lookup_failed: {}", e.message))?;
    if !status.connected {
        return Ok(false);
    }
    if !oauth_token_needs_refresh(status.expires_at_ms, unix_timestamp_ms()) {
        return Ok(false);
    }
    let Some(refresh_token) = service
        .resolve_plugin_oauth_refresh_token(plugin_id)
        .map_err(|e| format!("auth/secret_lookup_failed: {}", e.message))?
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    else {
        return Err(
            "auth/token_expired: OAuth access token expired and no refresh token is available; reconnect the account in plugin settings"
                .to_owned(),
        );
    };

    if !is_valid_plugin_public_https_url(&oauth.token_url) {
        return Err(
            "validation/oauth_url_invalid: OAuth token endpoint must be a public https:// URL"
                .to_owned(),
        );
    }

    let client_id = resolve_client_id(&service, plugin_id, oauth)?;
    let client_secret = match oauth.client_secret_setting.as_deref() {
        Some(key) if !key.trim().is_empty() => service
            .resolve_plugin_secret_plaintext(plugin_id, key.trim())
            .map_err(|e| format!("auth/secret_lookup_failed: {}", e.message))?,
        _ => None,
    };

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .user_agent("Vibex-Plugin-OAuth/0.2")
        .build()
        .map_err(|err| format!("auth/http_client_failed: {err}"))?;

    let use_basic = oauth
        .token_auth_method
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("basic"));

    let mut request = client
        .post(&oauth.token_url)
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
    let payload_text = response
        .text()
        .await
        .map_err(|err| format!("auth/token_read_failed: {err}"))?;
    if !status_code.is_success() {
        return Err(format!(
            "auth/token_refresh_rejected: provider returned HTTP {}",
            status_code.as_u16()
        ));
    }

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
                oauth.scopes.clone()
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

/// Runs a full browser OAuth 2.0 / PKCE authorization flow for a connector
/// plugin and stores the exchanged tokens strictly in the host Keychain.
pub async fn run_plugin_oauth_connect(
    home_dir: &Path,
    plugin_id: &PluginId,
    oauth: &PluginOAuthContribution,
) -> Result<PluginOAuthStatus, String> {
    if !is_valid_plugin_public_https_url(&oauth.authorize_url)
        || !is_valid_plugin_public_https_url(&oauth.token_url)
    {
        return Err(
            "validation/oauth_url_invalid: OAuth endpoints must be public https:// URLs".to_owned(),
        );
    }

    let service = PluginConfigService::new(home_dir, home_dir.join("vibex.db"));

    // Resolve client_id (user setting > manifest defaultClientId).
    let client_id = resolve_client_id(&service, plugin_id, oauth)?;
    let client_secret = match oauth.client_secret_setting.as_deref() {
        Some(key) if !key.trim().is_empty() => service
            .resolve_plugin_secret_plaintext(plugin_id, key.trim())
            .map_err(|e| format!("auth/secret_lookup_failed: {}", e.message))?,
        _ => None,
    };

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|err| format!("auth/loopback_bind_failed: {err}"))?;
    let port = listener
        .local_addr()
        .map_err(|err| format!("auth/loopback_addr_failed: {err}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/oauth/callback");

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
        qp.append_pair("client_id", &client_id);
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

    let code = await_loopback_callback(listener, &state, &oauth.provider_name).await?;

    // Exchange authorization code for access/refresh tokens.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .user_agent("Vibex-Plugin-OAuth/0.2")
        .build()
        .map_err(|err| format!("auth/http_client_failed: {err}"))?;

    let use_basic = oauth
        .token_auth_method
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("basic"));

    let mut request = client
        .post(&oauth.token_url)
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
    let payload_text = response
        .text()
        .await
        .map_err(|err| format!("auth/token_read_failed: {err}"))?;
    if !status.is_success() {
        return Err(format!(
            "auth/token_exchange_rejected: provider returned HTTP {}",
            status.as_u16()
        ));
    }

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
        .unwrap_or_else(|| oauth.scopes.clone());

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

async fn await_loopback_callback(
    listener: TcpListener,
    expected_state: &str,
    provider_name: &str,
) -> Result<String, String> {
    let accept_result = tokio::time::timeout(OAUTH_CALLBACK_TIMEOUT, async {
        loop {
            let (mut stream, _) = listener
                .accept()
                .await
                .map_err(|err| format!("auth/callback_accept_failed: {err}"))?;
            let mut buf = vec![0u8; OAUTH_MAX_HTTP_REQUEST_BYTES];
            let n = stream
                .read(&mut buf)
                .await
                .map_err(|err| format!("auth/callback_read_failed: {err}"))?;
            let req_text = String::from_utf8_lossy(&buf[..n]);
            let first_line = req_text.lines().next().unwrap_or_default();
            let path = first_line.split_whitespace().nth(1).unwrap_or("/");
            if !path.starts_with("/oauth/callback") {
                let _ = write_http_html(
                    &mut stream,
                    "404 Not Found",
                    "<h3>Vibex OAuth Callback</h3><p>Waiting for authorization callback...</p>",
                )
                .await;
                continue;
            }
            let parsed = Url::parse(&format!("http://127.0.0.1{path}"))
                .map_err(|err| format!("auth/callback_parse_failed: {err}"))?;
            let params: BTreeMap<String, String> = parsed
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();

            if let Some(error) = params.get("error") {
                let _ = write_http_html(
                    &mut stream,
                    "400 Bad Request",
                    "<h2>Authorization cancelled</h2><p>You can close this tab and return to Vibex.</p>",
                )
                .await;
                return Err(format!("auth/oauth_denied: provider returned `{error}`"));
            }
            let returned_state = params.get("state").map(String::as_str).unwrap_or_default();
            if returned_state != expected_state {
                let _ = write_http_html(
                    &mut stream,
                    "400 Bad Request",
                    "<h2>Invalid OAuth state</h2><p>CSRF verification failed. Please retry from Vibex.</p>",
                )
                .await;
                return Err("auth/state_mismatch: OAuth CSRF state check failed".to_owned());
            }
            let Some(code) = params.get("code").filter(|c| !c.trim().is_empty()).cloned() else {
                let _ = write_http_html(
                    &mut stream,
                    "400 Bad Request",
                    "<h2>Missing code</h2><p>No authorization code was returned.</p>",
                )
                .await;
                return Err("auth/missing_code: callback lacked authorization code".to_owned());
            };
            let escaped = provider_name
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let html = format!(
                "<!doctype html><html><body style=\"font-family:system-ui,sans-serif;padding:40px;background:#0b1220;color:#e8f3fb;text-align:center\"><h2>Connected to {escaped}</h2><p>Authorization succeeded. You may close this tab and return to Vibex.</p></body></html>"
            );
            let _ = write_http_html(&mut stream, "200 OK", &html).await;
            return Ok(code);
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

    #[test]
    fn oauth_token_needs_refresh_respects_expiry_and_skew_window() {
        let now = 1_000_000;
        assert!(!oauth_token_needs_refresh(None, now));
        assert!(!oauth_token_needs_refresh(Some(now + 120_000), now));
        assert!(oauth_token_needs_refresh(Some(now + 60_000), now));
        assert!(oauth_token_needs_refresh(Some(now + 10_000), now));
        assert!(oauth_token_needs_refresh(Some(now - 5_000), now));
    }
}
