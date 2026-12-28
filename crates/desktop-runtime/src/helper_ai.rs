//! The Utility / Helper AI client: one-shot, non-streaming model calls for
//! small built-in features.
//!
//! A helper call is one system prompt, one user message, and one text reply.
//! It goes to one of two places:
//!
//! - **The local Model Gateway** (the default). The call is an ordinary
//!   non-streaming `POST /v1/chat/completions` from loopback, so routing,
//!   translation, token ceilings and the request ledger all apply, and the
//!   `x-vibex-agent: vibex-helper` header attributes it to the `helper`
//!   identity in usage statistics.
//! - **A saved Provider, directly** (the fallback for users without the
//!   gateway). The call is rendered with the gateway's own wire encoders and
//!   authenticated with the gateway's own auth rules, so it behaves exactly
//!   like a gateway call to that Provider would.
//!
//! Every failure is a [`VibexError`] with a `helper_*` code. Messages never
//! carry a Secret: the Key is only ever written into a request header, and
//! transport errors are reported without their URL.

use std::sync::OnceLock;
use std::time::Duration;

use command_group::{AsyncCommandGroup as _, AsyncGroupChild};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt as _;
use vibex_config_switch::{ProviderConfigService, secrets};
use vibex_core::{
    AgentCredentialKind, AgentCredentialStatus, HELPER_EMPTY_REPLY, HELPER_GATEWAY_AGENT,
    HELPER_GATEWAY_UNAVAILABLE, HELPER_NOT_CONFIGURED, HELPER_TIMEOUT, HELPER_UPSTREAM,
    ModelProviderCredentialReference, ModelProviderEndpointKind, ModelProviderProfile,
    ModelProviderProfileId, ModelProviderProfileStatus, ModelProviderProxyPolicy, VibexError,
    VibexResult,
};
use vibex_model_gateway::{
    CanonicalMessage, CanonicalRequest, CanonicalResponse, ContentPart, ModelGatewayService, Role,
    SamplingParams, WireProtocol, apply_auth, apply_provider_headers, build_upstream_request,
    endpoint_url, parse_reply, resolved_provider_headers,
};

pub use vibex_core::{HelperCompletion, HelperCompletionRequest, HelperTarget};

/// The order a Provider's endpoints are tried for a helper call.
///
/// Chat Completions first: it is the shape the most vendors speak and the one
/// the gateway's own classifier uses for the same kind of short call.
const PROVIDER_PROTOCOL_PREFERENCE: [WireProtocol; 4] = [
    WireProtocol::ChatCompletions,
    WireProtocol::AnthropicMessages,
    WireProtocol::Responses,
    WireProtocol::GeminiGenerateContent,
];

/// The longest upstream message an error carries.
const MAX_ERROR_MESSAGE_CHARS: usize = 400;
/// Connect timeout for local loopback Model Gateway helper requests.
const HELPER_GATEWAY_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default connect timeout for direct Provider helper requests when the
/// Provider profile does not configure `connect_timeout_ms`.
const HELPER_PROVIDER_DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Maximum number of same-origin HTTP redirect hops followed for direct
/// Provider helper requests.
const MAX_HELPER_PROVIDER_REDIRECTS: usize = 5;
/// Maximum HTTP response bytes accepted from a one-shot Helper AI HTTP call (16 MiB).
const MAX_HELPER_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum stdout bytes accepted from a one-shot Helper AI CLI invocation (2 MiB).
const MAX_HELPER_STDOUT_BYTES: usize = 2 * 1024 * 1024;
/// Maximum stderr bytes retained for diagnostic error reporting (64 KiB).
const MAX_HELPER_STDERR_BYTES: usize = 64 * 1024;
/// Bounded wait time after terminating a Helper AI CLI process group.
const HELPER_PROCESS_GROUP_REAP_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(unix)]
const HELPER_PROCESS_GROUP_REAP_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Answers one helper call.
///
/// `gateway` and `providers` are the runtime's own services; nothing here opens
/// a listener or writes configuration.
pub async fn complete(
    gateway: &ModelGatewayService,
    providers: &ProviderConfigService,
    request: HelperCompletionRequest,
) -> VibexResult<HelperCompletion> {
    request.validate()?;
    match &request.target {
        HelperTarget::Gateway { .. } => {
            let Some(base_url) = gateway.base_url() else {
                return Err(VibexError::capability(
                    HELPER_GATEWAY_UNAVAILABLE,
                    "the Model Gateway is not running; turn it on, or choose a Provider for the Helper AI",
                ));
            };
            complete_via_gateway(&base_url, &request).await
        }
        HelperTarget::Provider { profile_id, .. } => {
            let profile = load_profile(providers, profile_id)?;
            complete_via_provider(&profile, &request).await
        }
        HelperTarget::AgentAccount { agent_id, model } => {
            complete_via_agent_account(providers, agent_id, model.as_deref(), &request).await
        }
    }
}

/// Command invocation plan for a zero-config one-shot Helper AI call executed
/// directly through a user's signed-in local Agent CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentAccountHelperCommand {
    pub program: String,
    pub args: Vec<String>,
    pub effective_model: String,
}

