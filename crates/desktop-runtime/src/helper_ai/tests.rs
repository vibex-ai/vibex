use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use vibex_core::{
    AgentCredential, ModelProviderEndpoint, ModelProviderEndpointKind, ModelProviderProfile,
    ModelProviderProfileId, ModelProviderProfileStatus, ProjectionSecretReference,
    ProviderModelAlias, ProviderSecretBackend, ProviderSecretSetupState, RequestId,
};

use super::*;

fn request(target: HelperTarget) -> HelperCompletionRequest {
    HelperCompletionRequest {
        target,
        system: "Fix spelling.".to_string(),
        user: "helo wrld".to_string(),
        temperature: Some(0.2),
        max_tokens: 256,
        timeout: Duration::from_secs(10),
    }
}

fn gateway_request() -> HelperCompletionRequest {
    request(HelperTarget::Gateway {
        model: "group/r1/deepseek-chat".to_string(),
    })
}

fn provider_request() -> HelperCompletionRequest {
    request(HelperTarget::Provider {
        profile_id: ModelProviderProfileId::new(),
        model: "deepseek-chat".to_string(),
    })
}

fn endpoint(url: &str, protocol: Option<WireProtocol>) -> ModelProviderEndpoint {
    ModelProviderEndpoint {
        id: format!(
            "endpoint-{}",
            protocol.map(|p| p.short_name()).unwrap_or("untyped")
        ),
        kind: ModelProviderEndpointKind::Api,
        url: url.to_string(),
        wire_protocol_id: protocol.map(|protocol| protocol.wire_protocol_id().to_string()),
    }
}

fn profile(endpoints: Vec<ModelProviderEndpoint>) -> ModelProviderProfile {
    ModelProviderProfile {
        display_name: "Local".to_string(),
        endpoints,
        status: ModelProviderProfileStatus::Enabled,
        ..ModelProviderProfile::default()
    }
}

#[test]
fn the_gateway_body_is_a_plain_non_streaming_chat_request() {
    let body = gateway_request_body(&gateway_request());
    assert_eq!(body["model"], "group/r1/deepseek-chat");
    assert_eq!(body["stream"], false);
    assert_eq!(body["max_tokens"], 256);
    assert_eq!(body["temperature"], 0.2);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "Fix spelling.");
    assert_eq!(body["messages"][1]["role"], "user");
    assert_eq!(body["messages"][1]["content"], "helo wrld");

    let mut bare = gateway_request();
    bare.system = "  ".to_string();
    bare.temperature = None;
    let body = gateway_request_body(&bare);
    assert_eq!(body["messages"].as_array().unwrap().len(), 1);
    assert!(body.get("temperature").is_none());
}

#[test]
fn a_provider_body_is_rendered_in_each_protocol() {
    let request = provider_request();

    let chat = provider_request_body(WireProtocol::ChatCompletions, &request, "m").unwrap();
    assert_eq!(chat["model"], "m");
    assert_eq!(chat["stream"], false);
    assert_eq!(chat["max_tokens"], 256);
    assert_eq!(chat["messages"][0]["role"], "system");
    assert_eq!(chat["messages"][1]["role"], "user");

    let anthropic = provider_request_body(WireProtocol::AnthropicMessages, &request, "m").unwrap();
    assert_eq!(anthropic["max_tokens"], 256);
    assert_eq!(anthropic["stream"], false);
    assert!(anthropic["system"].to_string().contains("Fix spelling."));
    assert_eq!(anthropic["messages"][0]["role"], "user");
    assert!(anthropic["messages"].to_string().contains("helo wrld"));

    let responses = provider_request_body(WireProtocol::Responses, &request, "m").unwrap();
    assert_eq!(responses["max_output_tokens"], 256);
    assert_eq!(responses["stream"], false);
    assert!(
        responses["instructions"]
            .to_string()
            .contains("Fix spelling.")
    );
    assert!(responses["input"].to_string().contains("helo wrld"));

    let gemini = provider_request_body(WireProtocol::GeminiGenerateContent, &request, "m").unwrap();
    assert_eq!(gemini["generationConfig"]["maxOutputTokens"], 256);
    assert!(
        gemini["systemInstruction"]
            .to_string()
            .contains("Fix spelling.")
    );
    assert!(gemini["contents"].to_string().contains("helo wrld"));
}

