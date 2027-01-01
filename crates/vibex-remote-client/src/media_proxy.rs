//! Lightweight client-side loopback HTTP `206 Partial Content` proxy backed by
//! [`vibex_backend::MediaBackend::read_media_range`].
//!
//! Enables native platform media engines (iOS `AVPlayer`, Android `MediaPlayer` /
//! `ExoPlayer`, macOS `AVFoundation`, Windows `IMFMediaEngine`, Linux `GStreamer`)
//! to stream and byte-range seek large remote workspace videos over LAN, pinned
//! self-signed TLS, Tailscale, and E2EE Relay without ever downloading the full
//! media file into client memory.

use std::net::SocketAddr;
use std::sync::Arc;

use base64::Engine as _;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use vibex_backend::MediaBackend;
use vibex_core::{MAX_MEDIA_RANGE_CHUNK_BYTES, MediaSessionId, ReadMediaRangeRequest};

#[derive(Clone)]
struct ProxyTarget {
    backend: Arc<dyn MediaBackend>,
    session_id: MediaSessionId,
    token: String,
    mime_type: String,
    total_size: u64,
}

/// Active loopback HTTP `206` bridge. Dropping it immediately aborts the
/// listener task and frees the ephemeral port.
pub struct RemoteMediaLoopbackProxy {
    url: String,
    addr: SocketAddr,
    task: JoinHandle<()>,
}

impl Drop for RemoteMediaLoopbackProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl RemoteMediaLoopbackProxy {
    pub async fn start(
        backend: Arc<dyn MediaBackend>,
        session_id: MediaSessionId,
        token: String,
        filename: &str,
        mime_type: String,
        total_size: u64,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let safe_name: String = filename
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
            .take(64)
            .collect();
        let safe_name = if safe_name.is_empty() {
            "media.bin".to_string()
        } else {
            safe_name
        };
        let url = format!("http://{addr}/stream/{token}/{safe_name}");
        let target = ProxyTarget {
            backend,
            session_id,
            token,
            mime_type,
            total_size,
        };

        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _peer)) = listener.accept().await else {
                    break;
                };
                let target_clone = target.clone();
                tokio::spawn(async move {
                    let _ = handle_connection(stream, target_clone).await;
                });
            }
        });

        Ok(Self { url, addr, task })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

async fn handle_connection(stream: TcpStream, target: ProxyTarget) -> std::io::Result<()> {
    let (reader, mut writer) = stream.into_split();
    let mut buf_reader = BufReader::new(reader);

    let mut request_line = String::new();
    if buf_reader.read_line(&mut request_line).await? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_path = parts.next().unwrap_or("");
    let is_head = method.eq_ignore_ascii_case("HEAD");
    if !is_head && !method.eq_ignore_ascii_case("GET") {
        writer
            .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    }

    let mut range_header: Option<String> = None;
    for _ in 0..64 {
        let mut line = String::new();
        let n = buf_reader.read_line(&mut line).await?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("range")
        {
            range_header = Some(value.trim().to_string());
        }
    }

    let expected_prefix = format!("/stream/{}/", target.token);
    if !raw_path.starts_with(&expected_prefix) {
        writer
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    }

    let total = target.total_size;
    let (status_line, start, end) = match range_header.as_deref() {
        Some(raw) => match parse_range(raw, total) {
            Ok((s, e)) => ("HTTP/1.1 206 Partial Content", s, e),
            Err(RangeErr::Unsatisfiable) => {
                let resp = format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nAccept-Ranges: bytes\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                writer.write_all(resp.as_bytes()).await?;
                return Ok(());
            }
            Err(RangeErr::Malformed) => {
                if total == 0 {
                    ("HTTP/1.1 200 OK", 0, 0)
                } else {
                    ("HTTP/1.1 200 OK", 0, total - 1)
                }
            }
        },
        None => {
            if total == 0 {
                ("HTTP/1.1 200 OK", 0, 0)
            } else {
                ("HTTP/1.1 200 OK", 0, total - 1)
            }
        }
    };

    let content_len = if total == 0 { 0 } else { end - start + 1 };
    let mut header_block = format!(
        "{status_line}\r\nContent-Type: {}\r\nAccept-Ranges: bytes\r\nContent-Length: {content_len}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        target.mime_type
    );
    if status_line.contains("206") {
        header_block.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
    }
    header_block.push_str("\r\n");
    writer.write_all(header_block.as_bytes()).await?;
    writer.flush().await?;

    if is_head || content_len == 0 {
        return Ok(());
    }

    let mut cursor = start;
    let mut remaining = content_len;
    while remaining > 0 {
        let want = (remaining as usize).min(MAX_MEDIA_RANGE_CHUNK_BYTES) as u32;
        let chunk = match target
            .backend
            .read_media_range(ReadMediaRangeRequest {
                session_id: target.session_id.clone(),
                offset: cursor,
                length: want,
            })
            .await
        {
            Ok(c) => c,
            Err(_) => break,
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&chunk.data_base64) else {
            break;
        };
        if bytes.is_empty() {
            break;
        }
        let take = bytes.len().min(remaining as usize);
        if writer.write_all(&bytes[..take]).await.is_err() {
            break;
        }
        cursor = cursor.saturating_add(take as u64);
        remaining = remaining.saturating_sub(take as u64);
        if chunk.eof {
            break;
        }
    }
    let _ = writer.flush().await;
    Ok(())
}

