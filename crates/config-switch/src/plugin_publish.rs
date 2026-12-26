//! Zero-server GitHub OAuth 2.0 Device Flow authentication and one-click
//! public / private ("Only me") plugin publishing.
//!
//! - Publisher OAuth tokens are stored strictly in the host OS keychain (or
//!   host secret file on headless servers) via [`crate::secrets`]. They are
//!   never returned to Agents, plugins, logs, or remote clients.
//! - Public plugins publish to `github.com/<handle>/vibex-plugin-<slug>` tagged
//!   `vibex-plugin`, attach deterministic `<slug>-<version>.vbxpkg` +
//!   `CHECKSUMS.sha256` release assets, and optionally open a fast-track PR
//!   against `vibex-ai/vibex-plugins`.
//! - Private plugins ("Only me") publish to a user-owned GitHub Private
//!   Repository tagged `vibex-plugin-private` for zero-cost cross-device sync.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use vibex_core::{
    ErrorCategory, PLUGIN_GITHUB_PRIVATE_TOPIC, PLUGIN_GITHUB_TOPIC, PLUGIN_MAX_ARCHIVE_BYTES,
    PLUGIN_MAX_EXTRACTED_BYTES, PLUGIN_MAX_FILES, PLUGIN_MAX_RELEASE_NOTES_CHARS,
    PLUGIN_MAX_SINGLE_FILE_BYTES, PLUGIN_MAX_THEME_ARCHIVE_BYTES, PLUGIN_MAX_THEME_EXTRACTED_BYTES,
    PLUGIN_REGISTRY_REPO, PluginActionKind, PluginActionStatus, PluginCategory, PluginId,
    PluginManifest, PluginPublishRequest, PluginPublishedDraft, PluginPublisherAccount,
    PluginPublisherDeviceAuthChallenge, PluginPublisherDeviceAuthPollRequest,
    PluginPublisherDeviceAuthState, PluginPublisherDeviceAuthStatus, PluginVisibility,
    PluginVisibilityRequest, PluginWithdrawVersionRequest, PublishedPluginSummary,
    PublishedPluginVersion, PublishedPluginsResponse, RequestId, VibexError, VibexResult,
    unix_timestamp_ms,
};
use vibex_db::PluginRepository;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::plugin::{
    PluginConfigService, is_unix_nofollow_io_error,
    read_regular_file_bytes_nofollow_nonblock_bounded,
    read_regular_file_utf8_nofollow_nonblock_bounded,
};
#[cfg(unix)]
use crate::plugin::{unix_o_nofollow_flag, unix_o_nonblock_flag};
use crate::secrets::{
    delete_provider_secret, provider_secret_write_backend, resolve_provider_secret_reference,
    store_provider_secret,
};

/// OS keychain lookup key holding the publisher's GitHub OAuth access token.
pub const PLUGIN_PUBLISHER_SECRET_KEY: &str = "vibex.plugin_publisher.github";

/// Default GitHub OAuth App client ID for Vibex plugin publishing Device Flow.
/// Can be overridden via `VIBEX_GITHUB_OAUTH_CLIENT_ID`.
pub const DEFAULT_GITHUB_OAUTH_CLIENT_ID: &str = "Ov23liVibexPluginPublisher";

const DEFAULT_GITHUB_WEB_BASE: &str = "https://github.com";
const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";
const GITHUB_USER_AGENT: &str = "vibex-plugin-publisher/0.2";
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_GITHUB_API_JSON_BYTES: usize = 8 * 1024 * 1024;
const MAX_GITHUB_PUBLISHER_REDIRECT_HOPS: usize = 5;
const MAX_PUBLISHER_ACCOUNT_BYTES: usize = 64 * 1024;
const MAX_PENDING_DEVICE_FLOWS: usize = 64;

fn github_publisher_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > MAX_GITHUB_PUBLISHER_REDIRECT_HOPS {
            return attempt.error("too many GitHub publisher redirects");
        }
        let target = attempt.url();
        if !matches!(target.scheme(), "http" | "https") {
            return attempt.error("refused non-HTTP(S) GitHub publisher redirect");
        }
        let Some(origin) = attempt.previous().first() else {
            return attempt.error("refused GitHub publisher redirect without origin");
        };
        let same_scheme = origin.scheme() == target.scheme();
        let same_host = match (origin.host_str(), target.host_str()) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        };
        let same_port = origin.port_or_known_default() == target.port_or_known_default();
        if same_scheme && same_host && same_port {
            attempt.follow()
        } else {
            attempt.error("refused cross-origin GitHub publisher redirect")
        }
    })
}

fn read_bounded_github_json<T: serde::de::DeserializeOwned>(
    resp: reqwest::blocking::Response,
    max_bytes: usize,
) -> Result<T, String> {
    use std::io::Read as _;

    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(format!(
            "GitHub API response length {len} exceeds {max_bytes} byte limit"
        ));
    }
    let initial_cap = resp
        .content_length()
        .map(|len| (len as usize).min(64 * 1024))
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(initial_cap);
    resp.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| format!("failed to read GitHub API response body: {err}"))?;
    if bytes.len() > max_bytes {
        return Err(format!(
            "GitHub API response body exceeds {max_bytes} byte limit"
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|err| format!("failed to parse GitHub API JSON response: {err}"))
}

fn shared_github_https_client() -> VibexResult<&'static Client> {
    static CLIENT: OnceLock<Result<Client, String>> = OnceLock::new();
    let res = CLIENT.get_or_init(|| {
        Client::builder()
            .timeout(HTTP_TIMEOUT)
            .connect_timeout(Duration::from_secs(5))
            .pool_idle_timeout(Duration::from_secs(90))
            .user_agent(GITHUB_USER_AGENT)
            .https_only(true)
            .redirect(github_publisher_redirect_policy())
            .build()
            .map_err(|err| format!("failed to construct GitHub HTTP client: {err}"))
    });
    match res {
        Ok(client) => Ok(client),
        Err(msg) => Err(VibexError::new(
            ErrorCategory::Remote,
            "plugin_publisher_http_client_failed",
            msg.clone(),
        )),
    }
}

fn write_publisher_account_atomic(target: &Path, raw: &[u8]) -> std::io::Result<()> {
    static ACCOUNT_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = target
        .file_name()
        .map(|n| n.to_string_lossy())
        .filter(|n| !n.is_empty())
        .unwrap_or(std::borrow::Cow::Borrowed("publisher_account.json"));
    let seq = ACCOUNT_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_result = (|| -> std::io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(raw)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, target)?;
        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_result
}

#[derive(Debug, Clone)]
struct PendingDeviceFlow {
    device_code: String,
    expires_at_ms: i64,
}

fn pending_device_flows() -> &'static Mutex<HashMap<String, PendingDeviceFlow>> {
    static FLOWS: OnceLock<Mutex<HashMap<String, PendingDeviceFlow>>> = OnceLock::new();
    FLOWS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn insert_pending_device_flow(
    flows: &mut HashMap<String, PendingDeviceFlow>,
    device_code_id: String,
    flow: PendingDeviceFlow,
    now_ms: i64,
) {
    flows.retain(|_, existing| existing.expires_at_ms > now_ms);
    while flows.len() >= MAX_PENDING_DEVICE_FLOWS {
        let Some(oldest_key) = flows
            .iter()
            .min_by_key(|(key, existing)| (existing.expires_at_ms, key.as_str()))
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        flows.remove(&oldest_key);
    }
    flows.insert(device_code_id, flow);
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredPublisherAccount {
    account: PluginPublisherAccount,
}

#[derive(Debug, Deserialize)]
struct GitHubDeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    #[serde(default = "default_device_interval")]
    interval: u64,
}

fn default_device_interval() -> u64 {
    5
}

#[derive(Debug, Deserialize)]
struct GitHubDeviceTokenResponse {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubUserProfile {
    login: String,
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubRepoInfo {
    name: String,
    html_url: String,
    private: bool,
    #[serde(default)]
    default_branch: Option<String>,
    #[serde(default)]
    topics: Vec<String>,
    #[serde(default)]
    stargazers_count: u64,
    #[serde(default)]
    #[allow(dead_code)]
    description: Option<String>,
    #[serde(default)]
    pushed_at: Option<String>,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubLatestReleaseTag {
    tag_name: String,
}

#[derive(Debug, Deserialize)]
struct GitHubReleaseInfo {
    id: u64,
    html_url: String,
    upload_url: String,
    #[serde(default)]
    body: Option<String>,
}

/// Result of deterministic `.vbxpkg` archive creation.
#[derive(Debug, Clone)]
pub struct DeterministicPluginArchive {
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub files: Vec<String>,
}

impl PluginConfigService {
    fn github_client_id(&self) -> String {
        std::env::var("VIBEX_GITHUB_OAUTH_CLIENT_ID")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_GITHUB_OAUTH_CLIENT_ID.to_owned())
    }

    fn github_web_base(&self) -> &str {
        #[cfg(test)]
        if let Some(override_base) = self.github_web_base_override.as_deref() {
            return override_base;
        }
        DEFAULT_GITHUB_WEB_BASE
    }

    fn github_api_base(&self) -> &str {
        #[cfg(test)]
        if let Some(override_base) = self.github_api_base_override.as_deref() {
            return override_base;
        }
        DEFAULT_GITHUB_API_BASE
    }

    fn publisher_account_path(&self) -> PathBuf {
        self.plugins_root().join("publisher_account.json")
    }

    fn build_github_client(&self) -> VibexResult<Client> {
        #[cfg(test)]
        if self.github_api_base_override.is_some() || self.github_web_base_override.is_some() {
            return Client::builder()
                .timeout(HTTP_TIMEOUT)
                .connect_timeout(Duration::from_secs(5))
                .user_agent(GITHUB_USER_AGENT)
                .redirect(github_publisher_redirect_policy())
                .build()
                .map_err(|err| {
                    VibexError::new(
                        ErrorCategory::Remote,
                        "plugin_publisher_http_client_failed",
                        format!("failed to construct GitHub HTTP client: {err}"),
                    )
                });
        }
        Ok(shared_github_https_client()?.clone())
    }

    fn read_publisher_token(&self) -> VibexResult<Option<String>> {
        let backend = provider_secret_write_backend();
        resolve_provider_secret_reference(
            backend,
            vibex_core::ProviderSecretSetupState::Available,
            PLUGIN_PUBLISHER_SECRET_KEY,
        )
    }

    /// Returns the currently connected GitHub publisher account when both the
    /// local non-secret profile and OS keychain token exist.
    pub fn get_publisher_account(&self) -> VibexResult<Option<PluginPublisherAccount>> {
        let path = self.publisher_account_path();
        let Ok(raw) =
            read_regular_file_utf8_nofollow_nonblock_bounded(&path, MAX_PUBLISHER_ACCOUNT_BYTES)
        else {
            return Ok(None);
        };
        let Ok(stored) = serde_json::from_str::<StoredPublisherAccount>(&raw) else {
            return Ok(None);
        };
        if self.read_publisher_token()?.is_none() {
            return Ok(None);
        }
        Ok(Some(stored.account))
    }

    /// Starts GitHub's OAuth 2.0 Device Authorization Grant flow without any
    /// Vibex OAuth backend.
    pub fn start_publisher_device_auth(&self) -> VibexResult<PluginPublisherDeviceAuthChallenge> {
        let client = self.build_github_client()?;
        let url = format!(
            "{}/login/device/code",
            self.github_web_base().trim_end_matches('/')
        );
        let resp = client
            .post(&url)
            .header("Accept", "application/json")
            .json(&json!({
                "client_id": self.github_client_id(),
                "scope": "repo read:user"
            }))
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_publisher_device_start_failed",
                    format!("failed to start GitHub Device Flow: {err}"),
                )
            })?;
        if !resp.status().is_success() {
            return Err(VibexError::provider(
                "plugin_publisher_device_start_failed",
                format!(
                    "GitHub Device Flow rejected request with HTTP {}",
                    resp.status()
                ),
            ));
        }
        let parsed: GitHubDeviceCodeResponse =
            read_bounded_github_json(resp, MAX_GITHUB_API_JSON_BYTES).map_err(|err| {
                VibexError::provider(
                    "plugin_publisher_device_start_failed",
                    format!("malformed GitHub Device Flow response: {err}"),
                )
            })?;

