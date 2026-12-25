//! The HTTP client GPUI's asset loader fetches remote resources with.
//!
//! [`gpui::Application::with_platform`] installs a client that refuses every
//! request, so an image a Markdown document points at over `http(s)` never
//! reaches the screen: the text view hands the destination to the asset
//! loader, the loader asks the application for a client, and the answer is
//! "unsupported". A session transcript is where screenshots and figures from
//! the network show up, so the desktop installs this adapter over the reqwest
//! client it already ships for updates and Agent installs.
//!
//! Two details are deliberate:
//!
//! * The request runs on a Tokio runtime this client owns. GPUI polls asset
//!   loads on its own background executor, which is not a Tokio reactor, and
//!   reqwest needs one; the oneshot channel bridges the two.
//! * Responses are buffered under a byte cap. The image loader reads a
//!   response to the end before decoding it anyway, and a transcript is
//!   untrusted output, so a chunked body must not grow the process without
//!   bound.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use futures_channel::oneshot;
use futures_util::future::BoxFuture;
use futures_util::{AsyncReadExt as _, StreamExt as _};
use gpui::http_client::{
    AsyncBody, HttpClient, Inner, RedirectPolicy, Request, RequestTimeout, Response, StatusCode,
    Url,
    http::{Extensions, HeaderValue},
};

/// The longest a remote resource may take, including its body.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// How long establishing the connection may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// The most bytes one response may carry.
///
/// The image loader would otherwise read an unbounded body into memory; 32 MiB
/// is several times a full-screen screenshot and still a hard ceiling.
const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

/// The most bytes one request body may carry when materialized for reqwest.
const MAX_REQUEST_BODY_BYTES: usize = MAX_RESPONSE_BYTES;

/// The redirects a follow-all request may take before it gives up.
const MAX_REDIRECTS: usize = 10;

/// The name a remote server sees. Static, so the header value is validated once.
const USER_AGENT: &str = concat!("Vibex/", env!("CARGO_PKG_VERSION"));

/// The client the application installs for GPUI's asset loader.
pub(crate) fn client() -> Arc<dyn HttpClient> {
    Arc::new(ReqwestHttpClient::new())
}

/// An [`HttpClient`] backed by reqwest on a runtime of its own.
///
/// reqwest 0.13 fixes its redirect policy when the client is built, so the
/// adapter keeps one client that follows redirects and one that does not and
/// picks between them per request. [`RedirectPolicy::FollowLimit`] limits are
/// bounded by [`MAX_REDIRECTS`] rather than honored exactly; no caller on this
/// client asks for a different limit today.
pub(crate) struct ReqwestHttpClient {
    client: reqwest::Client,
    no_redirect_client: reqwest::Client,
    /// `None` only after [`Drop`] has shut the runtime down.
    runtime: Option<tokio::runtime::Runtime>,
    user_agent: HeaderValue,
}

impl ReqwestHttpClient {
    pub(crate) fn new() -> Self {
        let user_agent = HeaderValue::from_static(USER_AGENT);
        let client = client_with_redirects(&user_agent, true);
        let no_redirect_client = client_with_redirects(&user_agent, false);
        // Two workers are enough for the handful of images a transcript shows
        // and keep the footprint of a dedicated runtime small.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("vibex-http")
            .build()
            .expect("the remote-resource runtime should start");
        Self {
            client,
            no_redirect_client,
            runtime: Some(runtime),
            user_agent,
        }
    }
}

impl Drop for ReqwestHttpClient {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            // A blocking shutdown panics if the client is dropped from an
            // async context, which tests and a future asset load can do; the
            // workers finish the task they are on and exit on their own.
            runtime.shutdown_background();
        }
    }
}

fn is_local_or_private_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || a == 0
        || ip.is_broadcast()
        || (a == 100 && (64..=127).contains(&b))
}

fn is_local_or_private_ipv6(ip: std::net::Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_local_or_private_ipv4(v4);
    }
    let first = ip.segments()[0];
    ip.is_loopback()
        || ip.is_unspecified()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xffc0) == 0xfe80
}

fn is_local_or_private_host(url: &reqwest::Url) -> bool {
    let Some(raw_host) = url.host_str() else {
        return false;
    };
    if let Some(v6_str) = raw_host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return v6_str
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(is_local_or_private_ipv6);
    }
    if let Ok(v4) = raw_host.parse::<std::net::Ipv4Addr>() {
        return is_local_or_private_ipv4(v4);
    }
    let host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || matches!(
            host.as_str(),
            "metadata.google.internal" | "metadata.goog" | "instance-data"
        )
}