/// Builds a non-interactive, zero-session-persistence one-shot CLI invocation
/// for `agent_id`. Returns `None` for Agents that do not support a clean
/// one-shot text mode.
pub(crate) fn build_agent_account_helper_command(
    agent_id: &vibex_core::AgentId,
    cli_path: &str,
    model: Option<&str>,
    prompt: &str,
) -> Option<AgentAccountHelperCommand> {
    let trimmed_model = model.map(str::trim).filter(|m| !m.is_empty());
    let mut args = Vec::new();
    match agent_id.as_str() {
        "claude" => {
            args.push("-p".to_string());
            args.push("--no-session-persistence".to_string());
            args.push("--output-format".to_string());
            args.push("text".to_string());
            if let Some(m) = trimmed_model {
                args.push("--model".to_string());
                args.push(m.to_string());
            }
            args.push(prompt.to_string());
        }
        "codex" => {
            args.push("exec".to_string());
            if let Some(m) = trimmed_model {
                args.push("--model".to_string());
                args.push(m.to_string());
            }
            args.push(prompt.to_string());
        }
        "gemini" => {
            args.push("-p".to_string());
            args.push(prompt.to_string());
            if let Some(m) = trimmed_model {
                args.push("--model".to_string());
                args.push(m.to_string());
            }
        }
        "opencode" => {
            args.push("run".to_string());
            if let Some(m) = trimmed_model {
                args.push("--model".to_string());
                args.push(m.to_string());
            }
            args.push(prompt.to_string());
        }
        _ => return None,
    }
    Some(AgentAccountHelperCommand {
        program: cli_path.to_string(),
        args,
        effective_model: trimmed_model
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{}:default", agent_id.as_str())),
    })
}

/// Answers a helper call using a signed-in local Agent CLI without requiring a
/// configured Model Gateway or Provider Profile.
pub async fn complete_via_agent_account(
    providers: &ProviderConfigService,
    agent_id: &vibex_core::AgentId,
    model: Option<&str>,
    request: &HelperCompletionRequest,
) -> VibexResult<HelperCompletion> {
    let _ = providers;
    let Some(cli_path) =
        vibex_config_switch::program_resolution::resolve_user_native_cli_path(agent_id, None)
    else {
        return Err(VibexError::capability(
            HELPER_NOT_CONFIGURED,
            format!(
                "local {} CLI is not installed for Helper AI execution",
                agent_id.as_str()
            ),
        ));
    };
    let combined_prompt = if request.system.trim().is_empty() {
        request.user.clone()
    } else {
        format!(
            "System instructions:\n{}\n\nRequest:\n{}",
            request.system.trim(),
            request.user.trim()
        )
    };
    let Some(plan) =
        build_agent_account_helper_command(agent_id, &cli_path, model, &combined_prompt)
    else {
        return Err(VibexError::capability(
            HELPER_NOT_CONFIGURED,
            format!(
                "Agent `{}` does not support one-shot Helper AI execution",
                agent_id.as_str()
            ),
        ));
    };

    run_agent_account_helper_command(
        agent_id.as_str(),
        &plan,
        request.timeout,
        MAX_HELPER_STDOUT_BYTES,
        MAX_HELPER_STDERR_BYTES,
    )
    .await
}

struct HelperProcessGroupGuard {
    child: AsyncGroupChild,
    #[cfg(unix)]
    pgid: Option<libc::pid_t>,
    disarmed: bool,
}

impl HelperProcessGroupGuard {
    fn new(child: AsyncGroupChild) -> Self {
        #[cfg(unix)]
        let pgid = child.id().and_then(|id| libc::pid_t::try_from(id).ok());
        Self {
            child,
            #[cfg(unix)]
            pgid,
            disarmed: false,
        }
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }

    async fn kill_and_reap(&mut self) {
        self.disarmed = true;
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(HELPER_PROCESS_GROUP_REAP_TIMEOUT, self.child.wait()).await;

        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            let deadline = tokio::time::Instant::now() + HELPER_PROCESS_GROUP_REAP_TIMEOUT;
            while tokio::time::Instant::now() < deadline {
                // SAFETY: signal 0 only checks whether any process in `-pgid` still exists.
                let alive = unsafe { libc::kill(-pgid, 0) } == 0
                    || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                if !alive {
                    break;
                }
                tokio::time::sleep(HELPER_PROCESS_GROUP_REAP_POLL_INTERVAL).await;
            }
        }
    }
}

impl Drop for HelperProcessGroupGuard {
    fn drop(&mut self) {
        if !self.disarmed {
            let _ = self.child.start_kill();
        }
    }
}

enum BoundedStdoutError {
    Overflow,
    Io(std::io::Error),
}

enum HelperCliWaitError {
    StdoutTooLarge,
    Io(std::io::Error),
}

async fn read_helper_stdout_bounded(
    mut stdout: tokio::process::ChildStdout,
    max_bytes: usize,
) -> Result<Vec<u8>, BoundedStdoutError> {
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let read = stdout
            .read(&mut buffer)
            .await
            .map_err(BoundedStdoutError::Io)?;
        if read == 0 {
            return Ok(output);
        }
        if output.len().saturating_add(read) > max_bytes {
            return Err(BoundedStdoutError::Overflow);
        }
        output.extend_from_slice(&buffer[..read]);
    }
}

async fn read_helper_stderr_truncated(
    mut stderr: tokio::process::ChildStderr,
    max_bytes: usize,
) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let read = stderr.read(&mut buffer).await?;
        if read == 0 {
            return Ok(output);
        }
        let remaining = max_bytes.saturating_sub(output.len());
        if remaining > 0 {
            output.extend_from_slice(&buffer[..read.min(remaining)]);
        }
    }
}