#[test]
fn a_reply_is_read_in_each_protocol() {
    let cases: [(WireProtocol, Value); 4] = [
        (
            WireProtocol::ChatCompletions,
            json!({
                "id": "c1",
                "model": "deepseek-chat",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": " OK \n"}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 7, "completion_tokens": 1}
            }),
        ),
        (
            WireProtocol::AnthropicMessages,
            json!({
                "id": "m1",
                "type": "message",
                "role": "assistant",
                "model": "deepseek-chat",
                "content": [{"type": "text", "text": "OK"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 7, "output_tokens": 1}
            }),
        ),
        (
            WireProtocol::Responses,
            json!({
                "id": "r1",
                "object": "response",
                "model": "deepseek-chat",
                "status": "completed",
                "output": [{
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": "OK"}]
                }],
                "usage": {"input_tokens": 7, "output_tokens": 1}
            }),
        ),
        (
            WireProtocol::GeminiGenerateContent,
            json!({
                "candidates": [{
                    "content": {"role": "model", "parts": [{"text": "OK"}]},
                    "finishReason": "STOP"
                }],
                "usageMetadata": {"promptTokenCount": 7, "candidatesTokenCount": 1},
                "modelVersion": "deepseek-chat"
            }),
        ),
    ];
    for (protocol, reply) in cases {
        let completion =
            completion_from_reply(protocol, reply.to_string().as_bytes(), "requested").unwrap();
        assert_eq!(completion.text, "OK", "{protocol:?}");
        assert_eq!(completion.input_tokens, Some(7), "{protocol:?}");
        assert_eq!(completion.output_tokens, Some(1), "{protocol:?}");
    }
}

#[test]
fn an_empty_or_unreadable_reply_is_a_helper_error() {
    let empty = json!({
        "id": "c1",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "  "}}]
    });
    let error = completion_from_reply(
        WireProtocol::ChatCompletions,
        empty.to_string().as_bytes(),
        "m",
    )
    .unwrap_err();
    assert_eq!(error.code, HELPER_EMPTY_REPLY);

    let error = completion_from_reply(WireProtocol::ChatCompletions, b"<html>", "m").unwrap_err();
    assert_eq!(error.code, HELPER_UPSTREAM);
}

#[test]
fn a_reply_without_a_model_reports_the_requested_one() {
    let reply = json!({
        "choices": [{"index": 0, "message": {"role": "assistant", "content": "OK"}}]
    });
    let completion = completion_from_reply(
        WireProtocol::ChatCompletions,
        reply.to_string().as_bytes(),
        "group/r1/m",
    )
    .unwrap();
    assert_eq!(completion.model, "group/r1/m");
    assert_eq!(completion.input_tokens, None);
}

#[test]
fn a_gateway_refusal_keeps_the_gateway_code() {
    let body = json!({
        "error": {
            "message": "No configured Provider serves the model `x`.",
            "type": "model_gateway_model_not_found",
            "code": "model_gateway_model_not_found"
        }
    });
    let error = gateway_refusal(404, body.to_string().as_bytes());
    assert_eq!(error.code, HELPER_UPSTREAM);
    assert!(error.message.contains("No configured Provider serves"));
    assert!(error.message.contains("model_gateway_model_not_found"));
    assert!(
        error
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.value == "model_gateway_model_not_found")
    );

    let error = gateway_refusal(502, b"not json");
    assert!(error.message.contains("502"));
}

#[test]
fn a_provider_refusal_is_read_from_the_vendor_shape() {
    let error = provider_refusal(
        401,
        json!({"error": {"message": "invalid api key"}})
            .to_string()
            .as_bytes(),
    );
    assert_eq!(error.code, HELPER_UPSTREAM);
    assert_eq!(error.message, "invalid api key");

    let long = "x".repeat(2_000);
    let error = provider_refusal(500, json!({"detail": long}).to_string().as_bytes());
    assert!(error.message.chars().count() <= MAX_ERROR_MESSAGE_CHARS + 1);
}

#[test]
fn the_provider_endpoint_follows_the_protocol_preference() {
    let mixed = profile(vec![
        endpoint(
            "https://g.example",
            Some(WireProtocol::GeminiGenerateContent),
        ),
        endpoint("https://r.example", Some(WireProtocol::Responses)),
        endpoint("https://a.example", Some(WireProtocol::AnthropicMessages)),
    ]);
    assert_eq!(
        provider_endpoint(&mixed).unwrap(),
        (WireProtocol::AnthropicMessages, "https://a.example")
    );

    let with_chat = profile(vec![
        endpoint("https://a.example", Some(WireProtocol::AnthropicMessages)),
        endpoint("https://c.example", Some(WireProtocol::ChatCompletions)),
    ]);
    assert_eq!(
        provider_endpoint(&with_chat).unwrap().0,
        WireProtocol::ChatCompletions
    );

    let untyped = profile(vec![endpoint("http://127.0.0.1:11434/v1", None)]);
    assert_eq!(
        provider_endpoint(&untyped).unwrap(),
        (WireProtocol::ChatCompletions, "http://127.0.0.1:11434/v1")
    );

    let error = provider_endpoint(&profile(Vec::new())).unwrap_err();
    assert_eq!(error.code, HELPER_NOT_CONFIGURED);
}

