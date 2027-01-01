//! Typed zero-copy bridge (`NshBridge`) and pure view-model snapshots for
//! `vibex-archive-ui`.

use std::sync::Arc;

use vibex_core::{ArchiveDocumentSnapshot, ArchiveEntryPreview, format_archive_context_anchor};
use vibex_nsh_ui::{NshLocale, NshThemePalette, NshUiAppearance};

pub use vibex_nsh_ui::PtrEqArc;

pub const ARCHIVE_MIN_ZOOM: u16 = 75;
pub const ARCHIVE_MAX_ZOOM: u16 = 175;
pub const ARCHIVE_ZOOM_STEP: u16 = 15;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ArchiveContentPhase {
    #[default]
    Loading,
    Ready,
    Error {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveUiSnapshot {
    pub revision: u64,
    pub locale: NshLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<NshThemePalette>,
    pub appearance: NshUiAppearance,
    pub compact_mode: bool,
    pub phase: ArchiveContentPhase,
    pub sidebar_open: bool,
    pub display_title: String,
    pub relative_path: Option<String>,
    pub system_open_available: bool,
    pub busy: bool,
    pub extracting: bool,
    pub notice: Option<String>,
    pub zoom_percent: u16,
    pub filter_query: String,
    pub document: Option<PtrEqArc<ArchiveDocumentSnapshot>>,
    pub selected_entry_path: Option<String>,
    pub entry_loading: bool,
    pub entry_error: Option<String>,
    pub entry_preview: Option<PtrEqArc<ArchiveEntryPreview>>,
}

impl Default for ArchiveUiSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            locale: NshLocale::En,
            dark_mode: false,
            theme_palette: None,
            appearance: NshUiAppearance::default(),
            compact_mode: false,
            phase: ArchiveContentPhase::Loading,
            sidebar_open: true,
            display_title: String::new(),
            relative_path: None,
            system_open_available: false,
            busy: true,
            extracting: false,
            notice: None,
            zoom_percent: 100,
            filter_query: String::new(),
            document: None,
            selected_entry_path: None,
            entry_loading: false,
            entry_error: None,
            entry_preview: None,
        }
    }
}

impl ArchiveUiSnapshot {
    pub fn format_quote_anchor(&self) -> Option<String> {
        let doc = self.document.as_ref()?;
        let path = self.relative_path.as_deref().unwrap_or(&doc.path);
        Some(format_archive_context_anchor(
            path,
            self.selected_entry_path.as_deref(),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveUiCommand {
    ToggleSidebar,
    SetFilter(String),
    SelectEntry(String),
    ExtractAll,
    ExtractSelected,
    QuoteSelection,
    SetZoom(u16),
    OpenInSystemApp,
    Reload,
    DismissNotice,
}

pub type ArchiveBridge = vibex_nsh_ui::NshBridge<Arc<ArchiveUiSnapshot>, ArchiveUiCommand>;

pub fn clamp_archive_zoom(zoom: u16) -> u16 {
    zoom.clamp(ARCHIVE_MIN_ZOOM, ARCHIVE_MAX_ZOOM)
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
