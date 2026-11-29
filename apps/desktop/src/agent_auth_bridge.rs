use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderName, HeaderValue, Request, Response, StatusCode};
use axum::routing::any;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use vibex_backend::{BackendFacade, MutationRequest};
use vibex_core::{
    AgentAuthBrowserHandoff, AgentAuthCallbackForwardRequest, AgentAuthenticationOperationId,
    AgentAuthenticationOperationState,
};

const MAX_INCOMING_CALLBACK_BODY_BYTES: usize = 512 * 1024;
const INITIAL_HANDOFF_POLL_DELAY: Duration = Duration::from_millis(150);
const HANDOFF_POLL_INTERVAL: Duration = Duration::from_millis(350);

pub(crate) enum RemoteAuthBrowserHandoffUpdate {
    Handoff {
        handoff: AgentAuthBrowserHandoff,
        bridge: Option<Result<LocalOAuthCallbackBridge, String>>,
    },
    Finished,
}

/// Polls an active remote Agent authentication operation for intercepted browser
/// URLs on Tokio, binding a [`LocalOAuthCallbackBridge`] whenever a loopback
/// OAuth callback port is advertised. Dropping the returned receiver stops the
/// poller cleanly.
pub(crate) fn spawn_remote_auth_browser_handoff_poller<C: gpui::AppContext>(
    cx: &C,
    backend: BackendFacade,
    operation_id: AgentAuthenticationOperationId,
) -> mpsc::UnboundedReceiver<RemoteAuthBrowserHandoffUpdate> {
    let (tx, rx) = mpsc::unbounded_channel();
    gpui_tokio::Tokio::spawn(cx, async move {
        let mut last_sequence = 0u64;
        let mut bound_port: Option<u16> = None;
        let mut first_tick = true;

        while !tx.is_closed() {
            let delay = if first_tick {
                first_tick = false;
                INITIAL_HANDOFF_POLL_DELAY
            } else {
                HANDOFF_POLL_INTERVAL
            };
            tokio::time::sleep(delay).await;
            if tx.is_closed() {
                break;
            }

            let operation = match backend
                .agent()
                .get_agent_authentication_operation(operation_id.clone())
                .await
            {
                Ok(operation) => operation,
                Err(_) => continue,
            };

            if let Some(handoff) = operation.browser_handoff
                && handoff.sequence > last_sequence
            {
                last_sequence = handoff.sequence;
                let bridge = match handoff.callback_port {
                    Some(port) if bound_port != Some(port) => {
                        let started = LocalOAuthCallbackBridge::start(
                            backend.clone(),
                            operation_id.clone(),
                            port,
                        )
                        .await;
                        if started.is_ok() {
                            bound_port = Some(port);
                        }
                        Some(started)
                    }
                    _ => None,
                };
                if tx
                    .send(RemoteAuthBrowserHandoffUpdate::Handoff { handoff, bridge })
                    .is_err()
                {
                    break;
                }
            }

            if matches!(
                operation.state,
                AgentAuthenticationOperationState::Succeeded
                    | AgentAuthenticationOperationState::Failed
                    | AgentAuthenticationOperationState::Cancelled
            ) {
                let _ = tx.send(RemoteAuthBrowserHandoffUpdate::Finished);
                break;
            }
        }
    })
    .detach();
    rx
}

type CallbackForwardFuture = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = Result<
                    vibex_core::AgentAuthCallbackForwardResponse,
                    vibex_backend::BackendError,
                >,
            > + Send,
    >,
>;

type CallbackForwardFn =
    std::sync::Arc<dyn Fn(AgentAuthCallbackForwardRequest) -> CallbackForwardFuture + Send + Sync>;

#[derive(Clone)]
struct CallbackBridgeState {
    forwarder: CallbackForwardFn,
    operation_id: AgentAuthenticationOperationId,
}