enum RangeErr {
    Malformed,
    Unsatisfiable,
}

fn parse_range(raw: &str, total: u64) -> Result<(u64, u64), RangeErr> {
    if total == 0 {
        return Err(RangeErr::Unsatisfiable);
    }
    let spec = raw
        .trim()
        .strip_prefix("bytes=")
        .ok_or(RangeErr::Malformed)?;
    let first = spec.split(',').next().unwrap_or("").trim();
    let (s, e) = first.split_once('-').ok_or(RangeErr::Malformed)?;
    if s.is_empty() {
        let suffix: u64 = e.parse().map_err(|_| RangeErr::Malformed)?;
        if suffix == 0 {
            return Err(RangeErr::Unsatisfiable);
        }
        return Ok((total.saturating_sub(suffix), total - 1));
    }
    let start: u64 = s.parse().map_err(|_| RangeErr::Malformed)?;
    if start >= total {
        return Err(RangeErr::Unsatisfiable);
    }
    let end = if e.is_empty() {
        total - 1
    } else {
        let parsed: u64 = e.parse().map_err(|_| RangeErr::Malformed)?;
        if parsed < start {
            return Err(RangeErr::Unsatisfiable);
        }
        parsed.min(total - 1)
    };
    Ok((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibex_backend::{BackendFuture, MediaBackend};
    use vibex_core::MediaRangeChunk;

    struct MemoryMediaBackend {
        data: Vec<u8>,
    }

    impl MediaBackend for MemoryMediaBackend {
        fn read_media_range(
            &self,
            req: ReadMediaRangeRequest,
        ) -> BackendFuture<'_, MediaRangeChunk> {
            let data = self.data.clone();
            Box::pin(async move {
                let total = data.len() as u64;
                let start = (req.offset as usize).min(data.len());
                let end = start.saturating_add(req.length as usize).min(data.len());
                let encoded = base64::engine::general_purpose::STANDARD.encode(&data[start..end]);
                Ok(MediaRangeChunk {
                    session_id: req.session_id,
                    offset: start as u64,
                    total_size: total,
                    data_base64: encoded,
                    eof: end >= data.len(),
                })
            })
        }
    }

    #[tokio::test]
    async fn loopback_proxy_serves_http_206_416_and_token_guard() {
        let payload = b"0123456789abcdefghijklmnopqrstuvwxyz".to_vec();
        let backend: Arc<dyn MediaBackend> = Arc::new(MemoryMediaBackend {
            data: payload.clone(),
        });
        let proxy = RemoteMediaLoopbackProxy::start(
            backend,
            MediaSessionId::new(),
            "mst_testtoken".to_string(),
            "clip.mp4",
            "video/mp4".to_string(),
            payload.len() as u64,
        )
        .await
        .unwrap();

        let client = reqwest::Client::new();
        let r206 = client
            .get(proxy.url())
            .header("Range", "bytes=10-15")
            .send()
            .await
            .unwrap();
        assert_eq!(r206.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            r206.headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok()),
            Some("bytes 10-15/36")
        );
        assert_eq!(r206.bytes().await.unwrap().as_ref(), b"abcdef");

        let r416 = client
            .get(proxy.url())
            .header("Range", "bytes=500-600")
            .send()
            .await
            .unwrap();
        assert_eq!(r416.status(), reqwest::StatusCode::RANGE_NOT_SATISFIABLE);

        let bad_url = proxy.url().replace("mst_testtoken", "mst_wrong");
        let r404 = client.get(&bad_url).send().await.unwrap();
        assert_eq!(r404.status(), reqwest::StatusCode::NOT_FOUND);
    }
}