#[test]
fn only_an_unambiguous_wrapping_is_unwrapped() {
    assert_eq!(unwrap_reply("  plain text \n"), "plain text");
    assert_eq!(unwrap_reply("```\nfix: typo\n```"), "fix: typo");
    assert_eq!(unwrap_reply("```text\nfix: typo\n```"), "fix: typo");
    assert_eq!(unwrap_reply("\"Hello there\""), "Hello there");
    // Two fences, or quotes inside the quotes, are content.
    let two_blocks = "```a``` and ```b```";
    assert_eq!(unwrap_reply(two_blocks), two_blocks);
    let quoted = "\"say \"hi\" now\"";
    assert_eq!(unwrap_reply(quoted), quoted);
    assert_eq!(unwrap_reply("\"\""), "\"\"");
}

#[test]
fn builds_zero_config_agent_account_helper_commands() {
    let claude = build_agent_account_helper_command(
        &vibex_core::AgentId::parse("claude").unwrap(),
        "/usr/local/bin/claude",
        Some("claude-haiku-4-5"),
        "Summarize this",
    )
    .expect("claude helper command");
    assert_eq!(claude.program, "/usr/local/bin/claude");
    assert!(
        claude
            .args
            .contains(&"--no-session-persistence".to_string())
    );
    assert!(claude.args.contains(&"text".to_string()));
    assert_eq!(claude.effective_model, "claude-haiku-4-5");

    let codex = build_agent_account_helper_command(
        &vibex_core::AgentId::parse("codex").unwrap(),
        "/usr/local/bin/codex",
        None,
        "Generate title",
    )
    .expect("codex helper command");
    assert_eq!(codex.args, vec!["exec", "Generate title"]);
    assert_eq!(codex.effective_model, "codex:default");

    let gemini = build_agent_account_helper_command(
        &vibex_core::AgentId::parse("gemini").unwrap(),
        "/usr/local/bin/gemini",
        None,
        "Hello",
    )
    .expect("gemini helper command");
    assert_eq!(gemini.args, vec!["-p", "Hello"]);

    assert!(
        build_agent_account_helper_command(
            &vibex_core::AgentId::parse("unknown-cli").unwrap(),
            "/bin/unknown",
            None,
            "Hi"
        )
        .is_none()
    );
}

/// What a one-shot mock server saw.
#[derive(Default)]
struct Seen {
    head: String,
    body: String,
}

