//! Authoritative native media workbench runtime engine (`vibex-media-engine`).
//!
//! Owns media session lifecycle (`<= 16` concurrent, `600 s` idle eviction),
//! workspace path confinement, pure-Rust container/codec/waveform probing,
//! bounded Remote v2 byte-range reading (`<= 512 KiB` chunks), and the
//! authenticated loopback HTTP `206 Partial Content` [`MediaStreamServer`].

pub mod http_range;
pub mod probe;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use uuid::Uuid;
use vibex_core::{
    MAX_MEDIA_RANGE_CHUNK_BYTES, MAX_MEDIA_SESSIONS, MAX_MEDIA_SOURCE_BYTES,
    MEDIA_SESSION_IDLE_TIMEOUT_SECS, MediaContainerFormat, MediaDocumentSnapshot, MediaRangeChunk,
    MediaSessionId, OpenMediaSessionRequest, ReadMediaRangeRequest, RemoteMediaAction, VibexError,
    VibexResult, WorkspaceId,
};
use vibex_fs::WorkspaceFileService;

use crate::http_range::{MediaStreamServer, ResolvedStreamTarget};
use crate::probe::probe_media_file;

const MEDIA_IDLE_TIMEOUT: Duration = Duration::from_secs(MEDIA_SESSION_IDLE_TIMEOUT_SECS);

/// Resolves a `WorkspaceId` to its canonical root path for path confinement.
pub type WorkspaceRootResolver = Arc<dyn Fn(&WorkspaceId) -> Option<PathBuf> + Send + Sync>;

struct ActiveMediaSession {
    source_path: PathBuf,
    mime_type: String,
    file_size_bytes: u64,
    stream_token: String,
    last_accessed: Instant,
}

#[derive(Default)]
pub struct MediaService {
    workspace_resolver: Option<WorkspaceRootResolver>,
    sessions: Mutex<BTreeMap<MediaSessionId, ActiveMediaSession>>,
    token_index: Mutex<BTreeMap<String, MediaSessionId>>,
    stream_server: OnceLock<MediaStreamServer>,
}

impl MediaService {
    pub fn new(workspace_resolver: Option<WorkspaceRootResolver>) -> Self {
        Self {
            workspace_resolver,
            sessions: Mutex::new(BTreeMap::new()),
            token_index: Mutex::new(BTreeMap::new()),
            stream_server: OnceLock::new(),
        }
    }

