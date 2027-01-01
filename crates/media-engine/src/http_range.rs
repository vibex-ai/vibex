//! Authenticated HTTP `206 Partial Content` streaming server (`MediaStreamServer`).
//!
//! Serves media files from `MediaService` over ephemeral `127.0.0.1:0` (or via
//! `RemoteGateway` `/api/v2/media/{token}/{filename}`) with strict byte-range
//! handling (`Accept-Ranges: bytes`, `206 Partial Content`, `416 Range Not Satisfiable`),
//! streaming in bounded 64 KiB chunks without ever loading full videos into RAM,
//! and revoking tokens immediately when a session closes.

use std::io::SeekFrom;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Weak;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tokio::fs::File as TokioFile;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use vibex_core::{VibexError, VibexResult};

use crate::MediaService;

const STREAM_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct ResolvedStreamTarget {
    pub path: PathBuf,
    pub mime_type: String,
    pub total_size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRangeParseError {
    Malformed,
    Unsatisfiable,
}

/// Parses a single HTTP `Range: bytes=...` header into an inclusive `(start, end)` pair.
pub fn parse_http_byte_range(
    header_value: &str,
    total_size: u64,
) -> Result<(u64, u64), ByteRangeParseError> {
    if total_size == 0 {
        return Err(ByteRangeParseError::Unsatisfiable);
    }
    let spec = header_value
        .trim()
        .strip_prefix("bytes=")
        .ok_or(ByteRangeParseError::Malformed)?;
    // Multi-range requests are normalized to the first requested range.
    let first = spec.split(',').next().unwrap_or("").trim();
    let (start_str, end_str) = first
        .split_once('-')
        .ok_or(ByteRangeParseError::Malformed)?;

    if start_str.is_empty() {
        // Suffix range: bytes=-N
        let suffix: u64 = end_str
            .parse()
            .map_err(|_| ByteRangeParseError::Malformed)?;
        if suffix == 0 {
            return Err(ByteRangeParseError::Unsatisfiable);
        }
        let start = total_size.saturating_sub(suffix);
        return Ok((start, total_size - 1));
    }

    let start: u64 = start_str
        .parse()
        .map_err(|_| ByteRangeParseError::Malformed)?;
    if start >= total_size {
        return Err(ByteRangeParseError::Unsatisfiable);
    }
    let end = if end_str.is_empty() {
        total_size - 1
    } else {
        let parsed: u64 = end_str
            .parse()
            .map_err(|_| ByteRangeParseError::Malformed)?;
        if parsed < start {
            return Err(ByteRangeParseError::Unsatisfiable);
        }
        parsed.min(total_size - 1)
    };
    Ok((start, end))
}

/// Builds an HTTP `200 OK` or `206 Partial Content` streaming response for `target`.
pub async fn build_media_range_response(
    method: Method,
    headers: &HeaderMap,
    target: ResolvedStreamTarget,
) -> Response {
    let total = target.total_size;
    let range_header = headers.get(header::RANGE).and_then(|v| v.to_str().ok());

    let (status, start, end) = match range_header {
        Some(raw) => match parse_http_byte_range(raw, total) {
            Ok((s, e)) => (StatusCode::PARTIAL_CONTENT, s, e),
            Err(ByteRangeParseError::Unsatisfiable) => {
                let mut resp = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
                if let Ok(val) = HeaderValue::from_str(&format!("bytes */{total}")) {
                    resp.headers_mut().insert(header::CONTENT_RANGE, val);
                }
                resp.headers_mut()
                    .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
                return resp;
            }
            Err(ByteRangeParseError::Malformed) => {
                if total == 0 {
                    (StatusCode::OK, 0, 0)
                } else {
                    (StatusCode::OK, 0, total - 1)
                }
            }
        },
        None => {
            if total == 0 {
                (StatusCode::OK, 0, 0)
            } else {
                (StatusCode::OK, 0, total - 1)
            }
        }
    };

    let content_len = if total == 0 { 0 } else { end - start + 1 };

    let mut builder = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, target.mime_type)
        .header(header::CONTENT_LENGTH, content_len.to_string())
        .header(header::CACHE_CONTROL, "no-store");

    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total}"),
        );
    }

    if method == Method::HEAD || content_len == 0 {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let mut file = match TokioFile::open(&target.path).await {
        Ok(f) => f,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    if start > 0 && file.seek(SeekFrom::Start(start)).await.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    let (tx, rx) = mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(4);
    tokio::spawn(async move {
        let mut remaining = content_len;
        let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            match file.read(&mut buf[..to_read]).await {
                Ok(0) => break,
                Ok(n) => {
                    remaining = remaining.saturating_sub(n as u64);
                    let chunk = axum::body::Bytes::copy_from_slice(&buf[..n]);
                    if tx.send(Ok(chunk)).await.is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = tx.send(Err(err)).await;
                    break;
                }
            }
        }
    });

    let stream = async_stream_from_rx(rx);
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

struct ReceiverStream<T> {
    rx: mpsc::Receiver<T>,
}

impl<T> futures_util::Stream for ReceiverStream<T> {
    type Item = T;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.rx.poll_recv(cx)
    }
}