        let now = unix_timestamp_ms();
        let expires_at_ms = now.saturating_add((parsed.expires_in as i64).saturating_mul(1000));
        let device_code_id = format!("dev_{}", RequestId::new());
        {
            let mut guard = pending_device_flows()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            insert_pending_device_flow(
                &mut guard,
                device_code_id.clone(),
                PendingDeviceFlow {
                    device_code: parsed.device_code,
                    expires_at_ms,
                },
                now,
            );
        }

        Ok(PluginPublisherDeviceAuthChallenge {
            device_code_id,
            user_code: parsed.user_code,
            verification_uri: parsed.verification_uri,
            interval_secs: parsed.interval.max(1),
            expires_at_ms,
        })
    }

    /// Polls GitHub once for completion of an active Device Flow challenge.
    pub fn poll_publisher_device_auth(
        &self,
        req: PluginPublisherDeviceAuthPollRequest,
    ) -> VibexResult<PluginPublisherDeviceAuthStatus> {
        let now = unix_timestamp_ms();
        let pending = {
            let guard = pending_device_flows()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.get(&req.device_code_id).cloned()
        };
        let Some(flow) = pending else {
            return Ok(PluginPublisherDeviceAuthStatus {
                state: PluginPublisherDeviceAuthState::Expired,
                account: None,
                message: Some("Device authorization challenge expired or was cancelled".to_owned()),
            });
        };
        if now >= flow.expires_at_ms {
            pending_device_flows()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&req.device_code_id);
            return Ok(PluginPublisherDeviceAuthStatus {
                state: PluginPublisherDeviceAuthState::Expired,
                account: None,
                message: Some("GitHub Device Flow code expired; start sign-in again".to_owned()),
            });
        }

        let client = self.build_github_client()?;
        let url = format!(
            "{}/login/oauth/access_token",
            self.github_web_base().trim_end_matches('/')
        );
        let resp = client
            .post(&url)
            .header("Accept", "application/json")
            .json(&json!({
                "client_id": self.github_client_id(),
                "device_code": flow.device_code,
                "grant_type": "urn:ietf:params:oauth:grant-type:device_code"
            }))
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_publisher_device_poll_failed",
                    format!("failed to poll GitHub Device Flow: {err}"),
                )
            })?;
        let token_resp: GitHubDeviceTokenResponse =
            read_bounded_github_json(resp, MAX_GITHUB_API_JSON_BYTES).map_err(|err| {
                VibexError::provider(
                    "plugin_publisher_device_poll_failed",
                    format!("malformed GitHub token response: {err}"),
                )
            })?;

        if let Some(access_token) = token_resp.access_token.filter(|t| !t.trim().is_empty()) {
            let profile = self.fetch_github_user_profile(&client, &access_token)?;
            store_provider_secret(PLUGIN_PUBLISHER_SECRET_KEY, &access_token)?;

            let account = PluginPublisherAccount {
                provider: "github".to_owned(),
                handle: profile.login,
                avatar_url: profile.avatar_url,
                connected_at_ms: unix_timestamp_ms(),
            };
            let stored = StoredPublisherAccount {
                account: account.clone(),
            };
            let raw = serde_json::to_vec_pretty(&stored).map_err(|err| {
                VibexError::storage("plugin_publisher_profile_save_failed", err.to_string())
            })?;
            write_publisher_account_atomic(&self.publisher_account_path(), &raw).map_err(
                |err| VibexError::storage("plugin_publisher_profile_save_failed", err.to_string()),
            )?;
            pending_device_flows()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&req.device_code_id);

            return Ok(PluginPublisherDeviceAuthStatus {
                state: PluginPublisherDeviceAuthState::Authorized,
                account: Some(account),
                message: None,
            });
        }

        let code = token_resp
            .error
            .as_deref()
            .unwrap_or("authorization_pending");
        let state = match code {
            "authorization_pending" => PluginPublisherDeviceAuthState::Pending,
            "slow_down" => PluginPublisherDeviceAuthState::SlowDown,
            "expired_token" => {
                pending_device_flows()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&req.device_code_id);
                PluginPublisherDeviceAuthState::Expired
            }
            "access_denied" => {
                pending_device_flows()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&req.device_code_id);
                PluginPublisherDeviceAuthState::Denied
            }
            _ => PluginPublisherDeviceAuthState::Pending,
        };
        Ok(PluginPublisherDeviceAuthStatus {
            state,
            account: None,
            message: token_resp.error_description,
        })
    }

    /// Removes the publisher's OS keychain token and local non-secret profile.
    pub fn sign_out_publisher(&self) -> VibexResult<()> {
        let _ = delete_provider_secret(PLUGIN_PUBLISHER_SECRET_KEY);
        let path = self.publisher_account_path();
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        Ok(())
    }

    /// Lists both saved local publish drafts and (when connected to GitHub) the
    /// publisher's GitHub-hosted public & private Vibex plugin repositories,
    /// enriched with cached marketplace index stats, local drafts, and latest
    /// release versions.
    pub fn list_published_plugins_full(&self) -> VibexResult<PublishedPluginsResponse> {
        let conn = self.open_migrated_db()?;
        let drafts = PluginRepository::list_published_drafts(&conn)?;
        let installed = PluginRepository::list_plugins(&conn).unwrap_or_default();
        let account = self.get_publisher_account()?;

        let mut plugins = Vec::new();
        if let (Some(acct), Some(token)) = (&account, self.read_publisher_token()?) {
            let client = self.build_github_client()?;
            let cached_market = self.cached_market_entries();
            plugins = self.list_github_plugin_repos(
                &client,
                &token,
                &acct.handle,
                &drafts,
                &installed,
                cached_market.as_deref(),
            )?;
        }

        Ok(PublishedPluginsResponse {
            account,
            plugins,
            drafts,
        })
    }

    /// Validates a local plugin directory, packs a deterministic `.vbxpkg`
    /// archive + `CHECKSUMS.sha256`, pushes metadata & immutable GitHub Release
    /// assets to the publisher's GitHub repository, and optionally opens a
    /// fast-track indexing PR to `vibex-ai/vibex-plugins`.
    pub fn publish_plugin(
        &self,
        req: PluginPublishRequest,
        idempotency_key: Option<&str>,
    ) -> VibexResult<PublishedPluginVersion> {
        if req.release_notes.chars().count() > PLUGIN_MAX_RELEASE_NOTES_CHARS {
            return Err(VibexError::validation(
                "plugin_release_notes_too_long",
                format!(
                    "release notes must be at most {PLUGIN_MAX_RELEASE_NOTES_CHARS} characters"
                ),
            ));
        }

        let source_dir = PathBuf::from(req.source_dir.trim());
        let report = self.check_local_plugin(&source_dir)?;
        if !report.valid {
            let detail = report
                .findings
                .iter()
                .find(|f| f.severity == vibex_core::PluginCheckSeverity::Error)
                .map(|f| format!("{}: {}", f.code, f.message))
                .unwrap_or_else(|| "plugin check failed".to_owned());
            return Err(VibexError::validation("plugin_manifest_invalid", detail));
        }
        let manifest = report.manifest.ok_or_else(|| {
            VibexError::validation("plugin_manifest_missing", "plugin manifest missing")
        })?;

        let account = self.get_publisher_account()?.ok_or_else(|| {
            VibexError::provider(
                "plugin_publisher_auth_required",
                "connect your GitHub account via Device Flow before publishing",
            )
        })?;
        let token = self.read_publisher_token()?.ok_or_else(|| {
            VibexError::provider(
                "plugin_publisher_auth_required",
                "GitHub publisher token missing from OS keychain; sign in again",
            )
        })?;

        let target_repo = format!(
            "https://github.com/{}/vibex-plugin-{}",
            account.handle.trim(),
            manifest.slug
        );
        let mut repo_urls: Vec<&str> = vec![target_repo.as_str()];
        if let Some(repo) = manifest.repository.as_deref() {
            repo_urls.push(repo);
        }
        self.assert_public_publish_not_blocked(
            &manifest.id,
            Some(&manifest.publisher),
            Some(&account.handle),
            &repo_urls,
            req.visibility == PluginVisibility::Public,
        )?;

        let mut conn = self.open_migrated_db()?;
        Self::claim_ledger_action(
            &mut conn,
            idempotency_key,
            &manifest.id,
            PluginActionKind::Publish,
        )?;

        let result = self.execute_github_publish(&account, &token, &source_dir, &manifest, &req);
        match &result {
            Ok(_) => {
                let draft = PluginPublishedDraft {
                    draft_id: format!("draft_{}", manifest.slug),
                    slug: manifest.slug.clone(),
                    source_dir: source_dir.to_string_lossy().into_owned(),
                    version: manifest.version.clone(),
                    visibility: req.visibility,
                    release_notes: req.release_notes.clone(),
                    last_check: serde_json::to_value(&report.findings).unwrap_or(Value::Null),
                    updated_at_ms: unix_timestamp_ms(),
                };
                let _ = PluginRepository::upsert_published_draft(&conn, &draft);
                Self::settle_ledger_action(
                    &conn,
                    idempotency_key,
                    PluginActionStatus::Succeeded,
                    None,
                );
            }
            Err(err) => {
                Self::settle_ledger_action(
                    &conn,
                    idempotency_key,
                    PluginActionStatus::Failed,
                    Some(&err.code),
                );
            }
        }
        result
    }

    /// Updates a published plugin's visibility (public discovery topic,
    /// private sync topic, or unlisted).
    pub fn set_published_visibility(
        &self,
        req: PluginVisibilityRequest,
    ) -> VibexResult<PublishedPluginSummary> {
        let publisher = self.get_publisher_account()?.ok_or_else(|| {
            VibexError::provider(
                "plugin_publisher_auth_required",
                "connect your GitHub account before changing visibility",
            )
        })?;
        let token = self.read_publisher_token()?.ok_or_else(|| {
            VibexError::provider(
                "plugin_publisher_auth_required",
                "GitHub publisher token missing; sign in again",
            )
        })?;
        let owner = validate_github_owner(&publisher.handle)?;
        let client = self.build_github_client()?;
        let repo_name = format!("vibex-plugin-{}", req.plugin_id.slug());
        let repo_url = format!("https://github.com/{owner}/{repo_name}");
        self.assert_public_publish_not_blocked(
            &req.plugin_id,
            None,
            Some(owner),
            &[repo_url.as_str()],
            req.visibility == PluginVisibility::Public,
        )?;
        let private = req.visibility == PluginVisibility::Private;

        self.patch_github_repo_private(&client, &token, owner, &repo_name, private)?;
        let topics: Vec<&str> = match req.visibility {
            PluginVisibility::Public => vec![PLUGIN_GITHUB_TOPIC],
            PluginVisibility::Private => vec![PLUGIN_GITHUB_PRIVATE_TOPIC],
            PluginVisibility::Unlisted => vec![],
        };
        self.set_github_repo_topics(&client, &token, owner, &repo_name, &topics)?;

        Ok(PublishedPluginSummary {
            plugin_id: req.plugin_id.clone(),
            slug: req.plugin_id.slug().to_owned(),
            name: req.plugin_id.slug().to_owned(),
            category: PluginCategory::NativeUi,
            visibility: req.visibility,
            latest_version: String::new(),
            repository_url: format!(
                "{}/{}/{}",
                self.github_web_base().trim_end_matches('/'),
                owner,
                repo_name
            ),
            stars: 0,
            downloads: 0,
            indexed: req.visibility == PluginVisibility::Public,
            updated_at_ms: unix_timestamp_ms(),
        })
    }

    /// Marks a published GitHub release tag as withdrawn (`draft: true` +
    /// withdrawal note) so clients and indexers stop offering it.
    pub fn withdraw_published_version(&self, req: PluginWithdrawVersionRequest) -> VibexResult<()> {
        let publisher = self.get_publisher_account()?.ok_or_else(|| {
            VibexError::provider(
                "plugin_publisher_auth_required",
                "connect your GitHub account before withdrawing a release",
            )
        })?;
        let token = self.read_publisher_token()?.ok_or_else(|| {
            VibexError::provider(
                "plugin_publisher_auth_required",
                "GitHub publisher token missing; sign in again",
            )
        })?;
        let owner = validate_github_owner(&publisher.handle)?;
        let client = self.build_github_client()?;
        let repo_name = format!("vibex-plugin-{}", req.plugin_id.slug());
        let tag = validate_github_release_tag(&format!(
            "v{}",
            req.version.trim().trim_start_matches('v')
        ))?;
        self.withdraw_github_release(&client, &token, owner, &repo_name, &tag)
    }

    fn withdraw_github_release(
        &self,
        client: &Client,
        token: &str,
        owner: &str,
        repo_name: &str,
        tag: &str,
    ) -> VibexResult<()> {
        let get_url = format!(
            "{}/repos/{}/{}/releases/tags/{}",
            self.github_api_base().trim_end_matches('/'),
            owner,
            repo_name,
            tag
        );
        let resp = client
            .get(&get_url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_withdraw_failed",
                    format!("failed to query GitHub release `{tag}`: {err}"),
                )
            })?;
        if !resp.status().is_success() {
            return Err(VibexError::provider(
                "plugin_withdraw_failed",
                format!(
                    "release `{tag}` not found on GitHub (HTTP {})",
                    resp.status()
                ),
            ));
        }
        let release: GitHubReleaseInfo = read_bounded_github_json(resp, MAX_GITHUB_API_JSON_BYTES)
            .map_err(|err| {
                VibexError::provider(
                    "plugin_withdraw_failed",
                    format!("invalid release JSON: {err}"),
                )
            })?;
        let patch_url = format!(
            "{}/repos/{}/{}/releases/{}",
            self.github_api_base().trim_end_matches('/'),
            owner,
            repo_name,
            release.id
        );
        let next_body = format!(
            "[WITHDRAWN] This plugin release was withdrawn by the publisher.\n\n{}",
            release.body.unwrap_or_default()
        );
        let patch = client
            .patch(&patch_url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .json(&json!({ "draft": true, "body": next_body }))
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_withdraw_failed",
                    format!("failed to withdraw release `{tag}`: {err}"),
                )
            })?;
        if !patch.status().is_success() {
            return Err(VibexError::provider(
                "plugin_withdraw_failed",
                format!(
                    "GitHub refused release withdrawal (HTTP {})",
                    patch.status()
                ),
            ));
        }
        Ok(())
    }

    fn execute_github_publish(
        &self,
        account: &PluginPublisherAccount,
        token: &str,
        source_dir: &Path,
        manifest: &PluginManifest,
        req: &PluginPublishRequest,
    ) -> VibexResult<PublishedPluginVersion> {
        let archive = build_deterministic_vbxpkg(source_dir, manifest)?;
        let client = self.build_github_client()?;
        let repo_name = format!("vibex-plugin-{}", manifest.slug);
        let is_private = req.visibility == PluginVisibility::Private;

        // 1. Ensure publisher repository exists with requested visibility.
        let repo = self.ensure_github_repo(
            &client,
            token,
            &account.handle,
            &repo_name,
            &manifest.description,
            is_private,
        )?;

        // 2. Apply discovery or private-sync topic.
        let topics: Vec<&str> = match req.visibility {
            PluginVisibility::Public => vec![PLUGIN_GITHUB_TOPIC],
            PluginVisibility::Private => vec![PLUGIN_GITHUB_PRIVATE_TOPIC],
            PluginVisibility::Unlisted => vec![],
        };
        self.set_github_repo_topics(&client, token, &account.handle, &repo_name, &topics)?;

        // 3. Push `vibex-plugin.json` and optional `README.md` to repo contents.
        let manifest_bytes = read_regular_file_bytes_nofollow_nonblock_bounded(
            &source_dir.join("vibex-plugin.json"),
            PLUGIN_MAX_SINGLE_FILE_BYTES as usize,
        )
        .map_err(|err| VibexError::storage("plugin_publish_read_failed", err.to_string()))?;
        let branch = repo.default_branch.as_deref().unwrap_or("main");
        self.upsert_github_file(
            &client,
            token,
            &account.handle,
            &repo_name,
            branch,
            "vibex-plugin.json",
            &manifest_bytes,
            &format!(
                "chore(plugin): publish {} v{}",
                manifest.slug, manifest.version
            ),
        )?;
        let readme_path = source_dir.join("README.md");
        if let Ok(readme_bytes) = read_regular_file_bytes_nofollow_nonblock_bounded(
            &readme_path,
            PLUGIN_MAX_SINGLE_FILE_BYTES as usize,
        ) {
            let _ = self.upsert_github_file(
                &client,
                token,
                &account.handle,
                &repo_name,
                branch,
                "README.md",
                &readme_bytes,
                &format!("docs(plugin): update README for v{}", manifest.version),
            );
        }

        // 4. Create immutable GitHub Release + attach `.vbxpkg` & `CHECKSUMS.sha256`.
        let tag = format!("v{}", manifest.version);
        let release = self.create_github_release(
            &client,
            token,
            &account.handle,
            &repo_name,
            &tag,
            &format!("{} v{}", manifest.name, manifest.version),
            &req.release_notes,
        )?;

        let asset_name = format!("{}-{}.vbxpkg", manifest.slug, manifest.version);
        let checksum_text = format!("{}  {asset_name}\n", archive.sha256);
        let upload_base = release
            .upload_url
            .split('{')
            .next()
            .unwrap_or(&release.upload_url);
        self.upload_github_release_asset(
            &client,
            token,
            upload_base,
            &asset_name,
            "application/zip",
            &archive.bytes,
        )?;
        self.upload_github_release_asset(
            &client,
            token,
            upload_base,
            "CHECKSUMS.sha256",
            "text/plain",
            checksum_text.as_bytes(),
        )?;

        // 5. Optional fast-track PR to `vibex-ai/vibex-plugins`.
        let registry_pr_url =
            if req.visibility == PluginVisibility::Public && req.submit_registry_pr {
                self.submit_fast_track_registry_pr(
                    &client,
                    token,
                    &account.handle,
                    manifest,
                    &repo.html_url,
                )
                .ok()
            } else {
                None
            };

        Ok(PublishedPluginVersion {
            plugin_id: manifest.id.clone(),
            version: manifest.version.clone(),
            visibility: req.visibility,
            repository_url: repo.html_url,
            release_url: release.html_url,
            registry_pr_url,
            sha256: archive.sha256,
            published_at_ms: unix_timestamp_ms(),
        })
    }

    fn fetch_github_user_profile(
        &self,
        client: &Client,
        token: &str,
    ) -> VibexResult<GitHubUserProfile> {
        let url = format!("{}/user", self.github_api_base().trim_end_matches('/'));
        let resp = client
            .get(&url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_publisher_profile_failed",
                    format!("failed to load GitHub profile: {err}"),
                )
            })?;
        if !resp.status().is_success() {
            return Err(VibexError::provider(
                "plugin_publisher_profile_failed",
                format!("GitHub /user failed with HTTP {}", resp.status()),
            ));
        }
        read_bounded_github_json(resp, MAX_GITHUB_API_JSON_BYTES).map_err(|err| {
            VibexError::provider(
                "plugin_publisher_profile_failed",
                format!("malformed GitHub /user JSON: {err}"),
            )
        })
    }

    fn list_github_plugin_repos(
        &self,
        client: &Client,
        token: &str,
        handle: &str,
        drafts: &[PluginPublishedDraft],
        installed: &[vibex_core::InstalledPlugin],
        cached_market: Option<&[vibex_core::PluginMarketEntry]>,
    ) -> VibexResult<Vec<PublishedPluginSummary>> {
        let url = format!(
            "{}/user/repos?per_page=100&sort=updated&affiliation=owner",
            self.github_api_base().trim_end_matches('/')
        );
        let resp = client
            .get(&url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_published_list_failed",
                    format!("failed to load GitHub repositories: {err}"),
                )
            })?;
        if resp.status().as_u16() == 401 {
            return Err(VibexError::provider(
                "plugin_publisher_auth_expired",
                "GitHub authorization expired or was revoked; sign in again to refresh published plugins",
            ));
        }
        if !resp.status().is_success() {
            return Err(VibexError::provider(
                "plugin_published_list_failed",
                format!("GitHub /user/repos failed with HTTP {}", resp.status()),
            ));
        }
        let repos: Vec<GitHubRepoInfo> =
            read_bounded_github_json(resp, MAX_GITHUB_API_JSON_BYTES).unwrap_or_default();
        let market_by_id: HashMap<&str, &vibex_core::PluginMarketEntry> = cached_market
            .unwrap_or(&[])
            .iter()
            .map(|entry| (entry.plugin_id.as_str(), entry))
            .collect();
        let drafts_by_slug: HashMap<&str, &PluginPublishedDraft> = drafts
            .iter()
            .map(|draft| (draft.slug.as_str(), draft))
            .collect();
        let installed_by_id: HashMap<&str, &vibex_core::InstalledPlugin> = installed
            .iter()
            .map(|plugin| (plugin.plugin_id.as_str(), plugin))
            .collect();

        let owner = validate_github_owner(handle)?;
        let mut release_lookups = 0usize;
        let mut out = Vec::new();
        for repo in repos {
            let has_pub = repo.topics.iter().any(|t| t == PLUGIN_GITHUB_TOPIC);
            let has_priv = repo.topics.iter().any(|t| t == PLUGIN_GITHUB_PRIVATE_TOPIC);
            if !has_pub && !has_priv && !repo.name.starts_with("vibex-plugin-") {
                continue;
            }
            let slug = repo
                .name
                .strip_prefix("vibex-plugin-")
                .unwrap_or(&repo.name)
                .to_ascii_lowercase();
            let publisher = handle.to_ascii_lowercase().replace('_', "-");
            let Ok(plugin_id) = PluginId::parse(format!("{publisher}.{slug}")) else {
                continue;
            };
            let visibility = if repo.private {
                PluginVisibility::Private
            } else if has_pub {
                PluginVisibility::Public
            } else {
                PluginVisibility::Unlisted
            };

            let market_entry = market_by_id.get(plugin_id.as_str()).copied();
            let local_plugin = installed_by_id.get(plugin_id.as_str()).copied();
            let local_draft = drafts_by_slug.get(slug.as_str()).copied();

            let name = market_entry
                .map(|m| m.name.clone())
                .or_else(|| local_plugin.map(|p| p.display_name.clone()))
                .unwrap_or_else(|| humanize_plugin_slug(&slug));
            let category = market_entry
                .map(|m| m.category)
                .or_else(|| local_plugin.map(|p| p.category))
                .unwrap_or(PluginCategory::NativeUi);
            let mut latest_version = market_entry
                .map(|m| m.latest_version.clone())
                .or_else(|| local_draft.map(|d| d.version.clone()))
                .or_else(|| local_plugin.map(|p| p.installed_version.clone()))
                .unwrap_or_default();
            if latest_version.is_empty() && release_lookups < 8 {
                release_lookups += 1;
                if let Some(tag) =
                    self.fetch_github_latest_release_version(client, token, owner, &repo.name)
                {
                    latest_version = tag;
                }
            }
            let stars = repo
                .stargazers_count
                .max(market_entry.map_or(0, |m| m.stars));
            let downloads = market_entry.map_or(0, |m| m.downloads);
            let indexed = if cached_market.is_some() {
                market_entry.is_some() && visibility == PluginVisibility::Public
            } else {
                visibility == PluginVisibility::Public
            };
            let updated_at_ms = repo
                .pushed_at
                .as_deref()
                .and_then(parse_rfc3339_utc_ms)
                .or_else(|| repo.updated_at.as_deref().and_then(parse_rfc3339_utc_ms))
                .or_else(|| local_draft.map(|d| d.updated_at_ms))
                .unwrap_or_else(unix_timestamp_ms);

            out.push(PublishedPluginSummary {
                plugin_id,
                slug,
                name,
                category,
                visibility,
                latest_version,
                repository_url: repo.html_url,
                stars,
                downloads,
                indexed,
                updated_at_ms,
            });
        }
        Ok(out)
    }

    fn fetch_github_latest_release_version(
        &self,
        client: &Client,
        token: &str,
        owner: &str,
        repo_name: &str,
    ) -> Option<String> {
        let url = format!(
            "{}/repos/{}/{}/releases/latest",
            self.github_api_base().trim_end_matches('/'),
            owner,
            repo_name
        );
        let resp = client
            .get(&url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let parsed: GitHubLatestReleaseTag =
            read_bounded_github_json(resp, MAX_GITHUB_API_JSON_BYTES).ok()?;
        let trimmed = parsed.tag_name.trim().trim_start_matches('v');
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    fn ensure_github_repo(
        &self,
        client: &Client,
        token: &str,
        owner: &str,
        repo_name: &str,
        description: &str,
        private: bool,
    ) -> VibexResult<GitHubRepoInfo> {
        let get_url = format!(
            "{}/repos/{}/{}",
            self.github_api_base().trim_end_matches('/'),
            owner,
            repo_name
        );
        let resp = client
            .get(&get_url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_publish_repo_failed",
                    err.to_string(),
                )
            })?;
        if resp.status().is_success() {
            let existing: GitHubRepoInfo =
                read_bounded_github_json(resp, MAX_GITHUB_API_JSON_BYTES)
                    .map_err(|err| VibexError::provider("plugin_publish_repo_failed", err))?;
            if existing.private != private {
                self.patch_github_repo_private(client, token, owner, repo_name, private)?;
            }
            return Ok(existing);
        }

        let create_url = format!(
            "{}/user/repos",
            self.github_api_base().trim_end_matches('/')
        );
        let create = client
            .post(&create_url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .json(&json!({
                "name": repo_name,
                "description": description,
                "private": private,
                "auto_init": true
            }))
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_publish_repo_failed",
                    err.to_string(),
                )
            })?;
        if !create.status().is_success() {
            return Err(VibexError::provider(
                "plugin_publish_repo_failed",
                format!(
                    "failed to create GitHub repository `{repo_name}` (HTTP {})",
                    create.status()
                ),
            ));
        }
        read_bounded_github_json(create, MAX_GITHUB_API_JSON_BYTES)
            .map_err(|err| VibexError::provider("plugin_publish_repo_failed", err))
    }

    fn patch_github_repo_private(
        &self,
        client: &Client,
        token: &str,
        owner: &str,
        repo_name: &str,
        private: bool,
    ) -> VibexResult<()> {
        let url = format!(
            "{}/repos/{}/{}",
            self.github_api_base().trim_end_matches('/'),
            owner,
            repo_name
        );
        let resp = client
            .patch(&url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .json(&json!({ "private": private }))
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_visibility_failed",
                    err.to_string(),
                )
            })?;
        if !resp.status().is_success() {
            return Err(VibexError::provider(
                "plugin_visibility_failed",
                format!(
                    "failed to update repository privacy (HTTP {})",
                    resp.status()
                ),
            ));
        }
        Ok(())
    }

    fn set_github_repo_topics(
        &self,
        client: &Client,
        token: &str,
        owner: &str,
        repo_name: &str,
        topics: &[&str],
    ) -> VibexResult<()> {
        let url = format!(
            "{}/repos/{}/{}/topics",
            self.github_api_base().trim_end_matches('/'),
            owner,
            repo_name
        );
        let resp = client
            .put(&url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .json(&json!({ "names": topics }))
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_publish_topics_failed",
                    err.to_string(),
                )
            })?;
        if !resp.status().is_success() {
            return Err(VibexError::provider(
                "plugin_publish_topics_failed",
                format!(
                    "failed to update repository topics (HTTP {})",
                    resp.status()
                ),
            ));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_github_file(
        &self,
        client: &Client,
        token: &str,
        owner: &str,
        repo_name: &str,
        branch: &str,
        path: &str,
        bytes: &[u8],
        message: &str,
    ) -> VibexResult<()> {
        let url = format!(
            "{}/repos/{}/{}/contents/{}",
            self.github_api_base().trim_end_matches('/'),
            owner,
            repo_name,
            path
        );
        let existing_sha = client
            .get(&url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .ok()
            .filter(|r| r.status().is_success())
            .and_then(|r| read_bounded_github_json::<Value>(r, MAX_GITHUB_API_JSON_BYTES).ok())
            .and_then(|v| v.get("sha").and_then(Value::as_str).map(str::to_owned));

        let mut payload = json!({
            "message": message,
            "content": BASE64_STANDARD.encode(bytes),
            "branch": branch,
        });
        if let Some(sha) = existing_sha {
            payload["sha"] = Value::String(sha);
        }
        let resp = client
            .put(&url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .json(&payload)
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_publish_push_failed",
                    err.to_string(),
                )
            })?;
        if !resp.status().is_success() {
            return Err(VibexError::provider(
                "plugin_publish_push_failed",
                format!(
                    "failed to upload `{path}` to GitHub (HTTP {})",
                    resp.status()
                ),
            ));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn create_github_release(
        &self,
        client: &Client,
        token: &str,
        owner: &str,
        repo_name: &str,
        tag: &str,
        name: &str,
        notes: &str,
    ) -> VibexResult<GitHubReleaseInfo> {
        let url = format!(
            "{}/repos/{}/{}/releases",
            self.github_api_base().trim_end_matches('/'),
            owner,
            repo_name
        );
        let resp = client
            .post(&url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .json(&json!({
                "tag_name": tag,
                "name": name,
                "body": notes,
                "draft": false,
                "prerelease": false
            }))
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_publish_release_failed",
                    err.to_string(),
                )
            })?;
        if !resp.status().is_success() {
            return Err(VibexError::provider(
                "plugin_publish_release_failed",
                format!(
                    "failed to create GitHub Release `{tag}` (HTTP {})",
                    resp.status()
                ),
            ));
        }
        read_bounded_github_json(resp, MAX_GITHUB_API_JSON_BYTES)
            .map_err(|err| VibexError::provider("plugin_publish_release_failed", err))
    }

    fn upload_github_release_asset(
        &self,
        client: &Client,
        token: &str,
        upload_base: &str,
        filename: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> VibexResult<()> {
        let url = format!("{upload_base}?name={filename}");
        let resp = client
            .post(&url)
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .header("Content-Type", content_type)
            .body(bytes.to_vec())
            .send()
            .map_err(|err| {
                VibexError::new(
                    ErrorCategory::Remote,
                    "plugin_publish_asset_failed",
                    err.to_string(),
                )
            })?;
        if !resp.status().is_success() {
            return Err(VibexError::provider(
                "plugin_publish_asset_failed",
                format!(
                    "failed to upload release asset `{filename}` (HTTP {})",
                    resp.status()
                ),
            ));
        }
        Ok(())
    }

    fn submit_fast_track_registry_pr(
        &self,
        client: &Client,
        token: &str,
        handle: &str,
        manifest: &PluginManifest,
        repo_url: &str,
    ) -> VibexResult<String> {
        let api = self.github_api_base().trim_end_matches('/');
        // 1. Ensure user fork of `vibex-ai/vibex-plugins` exists.
        let _ = client
            .post(format!("{api}/repos/{PLUGIN_REGISTRY_REPO}/forks"))
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send();

        // 2. Commit `registry/<slug>.json` onto fork default branch.
        let entry = json!({
            "schemaVersion": "vibex-plugin-registry-entry.v1",
            "id": manifest.id.as_str(),
            "slug": manifest.slug,
            "repository": repo_url,
            "trustTier": "community"
        });
        let entry_bytes = serde_json::to_vec_pretty(&entry).unwrap_or_default();
        self.upsert_github_file(
            client,
            token,
            handle,
            "vibex-plugins",
            "main",
            &format!("registry/{}.json", manifest.slug),
            &entry_bytes,
            &format!("registry: add {} v{}", manifest.slug, manifest.version),
        )?;

        // 3. Open PR against `vibex-ai/vibex-plugins`.
        let pr_resp = client
            .post(format!("{api}/repos/{PLUGIN_REGISTRY_REPO}/pulls"))
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .json(&json!({
                "title": format!("Register plugin {} v{}", manifest.slug, manifest.version),
                "head": format!("{handle}:main"),
                "base": "main",
                "body": format!("Automated fast-track registry entry for `{}` ({repo_url}).", manifest.id)
            }))
            .send()
            .map_err(|err| VibexError::new(ErrorCategory::Remote,"plugin_registry_pr_failed", err.to_string()))?;
        if !pr_resp.status().is_success() {
            return Err(VibexError::provider(
                "plugin_registry_pr_failed",
                format!(
                    "failed to open registry pull request (HTTP {})",
                    pr_resp.status()
                ),
            ));
        }
        let pr_json: Value = read_bounded_github_json(pr_resp, MAX_GITHUB_API_JSON_BYTES)
            .map_err(|err| VibexError::provider("plugin_registry_pr_failed", err))?;
        pr_json
            .get("html_url")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                VibexError::provider("plugin_registry_pr_failed", "PR response missing html_url")
            })
    }
}