    fn resolve_target_path(
        &self,
        workspace_id: Option<&WorkspaceId>,
        raw_path: &str,
    ) -> VibexResult<(PathBuf, String, String)> {
        if let Some(ws_id) = workspace_id {
            let resolver = self.workspace_resolver.as_ref().ok_or_else(|| {
                VibexError::capability(
                    "media_workspace_resolver_missing",
                    "workspace resolution is unavailable on this media service",
                )
            })?;
            let root = resolver(ws_id).ok_or_else(|| {
                VibexError::storage(
                    "workspace_not_found",
                    format!("workspace {} does not exist", ws_id.as_str()),
                )
            })?;
            let fs_service = WorkspaceFileService::new(&root, ws_id.clone())?;
            let resolved = fs_service.resolve_existing_path(ws_id, raw_path)?;
            let normalized = raw_path.replace('\\', "/");
            let title = Path::new(&normalized)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(&normalized)
                .to_string();
            Ok((resolved, normalized, title))
        } else {
            let canonical = std::fs::canonicalize(Path::new(raw_path)).map_err(|err| {
                VibexError::storage(
                    "media_source_not_found",
                    format!("failed to resolve local media file: {err}"),
                )
            })?;
            let normalized = raw_path.replace('\\', "/");
            let title = canonical
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|n| !n.is_empty())
                .unwrap_or(&normalized)
                .to_string();
            Ok((canonical, normalized, title))
        }
    }

    fn ensure_stream_server(self: &Arc<Self>) -> Option<&MediaStreamServer> {
        if let Some(existing) = self.stream_server.get() {
            return Some(existing);
        }
        let handle = tokio::runtime::Handle::try_current().ok()?;
        let server = MediaStreamServer::bind_on_handle(Arc::downgrade(self), &handle).ok()?;
        let _ = self.stream_server.set(server);
        self.stream_server.get()
    }

    fn evict_stale_locked(
        sessions: &mut BTreeMap<MediaSessionId, ActiveMediaSession>,
        token_index: &mut BTreeMap<String, MediaSessionId>,
    ) {
        let now = Instant::now();
        let expired: Vec<MediaSessionId> = sessions
            .iter()
            .filter(|(_, s)| now.duration_since(s.last_accessed) >= MEDIA_IDLE_TIMEOUT)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            if let Some(removed) = sessions.remove(&id) {
                token_index.remove(&removed.stream_token);
            }
        }
        while sessions.len() >= MAX_MEDIA_SESSIONS {
            let oldest = sessions
                .iter()
                .min_by_key(|(_, s)| s.last_accessed)
                .map(|(id, _)| id.clone());
            if let Some(id) = oldest {
                if let Some(removed) = sessions.remove(&id) {
                    token_index.remove(&removed.stream_token);
                }
            } else {
                break;
            }
        }
    }

    pub fn open_session(
        self: &Arc<Self>,
        req: OpenMediaSessionRequest,
    ) -> VibexResult<MediaDocumentSnapshot> {
        let (resolved, display_path, title) =
            self.resolve_target_path(req.workspace_id.as_ref(), &req.path)?;
        let metadata_fs = std::fs::metadata(&resolved).map_err(|err| {
            VibexError::storage(
                "media_stat_failed",
                format!("failed to inspect media file metadata: {err}"),
            )
        })?;
        if !metadata_fs.is_file() {
            return Err(VibexError::validation(
                "media_not_a_file",
                "media path must point to a regular file",
            ));
        }
        let file_size_bytes = metadata_fs.len();
        if file_size_bytes > MAX_MEDIA_SOURCE_BYTES {
            return Err(VibexError::validation(
                "media_source_too_large",
                "media file exceeds 4 GiB streaming safety limit",
            ));
        }
        let format = MediaContainerFormat::from_path(&display_path).ok_or_else(|| {
            VibexError::validation(
                "media_format_unsupported",
                "unsupported media file extension",
            )
        })?;

        let probed = probe_media_file(&resolved, format, file_size_bytes);
        let session_id = MediaSessionId::new();
        let stream_token = format!("mst_{}", Uuid::new_v4().simple());
        let safe_name = sanitize_url_filename(&title, format);
        let gateway_stream_path = format!("/api/v2/media/{stream_token}/{safe_name}");
        let local_stream_url = self
            .ensure_stream_server()
            .map(|srv| srv.url_for(&stream_token, &safe_name));

        {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut tokens = self
                .token_index
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            Self::evict_stale_locked(&mut sessions, &mut tokens);
            tokens.insert(stream_token.clone(), session_id.clone());
            sessions.insert(
                session_id.clone(),
                ActiveMediaSession {
                    source_path: resolved,
                    mime_type: format.mime_type().to_string(),
                    file_size_bytes,
                    stream_token: stream_token.clone(),
                    last_accessed: Instant::now(),
                },
            );
        }

        Ok(MediaDocumentSnapshot {
            session_id,
            workspace_id: req.workspace_id,
            path: display_path,
            title,
            kind: format.media_kind(),
            format,
            mime_type: format.mime_type().to_string(),
            file_size_bytes,
            stream_token,
            local_stream_url,
            gateway_stream_path,
            metadata: probed,
        })
    }

    pub fn read_range(&self, req: ReadMediaRangeRequest) -> VibexResult<MediaRangeChunk> {
        let (source_path, total_size) = {
            let mut sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let session = sessions.get_mut(&req.session_id).ok_or_else(|| {
                VibexError::conflict(
                    "media_session_not_found",
                    format!("media session {} was closed or evicted", req.session_id),
                )
            })?;
            session.last_accessed = Instant::now();
            (session.source_path.clone(), session.file_size_bytes)
        };

        if req.offset >= total_size {
            return Ok(MediaRangeChunk {
                session_id: req.session_id,
                offset: req.offset.min(total_size),
                total_size,
                data_base64: String::new(),
                eof: true,
            });
        }

        let want = (req.length as usize)
            .clamp(1, MAX_MEDIA_RANGE_CHUNK_BYTES)
            .min((total_size - req.offset) as usize);
        let mut file = File::open(&source_path).map_err(|err| {
            VibexError::storage(
                "media_open_failed",
                format!("failed to open media file for range read: {err}"),
            )
        })?;
        file.seek(SeekFrom::Start(req.offset)).map_err(|err| {
            VibexError::storage("media_seek_failed", format!("seek failed: {err}"))
        })?;

        let mut buf = vec![0u8; want];
        let mut filled = 0usize;
        while filled < want {
            let n = file.read(&mut buf[filled..]).map_err(|err| {
                VibexError::storage("media_read_failed", format!("range read failed: {err}"))
            })?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        buf.truncate(filled);
        let eof = req.offset.saturating_add(filled as u64) >= total_size;
        let encoded = base64::engine::general_purpose::STANDARD.encode(&buf);

        Ok(MediaRangeChunk {
            session_id: req.session_id,
            offset: req.offset,
            total_size,
            data_base64: encoded,
            eof,
        })
    }

    pub fn resolve_stream_target(&self, token: &str) -> Option<ResolvedStreamTarget> {
        let session_id = {
            let tokens = self
                .token_index
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            tokens.get(token).cloned()?
        };
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let session = sessions.get_mut(&session_id)?;
        if session.stream_token != token {
            return None;
        }
        session.last_accessed = Instant::now();
        Some(ResolvedStreamTarget {
            path: session.source_path.clone(),
            mime_type: session.mime_type.clone(),
            total_size: session.file_size_bytes,
        })
    }

    pub fn close_session(&self, session_id: &MediaSessionId) {
        let mut sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut tokens = self
            .token_index
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(removed) = sessions.remove(session_id) {
            tokens.remove(&removed.stream_token);
        }
    }

    pub async fn open_session_async(
        self: &Arc<Self>,
        req: OpenMediaSessionRequest,
    ) -> VibexResult<MediaDocumentSnapshot> {
        // Ensure loopback server binds on the Tokio runtime thread first.
        let _ = self.ensure_stream_server();
        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || this.open_session(req))
            .await
            .map_err(|err| VibexError::process("media_worker_join", err.to_string()))?
    }

    pub async fn read_range_async(
        self: &Arc<Self>,
        req: ReadMediaRangeRequest,
    ) -> VibexResult<MediaRangeChunk> {
        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || this.read_range(req))
            .await
            .map_err(|err| VibexError::process("media_worker_join", err.to_string()))?
    }

    pub async fn close_session_async(self: &Arc<Self>, session_id: MediaSessionId) {
        let this = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || this.close_session(&session_id)).await;
    }

    pub async fn dispatch_remote_action(
        self: &Arc<Self>,
        action: RemoteMediaAction,
    ) -> VibexResult<serde_json::Value> {
        match action {
            RemoteMediaAction::OpenSession(req) => {
                let snap = self.open_session_async(req).await?;
                serde_json::to_value(snap)
                    .map_err(|err| VibexError::process("media_serialize_snapshot", err.to_string()))
            }
            RemoteMediaAction::ReadRange(req) => {
                let chunk = self.read_range_async(req).await?;
                serde_json::to_value(chunk)
                    .map_err(|err| VibexError::process("media_serialize_chunk", err.to_string()))
            }
            RemoteMediaAction::CloseSession(req) => {
                self.close_session_async(req.session_id).await;
                Ok(serde_json::json!({ "closed": true }))
            }
        }
    }
}