async fn run_agent_account_helper_command(
    agent_label: &str,
    plan: &AgentAccountHelperCommand,
    timeout: Duration,
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
) -> VibexResult<HelperCompletion> {
    let mut command = tokio::process::Command::new(&plan.program);
    vibex_core::process_environment::sanitize_inherited_appimage_environment(command.as_std_mut());
    vibex_core::process_environment::apply_windows_no_window(command.as_std_mut());
    vibex_agent_acp::apply_windows_node_preload_hook_to_command(command.as_std_mut());
    command
        .args(&plan.args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let runtime_handle = tokio::runtime::Handle::try_current().ok();
    let child = vibex_core::process_environment::spawn_on_parent_death_signal_thread(move || {
        let _runtime_guard = runtime_handle.as_ref().map(tokio::runtime::Handle::enter);
        vibex_core::process_environment::attach_parent_death_signal(command.as_std_mut());
        let mut process_group = command.group();
        #[cfg(windows)]
        process_group.creation_flags(vibex_core::process_environment::WINDOWS_CREATE_NO_WINDOW);
        process_group.kill_on_drop(true).spawn()
    })
    .map_err(|error| {
        VibexError::provider(
            HELPER_UPSTREAM,
            format!("failed to launch Helper AI CLI `{agent_label}`: {error}"),
        )
    })?;

    let mut guard = HelperProcessGroupGuard::new(child);
    let Some(stdout) = guard.child.inner().stdout.take() else {
        guard.kill_and_reap().await;
        return Err(VibexError::provider(
            HELPER_UPSTREAM,
            format!("Helper AI CLI `{agent_label}` stdout pipe was unavailable"),
        ));
    };
    let Some(stderr) = guard.child.inner().stderr.take() else {
        guard.kill_and_reap().await;
        return Err(VibexError::provider(
            HELPER_UPSTREAM,
            format!("Helper AI CLI `{agent_label}` stderr pipe was unavailable"),
        ));
    };

    let wait_outcome = tokio::time::timeout(timeout, async {
        let stdout_fut = async {
            read_helper_stdout_bounded(stdout, max_stdout_bytes)
                .await
                .map_err(|err| match err {
                    BoundedStdoutError::Overflow => HelperCliWaitError::StdoutTooLarge,
                    BoundedStdoutError::Io(io_err) => HelperCliWaitError::Io(io_err),
                })
        };
        let stderr_fut = async {
            read_helper_stderr_truncated(stderr, max_stderr_bytes)
                .await
                .map_err(HelperCliWaitError::Io)
        };
        let status_fut = async { guard.child.wait().await.map_err(HelperCliWaitError::Io) };
        tokio::try_join!(stdout_fut, stderr_fut, status_fut)
    })
    .await;

    let (stdout_bytes, stderr_bytes, status) = match wait_outcome {
        Ok(Ok(completed)) => completed,
        Ok(Err(HelperCliWaitError::StdoutTooLarge)) => {
            guard.kill_and_reap().await;
            return Err(VibexError::provider(
                HELPER_UPSTREAM,
                format!(
                    "Helper AI CLI `{agent_label}` output exceeded maximum allowed size ({max_stdout_bytes} bytes)"
                ),
            ));
        }
        Ok(Err(HelperCliWaitError::Io(error))) => {
            guard.kill_and_reap().await;
            return Err(VibexError::provider(
                HELPER_UPSTREAM,
                format!("failed to launch Helper AI CLI `{agent_label}`: {error}"),
            ));
        }
        Err(_) => {
            guard.kill_and_reap().await;
            return Err(VibexError::provider(
                HELPER_TIMEOUT,
                format!(
                    "Helper AI CLI `{agent_label}` timed out after {}s",
                    timeout.as_secs()
                ),
            ));
        }
    };

    if !status.success() {
        guard.kill_and_reap().await;
        let stderr = bounded(&String::from_utf8_lossy(&stderr_bytes));
        let detail = if stderr.is_empty() {
            format!("exited with status {status}")
        } else {
            stderr
        };
        return Err(VibexError::provider(
            HELPER_UPSTREAM,
            format!("Helper AI CLI `{agent_label}` failed: {detail}"),
        ));
    }

    guard.disarm();
    let text = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
    if text.is_empty() {
        return Err(VibexError::provider(
            HELPER_EMPTY_REPLY,
            format!("Helper AI CLI `{agent_label}` returned an empty reply"),
        ));
    }

    Ok(HelperCompletion {
        text,
        model: plan.effective_model.clone(),
        input_tokens: None,
        output_tokens: None,
    })
}

/// Sends a helper call to a running gateway at `base_url`.
pub async fn complete_via_gateway(
    base_url: &str,
    request: &HelperCompletionRequest,
) -> VibexResult<HelperCompletion> {
    let url = format!("{}/v1/chat/completions", base_url.trim_end_matches('/'));
    // The gateway is on loopback: a system proxy must never see this call,
    // redirects are refused, and the perimeter refuses anything that looks
    // like a browser, so no Origin header is ever set.
    let client = gateway_http_client()?;
    let http = client
        .post(url)
        .timeout(request.timeout)
        .header("x-vibex-agent", HELPER_GATEWAY_AGENT)
        .json(&gateway_request_body(request));
    let (status, bytes) = send(http, request.timeout).await?;
    if !status.is_success() {
        return Err(gateway_refusal(status.as_u16(), &bytes));
    }
    completion_from_reply(
        WireProtocol::ChatCompletions,
        &bytes,
        request.target.model(),
    )
}

/// Sends a helper call straight to a saved Provider.
pub async fn complete_via_provider(
    profile: &ModelProviderProfile,
    request: &HelperCompletionRequest,
) -> VibexResult<HelperCompletion> {
    let (protocol, base) = provider_endpoint(profile)?;
    let model = upstream_model(profile, request.target.model());
    let body = provider_request_body(protocol, request, &model)?;
    let url = endpoint_url(base, protocol, &model, false).map_err(|error| {
        VibexError::validation(
            HELPER_NOT_CONFIGURED,
            format!("the Provider's address is unusable: {}", error.message()),
        )
    })?;
    let credential = provider_credential(profile, request.target.model(), &model)?;
    let proxy = explicit_proxy(profile, credential)?;
    let secret = match credential.and_then(|credential| credential.credential.secret_reference()) {
        Some(reference) => Some(
            secrets::resolve_provider_secret_reference(
                reference.backend,
                reference.setup_state,
                &reference.lookup_key,
            )
            .map_err(|error| {
                VibexError::validation(
                    HELPER_NOT_CONFIGURED,
                    format!("the Provider's Key could not be read ({})", error.code),
                )
            })?
            .ok_or_else(|| {
                VibexError::validation(
                    HELPER_NOT_CONFIGURED,
                    "the Provider's Key has no stored Secret",
                )
            })?,
        ),
        // A local runtime (Ollama, LM Studio, …) takes no Key.
        None => None,
    };

    let client = provider_http_client(profile, proxy)?;
    let mut http = client
        .as_client()
        .post(url)
        .timeout(request.timeout)
        .json(&body);
    if let Some(secret) = secret.as_deref() {
        http = apply_auth(
            http,
            protocol,
            secret,
            profile.metadata.auth_header_mode.as_deref(),
        );
    } else if protocol == WireProtocol::AnthropicMessages {
        http = http.header("anthropic-version", "2023-06-01");
    }
    let http = apply_provider_headers(http, &resolved_provider_headers(&profile.headers, None));
    let (status, bytes) = send(http, request.timeout).await?;
    if !status.is_success() {
        return Err(provider_refusal(status.as_u16(), &bytes));
    }
    completion_from_reply(protocol, &bytes, &model)
}

enum ProviderHttpClient {
    Pooled(&'static reqwest::Client),
    Custom(reqwest::Client),
}

impl ProviderHttpClient {
    fn as_client(&self) -> &reqwest::Client {
        match self {
            Self::Pooled(client) => client,
            Self::Custom(client) => client,
        }
    }
}

fn is_same_origin_http_url(origin: &url::Url, target: &url::Url) -> bool {
    if !matches!(origin.scheme(), "http" | "https") || !matches!(target.scheme(), "http" | "https")
    {
        return false;
    }
    let (Some(origin_host), Some(target_host)) = (origin.host_str(), target.host_str()) else {
        return false;
    };
    origin.scheme() == target.scheme()
        && origin_host.eq_ignore_ascii_case(target_host)
        && origin.port_or_known_default() == target.port_or_known_default()
}

fn helper_provider_redirect_allowed(
    previous: &[url::Url],
    target: &url::Url,
) -> Result<(), &'static str> {
    // `previous` includes the initial request URL, so `previous.len()` equals
    // the 1-based redirect hop count (1..=MAX_HELPER_PROVIDER_REDIRECTS are allowed).
    if previous.len() > MAX_HELPER_PROVIDER_REDIRECTS {
        return Err("too many provider redirects");
    }
    let (Some(origin), Some(prev)) = (previous.first(), previous.last()) else {
        return Err("cross-origin provider redirect refused");
    };
    if is_same_origin_http_url(origin, target) && is_same_origin_http_url(prev, target) {
        Ok(())
    } else {
        Err("cross-origin provider redirect refused")
    }
}

fn helper_provider_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match helper_provider_redirect_allowed(attempt.previous(), attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    })
}