/// Validates a GitHub owner/organization handle before interpolating it into a
/// GitHub API URL path segment.
fn validate_github_owner(handle: &str) -> VibexResult<&str> {
    let trimmed = handle.trim();
    let valid = !trimmed.is_empty()
        && trimmed.len() <= 39
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && !trimmed.starts_with('-')
        && !trimmed.ends_with('-');
    if !valid {
        return Err(VibexError::validation(
            "plugin_publisher_invalid_handle",
            "GitHub publisher handle contains invalid URL path characters",
        ));
    }
    Ok(trimmed)
}

/// Validates a GitHub release tag name before interpolating it into a GitHub
/// API URL path segment.
fn validate_github_release_tag(tag: &str) -> VibexResult<String> {
    let trimmed = tag.trim();
    let valid = trimmed.len() >= 2
        && trimmed.len() <= 128
        && !trimmed.contains("..")
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'));
    if !valid {
        return Err(VibexError::validation(
            "plugin_withdraw_invalid_version",
            "plugin release version contains invalid URL path characters",
        ));
    }
    Ok(trimmed.to_owned())
}

/// Packs `directory` into a deterministic `.vbxpkg` ZIP archive (sorted paths,
/// fixed mtime, zero symlinks, strict file/byte ceilings) and returns its bytes,
/// SHA-256 hex digest, and relative file inventory.
pub fn build_deterministic_vbxpkg(
    directory: &Path,
    manifest: &PluginManifest,
) -> VibexResult<DeterministicPluginArchive> {
    let is_theme =
        manifest.category == PluginCategory::Theme || !manifest.contributes.themes.is_empty();
    let (max_archive_bytes, max_uncompressed_bytes) = if is_theme {
        (
            PLUGIN_MAX_THEME_ARCHIVE_BYTES,
            PLUGIN_MAX_THEME_EXTRACTED_BYTES,
        )
    } else {
        (PLUGIN_MAX_ARCHIVE_BYTES, PLUGIN_MAX_EXTRACTED_BYTES)
    };

    let mut files = BTreeMap::new();
    let mut total_uncompressed_bytes = 0u64;
    collect_publishable_files(
        directory,
        directory,
        &mut files,
        &mut total_uncompressed_bytes,
        max_uncompressed_bytes,
        0,
    )?;

    let mut checksums_manifest = String::new();
    for (rel_path, bytes) in &files {
        let mut file_hasher = Sha256::new();
        file_hasher.update(bytes);
        let file_digest = file_hasher.finalize();
        use std::fmt::Write as _;
        for b in file_digest {
            let _ = write!(&mut checksums_manifest, "{b:02x}");
        }
        let _ = writeln!(&mut checksums_manifest, "  {rel_path}");
    }

    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::default());
        for (rel_path, bytes) in &files {
            zip.start_file(rel_path, options).map_err(|err| {
                VibexError::storage(
                    "plugin_pack_failed",
                    format!("failed to start ZIP entry `{rel_path}`: {err}"),
                )
            })?;
            zip.write_all(bytes).map_err(|err| {
                VibexError::storage(
                    "plugin_pack_failed",
                    format!("failed to write ZIP entry `{rel_path}`: {err}"),
                )
            })?;
        }
        zip.start_file("CHECKSUMS.sha256", options).map_err(|err| {
            VibexError::storage(
                "plugin_pack_failed",
                format!("failed to start ZIP entry `CHECKSUMS.sha256`: {err}"),
            )
        })?;
        zip.write_all(checksums_manifest.as_bytes())
            .map_err(|err| {
                VibexError::storage(
                    "plugin_pack_failed",
                    format!("failed to write ZIP entry `CHECKSUMS.sha256`: {err}"),
                )
            })?;
        zip.finish().map_err(|err| {
            VibexError::storage(
                "plugin_pack_failed",
                format!("failed to finalize ZIP: {err}"),
            )
        })?;
    }

    let bytes = cursor.into_inner();
    if bytes.len() as u64 > max_archive_bytes {
        return Err(VibexError::validation(
            "plugin_archive_unsafe",
            format!(
                "packed .vbxpkg archive ({} bytes) exceeds ceiling ({max_archive_bytes} bytes)",
                bytes.len()
            ),
        ));
    }

    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let digest = hasher.finalize();
    let mut sha256 = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut sha256, "{b:02x}");
    }

    Ok(DeterministicPluginArchive {
        bytes,
        sha256,
        files: files.into_keys().collect(),
    })
}