fn sanitize_url_filename(title: &str, format: MediaContainerFormat) -> String {
    let ext = match format {
        MediaContainerFormat::Mp4 => "mp4",
        MediaContainerFormat::Mov => "mov",
        MediaContainerFormat::M4v => "m4v",
        MediaContainerFormat::Webm => "webm",
        MediaContainerFormat::Mkv => "mkv",
        MediaContainerFormat::Avi => "avi",
        MediaContainerFormat::Mp3 => "mp3",
        MediaContainerFormat::Wav => "wav",
        MediaContainerFormat::Flac => "flac",
        MediaContainerFormat::M4a => "m4a",
        MediaContainerFormat::Aac => "aac",
        MediaContainerFormat::Ogg => "ogg",
        MediaContainerFormat::Opus => "opus",
    };
    let stem = Path::new(title)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("media");
    let clean: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(48)
        .collect();
    let clean = if clean.is_empty() {
        "media".to_string()
    } else {
        clean
    };
    format!("{clean}.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::tempdir;

    fn write_test_wav(path: &Path, sample_rate: u32, duration_secs: u32) {
        let num_samples = sample_rate * duration_secs;
        let data_bytes = num_samples * 2; // 16-bit mono PCM
        let mut f = File::create(path).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        f.write_all(&1u16.to_le_bytes()).unwrap(); // mono
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&(sample_rate * 2).to_le_bytes()).unwrap();
        f.write_all(&2u16.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_bytes.to_le_bytes()).unwrap();
        for i in 0..num_samples {
            let t = i as f32 / sample_rate as f32;
            let sample = ((t * 440.0 * std::f32::consts::TAU).sin() * 16000.0) as i16;
            f.write_all(&sample.to_le_bytes()).unwrap();
        }
        f.flush().unwrap();
    }

    #[tokio::test]
    async fn wav_probe_http_206_range_and_token_revocation_work() {
        let dir = tempdir().unwrap();
        let ws_id = WorkspaceId::new();
        let wav_path = dir.path().join("tone.wav");
        write_test_wav(&wav_path, 8000, 2);

        let root = dir.path().to_path_buf();
        let expected_ws = ws_id.clone();
        let svc = Arc::new(MediaService::new(Some(Arc::new(move |id| {
            (id == &expected_ws).then(|| root.clone())
        }))));

        let snap = svc
            .open_session_async(OpenMediaSessionRequest {
                workspace_id: Some(ws_id),
                path: "tone.wav".to_string(),
            })
            .await
            .unwrap();
        assert_eq!(snap.format, MediaContainerFormat::Wav);
        assert_eq!(snap.metadata.sample_rate_hz, Some(8000));
        assert_eq!(snap.metadata.channels, Some(1));
        assert!((snap.metadata.duration_secs.unwrap_or(0.0) - 2.0).abs() < 0.05);
        assert_eq!(snap.metadata.waveform_peaks.len(), 64);

        let url = snap
            .local_stream_url
            .clone()
            .expect("loopback HTTP 206 URL should bind");
        let client = reqwest::Client::new();

        // 1. Partial Content 206 range request
        let resp = client
            .get(&url)
            .header("Range", "bytes=0-11")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            resp.headers()
                .get("accept-ranges")
                .and_then(|v| v.to_str().ok()),
            Some("bytes")
        );
        assert!(
            resp.headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("bytes 0-11/"))
        );
        let body = resp.bytes().await.unwrap();
        assert_eq!(&body[0..4], b"RIFF");
        assert_eq!(&body[8..12], b"WAVE");

        // 2. Out-of-bounds range returns 416
        let oob = client
            .get(&url)
            .header("Range", "bytes=9999999-10000000")
            .send()
            .await
            .unwrap();
        assert_eq!(oob.status(), reqwest::StatusCode::RANGE_NOT_SATISFIABLE);

        // 3. Remote v2 read_range chunk
        let chunk = svc
            .read_range_async(ReadMediaRangeRequest {
                session_id: snap.session_id.clone(),
                offset: 0,
                length: 12,
            })
            .await
            .unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&chunk.data_base64)
            .unwrap();
        assert_eq!(&decoded[0..4], b"RIFF");

        // 4. Closing session immediately revokes stream token -> 404
        svc.close_session_async(snap.session_id).await;
        let revoked = client.get(&url).send().await.unwrap();
        assert_eq!(revoked.status(), reqwest::StatusCode::NOT_FOUND);
    }
}
