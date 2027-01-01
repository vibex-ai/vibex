//! Typed zero-copy bridge (`NshBridge`) and pure view-model snapshots for
//! `vibex-media-ui` (Route B cross-platform video & audio workbench).

use std::sync::Arc;

use vibex_core::{MediaDocumentSnapshot, format_media_context_anchor, format_media_timestamp};
use vibex_nsh_ui::{NshLocale, NshThemePalette, NshUiAppearance};

pub use vibex_nsh_ui::PtrEqArc;

pub const NATIVE_MEDIA_COMPONENT_NAME: &str = "vibex-media-video";
pub const PLAYBACK_SPEEDS: &[f32] = &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

/// Selects which native playback primitive is mounted inside the persistent stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaHostKind {
    /// Desktop GPUI: mounts `nsh_core::element::native("vibex-media-video")`
    /// (`AVFoundation` zero-copy `CVPixelBuffer` on macOS, `IMFMediaEngine` on
    /// Windows, dynamic `libgstreamer` on Linux).
    #[default]
    DesktopNative,
    /// Native Mobile (iOS / Android): mounts `nsh_core::element::video(url)`
    /// backed by UIKit `AVPlayer` / Android `MediaPlayer`.
    MobileVideo,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MediaContentPhase {
    #[default]
    Loading,
    Ready,
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaTimestampNote {
    pub id: u64,
    pub start_secs: f64,
    pub end_secs: Option<f64>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaUiSnapshot {
    pub revision: u64,
    pub locale: NshLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<NshThemePalette>,
    pub appearance: NshUiAppearance,
    pub compact_mode: bool,
    pub host_kind: MediaHostKind,
    pub phase: MediaContentPhase,
    pub display_title: String,
    pub relative_path: Option<String>,
    pub system_open_available: bool,
    pub notice: Option<String>,
    pub document: Option<PtrEqArc<MediaDocumentSnapshot>>,
    /// Local file URI or authenticated HTTP `206 Partial Content` URL fed to the player.
    pub playback_url: Option<String>,
    pub notes_open: bool,
    pub notes: Vec<MediaTimestampNote>,
}

impl Default for MediaUiSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            locale: NshLocale::En,
            dark_mode: false,
            theme_palette: None,
            appearance: NshUiAppearance::default(),
            compact_mode: false,
            host_kind: MediaHostKind::DesktopNative,
            phase: MediaContentPhase::Loading,
            display_title: String::new(),
            relative_path: None,
            system_open_available: false,
            notice: None,
            document: None,
            playback_url: None,
            notes_open: false,
            notes: Vec::new(),
        }
    }
}

impl MediaUiSnapshot {
    pub fn format_quote_at(&self, start_secs: f64, end_secs: Option<f64>) -> Option<String> {
        let path = self
            .relative_path
            .as_deref()
            .or_else(|| self.document.as_ref().map(|d| d.path.as_str()))?;
        Some(format_media_context_anchor(path, start_secs, end_secs))
    }

    pub fn format_notes_for_chat(&self) -> Option<String> {
        if self.notes.is_empty() {
            return None;
        }
        let path = self
            .relative_path
            .as_deref()
            .or_else(|| self.document.as_ref().map(|d| d.path.as_str()))?;
        let mut lines = Vec::with_capacity(self.notes.len());
        for note in &self.notes {
            let anchor = format_media_context_anchor(path, note.start_secs, note.end_secs);
            if note.text.trim().is_empty() {
                lines.push(format!("- {anchor}"));
            } else {
                lines.push(format!("- {anchor} {}", note.text.trim()));
            }
        }
        Some(lines.join("\n"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum MediaUiCommand {
    QuoteTimestamp {
        start_secs: f64,
        end_secs: Option<f64>,
    },
    DispatchNotesToChat,
    ToggleNotes,
    AddNote {
        start_secs: f64,
        text: String,
    },
    RemoveNote {
        id: u64,
    },
    OpenInSystemApp,
    Reload,
    DismissNotice,
}

pub type MediaBridge = vibex_nsh_ui::NshBridge<Arc<MediaUiSnapshot>, MediaUiCommand>;

pub fn next_playback_speed(current: f32) -> f32 {
    let idx = PLAYBACK_SPEEDS
        .iter()
        .position(|&s| (s - current).abs() < 0.05)
        .unwrap_or(2);
    PLAYBACK_SPEEDS[(idx + 1) % PLAYBACK_SPEEDS.len()]
}

pub fn format_speed_label(rate: f32) -> String {
    if (rate.fract()).abs() < 0.01 {
        format!("{:.0}x", rate)
    } else {
        format!("{rate:.2}x").trim_end_matches('0').to_string()
    }
}

pub fn format_timecode_pair(current: f64, duration: f64) -> String {
    format!(
        "{} / {}",
        format_media_timestamp(current),
        format_media_timestamp(duration)
    )
}

pub fn format_human_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}