fn collect_publishable_files(
    root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, Vec<u8>>,
    total_uncompressed_bytes: &mut u64,
    max_uncompressed_bytes: u64,
    depth: usize,
) -> VibexResult<()> {
    if depth > 12 {
        return Err(VibexError::validation(
            "plugin_archive_unsafe",
            "plugin directory nesting exceeds safe limit",
        ));
    }
    let entries = fs::read_dir(dir).map_err(|err| {
        VibexError::storage("plugin_pack_read_failed", format!("read_dir failed: {err}"))
    })?;
    for entry in entries {
        let entry =
            entry.map_err(|err| VibexError::storage("plugin_pack_read_failed", err.to_string()))?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git" | "node_modules" | "target" | ".DS_Store"
        ) || (depth == 0 && name_str.as_ref() == "CHECKSUMS.sha256")
        {
            continue;
        }
        let meta = fs::symlink_metadata(&path)
            .map_err(|err| VibexError::storage("plugin_pack_read_failed", err.to_string()))?;
        if meta.file_type().is_symlink() {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!("plugin contains forbidden symbolic link `{name_str}`"),
            ));
        }
        if meta.is_dir() {
            collect_publishable_files(
                root,
                &path,
                out,
                total_uncompressed_bytes,
                max_uncompressed_bytes,
                depth + 1,
            )?;
        } else if meta.is_file() {
            if out.len() >= PLUGIN_MAX_FILES.saturating_sub(1) {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("plugin exceeds maximum file count ({PLUGIN_MAX_FILES})"),
                ));
            }
            if meta.len() > PLUGIN_MAX_SINGLE_FILE_BYTES {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!(
                        "file `{name_str}` exceeds single-file ceiling ({PLUGIN_MAX_SINGLE_FILE_BYTES} bytes)"
                    ),
                ));
            }
            if total_uncompressed_bytes.saturating_add(meta.len()) > max_uncompressed_bytes {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!(
                        "uncompressed plugin files exceed safety ceiling ({max_uncompressed_bytes} bytes)"
                    ),
                ));
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|err| VibexError::storage("plugin_pack_read_failed", err.to_string()))?
                .to_string_lossy()
                .replace('\\', "/");

            let mut options = fs::OpenOptions::new();
            options.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                let flags = unix_o_nofollow_flag() | unix_o_nonblock_flag();
                if flags != 0 {
                    options.custom_flags(flags);
                }
            }
            let file = options.open(&path).map_err(|err| {
                if is_unix_nofollow_io_error(&err) {
                    VibexError::validation(
                        "plugin_archive_unsafe",
                        format!("plugin contains forbidden symbolic link `{name_str}`"),
                    )
                } else {
                    VibexError::storage("plugin_pack_read_failed", err.to_string())
                }
            })?;
            let opened_meta = file
                .metadata()
                .map_err(|err| VibexError::storage("plugin_pack_read_failed", err.to_string()))?;
            if !opened_meta.file_type().is_file() {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!("plugin contains forbidden non-regular file `{name_str}`"),
                ));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt as _;
                if (meta.dev(), meta.ino()) != (opened_meta.dev(), opened_meta.ino()) {
                    return Err(VibexError::validation(
                        "plugin_archive_unsafe",
                        format!("file `{name_str}` changed concurrently while packing"),
                    ));
                }
            }
            if opened_meta.len() > PLUGIN_MAX_SINGLE_FILE_BYTES {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!(
                        "file `{name_str}` exceeds single-file ceiling ({PLUGIN_MAX_SINGLE_FILE_BYTES} bytes)"
                    ),
                ));
            }
            let remaining = max_uncompressed_bytes.saturating_sub(*total_uncompressed_bytes);
            if opened_meta.len() > remaining {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!(
                        "uncompressed plugin files exceed safety ceiling ({max_uncompressed_bytes} bytes)"
                    ),
                ));
            }
            let read_cap = PLUGIN_MAX_SINGLE_FILE_BYTES.min(remaining);
            let initial_cap =
                usize::try_from(opened_meta.len().min(read_cap).min(64 * 1024)).unwrap_or(0);
            let mut bytes = Vec::with_capacity(initial_cap);
            file.take(read_cap.saturating_add(1))
                .read_to_end(&mut bytes)
                .map_err(|err| VibexError::storage("plugin_pack_read_failed", err.to_string()))?;
            let actual_len = bytes.len() as u64;
            if actual_len > PLUGIN_MAX_SINGLE_FILE_BYTES {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!(
                        "file `{name_str}` exceeds single-file ceiling ({PLUGIN_MAX_SINGLE_FILE_BYTES} bytes)"
                    ),
                ));
            }
            if total_uncompressed_bytes.saturating_add(actual_len) > max_uncompressed_bytes {
                return Err(VibexError::validation(
                    "plugin_archive_unsafe",
                    format!(
                        "uncompressed plugin files exceed safety ceiling ({max_uncompressed_bytes} bytes)"
                    ),
                ));
            }
            *total_uncompressed_bytes = total_uncompressed_bytes.saturating_add(actual_len);
            out.insert(rel, bytes);
        } else {
            return Err(VibexError::validation(
                "plugin_archive_unsafe",
                format!("plugin contains forbidden non-regular file `{name_str}`"),
            ));
        }
    }
    Ok(())
}