fn async_stream_from_rx<T>(rx: mpsc::Receiver<T>) -> ReceiverStream<T> {
    ReceiverStream { rx }
}

/// Loopback HTTP `206 Partial Content` media server bound to `127.0.0.1:0`.
pub struct MediaStreamServer {
    addr: SocketAddr,
    task: JoinHandle<()>,
}

impl Drop for MediaStreamServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MediaStreamServer {
    pub fn bind_on_handle(
        service: Weak<MediaService>,
        handle: &tokio::runtime::Handle,
    ) -> VibexResult<Self> {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").map_err(|err| {
            VibexError::storage(
                "media_stream_bind_failed",
                format!("failed to bind loopback media stream server: {err}"),
            )
        })?;
        std_listener
            .set_nonblocking(true)
            .map_err(|err| VibexError::storage("media_stream_bind_failed", err.to_string()))?;
        let addr = std_listener
            .local_addr()
            .map_err(|err| VibexError::storage("media_stream_bind_failed", err.to_string()))?;

        let app = Router::new()
            .route(
                "/media/{token}/{filename}",
                get(handle_media_get).head(handle_media_head),
            )
            .route(
                "/media/{token}",
                get(handle_media_get_bare).head(handle_media_head_bare),
            )
            .with_state(service);

        let task = handle.spawn(async move {
            let Ok(listener) = TcpListener::from_std(std_listener) else {
                return;
            };
            let _ = axum::serve(listener, app).await;
        });

        Ok(Self { addr, task })
    }

    pub fn url_for(&self, token: &str, safe_filename: &str) -> String {
        format!("http://{}/media/{token}/{safe_filename}", self.addr)
    }
}

async fn handle_media_get(
    State(service): State<Weak<MediaService>>,
    AxumPath((token, _filename)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    serve_token(service, &token, Method::GET, &headers).await
}

async fn handle_media_head(
    State(service): State<Weak<MediaService>>,
    AxumPath((token, _filename)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    serve_token(service, &token, Method::HEAD, &headers).await
}

async fn handle_media_get_bare(
    State(service): State<Weak<MediaService>>,
    AxumPath(token): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    serve_token(service, &token, Method::GET, &headers).await
}

async fn handle_media_head_bare(
    State(service): State<Weak<MediaService>>,
    AxumPath(token): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    serve_token(service, &token, Method::HEAD, &headers).await
}

async fn serve_token(
    service: Weak<MediaService>,
    token: &str,
    method: Method,
    headers: &HeaderMap,
) -> Response {
    let Some(svc) = service.upgrade() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(target) = svc.resolve_stream_target(token) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    build_media_range_response(method, headers, target).await
}