fn desktop_http_redirect_allowed(
    previous: &[reqwest::Url],
    target: &reqwest::Url,
) -> Result<(), &'static str> {
    if previous.len() > MAX_REDIRECTS {
        return Err("too many redirects");
    }
    if !matches!(target.scheme(), "http" | "https") {
        return Err("unsupported redirect scheme");
    }
    if target.host_str().is_none_or(str::is_empty) {
        return Err("redirect target is missing a host");
    }
    if previous.iter().any(|prev| prev.scheme() == "https") && target.scheme() == "http" {
        return Err("HTTPS-to-HTTP redirect downgrade blocked");
    }
    if previous.iter().any(|prev| !is_local_or_private_host(prev))
        && is_local_or_private_host(target)
    {
        return Err("cross-network redirect to local or private host blocked");
    }
    Ok(())
}

fn desktop_http_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        match desktop_http_redirect_allowed(attempt.previous(), attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(reason) => attempt.error(reason),
        }
    })
}

fn client_with_redirects(user_agent: &HeaderValue, follow: bool) -> reqwest::Client {
    let policy = if follow {
        desktop_http_redirect_policy()
    } else {
        reqwest::redirect::Policy::none()
    };
    reqwest::Client::builder()
        .user_agent(user_agent.clone())
        .connect_timeout(CONNECT_TIMEOUT)
        .redirect(policy)
        .build()
        .unwrap_or_default()
}

impl Default for ReqwestHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

impl HttpClient for ReqwestHttpClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        // reqwest already applies the environment's proxy settings.
        None
    }

    fn send(&self, request: Request<AsyncBody>) -> BoxFuture<'static, Result<Response<AsyncBody>>> {
        let client = if follows_redirects(request.extensions()) {
            self.client.clone()
        } else {
            self.no_redirect_client.clone()
        };
        let (sender, receiver) = oneshot::channel();
        let Some(runtime) = self.runtime.as_ref() else {
            return Box::pin(async { Err(anyhow!("the HTTP runtime is shut down")) });
        };
        runtime.spawn(async move {
            let _ = sender.send(execute(&client, request).await);
        });
        Box::pin(async move {
            receiver
                .await
                .map_err(|_| anyhow!("the HTTP runtime stopped before answering"))?
        })
    }
}

/// Perform one request and read its body, both under the size cap.
async fn execute(
    client: &reqwest::Client,
    request: Request<AsyncBody>,
) -> Result<Response<AsyncBody>> {
    let (parts, body) = request.into_parts();
    let uri = parts.uri.to_string();
    let mut outgoing = client.request(parts.method, uri.clone()).timeout(
        parts
            .extensions
            .get::<RequestTimeout>()
            .map_or(REQUEST_TIMEOUT, |timeout| timeout.0),
    );
    for (name, value) in &parts.headers {
        outgoing = outgoing.header(name, value);
    }
    let body = read_request_body(body).await?;
    if !body.is_empty() {
        outgoing = outgoing.body(body);
    }

    let response = outgoing
        .send()
        .await
        .with_context(|| format!("fetching {uri}"))?;
    let status = StatusCode::from_u16(response.status().as_u16())?;
    let headers = response.headers().clone();
    if let Some(content_len) = response.content_length()
        && content_len > MAX_RESPONSE_BYTES as u64
    {
        bail!("{uri} exceeds the {MAX_RESPONSE_BYTES}-byte response limit");
    }
    let initial_capacity = response.content_length().map_or(0, |len| {
        len.min(MAX_RESPONSE_BYTES as u64).min(64 * 1024) as usize
    });
    let mut body = Vec::with_capacity(initial_capacity);
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.with_context(|| format!("reading {uri}"))?;
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            bail!("{uri} exceeds the {MAX_RESPONSE_BYTES}-byte response limit");
        }
        body.extend_from_slice(&chunk);
    }

    let mut response = Response::new(AsyncBody::from(body));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    Ok(response)
}

/// Whether a request asked for redirects to be followed.
///
/// [`HttpClient::get`] encodes its `follow_redirects` flag as a
/// [`RedirectPolicy`] extension.
fn follows_redirects(extensions: &Extensions) -> bool {
    matches!(
        extensions.get::<RedirectPolicy>(),
        Some(RedirectPolicy::FollowLimit(_) | RedirectPolicy::FollowAll)
    )
}