/// Ephemeral loopback HTTP bridge on the desktop client that accepts OAuth
/// redirects sent to `http://localhost:<port>/...` by the local browser and
/// forwards them over the authenticated Vibex remote RPC channel to the remote
/// authority host's loopback listener.
pub(crate) struct LocalOAuthCallbackBridge {
    port: u16,
    #[cfg(test)]
    operation_id: AgentAuthenticationOperationId,
    server_tasks: Vec<JoinHandle<()>>,
}

impl LocalOAuthCallbackBridge {
    pub(crate) async fn start(
        backend: BackendFacade,
        operation_id: AgentAuthenticationOperationId,
        port: u16,
    ) -> Result<Self, String> {
        let forwarder: CallbackForwardFn = std::sync::Arc::new(move |request| {
            let backend = backend.clone();
            Box::pin(async move {
                backend
                    .agent()
                    .forward_agent_auth_callback(MutationRequest::new(request))
                    .await
            })
        });
        Self::start_with_forwarder(operation_id, port, forwarder).await
    }

    async fn start_with_forwarder(
        operation_id: AgentAuthenticationOperationId,
        port: u16,
        forwarder: CallbackForwardFn,
    ) -> Result<Self, String> {
        let ipv4_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let ipv4_listener = TcpListener::bind(ipv4_addr)
            .await
            .map_err(|error| format!("127.0.0.1:{port}: {error}"))?;

        let state = CallbackBridgeState {
            forwarder,
            #[cfg(test)]
            operation_id: operation_id.clone(),
            #[cfg(not(test))]
            operation_id,
        };
        let router = Router::new()
            .fallback(any(handle_callback_request))
            .with_state(state);

        let mut server_tasks = Vec::with_capacity(2);
        let ipv4_router = router.clone();
        server_tasks.push(tokio::spawn(async move {
            let _ = axum::serve(ipv4_listener, ipv4_router).await;
        }));

        // Best-effort IPv6 loopback listener so browsers resolving `localhost`
        // to `::1` also hit the local bridge seamlessly.
        let ipv6_addr = SocketAddr::from((Ipv6Addr::LOCALHOST, port));
        if let Ok(ipv6_listener) = TcpListener::bind(ipv6_addr).await {
            server_tasks.push(tokio::spawn(async move {
                let _ = axum::serve(ipv6_listener, router).await;
            }));
        }

        Ok(Self {
            port,
            #[cfg(test)]
            operation_id,
            server_tasks,
        })
    }

    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    #[cfg(test)]
    pub(crate) fn operation_id(&self) -> &AgentAuthenticationOperationId {
        &self.operation_id
    }
}

impl Drop for LocalOAuthCallbackBridge {
    fn drop(&mut self) {
        for task in self.server_tasks.drain(..) {
            task.abort();
        }
    }
}

