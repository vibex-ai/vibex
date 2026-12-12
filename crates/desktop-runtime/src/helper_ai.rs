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

use std::time::Duration;

use serde_json::{Value, json};
use vibex_config_switch::{ProviderConfigService, secrets};
use vibex_core::{
    HELPER_EMPTY_REPLY, HELPER_GATEWAY_AGENT, HELPER_GATEWAY_UNAVAILABLE, HELPER_NOT_CONFIGURED,
    HELPER_TIMEOUT, HELPER_UPSTREAM, ModelProviderEndpointKind, ModelProviderProfile,
    ModelProviderProfileId, ModelProviderProfileStatus, VibexError, VibexResult,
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
    }
}

/// Sends a helper call to a running gateway at `base_url`.
pub async fn complete_via_gateway(
    base_url: &str,
    request: &HelperCompletionRequest,
) -> VibexResult<HelperCompletion> {
    let url = format!("{}/v1/chat/completions", base_url.trim_end_matches('/'));
    // The gateway is on loopback: a system proxy must never see this call, and
    // the perimeter refuses anything that looks like a browser, so no Origin
    // header is ever set.
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(request.timeout)
        .user_agent(HELPER_GATEWAY_AGENT)
        .build()
        .map_err(|error| transport_error(&error))?;
    let http = client
        .post(url)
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
    let credential = profile
        .credentials
        .iter()
        .find(|credential| credential.status == vibex_core::AgentCredentialStatus::Ready)
        .or_else(|| profile.credentials.first());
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

    let mut builder = reqwest::Client::builder()
        .timeout(request.timeout)
        .danger_accept_invalid_certs(profile.metadata.tls_accept_invalid)
        .user_agent("vibex-helper/1");
    if let Some(connect) = profile.metadata.connect_timeout_ms {
        builder = builder.connect_timeout(Duration::from_millis(connect));
    }
    let proxy = credential
        .and_then(|credential| credential.proxy_url.as_deref())
        .map(str::trim)
        .filter(|proxy| !proxy.is_empty())
        .map(str::to_string)
        .or_else(|| match &profile.proxy_policy {
            vibex_core::ModelProviderProxyPolicy::Endpoint(proxy) => Some(proxy.clone()),
            _ => None,
        });
    if matches!(
        profile.proxy_policy,
        vibex_core::ModelProviderProxyPolicy::Disabled
    ) && proxy.is_none()
    {
        builder = builder.no_proxy();
    }
    if let Some(proxy) = proxy.and_then(|proxy| reqwest::Proxy::all(proxy).ok()) {
        builder = builder.proxy(proxy);
    }
    let client = builder.build().map_err(|error| transport_error(&error))?;
    let mut http = client.post(url).json(&body);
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

async fn send(
    request: reqwest::RequestBuilder,
    timeout: Duration,
) -> VibexResult<(reqwest::StatusCode, Vec<u8>)> {
    let call = async {
        let response = request
            .send()
            .await
            .map_err(|error| transport_error(&error))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|error| transport_error(&error))?;
        Ok::<_, VibexError>((status, bytes.to_vec()))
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