fn gateway_http_client() -> VibexResult<&'static reqwest::Client> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .no_proxy()
                .connect_timeout(HELPER_GATEWAY_CONNECT_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(HELPER_GATEWAY_AGENT)
                .build()
                .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(|message| {
            VibexError::provider(
                HELPER_UPSTREAM,
                format!("the helper call could not be sent: {}", bounded(message)),
            )
        })
}

fn default_provider_http_client(no_proxy: bool) -> VibexResult<&'static reqwest::Client> {
    static SYSTEM_PROXY_CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    static NO_PROXY_CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    let cell = if no_proxy {
        &NO_PROXY_CLIENT
    } else {
        &SYSTEM_PROXY_CLIENT
    };
    cell.get_or_init(|| {
        let mut builder = reqwest::Client::builder()
            .connect_timeout(HELPER_PROVIDER_DEFAULT_CONNECT_TIMEOUT)
            .redirect(helper_provider_redirect_policy())
            .user_agent("vibex-helper/1");
        if no_proxy {
            builder = builder.no_proxy();
        }
        builder.build().map_err(|error| error.to_string())
    })
    .as_ref()
    .map_err(|message| {
        VibexError::provider(
            HELPER_UPSTREAM,
            format!("the helper call could not be sent: {}", bounded(message)),
        )
    })
}