async fn handle_callback_request(
    State(state): State<CallbackBridgeState>,
    request: Request<Body>,
) -> Response<Body> {
    let method = request.method().as_str().to_ascii_uppercase();
    if !matches!(method.as_str(), "GET" | "POST" | "HEAD" | "OPTIONS") {
        return plain_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "Unsupported HTTP method for OAuth callback.",
        );
    }

    let path_and_query = request
        .uri()
        .path_and_query()
        .map(|value| value.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());

    let mut headers = Vec::new();
    for (name, value) in request.headers() {
        let lowered = name.as_str().to_ascii_lowercase();
        if !matches!(
            lowered.as_str(),
            "accept"
                | "accept-language"
                | "content-type"
                | "cookie"
                | "origin"
                | "referer"
                | "x-requested-with"
        ) {
            continue;
        }
        if let Ok(text) = value.to_str() {
            headers.push((lowered, text.to_string()));
        }
    }

    let body_bytes =
        match axum::body::to_bytes(request.into_body(), MAX_INCOMING_CALLBACK_BODY_BYTES).await {
            Ok(bytes) => bytes,
            Err(_) => {
                return plain_response(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "OAuth callback request body exceeded the allowed limit.",
                );
            }
        };
    let body_base64 = (!body_bytes.is_empty()).then(|| BASE64_STANDARD.encode(&body_bytes));

    let forwarded = match (state.forwarder)(AgentAuthCallbackForwardRequest {
        operation_id: state.operation_id.clone(),
        method,
        path_and_query,
        headers,
        body_base64,
    })
    .await
    {
        Ok(response) => response,
        Err(error) => {
            let escaped = escape_html(&format!("{}: {}", error.code, error.message));
            return html_response(
                StatusCode::BAD_GATEWAY,
                &format!(
                    "<!doctype html><html><head><meta charset=\"utf-8\"><title>Vibex Remote Sign-in</title></head><body style=\"font-family:system-ui,sans-serif;padding:32px;max-width:560px;margin:0 auto;\"><h2>Remote sign-in callback could not be delivered</h2><p>Vibex could not forward the OAuth callback to the remote instance.</p><pre style=\"white-space:pre-wrap;background:#f4f4f5;padding:12px;border-radius:6px;\">{escaped}</pre><p>Return to Vibex to retry or paste this page's URL manually.</p></body></html>"
                ),
            );
        }
    };

    let status = StatusCode::from_u16(forwarded.status).unwrap_or(StatusCode::OK);
    let body = BASE64_STANDARD
        .decode(&forwarded.body_base64)
        .unwrap_or_default();
    let mut builder = Response::builder().status(status);
    for (name, value) in forwarded.headers {
        if let (Ok(header_name), Ok(header_value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            builder = builder.header(header_name, header_value);
        }
    }
    builder
        .body(Body::from(body))
        .unwrap_or_else(|_| plain_response(StatusCode::OK, "Sign-in callback forwarded."))
}

fn plain_response(status: StatusCode, text: &str) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(
            axum::http::header::CONTENT_TYPE,
            "text/plain; charset=utf-8",
        )
        .body(Body::from(text.to_string()))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn html_response(status: StatusCode, html: &str) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(axum::http::header::CONTENT_TYPE, "text/html; charset=utf-8")
        .body(Body::from(html.to_string()))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use vibex_core::AgentAuthCallbackForwardResponse;

    use super::*;

    fn allocate_free_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    #[tokio::test]
    async fn local_oauth_bridge_forwards_browser_callback_through_backend() {
        let captured = Arc::new(Mutex::new(Vec::<AgentAuthCallbackForwardRequest>::new()));
        let captured_for_fn = captured.clone();
        let forwarder: CallbackForwardFn = Arc::new(move |request| {
            captured_for_fn.lock().unwrap().push(request);
            Box::pin(async {
                Ok(AgentAuthCallbackForwardResponse {
                    status: 200,
                    headers: vec![(
                        "content-type".to_string(),
                        "text/html; charset=utf-8".to_string(),
                    )],
                    body_base64: BASE64_STANDARD.encode("<h1>Signed in</h1>"),
                })
            })
        });
        let operation_id = AgentAuthenticationOperationId::new();
        let port = allocate_free_port();

        let bridge =
            LocalOAuthCallbackBridge::start_with_forwarder(operation_id.clone(), port, forwarder)
                .await
                .expect("bridge should bind loopback port");
        assert_eq!(bridge.port(), port);
        assert_eq!(bridge.operation_id(), &operation_id);

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let response = client
            .get(format!(
                "http://127.0.0.1:{port}/oauth-callback?code=hello&state=xyz"
            ))
            .send()
            .await
            .expect("callback HTTP request should reach local bridge");
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.text().await.unwrap(), "<h1>Signed in</h1>");

        let captured = captured.lock().unwrap();
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].operation_id, operation_id);
        assert_eq!(captured[0].method, "GET");
        assert_eq!(
            captured[0].path_and_query,
            "/oauth-callback?code=hello&state=xyz"
        );
    }
}
