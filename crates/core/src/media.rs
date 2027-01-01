//! Authoritative native media workbench DTOs (`.mp4`, `.mov`, `.m4v`, `.webm`,
//! `.mkv`, `.avi`, `.mp3`, `.wav`, `.flac`, `.m4a`, `.aac`, `.ogg`, `.opus`)
//! shared between `crates/media-engine`, `DesktopRuntime`, Remote Protocol v2,
//! `vibex-backend`, `vibex-media-ui`, Desktop, and Mobile clients.

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{RemoteAuthProof, WorkspaceId};

pub const MAX_MEDIA_SESSIONS: usize = 16;
pub const MEDIA_SESSION_IDLE_TIMEOUT_SECS: u64 = 600;
pub const MAX_MEDIA_SOURCE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const MAX_MEDIA_RANGE_CHUNK_BYTES: usize = 512 * 1024;
pub const MEDIA_WAVEFORM_BARS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MediaSessionId(pub String);

impl MediaSessionId {
    pub fn new() -> Self {
        Self(format!("med_{}", Uuid::new_v4().simple()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for MediaSessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for MediaSessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Video,
    Audio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaContainerFormat {
    Mp4,
    Mov,
    M4v,
    Webm,
    Mkv,
    Avi,
    Mp3,
    Wav,
    Flac,
    M4a,
    Aac,
    Ogg,
    Opus,
}

impl MediaContainerFormat {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Mov => "MOV",
            Self::M4v => "M4V",
            Self::Webm => "WebM",
            Self::Mkv => "MKV",
            Self::Avi => "AVI",
            Self::Mp3 => "MP3",
            Self::Wav => "WAV",
            Self::Flac => "FLAC",
            Self::M4a => "M4A",
            Self::Aac => "AAC",
            Self::Ogg => "OGG",
            Self::Opus => "Opus",
        }
    }

    pub const fn mime_type(self) -> &'static str {
        match self {
            Self::Mp4 => "video/mp4",
            Self::Mov => "video/quicktime",
            Self::M4v => "video/x-m4v",
            Self::Webm => "video/webm",
            Self::Mkv => "video/x-matroska",
            Self::Avi => "video/x-msvideo",
            Self::Mp3 => "audio/mpeg",
            Self::Wav => "audio/wav",
            Self::Flac => "audio/flac",
            Self::M4a => "audio/mp4",
            Self::Aac => "audio/aac",
            Self::Ogg => "audio/ogg",
            Self::Opus => "audio/opus",
        }
    }

    pub const fn media_kind(self) -> MediaKind {
        match self {
            Self::Mp4 | Self::Mov | Self::M4v | Self::Webm | Self::Mkv | Self::Avi => {
                MediaKind::Video
            }
            Self::Mp3 | Self::Wav | Self::Flac | Self::M4a | Self::Aac | Self::Ogg | Self::Opus => {
                MediaKind::Audio
            }
        }
    }

    pub fn from_path(path: &str) -> Option<Self> {
        let ext = std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)?;
        match ext.as_str() {
            "mp4" => Some(Self::Mp4),
            "mov" => Some(Self::Mov),
            "m4v" => Some(Self::M4v),
            "webm" => Some(Self::Webm),
            "mkv" => Some(Self::Mkv),
            "avi" => Some(Self::Avi),
            "mp3" => Some(Self::Mp3),
            "wav" => Some(Self::Wav),
            "flac" => Some(Self::Flac),
            "m4a" => Some(Self::M4a),
            "aac" => Some(Self::Aac),
            "ogg" => Some(Self::Ogg),
            "opus" => Some(Self::Opus),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaMetadataProbe {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_secs: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate_hz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    /// Normalized `0..=100` amplitude peaks (up to 64 bars) for audio stage rendering.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waveform_peaks: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDocumentSnapshot {
    pub session_id: MediaSessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    pub path: String,
    pub title: String,
    pub kind: MediaKind,
    pub format: MediaContainerFormat,
    pub mime_type: String,
    pub file_size_bytes: u64,
    /// Unguessable capability token (`mst_<uuid>`) revoked immediately when session closes.
    pub stream_token: String,
    /// Loopback HTTP `206 Partial Content` URL when served on local `DesktopRuntime`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_stream_url: Option<String>,
    /// Relative HTTP `206 Partial Content` path on `RemoteGateway` (`/api/v2/media/<token>/<name>`).
    pub gateway_stream_path: String,
    pub metadata: MediaMetadataProbe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenMediaSessionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadMediaRangeRequest {
    pub session_id: MediaSessionId,
    pub offset: u64,
    pub length: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaRangeChunk {
    pub session_id: MediaSessionId,
    pub offset: u64,
    pub total_size: u64,
    pub data_base64: String,
    pub eof: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseMediaSessionRequest {
    pub session_id: MediaSessionId,
}

/// Typed Remote Protocol v2 media operations routed over `RemoteWorkbenchRequest::MediaRpc`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", content = "payload", rename_all = "snake_case")]
pub enum RemoteMediaAction {
    OpenSession(OpenMediaSessionRequest),
    ReadRange(ReadMediaRangeRequest),
    CloseSession(CloseMediaSessionRequest),
}

impl RemoteMediaAction {
    pub const fn is_read_only(&self) -> bool {
        true
    }

    pub const fn label(&self) -> &'static str {
        match self {
            Self::OpenSession(_) => "open_session",
            Self::ReadRange(_) => "read_range",
            Self::CloseSession(_) => "close_session",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMediaRpcRequest {
    pub auth: RemoteAuthProof,
    pub action: RemoteMediaAction,
}

impl fmt::Debug for RemoteMediaRpcRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteMediaRpcRequest")
            .field("auth", &"<redacted>")
            .field("action", &self.action.label())
            .finish()
    }
}

/// Formats seconds as `MM:SS` (or `HH:MM:SS` for >= 1 hour).
pub fn format_media_timestamp(seconds: f64) -> String {
    let clamped = if seconds.is_finite() && seconds > 0.0 {
        seconds.floor() as u64
    } else {
        0
    };
    let hours = clamped / 3600;
    let mins = (clamped % 3600) / 60;
    let secs = clamped % 60;
    if hours > 0 {
        format!("{hours:02}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// Formats a unified Vibex AI context anchor for media playback timestamps.
/// Example: `@repro.mp4#t=01:18` or `@repro.mp4#t=01:18-01:25`.
pub fn format_media_context_anchor(path: &str, start_secs: f64, end_secs: Option<f64>) -> String {
    let clean = path.trim().trim_start_matches('@');
    let start = format_media_timestamp(start_secs);
    match end_secs {
        Some(end) if end.is_finite() && end > start_secs + 0.5 => {
            format!("@{clean}#t={start}-{}", format_media_timestamp(end))
        }
        _ => format!("@{clean}#t={start}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_format_and_timestamp_anchors_match_spec() {
        assert_eq!(
            MediaContainerFormat::from_path("demo/repro.MP4"),
            Some(MediaContainerFormat::Mp4)
        );
        assert_eq!(
            MediaContainerFormat::from_path("voice/clip.opus"),
            Some(MediaContainerFormat::Opus)
        );
        assert_eq!(MediaContainerFormat::Opus.media_kind(), MediaKind::Audio);
        assert_eq!(MediaContainerFormat::M4v.media_kind(), MediaKind::Video);
        assert_eq!(format_media_timestamp(78.4), "01:18");
        assert_eq!(format_media_timestamp(3665.0), "01:01:05");
        assert_eq!(
            format_media_context_anchor("repro.mp4", 78.0, Some(85.0)),
            "@repro.mp4#t=01:18-01:25"
        );
        assert_eq!(
            format_media_context_anchor("voice.wav", 12.2, None),
            "@voice.wav#t=00:12"
        );
    }
}