/// Materialize a request body so it can be handed to reqwest.
///
/// GPUI's image loader sends an empty body; the buffering branch exists so a
/// JSON or form request through the same client still works.
async fn read_request_body(body: AsyncBody) -> Result<Vec<u8>> {
    match body.0 {
        Inner::Empty => Ok(Vec::new()),
        Inner::Bytes(cursor) => {
            if cursor.get_ref().len() > MAX_REQUEST_BODY_BYTES {
                bail!("request body exceeds the {MAX_REQUEST_BODY_BYTES}-byte limit");
            }
            Ok(cursor.into_inner().to_vec())
        }
        Inner::AsyncReader(mut reader) => {
            let mut bytes = Vec::new();
            (&mut reader)
                .take(MAX_REQUEST_BODY_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .context("reading the request body")?;
            if bytes.len() > MAX_REQUEST_BODY_BYTES {
                bail!("request body exceeds the {MAX_REQUEST_BODY_BYTES}-byte limit");
            }
            Ok(bytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::{
        Router,
        http::{StatusCode as AxumStatus, header},
        response::Redirect,
        routing::get,
    };

    const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\nsession-image";

    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        format!("http://{address}")
    }

    async fn read_all(response: Response<AsyncBody>) -> Vec<u8> {
        let mut body = response.into_body();
        let mut bytes = Vec::new();
        body.read_to_end(&mut bytes).await.unwrap();
        bytes
    }

    #[tokio::test]
    async fn fetches_a_remote_image_with_its_status_headers_and_body() {
        let router = Router::new().route(
            "/image.png",
            get(|| async { ([(header::CONTENT_TYPE, "image/png")], IMAGE) }),
        );
        let base = serve(router).await;

        let response = ReqwestHttpClient::new()
            .get(&format!("{base}/image.png"), ().into(), true)
            .await
            .expect("the image should load");

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
        assert_eq!(read_all(response).await, IMAGE);
    }

    #[tokio::test]
    async fn follows_redirects_only_when_the_caller_asks() {
        let router = Router::new()
            .route("/image.png", get(|| async { IMAGE }))
            .route(
                "/redirect",
                get(|| async { Redirect::temporary("/image.png") }),
            );
        let base = serve(router).await;
        let client = ReqwestHttpClient::new();

        let followed = client
            .get(&format!("{base}/redirect"), ().into(), true)
            .await
            .expect("a followed redirect should load");
        assert_eq!(followed.status(), StatusCode::OK);
        assert_eq!(read_all(followed).await, IMAGE);

        let unfollowed = client
            .get(&format!("{base}/redirect"), ().into(), false)
            .await
            .expect("an unfollowed redirect is still a response");
        assert_eq!(unfollowed.status(), StatusCode::TEMPORARY_REDIRECT);
    }

    /// A server error is data the image loader reports, not a transport error.
    #[tokio::test]
    async fn keeps_an_error_status_available_to_the_caller() {
        let router = Router::new().route(
            "/missing.png",
            get(|| async { (AxumStatus::NOT_FOUND, "no such image") }),
        );
        let base = serve(router).await;

        let response = ReqwestHttpClient::new()
            .get(&format!("{base}/missing.png"), ().into(), true)
            .await
            .expect("the response should reach the caller");

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(read_all(response).await, b"no such image");
    }

    #[tokio::test]
    async fn refuses_a_destination_that_is_not_a_url() {
        let error = ReqwestHttpClient::new()
            .get("session-image.png", ().into(), true)
            .await
            .err()
            .expect("a scheme-less destination cannot be fetched");
        assert!(!error.to_string().is_empty());
    }

    #[test]
    fn classifies_local_private_metadata_and_public_hosts_and_blocks_unsafe_redirects() {
        for local in [
            "http://localhost/image.png",
            "http://sub.localhost:8080/image.png",
            "http://localhost./image.png",
            "http://printer.local/image.png",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://metadata.goog/computeMetadata/v1/",
            "http://instance-data/latest/meta-data/",
            "http://127.0.0.1:8080/image.png",
            "http://127.255.0.1/image.png",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/image.png",
            "http://172.16.0.1/image.png",
            "http://172.31.255.254/image.png",
            "http://192.168.1.1/image.png",
            "http://100.64.0.1/image.png",
            "http://100.127.255.254/image.png",
            "http://0.0.0.0/image.png",
            "http://0.1.2.3/image.png",
            "http://255.255.255.255/image.png",
            "http://[::1]:3000/image.png",
            "http://[::]/image.png",
            "http://[fc00::1]/image.png",
            "http://[fd12:3456::1]/image.png",
            "http://[fe80::1]/image.png",
            "http://[::ffff:127.0.0.1]/image.png",
            "http://[::ffff:169.254.169.254]/image.png",
            "http://[::ffff:10.0.0.1]/image.png",
        ] {
            let parsed = reqwest::Url::parse(local).expect(local);
            assert!(
                is_local_or_private_host(&parsed),
                "expected {local} to be classified as local/private"
            );
        }

        for public in [
            "https://cdn.example.com/assets/image.png",
            "https://1.1.1.1/image.png",
            "https://8.8.8.8/image.png",
            "https://172.32.0.1/image.png",
            "https://100.63.255.255/image.png",
            "https://100.128.0.1/image.png",
            "https://[2606:4700:4700::1111]/image.png",
            "https://[::ffff:1.1.1.1]/image.png",
        ] {
            let parsed = reqwest::Url::parse(public).expect(public);
            assert!(
                !is_local_or_private_host(&parsed),
                "expected {public} to be classified as public"
            );
        }

        let public_a = reqwest::Url::parse("https://assets.example.com/a.png").unwrap();
        let public_b = reqwest::Url::parse("https://cdn.example.org/b.png").unwrap();
        let public_http = reqwest::Url::parse("http://cdn.example.org/b.png").unwrap();
        let local_a = reqwest::Url::parse("http://127.0.0.1:8080/a.png").unwrap();
        let local_b = reqwest::Url::parse("http://127.0.0.1:8080/b.png").unwrap();
        let local_https = reqwest::Url::parse("https://127.0.0.1:8443/b.png").unwrap();
        let aws_meta = reqwest::Url::parse("https://169.254.169.254/latest/meta-data/").unwrap();
        let gcp_meta =
            reqwest::Url::parse("https://metadata.google.internal/computeMetadata/v1/").unwrap();
        let mapped_v6 = reqwest::Url::parse("https://[::ffff:127.0.0.1]:8443/secret").unwrap();
        let file_url = reqwest::Url::parse("file:///etc/passwd").unwrap();
        let ftp_url = reqwest::Url::parse("ftp://files.example.com/a.bin").unwrap();

        // Allowed: public HTTPS -> public HTTPS CDN and local -> local redirects.
        assert!(desktop_http_redirect_allowed(std::slice::from_ref(&public_a), &public_b).is_ok());
        assert!(desktop_http_redirect_allowed(std::slice::from_ref(&local_a), &local_b).is_ok());
        assert!(
            desktop_http_redirect_allowed(std::slice::from_ref(&local_a), &local_https).is_ok()
        );

        // Blocked: HTTPS -> HTTP protocol downgrade.
        assert!(
            desktop_http_redirect_allowed(std::slice::from_ref(&public_a), &public_http).is_err()
        );
        assert!(
            desktop_http_redirect_allowed(std::slice::from_ref(&local_https), &local_b).is_err()
        );

        // Blocked: public -> loopback / cloud metadata / IPv4-mapped IPv6.
        assert!(
            desktop_http_redirect_allowed(std::slice::from_ref(&public_a), &local_https).is_err()
        );
        assert!(desktop_http_redirect_allowed(std::slice::from_ref(&public_a), &aws_meta).is_err());
        assert!(desktop_http_redirect_allowed(std::slice::from_ref(&public_a), &gcp_meta).is_err());
        assert!(
            desktop_http_redirect_allowed(std::slice::from_ref(&public_a), &mapped_v6).is_err()
        );
        assert!(
            desktop_http_redirect_allowed(&[local_a.clone(), public_a.clone()], &local_https)
                .is_err()
        );

        // Blocked: non-http(s) schemes.
        assert!(desktop_http_redirect_allowed(std::slice::from_ref(&public_a), &file_url).is_err());
        assert!(desktop_http_redirect_allowed(std::slice::from_ref(&public_a), &ftp_url).is_err());

        // Hop cap: MAX_REDIRECTS previous entries allowed, MAX_REDIRECTS + 1 rejected.
        let at_limit = vec![public_a.clone(); MAX_REDIRECTS];
        assert!(desktop_http_redirect_allowed(&at_limit, &public_b).is_ok());
        let over_limit = vec![public_a; MAX_REDIRECTS + 1];
        assert!(desktop_http_redirect_allowed(&over_limit, &public_b).is_err());
    }

    #[tokio::test]
    async fn blocks_public_to_loopback_redirect_without_connecting_to_loopback_target() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let secret_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let secret_addr = secret_listener.local_addr().unwrap();
        let secret_hits = Arc::new(AtomicUsize::new(0));
        let secret_hits_clone = Arc::clone(&secret_hits);
        let secret_server = tokio::spawn(async move {
            while secret_listener.accept().await.is_ok() {
                secret_hits_clone.fetch_add(1, Ordering::SeqCst);
            }
        });

        let origin_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_addr = origin_listener.local_addr().unwrap();
        let origin_server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = origin_listener.accept().await {
                let mut req = [0u8; 2048];
                let _ = socket.read(&mut req).await;
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{secret_addr}/secret\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(resp.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .no_proxy()
            .resolve("assets.example.com", origin_addr)
            .redirect(desktop_http_redirect_policy())
            .build()
            .unwrap();
        let err = client
            .get(format!(
                "http://assets.example.com:{}/image.png",
                origin_addr.port()
            ))
            .send()
            .await
            .expect_err("public -> loopback 302 redirect must be blocked");
        assert!(err.is_redirect(), "expected redirect error, got {err}");
        assert_eq!(
            secret_hits.load(Ordering::SeqCst),
            0,
            "blocked redirect must never connect to loopback target"
        );
        origin_server.abort();
        secret_server.abort();
    }

    #[tokio::test]
    async fn rejects_oversized_content_length_before_streaming_body() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let declared_len = MAX_RESPONSE_BYTES as u64 + 1;
        let server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut req = [0u8; 2048];
                let _ = socket.read(&mut req).await;
                let headers = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {declared_len}\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(headers.as_bytes()).await;
                let _ = socket.flush().await;
                // Deliberately send zero body bytes and hold the socket open until
                // the client drops it after rejecting Content-Length up front.
                let mut drain = [0u8; 64];
                let _ = socket.read(&mut drain).await;
            }
        });

        let result = tokio::time::timeout(
            Duration::from_secs(5),
            ReqwestHttpClient::new().get(&format!("http://{address}/huge.png"), ().into(), true),
        )
        .await
        .expect("oversized Content-Length must fail immediately without waiting for body");
        let err = result
            .err()
            .expect("oversized Content-Length response must be rejected");
        assert!(
            err.to_string().contains("response limit"),
            "unexpected error: {err}"
        );
        server.abort();
    }

    #[tokio::test]
    async fn read_request_body_rejects_oversized_bytes_and_async_readers() {
        use std::pin::Pin;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::task::{Context, Poll};

        struct CountingZeroReader {
            remaining: usize,
            read_bytes: Arc<AtomicUsize>,
        }

        impl futures_util::AsyncRead for CountingZeroReader {
            fn poll_read(
                mut self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
                buf: &mut [u8],
            ) -> Poll<std::io::Result<usize>> {
                if self.remaining == 0 {
                    return Poll::Ready(Ok(0));
                }
                let n = self.remaining.min(buf.len());
                buf[..n].fill(0);
                self.remaining -= n;
                self.read_bytes.fetch_add(n, Ordering::SeqCst);
                Poll::Ready(Ok(n))
            }
        }

        // In-bounds buffers and async readers succeed.
        assert_eq!(
            read_request_body(AsyncBody::from(b"hello".to_vec()))
                .await
                .unwrap(),
            b"hello"
        );
        let small_read = Arc::new(AtomicUsize::new(0));
        let small_body = read_request_body(AsyncBody::from_reader(CountingZeroReader {
            remaining: 128,
            read_bytes: Arc::clone(&small_read),
        }))
        .await
        .unwrap();
        assert_eq!(small_body.len(), 128);

        // Oversized Bytes body is rejected before copying.
        let oversized_bytes_err =
            read_request_body(AsyncBody::from(vec![0u8; MAX_REQUEST_BODY_BYTES + 1]))
                .await
                .expect_err("oversized Bytes body must fail");
        assert!(
            oversized_bytes_err.to_string().contains("limit"),
            "unexpected error: {oversized_bytes_err}"
        );

        // Oversized AsyncReader is bounded and never drained past MAX_REQUEST_BODY_BYTES + 1.
        let pulled = Arc::new(AtomicUsize::new(0));
        let oversized_reader_err = read_request_body(AsyncBody::from_reader(CountingZeroReader {
            remaining: MAX_REQUEST_BODY_BYTES + 4 * 1024 * 1024,
            read_bytes: Arc::clone(&pulled),
        }))
        .await
        .expect_err("oversized AsyncReader body must fail");
        assert!(
            oversized_reader_err.to_string().contains("limit"),
            "unexpected error: {oversized_reader_err}"
        );
        assert_eq!(
            pulled.load(Ordering::SeqCst),
            MAX_REQUEST_BODY_BYTES + 1,
            "oversized AsyncReader must stop reading immediately past the limit"
        );
    }
}