fn humanize_plugin_slug(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = first.to_uppercase().to_string();
                    word.push_str(&chars.as_str().to_ascii_lowercase());
                    word
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parses an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ` or fractional)
/// into Unix epoch milliseconds without adding external time dependencies.
fn parse_rfc3339_utc_ms(raw: &str) -> Option<i64> {
    let trimmed = raw.trim().strip_suffix('Z')?;
    let (date_part, time_part) = trimmed.split_once('T')?;
    let mut date_iter = date_part.split('-');
    let year: i64 = date_iter.next()?.parse().ok()?;
    let month: u32 = date_iter.next()?.parse().ok()?;
    let day: u32 = date_iter.next()?.parse().ok()?;
    if date_iter.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let time_no_frac = time_part.split('.').next()?;
    let mut time_iter = time_no_frac.split(':');
    let hour: i64 = time_iter.next()?.parse().ok()?;
    let minute: i64 = time_iter.next()?.parse().ok()?;
    let second: i64 = time_iter.next()?.parse().ok()?;
    if time_iter.next().is_some()
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }

    // Howard Hinnant's proleptic Gregorian days-from-civil algorithm.
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days_since_epoch = era * 146_097 + doe - 719_468;

    let secs = days_since_epoch * 86_400 + hour * 3_600 + minute * 60 + second;
    Some(secs.saturating_mul(1_000))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    fn home_tmp_dir(prefix: &str) -> tempfile::TempDir {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("tmp"))
            .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
            .unwrap_or_else(std::env::temp_dir);
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(base)
            .expect("tempdir")
    }

    fn spawn_mock_github_server() -> (String, Arc<Mutex<Vec<String>>>, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock github");
        listener.set_nonblocking(true).expect("nonblocking");
        let addr = listener.local_addr().expect("local addr");
        let base = format!("http://{addr}");
        let base_for_thread = base.clone();
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let recorded_thread = recorded.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();

        std::thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let _ = stream.set_nonblocking(false);
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                if content_len > 0 {
                    let mut sink = vec![0u8; content_len.min(1024 * 1024)];
                    let _ = reader.read_exact(&mut sink);
                }

                let parts: Vec<&str> = request_line.split_whitespace().collect();
                let method = parts.first().copied().unwrap_or("GET");
                let path = parts.get(1).copied().unwrap_or("/");
                recorded_thread
                    .lock()
                    .unwrap()
                    .push(format!("{method} {path}"));

                let (status, body) = match (method, path) {
                    ("POST", "/login/device/code") => (
                        "200 OK",
                        json!({
                            "device_code": "dev_secret_code_123",
                            "user_code": "ABCD-1234",
                            "verification_uri": format!("{base_for_thread}/login/device"),
                            "expires_in": 900,
                            "interval": 1
                        })
                        .to_string(),
                    ),
                    ("POST", "/login/oauth/access_token") => (
                        "200 OK",
                        json!({ "access_token": "gho_mock_publisher_token" }).to_string(),
                    ),
                    ("GET", "/user") => (
                        "200 OK",
                        json!({
                            "login": "octodev",
                            "avatar_url": "https://github.com/octodev.png"
                        })
                        .to_string(),
                    ),
                    ("GET", p) if p.starts_with("/repos/octodev/vibex-plugin-") && !p.contains("/contents/") && !p.contains("/releases/") => {
                        ("404 Not Found", json!({ "message": "Not Found" }).to_string())
                    }
                    ("GET", p) if p.starts_with("/user/repos") => (
                        "200 OK",
                        json!([{
                            "name": "vibex-plugin-hello-panel",
                            "html_url": format!("{base_for_thread}/octodev/vibex-plugin-hello-panel"),
                            "private": false,
                            "default_branch": "main",
                            "topics": ["vibex-plugin"],
                            "stargazers_count": 7,
                            "description": "Long repository marketing description that must not replace plugin name",
                            "pushed_at": "2026-03-15T10:30:00Z"
                        }])
                        .to_string(),
                    ),
                    ("POST", "/user/repos") => (
                        "201 Created",
                        json!({
                            "name": "vibex-plugin-hello-panel",
                            "html_url": format!("{base_for_thread}/octodev/vibex-plugin-hello-panel"),
                            "private": false,
                            "default_branch": "main",
                            "topics": [],
                            "stargazers_count": 0
                        })
                        .to_string(),
                    ),
                    ("PUT", p) if p.contains("/topics") => {
                        ("200 OK", json!({ "names": ["vibex-plugin"] }).to_string())
                    }
                    ("GET", p) if p.contains("/contents/") => {
                        ("404 Not Found", json!({ "message": "Not Found" }).to_string())
                    }
                    ("PUT", p) if p.contains("/contents/") => {
                        ("201 Created", json!({ "content": { "sha": "abc123" } }).to_string())
                    }
                    ("POST", p) if p.ends_with("/releases") => (
                        "201 Created",
                        json!({
                            "id": 99,
                            "html_url": format!("{base_for_thread}/octodev/vibex-plugin-hello-panel/releases/tag/v1.0.0"),
                            "upload_url": format!("{base_for_thread}/uploads/releases/99/assets{{?name,label}}")
                        })
                        .to_string(),
                    ),
                    ("POST", p) if p.starts_with("/uploads/releases/99/assets") => {
                        ("201 Created", json!({ "id": 1 }).to_string())
                    }
                    ("GET", p) if p.contains("/releases/tags/v1.0.0") => (
                        "200 OK",
                        json!({
                            "id": 99,
                            "html_url": format!("{base_for_thread}/octodev/vibex-plugin-hello-panel/releases/tag/v1.0.0"),
                            "upload_url": format!("{base_for_thread}/uploads/releases/99/assets{{?name,label}}"),
                            "body": "Initial release"
                        })
                        .to_string(),
                    ),
                    ("PATCH", p) if p.contains("/releases/99") || p.starts_with("/repos/octodev/") => {
                        ("200 OK", json!({ "ok": true }).to_string())
                    }
                    ("POST", p) if p.ends_with("/forks") => {
                        ("202 Accepted", json!({ "full_name": "octodev/vibex-plugins" }).to_string())
                    }
                    ("POST", p) if p.ends_with("/pulls") => (
                        "201 Created",
                        json!({ "html_url": format!("{base_for_thread}/vibex-ai/vibex-plugins/pull/42") })
                            .to_string(),
                    ),
                    _ => ("200 OK", json!({}).to_string()),
                };

                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        (base, recorded, stop)
    }

    fn test_publisher_secret_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    #[test]
    fn device_flow_deterministic_pack_publish_and_withdraw_work_end_to_end() {
        let _secret_guard = test_publisher_secret_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = home_tmp_dir("vibex-publish-test-");
        let home = dir.path().join("home");
        let db_path = home.join("vibex.db");
        fs::create_dir_all(&home).expect("home");

        let (mock_base, recorded, stop) = spawn_mock_github_server();
        let service = PluginConfigService::new(&home, &db_path)
            .with_test_github_bases(&mock_base, &mock_base);

        // 1. Device Flow start & poll -> stores token in secret store and returns account
        let challenge = service
            .start_publisher_device_auth()
            .expect("start device auth");
        assert_eq!(challenge.user_code, "ABCD-1234");
        let poll = service
            .poll_publisher_device_auth(PluginPublisherDeviceAuthPollRequest {
                device_code_id: challenge.device_code_id,
            })
            .expect("poll device auth");
        assert_eq!(poll.state, PluginPublisherDeviceAuthState::Authorized);
        assert_eq!(poll.account.as_ref().unwrap().handle, "octodev");
        assert_eq!(
            service.get_publisher_account().unwrap().unwrap().handle,
            "octodev"
        );

        // 2. Scaffold a valid plugin folder & verify deterministic `.vbxpkg` SHA-256
        let plugin_dir = dir.path().join("hello-panel");
        fs::create_dir_all(plugin_dir.join("ui")).expect("ui");
        fs::write(plugin_dir.join("ui/bundle.js"), "console.log('hi');\n").expect("js");
        fs::write(plugin_dir.join("README.md"), "# Hello Panel\n").expect("readme");
        let manifest_json = json!({
            "schemaVersion": "vibex-plugin.v1",
            "id": "octodev.hello-panel",
            "slug": "hello-panel",
            "name": "Hello Panel",
            "version": "1.0.0",
            "minVibexVersion": "0.2.0",
            "publisher": "octodev",
            "license": "MIT",
            "description": "Demo native panel plugin",
            "category": "native_ui",
            "contributes": {
                "views": [{
                    "id": "main",
                    "title": "Hello",
                    "slot": "right_rail",
                    "entry": "ui/bundle.js"
                }]
            },
            "capabilities": { "storage": true }
        });
        fs::write(
            plugin_dir.join("vibex-plugin.json"),
            serde_json::to_string_pretty(&manifest_json).unwrap(),
        )
        .expect("manifest");

        let manifest: PluginManifest = serde_json::from_value(manifest_json).unwrap();
        let pack1 = build_deterministic_vbxpkg(&plugin_dir, &manifest).expect("pack 1");
        let pack2 = build_deterministic_vbxpkg(&plugin_dir, &manifest).expect("pack 2");
        assert_eq!(pack1.sha256, pack2.sha256, "archive must be deterministic");
        assert!(pack1.files.contains(&"vibex-plugin.json".to_owned()));

        // 3. Publish publicly with fast-track registry PR
        let published = service
            .publish_plugin(
                PluginPublishRequest {
                    source_dir: plugin_dir.to_string_lossy().into_owned(),
                    visibility: PluginVisibility::Public,
                    release_notes: "Initial public release".to_owned(),
                    submit_registry_pr: true,
                },
                Some("pub-idem-1"),
            )
            .expect("publish plugin");
        assert_eq!(published.version, "1.0.0");
        assert_eq!(published.sha256, pack1.sha256);
        assert!(published.registry_pr_url.is_some());

        // 3b. `list_my_published_plugins()` delegates to the real GitHub + draft
        //     implementation, preserves a clean plugin title (never the repo
        //     description), enriches latest_version, and parses pushed_at.
        let listed = service.list_my_published_plugins().expect("list published");
        assert_eq!(listed.account.as_ref().unwrap().handle, "octodev");
        assert_eq!(listed.drafts.len(), 1);
        assert_eq!(listed.plugins.len(), 1);
        assert_eq!(listed.plugins[0].name, "Hello Panel");
        assert_eq!(listed.plugins[0].latest_version, "1.0.0");
        assert_eq!(listed.plugins[0].stars, 7);
        assert_eq!(listed.plugins[0].updated_at_ms, 1_773_570_600_000);

        // 4. Toggle visibility to Private & withdraw v1.0.0
        let priv_summary = service
            .set_published_visibility(PluginVisibilityRequest {
                plugin_id: manifest.id.clone(),
                visibility: PluginVisibility::Private,
            })
            .expect("set private visibility");
        assert_eq!(priv_summary.visibility, PluginVisibility::Private);

        service
            .withdraw_published_version(PluginWithdrawVersionRequest {
                plugin_id: manifest.id.clone(),
                version: "1.0.0".to_owned(),
            })
            .expect("withdraw release");

        // 5. Sign out clears account
        service.sign_out_publisher().expect("sign out");
        assert!(service.get_publisher_account().unwrap().is_none());

        let log = recorded.lock().unwrap().clone();
        assert!(log.iter().any(|r| r.contains("POST /user/repos")));
        assert!(
            log.iter()
                .any(|r| r.contains("/uploads/releases/99/assets?name=hello-panel-1.0.0.vbxpkg"))
        );
        assert!(
            log.iter()
                .any(|r| r.contains("/uploads/releases/99/assets?name=CHECKSUMS.sha256"))
        );
        assert!(log.iter().any(|r| r.contains("/pulls")));
        stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn github_owner_and_release_tag_validators_reject_path_injection() {
        assert_eq!(validate_github_owner("octo-dev_1").unwrap(), "octo-dev_1");
        assert!(validate_github_owner("").is_err());
        assert!(validate_github_owner("../admin").is_err());
        assert!(validate_github_owner("octo/dev").is_err());
        assert!(validate_github_owner("octo?token=1").is_err());
        assert!(validate_github_owner("-leading").is_err());

        assert_eq!(
            validate_github_release_tag("v1.2.3-rc.1+build").unwrap(),
            "v1.2.3-rc.1+build"
        );
        assert!(validate_github_release_tag("v").is_err());
        assert!(validate_github_release_tag("v1.0.0/../other").is_err());
        assert!(validate_github_release_tag("v1.0.0?draft=false").is_err());
    }

    #[test]
    fn shared_production_github_client_reuses_https_only_pool() {
        let first = shared_github_https_client().expect("shared production github client");
        let second = shared_github_https_client().expect("shared production github client");
        assert!(std::ptr::eq(first, second));

        let dir = home_tmp_dir("vibex-publish-client-");
        let home = dir.path().join("home");
        let db_path = home.join("vibex.db");
        let service = PluginConfigService::new(&home, &db_path);
        let client = service
            .build_github_client()
            .expect("default client should build from shared pool");
        let err = client
            .get("http://127.0.0.1:9/test")
            .send()
            .expect_err("production github client must enforce https_only");
        assert!(
            err.to_string().to_ascii_lowercase().contains("https")
                || err.is_builder()
                || err.is_request(),
            "unexpected error for http URL: {err}"
        );
    }

    #[test]
    fn write_publisher_account_atomic_persists_with_0600_and_no_tmp_leftovers() {
        let dir = home_tmp_dir("vibex-publish-account-");
        let plugins_dir = dir.path().join("plugins");
        let target = plugins_dir.join("publisher_account.json");

        let first = br#"{"account":{"provider":"github","handle":"octo1","avatarUrl":null,"connectedAtMs":1}}"#;
        write_publisher_account_atomic(&target, first).expect("initial atomic write");
        assert_eq!(fs::read(&target).unwrap(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "publisher_account.json must be 0600");
        }

        let second = br#"{"account":{"provider":"github","handle":"octo2","avatarUrl":null,"connectedAtMs":2}}"#;
        write_publisher_account_atomic(&target, second).expect("atomic overwrite");
        assert_eq!(fs::read(&target).unwrap(), second);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode, 0o600,
                "overwritten publisher_account.json must stay 0600"
            );
        }

        let leftovers: Vec<_> = fs::read_dir(&plugins_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "leftover tmp files: {leftovers:?}");
    }

    #[test]
    fn read_bounded_github_json_rejects_oversized_content_length_and_streaming_bodies() {
        let client = Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .expect("test client");

        // 1. Content-Length exceeding max_bytes is rejected upfront.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut req = [0u8; 1024];
            let _ = stream.read(&mut req);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                MAX_GITHUB_API_JSON_BYTES + 1
            );
            let _ = stream.write_all(resp.as_bytes());
        });
        let resp = client
            .get(format!("http://{addr}/user"))
            .send()
            .expect("send oversized content-length");
        let err = read_bounded_github_json::<Value>(resp, MAX_GITHUB_API_JSON_BYTES)
            .expect_err("oversized Content-Length must be rejected");
        assert!(err.contains("exceeds"), "unexpected error: {err}");
        let _ = server.join();

        // 2. Streaming body without Content-Length exceeding max_bytes is rejected.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut req = [0u8; 1024];
            let _ = stream.read(&mut req);
            let header =
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(header.as_bytes());
            let body = format!("{{\"pad\":\"{}\"}}", "x".repeat(2048));
            let _ = stream.write_all(body.as_bytes());
        });
        let resp = client
            .get(format!("http://{addr}/stream"))
            .send()
            .expect("send streaming response");
        let err = read_bounded_github_json::<Value>(resp, 512)
            .expect_err("oversized streaming body must be rejected");
        assert!(err.contains("exceeds"), "unexpected error: {err}");
        let _ = server.join();

        // 3. Valid JSON within the limit succeeds.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let server = std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut req = [0u8; 1024];
            let _ = stream.read(&mut req);
            let body = r#"{"login":"octo"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        });
        let resp = client
            .get(format!("http://{addr}/ok"))
            .send()
            .expect("send ok response");
        let parsed: Value =
            read_bounded_github_json(resp, 512).expect("bounded JSON within limit should parse");
        assert_eq!(parsed["login"], "octo");
        let _ = server.join();
    }

    #[test]
    fn submit_fast_track_registry_pr_rejects_non_2xx_response() {
        let dir = home_tmp_dir("vibex-publish-pr-err-");
        let home = dir.path().join("home");
        let db_path = home.join("vibex.db");
        fs::create_dir_all(&home).expect("home");

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock pr server");
        let addr = listener.local_addr().expect("addr");
        let base = format!("http://{addr}");
        let base_for_thread = base.clone();
        let server = std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                if content_len > 0 {
                    let mut sink = vec![0u8; content_len.min(1024 * 1024)];
                    let _ = reader.read_exact(&mut sink);
                }
                let parts: Vec<&str> = request_line.split_whitespace().collect();
                let method = parts.first().copied().unwrap_or("GET");
                let path = parts.get(1).copied().unwrap_or("/");
                let (status, body) = match (method, path) {
                    ("POST", p) if p.ends_with("/forks") => (
                        "202 Accepted",
                        json!({ "full_name": "octodev/vibex-plugins" }).to_string(),
                    ),
                    ("GET", p) if p.contains("/contents/") => (
                        "404 Not Found",
                        json!({ "message": "Not Found" }).to_string(),
                    ),
                    ("PUT", p) if p.contains("/contents/") => (
                        "201 Created",
                        json!({ "content": { "sha": "abc123" } }).to_string(),
                    ),
                    ("POST", p) if p.ends_with("/pulls") => (
                        "422 Unprocessable Entity",
                        // Even if an error body contains html_url, non-2xx must be rejected first.
                        json!({
                            "message": "Validation Failed",
                            "html_url": format!("{base_for_thread}/should-not-accept")
                        })
                        .to_string(),
                    ),
                    _ => ("200 OK", json!({}).to_string()),
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        let service =
            PluginConfigService::new(&home, &db_path).with_test_github_bases(&base, &base);
        let client = service.build_github_client().expect("client");
        let manifest: PluginManifest = serde_json::from_value(json!({
            "schemaVersion": "vibex-plugin.v1",
            "id": "octodev.hello-panel",
            "slug": "hello-panel",
            "name": "Hello Panel",
            "version": "1.0.0",
            "minVibexVersion": "0.2.0",
            "publisher": "octodev",
            "license": "MIT",
            "description": "Demo native panel plugin",
            "category": "native_ui",
            "contributes": {},
            "capabilities": {}
        }))
        .unwrap();

        let err = service
            .submit_fast_track_registry_pr(
                &client,
                "gho_mock_token",
                "octodev",
                &manifest,
                "https://github.com/octodev/vibex-plugin-hello-panel",
            )
            .expect_err("non-2xx PR response must fail");
        assert_eq!(err.code, "plugin_registry_pr_failed");
        assert!(
            err.message.contains("HTTP 422"),
            "error should report HTTP status: {}",
            err.message
        );
        let _ = server.join();
    }

    #[test]
    fn pending_device_flows_are_bounded_and_evict_expired_and_earliest_expiring() {
        let mut flows = HashMap::new();
        let now = 10_000_i64;

        // Pre-populate an already expired entry; it must be pruned on insert.
        flows.insert(
            "dev_expired".to_owned(),
            PendingDeviceFlow {
                device_code: "old".to_owned(),
                expires_at_ms: now - 1,
            },
        );

        for i in 0..(MAX_PENDING_DEVICE_FLOWS + 10) {
            insert_pending_device_flow(
                &mut flows,
                format!("dev_{i:03}"),
                PendingDeviceFlow {
                    device_code: format!("code_{i}"),
                    expires_at_ms: now + 1_000 + (i as i64) * 100,
                },
                now,
            );
            assert!(
                flows.len() <= MAX_PENDING_DEVICE_FLOWS,
                "pending_device_flows must never exceed {MAX_PENDING_DEVICE_FLOWS}"
            );
        }

        assert_eq!(flows.len(), MAX_PENDING_DEVICE_FLOWS);
        assert!(!flows.contains_key("dev_expired"));
        // The 10 earliest-expiring active entries (0..10) were evicted.
        for i in 0..10 {
            assert!(
                !flows.contains_key(&format!("dev_{i:03}")),
                "earliest-expiring entry dev_{i:03} should have been evicted"
            );
        }
        for i in 10..(MAX_PENDING_DEVICE_FLOWS + 10) {
            assert!(
                flows.contains_key(&format!("dev_{i:03}")),
                "newer entry dev_{i:03} should remain"
            );
        }
    }

    #[test]
    fn build_github_client_enforces_same_origin_and_hop_bounded_redirects() {
        let dir = home_tmp_dir("vibex-publish-redir-");
        let home = dir.path().join("home");
        let db_path = home.join("vibex.db");
        fs::create_dir_all(&home).expect("home");

        let foreign_listener = TcpListener::bind("127.0.0.1:0").expect("bind foreign");
        foreign_listener.set_nonblocking(true).expect("nonblocking");
        let foreign_addr = foreign_listener.local_addr().expect("foreign addr");
        let foreign_hit = Arc::new(AtomicBool::new(false));
        let foreign_hit_thread = foreign_hit.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_foreign = stop.clone();
        let foreign_thread = std::thread::spawn(move || {
            while !stop_foreign.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = foreign_listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                foreign_hit_thread.store(true, Ordering::Relaxed);
                let mut req = [0u8; 512];
                let _ = stream.read(&mut req);
                let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let origin_listener = TcpListener::bind("127.0.0.1:0").expect("bind origin");
        origin_listener.set_nonblocking(true).expect("nonblocking");
        let origin_addr = origin_listener.local_addr().expect("origin addr");
        let origin_base = format!("http://{origin_addr}");
        let foreign_url = format!("http://{foreign_addr}/steal");
        let stop_origin = stop.clone();
        let origin_thread = std::thread::spawn(move || {
            while !stop_origin.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = origin_listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let _ = stream.set_nonblocking(false);
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).is_err() {
                    continue;
                }
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
                        break;
                    }
                }
                let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                let resp = match path {
                    "/same-origin" => format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{origin_addr}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    ),
                    "/final" => {
                        let body = r#"{"ok":true}"#;
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    }
                    "/cross-origin" => format!(
                        "HTTP/1.1 302 Found\r\nLocation: {foreign_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    ),
                    "/scheme-change" => format!(
                        "HTTP/1.1 302 Found\r\nLocation: https://{origin_addr}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    ),
                    "/scheme-redirect" => {
                        "HTTP/1.1 302 Found\r\nLocation: file:///etc/passwd\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_owned()
                    }
                    p if p.starts_with("/hop/") => {
                        let step: usize = p.trim_start_matches("/hop/").parse().unwrap_or(0);
                        format!(
                            "HTTP/1.1 302 Found\r\nLocation: /hop/{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            step + 1
                        )
                    }
                    _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_owned(),
                };
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let service = PluginConfigService::new(&home, &db_path)
            .with_test_github_bases(&origin_base, &origin_base);
        let client = service.build_github_client().expect("build github client");

        // Same-origin redirect is accepted.
        let ok_resp = client
            .get(format!("{origin_base}/same-origin"))
            .send()
            .expect("same-origin redirect should succeed");
        assert!(ok_resp.status().is_success());
        let parsed: Value = read_bounded_github_json(ok_resp, 1024).expect("parse ok");
        assert_eq!(parsed["ok"], true);

        // Cross-origin redirect is refused and never contacts foreign server.
        let cross_err = client
            .get(format!("{origin_base}/cross-origin"))
            .bearer_auth("gho_secret_token")
            .send()
            .expect_err("cross-origin redirect must be refused");
        assert!(
            cross_err.is_redirect() || cross_err.to_string().contains("cross-origin"),
            "unexpected cross-origin error: {cross_err}"
        );
        assert!(
            !foreign_hit.load(Ordering::Relaxed),
            "foreign host must never receive redirected request"
        );

        // Scheme-changing redirect (http -> https on same host:port) is refused.
        let scheme_change_err = client
            .get(format!("{origin_base}/scheme-change"))
            .send()
            .expect_err("scheme-changing redirect must be refused");
        assert!(
            scheme_change_err.is_redirect()
                || scheme_change_err.to_string().contains("cross-origin"),
            "unexpected scheme-change error: {scheme_change_err}"
        );

        // Non-HTTP(S) redirect scheme (file://) is never followed.
        match client.get(format!("{origin_base}/scheme-redirect")).send() {
            Err(_) => {}
            Ok(resp) => {
                assert!(
                    resp.status().is_redirection(),
                    "non-HTTP(S) redirect must not be followed, got {}",
                    resp.status()
                );
                assert_eq!(resp.url().scheme(), "http");
            }
        }

        // Redirect chain exceeding 5 hops is refused.
        let hop_err = client
            .get(format!("{origin_base}/hop/0"))
            .send()
            .expect_err("redirect chain > 5 hops must be refused");
        assert!(
            hop_err.is_redirect() || hop_err.to_string().contains("too many"),
            "unexpected hop overflow error: {hop_err}"
        );

        stop.store(true, Ordering::Relaxed);
        let _ = origin_thread.join();
        let _ = foreign_thread.join();
    }

    #[test]
    fn get_publisher_account_rejects_symlinks_oversized_files_and_fifos() {
        let _secret_guard = test_publisher_secret_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = home_tmp_dir("vibex-publish-acct-guard-");
        let home = dir.path().join("home");
        let db_path = home.join("vibex.db");
        fs::create_dir_all(&home).expect("home");

        store_provider_secret(PLUGIN_PUBLISHER_SECRET_KEY, "gho_test_token")
            .expect("store test token");

        let service = PluginConfigService::new(&home, &db_path);
        let account_path = service.publisher_account_path();
        let valid_json = br#"{"account":{"provider":"github","handle":"octo","avatarUrl":null,"connectedAtMs":1}}"#;

        // 1. Valid regular file works.
        write_publisher_account_atomic(&account_path, valid_json).expect("write valid account");
        assert_eq!(
            service
                .get_publisher_account()
                .expect("read valid account")
                .expect("account present")
                .handle,
            "octo"
        );

        // 2. Oversized file (> 64 KiB) is rejected.
        let oversized = format!(
            r#"{{"account":{{"provider":"github","handle":"octo","avatarUrl":"{}","connectedAtMs":1}}}}"#,
            "a".repeat(MAX_PUBLISHER_ACCOUNT_BYTES + 128)
        );
        fs::write(&account_path, oversized.as_bytes()).expect("write oversized account");
        assert!(
            service
                .get_publisher_account()
                .expect("oversized should not error")
                .is_none(),
            "oversized publisher_account.json must be rejected"
        );

        // 3. Symlink to a valid JSON file is rejected.
        #[cfg(unix)]
        {
            let target_json = dir.path().join("external_account.json");
            fs::write(&target_json, valid_json).expect("write target");
            let _ = fs::remove_file(&account_path);
            std::os::unix::fs::symlink(&target_json, &account_path).expect("create symlink");
            assert!(
                service
                    .get_publisher_account()
                    .expect("symlink should not error")
                    .is_none(),
                "symlinked publisher_account.json must be rejected"
            );

            // 4. FIFO at publisher_account.json is rejected without blocking.
            let _ = fs::remove_file(&account_path);
            let status = std::process::Command::new("mkfifo")
                .arg(&account_path)
                .status()
                .expect("spawn mkfifo");
            assert!(status.success(), "mkfifo failed");
            assert!(
                service
                    .get_publisher_account()
                    .expect("fifo should not error")
                    .is_none(),
                "FIFO publisher_account.json must be rejected without blocking"
            );
            let _ = fs::remove_file(&account_path);
        }

        let _ = delete_provider_secret(PLUGIN_PUBLISHER_SECRET_KEY);
    }

    #[test]
    fn build_deterministic_vbxpkg_rejects_fifos_oversized_files_and_cumulative_overflow() {
        let manifest: PluginManifest = serde_json::from_value(json!({
            "schemaVersion": "vibex-plugin.v1",
            "id": "octodev.pack-guard",
            "slug": "pack-guard",
            "name": "Pack Guard",
            "version": "1.0.0",
            "minVibexVersion": "0.2.0",
            "publisher": "octodev",
            "license": "MIT",
            "description": "Packer safety test",
            "category": "native_ui",
            "contributes": {},
            "capabilities": {}
        }))
        .unwrap();

        // 1. Oversized single file is rejected.
        let dir_single = home_tmp_dir("vibex-pack-single-");
        let plugin_single = dir_single.path().join("plugin");
        fs::create_dir_all(&plugin_single).expect("dir");
        fs::write(plugin_single.join("vibex-plugin.json"), "{}").expect("manifest");
        let big = fs::File::create(plugin_single.join("huge.bin")).expect("create huge");
        big.set_len(PLUGIN_MAX_SINGLE_FILE_BYTES + 1)
            .expect("set_len huge");
        let err = build_deterministic_vbxpkg(&plugin_single, &manifest)
            .expect_err("oversized single file must fail");
        assert_eq!(err.code, "plugin_archive_unsafe");

        // 2. Cumulative uncompressed byte overflow (highly compressible zeros) is rejected before zipping.
        let dir_cum = home_tmp_dir("vibex-pack-cum-");
        let plugin_cum = dir_cum.path().join("plugin");
        fs::create_dir_all(&plugin_cum).expect("dir");
        fs::write(plugin_cum.join("vibex-plugin.json"), "{}").expect("manifest");
        let files_needed = (PLUGIN_MAX_EXTRACTED_BYTES / PLUGIN_MAX_SINGLE_FILE_BYTES) + 1;
        for idx in 0..files_needed {
            let f = fs::File::create(plugin_cum.join(format!("chunk-{idx:02}.bin")))
                .expect("create chunk");
            f.set_len(PLUGIN_MAX_SINGLE_FILE_BYTES)
                .expect("set_len chunk");
        }
        let err = build_deterministic_vbxpkg(&plugin_cum, &manifest)
            .expect_err("cumulative uncompressed overflow must fail");
        assert_eq!(err.code, "plugin_archive_unsafe");

        // 3. FIFO special file is rejected on Unix without blocking.
        #[cfg(unix)]
        {
            let dir_fifo = home_tmp_dir("vibex-pack-fifo-");
            let plugin_fifo = dir_fifo.path().join("plugin");
            fs::create_dir_all(&plugin_fifo).expect("dir");
            fs::write(plugin_fifo.join("vibex-plugin.json"), "{}").expect("manifest");
            let fifo = plugin_fifo.join("trap.fifo");
            let status = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .expect("spawn mkfifo");
            assert!(status.success(), "mkfifo failed");
            let err = build_deterministic_vbxpkg(&plugin_fifo, &manifest)
                .expect_err("FIFO inside plugin directory must fail");
            assert_eq!(err.code, "plugin_archive_unsafe");
            let _ = fs::remove_file(&fifo);
        }
    }
}