fn provider_http_client(
    profile: &ModelProviderProfile,
    proxy: Option<reqwest::Proxy>,
) -> VibexResult<ProviderHttpClient> {
    let no_proxy = matches!(profile.proxy_policy, ModelProviderProxyPolicy::Disabled);
    let allow_invalid_tls = profile.metadata.effective_tls_accept_invalid();
    if profile.metadata.tls_accept_invalid && !allow_invalid_tls {
        tracing::warn!(
            target: "vibex.helper_ai",
            "ignoring tls_accept_invalid on a catalogued non-local provider"
        );
    }
    if !allow_invalid_tls && profile.metadata.connect_timeout_ms.is_none() && proxy.is_none() {
        return Ok(ProviderHttpClient::Pooled(default_provider_http_client(
            no_proxy,
        )?));
    }

    let mut builder = reqwest::Client::builder()
        .connect_timeout(
            profile
                .metadata
                .connect_timeout_ms
                .map(Duration::from_millis)
                .unwrap_or(HELPER_PROVIDER_DEFAULT_CONNECT_TIMEOUT),
        )
        .redirect(helper_provider_redirect_policy())
        .user_agent("vibex-helper/1");
    if allow_invalid_tls {
        builder = builder.danger_accept_invalid_certs(true);
    }
    if no_proxy && proxy.is_none() {
        builder = builder.no_proxy();
    }
    if let Some(proxy) = proxy {
        builder = builder.proxy(proxy);
    }
    let client = builder.build().map_err(|error| transport_error(&error))?;
    Ok(ProviderHttpClient::Custom(client))
}

/// Strips one wrapping the model may put around a whole reply: a single
/// fenced code block, or one pair of straight double quotes.
///
/// Only a wrapping that is unambiguous is removed — a reply with a second
/// fence, or with quotes inside the quoted text, is returned unchanged. It is
/// not applied by [`complete`]: whether a fence is wrapping or content depends
/// on the feature, so each caller decides.
pub fn unwrap_reply(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(inner) = trimmed
        .strip_prefix("```")
        .and_then(|rest| rest.strip_suffix("```"))
        && !inner.contains("```")
    {
        // The opening fence may name a language on its own line.
        return match inner.split_once('\n') {
            Some((info, body)) if !info.trim().contains(char::is_whitespace) => body.trim(),
            _ => inner.trim(),
        };
    }
    if let Some(inner) = trimmed
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        && !inner.contains('"')
        && !inner.trim().is_empty()
    {
        return inner.trim();
    }
    trimmed
}

fn load_profile(
    providers: &ProviderConfigService,
    profile_id: &ModelProviderProfileId,
) -> VibexResult<ModelProviderProfile> {
    let profile = providers
        .list_model_provider_profiles()?
        .into_iter()
        .find(|profile| &profile.id == profile_id)
        .ok_or_else(|| {
            VibexError::validation(
                HELPER_NOT_CONFIGURED,
                "the Provider chosen for the Helper AI no longer exists",
            )
        })?;
    if profile.status != ModelProviderProfileStatus::Enabled {
        return Err(VibexError::validation(
            HELPER_NOT_CONFIGURED,
            "the Provider chosen for the Helper AI is disabled",
        ));
    }
    Ok(profile)
}

/// The body of a gateway helper call: a plain Chat Completions request.
pub(crate) fn gateway_request_body(request: &HelperCompletionRequest) -> Value {
    let mut messages = Vec::with_capacity(2);
    if !request.system.trim().is_empty() {
        messages.push(json!({"role": "system", "content": request.system}));
    }
    messages.push(json!({"role": "user", "content": request.user}));
    let mut body = json!({
        "model": request.target.model(),
        "messages": messages,
        "max_tokens": request.max_tokens,
        "stream": false,
    });
    if let (Some(temperature), Some(object)) = (request.temperature, body.as_object_mut()) {
        object.insert("temperature".to_string(), json!(temperature));
    }
    body
}

/// The endpoint a direct helper call uses, by protocol preference.
///
/// A typed endpoint is a statement of what the Provider speaks; an untyped one
/// is only an address, and a helper call tries it as Chat Completions.
pub(crate) fn provider_endpoint(
    profile: &ModelProviderProfile,
) -> VibexResult<(WireProtocol, &str)> {
    let api = |endpoint: &&vibex_core::ModelProviderEndpoint| {
        endpoint.kind == ModelProviderEndpointKind::Api && !endpoint.url.trim().is_empty()
    };
    for protocol in PROVIDER_PROTOCOL_PREFERENCE {
        if let Some(endpoint) = profile.endpoints.iter().filter(api).find(|endpoint| {
            endpoint.wire_protocol_id.as_deref() == Some(protocol.wire_protocol_id())
        }) {
            return Ok((protocol, endpoint.url.as_str()));
        }
    }
    profile
        .endpoints
        .iter()
        .filter(api)
        .find(|endpoint| endpoint.wire_protocol_id.is_none())
        .map(|endpoint| (WireProtocol::ChatCompletions, endpoint.url.as_str()))
        .ok_or_else(|| {
            VibexError::validation(
                HELPER_NOT_CONFIGURED,
                "the Provider has no API endpoint a helper call can use",
            )
        })
}