/// A loopback server that answers one request with `status` and `body`, or
/// never answers when `body` is `None`.
async fn one_shot_server(
    status: u16,
    body: Option<Value>,
) -> (String, Arc<Mutex<Seen>>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let recorder = Arc::clone(&seen);
    let task = tokio::spawn(async move {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut buffer = Vec::new();
        let mut chunk = [0_u8; 4096];
        let (head, mut rest) = loop {
            let read = socket.read(&mut chunk).await.unwrap_or(0);
            if read == 0 {
                return;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buffer[..end]).to_string();
                break (head, buffer[end + 4..].to_vec());
            }
        };
        let length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while rest.len() < length {
            let read = socket.read(&mut chunk).await.unwrap_or(0);
            if read == 0 {
                break;
            }
            rest.extend_from_slice(&chunk[..read]);
        }
        {
            let mut seen = recorder.lock().await;
            seen.head = head;
            seen.body = String::from_utf8_lossy(&rest).to_string();
        }
        let Some(body) = body else {
            tokio::time::sleep(Duration::from_secs(30)).await;
            return;
        };
        let body = body.to_string();
        let response = format!(
            "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    });
    (format!("http://{address}"), seen, task)
}

fn chat_reply(text: &str) -> Value {
    json!({
        "id": "c1",
        "model": "deepseek-chat",
        "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 9, "completion_tokens": 1}
    })
}

#[tokio::test]
async fn a_gateway_call_identifies_as_the_helper_and_sends_no_origin() {
    let (base_url, seen, task) = one_shot_server(200, Some(chat_reply("OK"))).await;

    let completion = complete_via_gateway(&base_url, &gateway_request())
        .await
        .unwrap();
    assert_eq!(completion.text, "OK");
    assert_eq!(completion.model, "deepseek-chat");
    assert_eq!(completion.input_tokens, Some(9));

    let seen = seen.lock().await;
    let head = seen.head.to_ascii_lowercase();
    assert!(head.starts_with("post /v1/chat/completions "), "{head}");
    assert!(head.contains("x-vibex-agent: vibex-helper"), "{head}");
    assert!(!head.contains("\norigin:"), "{head}");
    assert!(!head.contains("authorization:"), "{head}");
    let body: Value = serde_json::from_str(&seen.body).unwrap();
    assert_eq!(body["stream"], false);
    assert_eq!(body["model"], "group/r1/deepseek-chat");
    task.abort();
}

#[tokio::test]
async fn a_gateway_error_comes_back_with_its_code() {
    let (base_url, _seen, task) = one_shot_server(
        429,
        Some(json!({
            "error": {"message": "every Key is cooling", "code": "model_gateway_keys_cooling"}
        })),
    )
    .await;
    let error = complete_via_gateway(&base_url, &gateway_request())
        .await
        .unwrap_err();
    assert_eq!(error.code, HELPER_UPSTREAM);
    assert!(error.message.contains("model_gateway_keys_cooling"));
    task.abort();
}

#[tokio::test]
async fn a_silent_upstream_is_a_helper_timeout() {
    let (base_url, _seen, task) = one_shot_server(200, None).await;
    let mut request = gateway_request();
    request.timeout = Duration::from_secs(1);
    let error = complete_via_gateway(&base_url, &request).await.unwrap_err();
    assert_eq!(error.code, HELPER_TIMEOUT);
    task.abort();
}

#[tokio::test]
async fn a_direct_call_to_a_keyless_provider_uses_its_protocol() {
    let (base_url, seen, task) = one_shot_server(
        200,
        Some(json!({
            "id": "m1",
            "type": "message",
            "role": "assistant",
            "model": "claude-test",
            "content": [{"type": "text", "text": "OK"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 4, "output_tokens": 1}
        })),
    )
    .await;
    let provider = profile(vec![endpoint(
        &base_url,
        Some(WireProtocol::AnthropicMessages),
    )]);
    let completion = complete_via_provider(&provider, &provider_request())
        .await
        .unwrap();
    assert_eq!(completion.text, "OK");
    assert_eq!(completion.model, "claude-test");

    let seen = seen.lock().await;
    let head = seen.head.to_ascii_lowercase();
    assert!(head.starts_with("post /v1/messages "), "{head}");
    assert!(head.contains("anthropic-version: 2023-06-01"), "{head}");
    assert!(!head.contains("x-api-key"), "{head}");
    let body: Value = serde_json::from_str(&seen.body).unwrap();
    assert_eq!(body["model"], "deepseek-chat");
    assert_eq!(body["max_tokens"], 256);
    task.abort();
}

fn api_key(
    name: &str,
    status: AgentCredentialStatus,
    models: &[&str],
) -> ModelProviderCredentialReference {
    ModelProviderCredentialReference {
        display_name: name.to_string(),
        status,
        credential: AgentCredential::ApiKey {
            secret: ProjectionSecretReference {
                id: RequestId::new(),
                backend: ProviderSecretBackend::Placeholder,
                setup_state: ProviderSecretSetupState::Missing,
                lookup_key: format!("secret-{name}"),
                redacted_hint: String::new(),
                revision: 1,
                legacy_secret_reference_id: None,
            },
            target_hint: None,
        },
        models: models.iter().map(|model| model.to_string()).collect(),
        ..ModelProviderCredentialReference::default()
    }
}

fn chosen<'a>(profile: &'a ModelProviderProfile, requested: &str) -> VibexResult<Option<&'a str>> {
    let upstream = upstream_model(profile, requested);
    provider_credential(profile, requested, &upstream)
        .map(|credential| credential.map(|credential| credential.display_name.as_str()))
}

#[test]
fn a_provider_without_keys_is_keyless() {
    assert_eq!(chosen(&profile(Vec::new()), "m").unwrap(), None);
}

#[test]
fn a_model_scoped_key_serves_only_its_models() {
    let mut provider = profile(Vec::new());
    provider.metadata.model_aliases = vec![ProviderModelAlias {
        alias: "fast".to_string(),
        upstream: "deepseek-chat".to_string(),
    }];
    provider.credentials = vec![
        api_key(
            "reasoner",
            AgentCredentialStatus::Ready,
            &["deepseek-reasoner"],
        ),
        api_key("chat", AgentCredentialStatus::Ready, &["deepseek-chat"]),
    ];
    // The requested id, or the upstream id an alias resolves to, both match.
    assert_eq!(chosen(&provider, "deepseek-chat").unwrap(), Some("chat"));
    assert_eq!(chosen(&provider, "fast").unwrap(), Some("chat"));
    assert_eq!(
        chosen(&provider, "deepseek-reasoner").unwrap(),
        Some("reasoner")
    );

    // No Key may serve the model: not configured, never an unrelated Key.
    let error = chosen(&provider, "other-model").unwrap_err();
    assert_eq!(error.code, HELPER_NOT_CONFIGURED);
    assert!(error.message.contains("other-model"), "{}", error.message);

    // An unscoped Key serves every model.
    provider
        .credentials
        .push(api_key("any", AgentCredentialStatus::Ready, &[]));
    assert_eq!(chosen(&provider, "other-model").unwrap(), Some("any"));
}

#[test]
fn a_ready_key_is_preferred_and_an_unready_one_is_never_used() {
    let mut provider = profile(Vec::new());
    provider.credentials = vec![
        api_key("missing", AgentCredentialStatus::Missing, &[]),
        api_key("referenced", AgentCredentialStatus::Referenced, &[]),
        api_key("ready", AgentCredentialStatus::Ready, &["m"]),
        api_key("ready-other", AgentCredentialStatus::Ready, &["n"]),
    ];
    assert_eq!(chosen(&provider, "m").unwrap(), Some("ready"));
    // Without a Ready Key for `x`, a Referenced one is still usable.
    assert_eq!(chosen(&provider, "x").unwrap(), Some("referenced"));

    // Keys exist and serve the model, but none is usable.
    provider.credentials = vec![
        api_key("missing", AgentCredentialStatus::Missing, &[]),
        api_key("expired", AgentCredentialStatus::Expired, &["m"]),
        api_key("ready-other", AgentCredentialStatus::Ready, &["n"]),
    ];
    let error = chosen(&provider, "m").unwrap_err();
    assert_eq!(error.code, HELPER_NOT_CONFIGURED);
}

#[test]
fn an_explicit_proxy_that_cannot_be_used_fails_closed() {
    let secret_proxy = "http://user:hunter2@exa mple.invalid:8080";
    let mut provider = profile(Vec::new());
    assert!(explicit_proxy(&provider, None).unwrap().is_none());

    provider.proxy_policy = ModelProviderProxyPolicy::Endpoint(secret_proxy.to_string());
    let error = explicit_proxy(&provider, None).unwrap_err();
    assert_eq!(error.code, HELPER_NOT_CONFIGURED);
    assert!(!error.message.contains("hunter2"), "{}", error.message);

    // A per-Key proxy wins over the Provider policy, and is checked too.
    let mut key = api_key("k", AgentCredentialStatus::Ready, &[]);
    key.proxy_url = Some("http://127.0.0.1:3128".to_string());
    assert!(explicit_proxy(&provider, Some(&key)).unwrap().is_some());
    provider.proxy_policy = ModelProviderProxyPolicy::InheritSystem;
    key.proxy_url = Some(secret_proxy.to_string());
    let error = explicit_proxy(&provider, Some(&key)).unwrap_err();
    assert_eq!(error.code, HELPER_NOT_CONFIGURED);
    assert!(!error.message.contains("hunter2"), "{}", error.message);
}

#[tokio::test]
async fn a_direct_call_never_bypasses_a_broken_proxy() {
    let (base_url, seen, task) = one_shot_server(200, Some(chat_reply("OK"))).await;
    let mut provider = profile(vec![endpoint(
        &base_url,
        Some(WireProtocol::ChatCompletions),
    )]);
    provider.proxy_policy = ModelProviderProxyPolicy::Endpoint("http://exa mple:1".to_string());
    let error = complete_via_provider(&provider, &provider_request())
        .await
        .unwrap_err();
    assert_eq!(error.code, HELPER_NOT_CONFIGURED);
    // Nothing reached the Provider over the open network.
    assert!(seen.lock().await.head.is_empty());
    task.abort();
}

#[test]
fn helper_ai_cli_spawn_applies_windows_no_window_and_linux_pdeathsig() {
    let source = include_str!("../helper_ai.rs");
    let (_, body) = source
        .split_once("pub async fn complete_via_agent_account(")
        .expect("complete_via_agent_account must exist");
    let fn_body = body
        .split_once("pub async fn complete_via_gateway(")
        .map(|(head, _)| head)
        .unwrap_or(body);
    assert!(fn_body.contains("sanitize_inherited_appimage_environment"));
    assert!(fn_body.contains("apply_windows_no_window"));
    assert!(fn_body.contains("apply_windows_node_preload_hook_to_command"));
    assert!(fn_body.contains("spawn_on_parent_death_signal_thread"));
    assert!(fn_body.contains("attach_parent_death_signal"));
    assert!(!fn_body.contains("command.output()"));
}

#[test]
fn pooled_http_clients_are_reused_and_custom_overrides_fall_back() {
    let gw1 = gateway_http_client().expect("gateway client 1");
    let gw2 = gateway_http_client().expect("gateway client 2");
    assert!(
        std::ptr::eq(gw1, gw2),
        "gateway_http_client must reuse a pooled OnceLock client"
    );

    let sys1 = default_provider_http_client(false).expect("system-proxy client 1");
    let sys2 = default_provider_http_client(false).expect("system-proxy client 2");
    assert!(
        std::ptr::eq(sys1, sys2),
        "default system-proxy provider client must be reused"
    );

    let no_proxy1 = default_provider_http_client(true).expect("no-proxy client 1");
    let no_proxy2 = default_provider_http_client(true).expect("no-proxy client 2");
    assert!(
        std::ptr::eq(no_proxy1, no_proxy2),
        "default no-proxy provider client must be reused"
    );
    assert!(
        !std::ptr::eq(sys1, no_proxy1),
        "system-proxy and no-proxy pools must be distinct"
    );

    let default_profile = profile(Vec::new());
    match provider_http_client(&default_profile, None).expect("default provider client") {
        ProviderHttpClient::Pooled(ptr) => assert!(std::ptr::eq(ptr, sys1)),
        ProviderHttpClient::Custom(_) => panic!("default profile should reuse pooled client"),
    }

    let mut disabled_proxy_profile = profile(Vec::new());
    disabled_proxy_profile.proxy_policy = ModelProviderProxyPolicy::Disabled;
    match provider_http_client(&disabled_proxy_profile, None).expect("no-proxy provider client") {
        ProviderHttpClient::Pooled(ptr) => assert!(std::ptr::eq(ptr, no_proxy1)),
        ProviderHttpClient::Custom(_) => {
            panic!("disabled-proxy profile without custom overrides should reuse pooled client")
        }
    }

    let mut invalid_tls_profile = profile(Vec::new());
    invalid_tls_profile.metadata.tls_accept_invalid = true;
    assert!(matches!(
        provider_http_client(&invalid_tls_profile, None).expect("tls override client"),
        ProviderHttpClient::Custom(_)
    ));

    let mut locked_catalog_tls_profile = profile(Vec::new());
    locked_catalog_tls_profile.metadata.catalog_id = Some("openai".to_string());
    locked_catalog_tls_profile.metadata.category = Some("vendor".to_string());
    locked_catalog_tls_profile.metadata.tls_accept_invalid = true;
    match provider_http_client(&locked_catalog_tls_profile, None)
        .expect("catalog provider must stay on pooled verified client")
    {
        ProviderHttpClient::Pooled(ptr) => assert!(std::ptr::eq(ptr, sys1)),
        ProviderHttpClient::Custom(_) => {
            panic!("catalogued non-local provider must ignore tls_accept_invalid")
        }
    }

    let mut connect_timeout_profile = profile(Vec::new());
    connect_timeout_profile.metadata.connect_timeout_ms = Some(500);
    assert!(matches!(
        provider_http_client(&connect_timeout_profile, None)
            .expect("connect_timeout override client"),
        ProviderHttpClient::Custom(_)
    ));

    let explicit_proxy = reqwest::Proxy::all("http://127.0.0.1:3128").expect("valid proxy");
    assert!(matches!(
        provider_http_client(&default_profile, Some(explicit_proxy))
            .expect("proxy override client"),
        ProviderHttpClient::Custom(_)
    ));
}

#[tokio::test]
async fn gateway_client_refuses_http_redirects() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let target_hits = Arc::new(AtomicUsize::new(0));
    let target_hits_server = Arc::clone(&target_hits);
    let target_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let target_addr = target_listener.local_addr().unwrap();
    let target_task = tokio::spawn(async move {
        if let Ok((mut socket, _)) = target_listener.accept().await {
            target_hits_server.fetch_add(1, Ordering::SeqCst);
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await;
        }
    });

    let redirect_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let redirect_addr = redirect_listener.local_addr().unwrap();
    let redirect_task = tokio::spawn(async move {
        if let Ok((mut socket, _)) = redirect_listener.accept().await {
            let mut buf = [0_u8; 4096];
            let _ = socket.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/leak\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });

    let err = complete_via_gateway(&format!("http://{redirect_addr}"), &gateway_request())
        .await
        .expect_err("redirecting gateway response must fail");
    assert_eq!(err.code, HELPER_UPSTREAM);
    assert!(err.message.contains("302"), "got: {}", err.message);
    assert_eq!(
        target_hits.load(Ordering::SeqCst),
        0,
        "pooled gateway client must never follow HTTP redirects"
    );

    redirect_task.abort();
    target_task.abort();
}

#[tokio::test]
async fn send_bounded_rejects_oversized_chunked_and_content_length_responses() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // 1. Oversized chunked HTTP response (no Content-Length) is aborted early.
    let bytes_written = Arc::new(AtomicUsize::new(0));
    let bytes_written_server = Arc::clone(&bytes_written);
    let chunked_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let chunked_addr = chunked_listener.local_addr().unwrap();
    let chunked_task = tokio::spawn(async move {
        if let Ok((mut socket, _)) = chunked_listener.accept().await {
            let mut req_buf = [0_u8; 4096];
            let _ = socket.read(&mut req_buf).await;
            let head = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            if socket.write_all(head).await.is_err() {
                return;
            }
            let payload = vec![b'a'; 64 * 1024];
            let chunk_header = format!("{:x}\r\n", payload.len());
            // Up to 64 MiB if not aborted by the bounded reader.
            for _ in 0..1024 {
                if socket.write_all(chunk_header.as_bytes()).await.is_err()
                    || socket.write_all(&payload).await.is_err()
                    || socket.write_all(b"\r\n").await.is_err()
                {
                    break;
                }
                bytes_written_server.fetch_add(payload.len(), Ordering::SeqCst);
            }
            let _ = socket.write_all(b"0\r\n\r\n").await;
        }
    });

    let client = gateway_http_client().expect("gateway client");
    let err = send_bounded(
        client
            .post(format!("http://{chunked_addr}/oversized-chunked"))
            .timeout(Duration::from_secs(5)),
        Duration::from_secs(5),
        8 * 1024,
    )
    .await
    .expect_err("oversized chunked response must be rejected");
    assert_eq!(err.code, HELPER_UPSTREAM);
    assert!(
        err.message.contains("8192-byte limit"),
        "unexpected error message: {}",
        err.message
    );
    let written = bytes_written.load(Ordering::SeqCst);
    assert!(
        written < 16 * 1024 * 1024,
        "chunked read must abort early without draining 64 MiB, written={written}"
    );
    chunked_task.abort();

    // 2. Oversized Content-Length header is rejected upfront.
    let cl_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let cl_addr = cl_listener.local_addr().unwrap();
    let cl_task = tokio::spawn(async move {
        if let Ok((mut socket, _)) = cl_listener.accept().await {
            let mut req_buf = [0_u8; 4096];
            let _ = socket.read(&mut req_buf).await;
            let body = vec![b'b'; 2048];
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(&body).await;
        }
    });

    let cl_err = send_bounded(
        client
            .post(format!("http://{cl_addr}/oversized-cl"))
            .timeout(Duration::from_secs(5)),
        Duration::from_secs(5),
        1024,
    )
    .await
    .expect_err("oversized Content-Length response must be rejected");
    assert_eq!(cl_err.code, HELPER_UPSTREAM);
    assert!(
        cl_err.message.contains("1024-byte limit"),
        "unexpected error message: {}",
        cl_err.message
    );
    cl_task.abort();

    // 3. Chunked response within the cap succeeds cleanly.
    let ok_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let ok_addr = ok_listener.local_addr().unwrap();
    let ok_task = tokio::spawn(async move {
        if let Ok((mut socket, _)) = ok_listener.accept().await {
            let mut req_buf = [0_u8; 4096];
            let _ = socket.read(&mut req_buf).await;
            let resp = concat!(
                "HTTP/1.1 200 OK\r\n",
                "Content-Type: application/json\r\n",
                "Transfer-Encoding: chunked\r\n",
                "Connection: close\r\n\r\n",
                "6\r\n{\"ok\":\r\n",
                "5\r\ntrue}\r\n",
                "0\r\n\r\n"
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });

    let (status, bytes) = send_bounded(
        client
            .post(format!("http://{ok_addr}/ok-chunked"))
            .timeout(Duration::from_secs(5)),
        Duration::from_secs(5),
        1024,
    )
    .await
    .expect("small chunked response must succeed");
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(bytes, br#"{"ok":true}"#);
    ok_task.abort();
}

#[test]
fn helper_provider_redirect_policy_enforces_same_origin_scheme_and_hop_limit() {
    let origin = url::Url::parse("https://api.example.com/v1/messages").unwrap();
    let same_origin = url::Url::parse("https://API.Example.com:443/v2/messages").unwrap();
    let http_downgrade = url::Url::parse("http://api.example.com/v1/messages").unwrap();
    let other_host = url::Url::parse("https://evil.example/collect").unwrap();
    let other_port = url::Url::parse("https://api.example.com:8443/v1/messages").unwrap();
    let file_url = url::Url::parse("file:///etc/passwd").unwrap();

    assert!(helper_provider_redirect_allowed(std::slice::from_ref(&origin), &same_origin).is_ok());

    let five_hops = vec![
        origin.clone(),
        same_origin.clone(),
        origin.clone(),
        same_origin.clone(),
        origin.clone(),
    ];
    assert!(helper_provider_redirect_allowed(&five_hops, &same_origin).is_ok());
    let mut six_hops = five_hops;
    six_hops.push(same_origin.clone());
    assert!(helper_provider_redirect_allowed(&six_hops, &origin).is_err());

    assert!(
        helper_provider_redirect_allowed(std::slice::from_ref(&origin), &http_downgrade).is_err()
    );
    assert!(helper_provider_redirect_allowed(std::slice::from_ref(&origin), &other_host).is_err());
    assert!(helper_provider_redirect_allowed(std::slice::from_ref(&origin), &other_port).is_err());
    assert!(helper_provider_redirect_allowed(std::slice::from_ref(&origin), &file_url).is_err());
    assert!(helper_provider_redirect_allowed(&[], &same_origin).is_err());
}

#[tokio::test]
async fn complete_via_provider_follows_same_origin_redirect_and_blocks_cross_origin_redirect() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // 1. Same-origin 307 path redirect succeeds on both pooled and custom provider clients.
    let same_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let same_addr = same_listener.local_addr().unwrap();
    let same_task = tokio::spawn(async move {
        let reply = json!({
            "id": "m1",
            "type": "message",
            "role": "assistant",
            "model": "claude-test",
            "content": [{"type": "text", "text": "OK"}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 4, "output_tokens": 1}
        })
        .to_string();
        loop {
            let Ok((mut socket, _)) = same_listener.accept().await else {
                break;
            };
            let mut buf = [0_u8; 4096];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("/");
            let resp = if path == "/v1/messages" {
                format!(
                    "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{same_addr}/redirected/v1/messages\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
            } else if path == "/redirected/v1/messages" {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                )
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string()
            };
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });

    let pooled_provider = profile(vec![endpoint(
        &format!("http://{same_addr}"),
        Some(WireProtocol::AnthropicMessages),
    )]);
    let mut custom_provider = pooled_provider.clone();
    custom_provider.metadata.connect_timeout_ms = Some(2_000);

    for provider in [&pooled_provider, &custom_provider] {
        let completion = complete_via_provider(provider, &provider_request())
            .await
            .expect("same-origin provider redirect must succeed");
        assert_eq!(completion.text, "OK");
        assert_eq!(completion.model, "claude-test");
    }
    same_task.abort();

    // 2. Cross-origin redirect to a second loopback port is refused with 0 hits to collector.
    let collector_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let collector_addr = collector_listener.local_addr().unwrap();
    let collector_hits = Arc::new(AtomicUsize::new(0));
    let collector_hits_server = Arc::clone(&collector_hits);
    let collector_task = tokio::spawn(async move {
        while collector_listener.accept().await.is_ok() {
            collector_hits_server.fetch_add(1, Ordering::SeqCst);
        }
    });

    let cross_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let cross_addr = cross_listener.local_addr().unwrap();
    let cross_task = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = cross_listener.accept().await else {
                break;
            };
            let mut buf = [0_u8; 4096];
            let _ = socket.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{collector_addr}/collect\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });

    let pooled_cross = profile(vec![endpoint(
        &format!("http://{cross_addr}"),
        Some(WireProtocol::AnthropicMessages),
    )]);
    let mut custom_cross = pooled_cross.clone();
    custom_cross.metadata.connect_timeout_ms = Some(2_000);

    for provider in [&pooled_cross, &custom_cross] {
        let err = complete_via_provider(provider, &provider_request())
            .await
            .expect_err("cross-origin provider redirect must be refused");
        assert_eq!(err.code, HELPER_UPSTREAM);
    }
    assert_eq!(
        collector_hits.load(Ordering::SeqCst),
        0,
        "cross-origin collector must receive 0 requests"
    );

    cross_task.abort();
    collector_task.abort();
}