/// The Key a direct helper call to `profile` uses for `requested_model`.
///
/// Mirrors the gateway's Key pool: a Key with a model scope serves only the
/// ids it lists, matched against the requested name or its resolved upstream
/// alias. Among the Keys that may serve the model a `Ready` one is preferred,
/// then a `Referenced` one, then a keyless local runtime entry. A Provider
/// with no Keys at all is keyless (`Ok(None)`); a Provider whose Keys exist
/// but none may serve the model, or none is usable, is not configured — the
/// call never falls back to an unrelated or unready Key.
pub(crate) fn provider_credential<'a>(
    profile: &'a ModelProviderProfile,
    requested_model: &str,
    upstream_model: &str,
) -> VibexResult<Option<&'a ModelProviderCredentialReference>> {
    if profile.credentials.is_empty() {
        return Ok(None);
    }
    let requested_model = requested_model.trim();
    let mut compatible = profile
        .credentials
        .iter()
        .filter(|credential| {
            credential.models.is_empty()
                || credential
                    .models
                    .iter()
                    .any(|model| model == requested_model || model == upstream_model)
        })
        .peekable();
    if compatible.peek().is_none() {
        return Err(VibexError::validation(
            HELPER_NOT_CONFIGURED,
            format!("no Key on the Provider may serve the model `{requested_model}`"),
        ));
    }
    let rank = |credential: &ModelProviderCredentialReference| match credential.status {
        AgentCredentialStatus::Ready => Some(0),
        AgentCredentialStatus::Referenced => Some(1),
        _ if credential.credential.kind() == AgentCredentialKind::Local => Some(2),
        _ => None,
    };
    compatible
        .filter_map(|credential| rank(credential).map(|rank| (rank, credential)))
        .min_by_key(|(rank, _)| *rank)
        .map(|(_, credential)| Some(credential))
        .ok_or_else(|| {
            VibexError::validation(
                HELPER_NOT_CONFIGURED,
                format!("no Key on the Provider that may serve `{requested_model}` is ready"),
            )
        })
}

/// The proxy a direct helper call must go through, if one is configured.
///
/// A per-Key proxy wins over the Provider's `Endpoint` policy. A proxy the
/// user configured explicitly is never skipped: an address `reqwest` cannot
/// use fails the call instead of sending the draft over the open network. The
/// error never repeats the address, which may carry proxy credentials.
pub(crate) fn explicit_proxy(
    profile: &ModelProviderProfile,
    credential: Option<&ModelProviderCredentialReference>,
) -> VibexResult<Option<reqwest::Proxy>> {
    let per_key = credential
        .and_then(|credential| credential.proxy_url.as_deref())
        .map(str::trim)
        .filter(|proxy| !proxy.is_empty());
    let proxy = match (per_key, &profile.proxy_policy) {
        (Some(proxy), _) => proxy,
        (None, ModelProviderProxyPolicy::Endpoint(proxy)) => proxy.trim(),
        (None, _) => return Ok(None),
    };
    reqwest::Proxy::all(proxy).map(Some).map_err(|_| {
        VibexError::validation(
            HELPER_NOT_CONFIGURED,
            "the proxy configured for the Provider is not a usable address; fix it before using the Provider for the Helper AI",
        )
    })
}

/// The upstream model id for a configured name, resolving a local alias.
fn upstream_model(profile: &ModelProviderProfile, model: &str) -> String {
    let model = model.trim();
    profile
        .metadata
        .model_aliases
        .iter()
        .find(|alias| alias.alias == model)
        .map(|alias| alias.upstream.clone())
        .unwrap_or_else(|| model.to_string())
}

/// Renders a helper call in a Provider's own protocol.
pub(crate) fn provider_request_body(
    protocol: WireProtocol,
    request: &HelperCompletionRequest,
    model: &str,
) -> VibexResult<Value> {
    let mut canonical = CanonicalRequest::for_model(model);
    if !request.system.trim().is_empty() {
        canonical.system = vec![ContentPart::Text(request.system.clone())];
    }
    canonical.messages = vec![CanonicalMessage {
        role: Role::User,
        parts: vec![ContentPart::Text(request.user.clone())],
    }];
    canonical.sampling = SamplingParams {
        temperature: request.temperature,
        max_tokens: Some(u64::from(request.max_tokens)),
        ..SamplingParams::default()
    };
    build_upstream_request(protocol, &canonical, model, false).map_err(|error| {
        VibexError::validation(
            HELPER_NOT_CONFIGURED,
            format!(
                "the helper request could not be encoded: {}",
                error.message()
            ),
        )
    })
}

/// Reads a whole reply in `protocol` into a completion.
pub(crate) fn completion_from_reply(
    protocol: WireProtocol,
    bytes: &[u8],
    requested_model: &str,
) -> VibexResult<HelperCompletion> {
    let reply = parse_reply(protocol, bytes).map_err(|error| {
        VibexError::provider(
            HELPER_UPSTREAM,
            format!("the reply could not be read: {}", error.message()),
        )
    })?;
    completion_from_response(reply, requested_model)
}

fn completion_from_response(
    reply: CanonicalResponse,
    requested_model: &str,
) -> VibexResult<HelperCompletion> {
    let text = reply
        .parts
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<String>()
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(VibexError::provider(
            HELPER_EMPTY_REPLY,
            "the model answered without any text",
        ));
    }
    let model = if reply.model.trim().is_empty() {
        requested_model.to_string()
    } else {
        reply.model
    };
    let tokens = |value: u64| (value > 0).then_some(value);
    Ok(HelperCompletion {
        text,
        model,
        input_tokens: tokens(reply.usage.input_tokens),
        output_tokens: tokens(reply.usage.output_tokens),
    })
}

async fn read_response_bytes_bounded(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> VibexResult<Vec<u8>> {
    if let Some(content_length) = response.content_length()
        && content_length > max_bytes as u64
    {
        return Err(VibexError::provider(
            HELPER_UPSTREAM,
            format!(
                "the helper response exceeded the {max_bytes}-byte limit (Content-Length: {content_length})"
            ),
        ));
    }
    let initial_capacity = response
        .content_length()
        .and_then(|len| usize::try_from(len).ok())
        .map_or(0, |len| len.min(max_bytes).min(64 * 1024));
    let mut bytes = Vec::with_capacity(initial_capacity);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| transport_error(&error))?
    {
        if bytes
            .len()
            .checked_add(chunk.len())
            .is_none_or(|total| total > max_bytes)
        {
            return Err(VibexError::provider(
                HELPER_UPSTREAM,
                format!("the helper response exceeded the {max_bytes}-byte limit"),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

async fn send(
    request: reqwest::RequestBuilder,
    timeout: Duration,
) -> VibexResult<(reqwest::StatusCode, Vec<u8>)> {
    send_bounded(request, timeout, MAX_HELPER_RESPONSE_BYTES).await
}

async fn send_bounded(
    request: reqwest::RequestBuilder,
    timeout: Duration,
    max_bytes: usize,
) -> VibexResult<(reqwest::StatusCode, Vec<u8>)> {
    let call = async {
        let response = request
            .send()
            .await
            .map_err(|error| transport_error(&error))?;
        let status = response.status();
        let bytes = read_response_bytes_bounded(response, max_bytes).await?;
        Ok::<_, VibexError>((status, bytes))
    };
    match tokio::time::timeout(timeout, call).await {
        Ok(result) => result,
        Err(_) => Err(timeout_error(timeout)),
    }
}

fn timeout_error(timeout: Duration) -> VibexError {
    VibexError::provider(
        HELPER_TIMEOUT,
        format!(
            "the helper call did not finish within {} seconds",
            timeout.as_secs()
        ),
    )
}

fn transport_error(error: &reqwest::Error) -> VibexError {
    if error.is_timeout() {
        return VibexError::provider(HELPER_TIMEOUT, "the helper call timed out");
    }
    // The URL is dropped: a vendor address can carry a query-string Key.
    let mut message = error.to_string();
    if let Some(url) = error.url() {
        message = message.replace(url.as_str(), "<endpoint>");
    }
    VibexError::provider(
        HELPER_UPSTREAM,
        format!("the helper call could not be sent: {}", bounded(&message)),
    )
}

/// The gateway's own refusal, which carries an OpenAI-shaped error with a code.
fn gateway_refusal(status: u16, bytes: &[u8]) -> VibexError {
    let value = serde_json::from_slice::<Value>(bytes).unwrap_or(Value::Null);
    let message = value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .map(bounded)
        .unwrap_or_else(|| format!("the Model Gateway answered HTTP {status}"));
    let code = value
        .pointer("/error/code")
        .and_then(Value::as_str)
        .filter(|code| !code.trim().is_empty());
    let error = VibexError::provider(
        HELPER_UPSTREAM,
        match code {
            Some(code) => format!("{message} ({code})"),
            None => message,
        },
    )
    .with_diagnostic("http_status", status.to_string());
    match code {
        Some(code) => error.with_diagnostic("gateway_code", code),
        None => error,
    }
}

/// A Provider's refusal, read from whichever error shape its vendor uses.
fn provider_refusal(status: u16, bytes: &[u8]) -> VibexError {
    let body = String::from_utf8_lossy(bytes);
    let value = serde_json::from_str::<Value>(body.trim()).unwrap_or(Value::Null);
    let message = [
        "/error/message",
        "/error/msg",
        "/message",
        "/error",
        "/detail",
    ]
    .iter()
    .find_map(|pointer| value.pointer(pointer).and_then(Value::as_str))
    .map(bounded)
    .unwrap_or_else(|| format!("the Provider answered HTTP {status}"));
    VibexError::provider(HELPER_UPSTREAM, message)
        .with_diagnostic("http_status", status.to_string())
}

fn bounded(value: &str) -> String {
    let value = value.trim();
    if value.chars().count() <= MAX_ERROR_MESSAGE_CHARS {
        return value.to_string();
    }
    let mut bounded = value
        .chars()
        .take(MAX_ERROR_MESSAGE_CHARS)
        .collect::<String>();
    bounded.push('…');
    bounded
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
mod process_group_tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::{Duration, Instant};

    use super::*;

    fn assert_pid_reaped(label: &str, pid: libc::pid_t) {
        // SAFETY: signal 0 only probes process existence.
        let rc = unsafe { libc::kill(pid, 0) };
        let err = std::io::Error::last_os_error();
        assert_eq!(rc, -1, "{label} PID {pid} must be terminated");
        assert_eq!(
            err.raw_os_error(),
            Some(libc::ESRCH),
            "{label} PID {pid} must be reaped (ESRCH), got {err}"
        );
    }

    fn read_wrapper_and_grandchild_pids(path: &std::path::Path) -> (libc::pid_t, libc::pid_t) {
        let raw = std::fs::read_to_string(path)
            .expect("wrapper script should have recorded wrapper and grandchild PIDs");
        let mut parts = raw.split_whitespace();
        let wrapper_pid: libc::pid_t = parts
            .next()
            .expect("wrapper pid")
            .parse()
            .expect("valid wrapper pid");
        let grandchild_pid: libc::pid_t = parts
            .next()
            .expect("grandchild pid")
            .parse()
            .expect("valid grandchild pid");
        assert!(wrapper_pid > 0 && grandchild_pid > 0 && wrapper_pid != grandchild_pid);
        (wrapper_pid, grandchild_pid)
    }

    #[tokio::test]
    async fn helper_cli_timeout_kills_and_reaps_grandchild_process_group() {
        let temp = tempfile::tempdir().unwrap();
        let pids_tmp = temp.path().join("pids.tmp");
        let pids_file = temp.path().join("pids.txt");
        let wrapper = temp.path().join("slow-helper.sh");
        let script = format!(
            "#!/bin/sh\n\
             sleep 60 &\n\
             grandchild=$!\n\
             printf '%s %s\\n' \"$$\" \"$grandchild\" > \"{}\"\n\
             mv \"{}\" \"{}\"\n\
             wait \"$grandchild\"\n",
            pids_tmp.display(),
            pids_tmp.display(),
            pids_file.display()
        );
        std::fs::write(&wrapper, script).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let plan = AgentAccountHelperCommand {
            program: wrapper.to_string_lossy().into_owned(),
            args: Vec::new(),
            effective_model: "test:default".to_string(),
        };
        let err = run_agent_account_helper_command(
            "test",
            &plan,
            Duration::from_millis(500),
            MAX_HELPER_STDOUT_BYTES,
            MAX_HELPER_STDERR_BYTES,
        )
        .await
        .expect_err("timed-out helper CLI must fail");
        assert_eq!(err.code, HELPER_TIMEOUT);

        let (wrapper_pid, grandchild_pid) = read_wrapper_and_grandchild_pids(&pids_file);
        assert_pid_reaped("wrapper", wrapper_pid);
        assert_pid_reaped("grandchild", grandchild_pid);
    }

    #[tokio::test]
    async fn helper_cli_runaway_stdout_aborts_promptly_and_kills_child_tree() {
        let temp = tempfile::tempdir().unwrap();
        let pids_tmp = temp.path().join("pids.tmp");
        let pids_file = temp.path().join("pids.txt");
        let wrapper = temp.path().join("runaway-stdout.sh");
        let script = format!(
            "#!/bin/sh\n\
             sleep 60 &\n\
             grandchild=$!\n\
             printf '%s %s\\n' \"$$\" \"$grandchild\" > \"{}\"\n\
             mv \"{}\" \"{}\"\n\
             block=$(printf '%01024d' 0)\n\
             while :; do\n\
               printf '%s' \"$block\"\n\
             done\n",
            pids_tmp.display(),
            pids_tmp.display(),
            pids_file.display()
        );
        std::fs::write(&wrapper, script).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let plan = AgentAccountHelperCommand {
            program: wrapper.to_string_lossy().into_owned(),
            args: Vec::new(),
            effective_model: "test:default".to_string(),
        };
        let started = Instant::now();
        let err = run_agent_account_helper_command(
            "test",
            &plan,
            Duration::from_secs(30),
            64 * 1024,
            MAX_HELPER_STDERR_BYTES,
        )
        .await
        .expect_err("oversized stdout must fail with HELPER_UPSTREAM");
        assert_eq!(err.code, HELPER_UPSTREAM);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "runaway stdout must abort promptly without waiting for timeout (elapsed {:?})",
            started.elapsed()
        );

        let (wrapper_pid, grandchild_pid) = read_wrapper_and_grandchild_pids(&pids_file);
        assert_pid_reaped("wrapper", wrapper_pid);
        assert_pid_reaped("grandchild", grandchild_pid);
    }

    #[tokio::test]
    async fn helper_cli_drains_oversized_stderr_without_deadlock() {
        let temp = tempfile::tempdir().unwrap();
        let wrapper = temp.path().join("noisy-stderr.sh");
        let script = "#!/bin/sh\n\
            block=$(printf '%01024d' 0)\n\
            i=0\n\
            while [ \"$i\" -lt 128 ]; do\n\
              printf '%s\\n' \"$block\" >&2\n\
              i=$((i + 1))\n\
            done\n\
            printf 'clean answer\\n'\n";
        std::fs::write(&wrapper, script).unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

        let plan = AgentAccountHelperCommand {
            program: wrapper.to_string_lossy().into_owned(),
            args: Vec::new(),
            effective_model: "test:default".to_string(),
        };
        let completion = run_agent_account_helper_command(
            "test",
            &plan,
            Duration::from_secs(10),
            MAX_HELPER_STDOUT_BYTES,
            MAX_HELPER_STDERR_BYTES,
        )
        .await
        .expect("oversized stderr must be drained without deadlocking a valid stdout reply");
        assert_eq!(completion.text, "clean answer");
    }
}
