//! Zero-copy typed bidirectional bridge between any host (GPUI desktop,
//! native mobile, or headless tests) and `OfficeWorkbenchRoot`.

use std::ops::Deref;
use std::sync::Arc;

use base64::Engine as _;
use nsh_core::{
    element::ImageSrc,
    geometry::{Points, Size, px},
};
use vibex_core::{
    OfficeCellValueKind, OfficeCreateKind, OfficeDocumentSnapshot, OfficeEditOperation,
    OfficeEditRefusal, OfficeEngineFamily, OfficeExportFormat, OfficeGitDiffSummary, OfficeHitBox,
    OfficeMetafilePayload, OfficeOutlinePage, OfficeProposalDecision, OfficeProposalDiffRender,
    OfficeProposalId, OfficeRenderedImage, OfficeSearchPage, OfficeSelectionStats,
    OfficeSheetViewport,
};
use vibex_nsh_ui::{NshLocale, NshThemePalette, NshUiAppearance};

/// Reserved optional desktop-only `NativeComponent` slot identifier for a
/// future direct-GPU 60fps canvas mode (Phase 4+ escape hatch).
pub const OFFICE_FAST_CANVAS_COMPONENT: &str = "vibex-office-fast-canvas";

/// Pointer-equality `Arc<T>` wrapper so `OfficeBridge::push_snapshot_if_changed`
/// compares multi-megabyte rendered page PNGs, sheet viewports, and outline
/// pages in O(1) without deep byte scanning.
#[derive(Debug)]
pub struct PtrEqArc<T: ?Sized>(pub Arc<T>);

impl<T: ?Sized> PtrEqArc<T> {
    pub fn from_arc(inner: Arc<T>) -> Self {
        Self(inner)
    }
}

impl<T> PtrEqArc<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(value))
    }
}

impl<T: ?Sized> Clone for PtrEqArc<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: ?Sized> PartialEq for PtrEqArc<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T: ?Sized> Eq for PtrEqArc<T> {}

impl<T: ?Sized> Deref for PtrEqArc<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Top-level surface host mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OfficeSurfaceMode {
    /// Spatial document workbench (`Read` · `Review` · `Edit`).
    #[default]
    Workbench,
    /// Two-tab Git Changes diff surface (`Semantic changes` | `Visual compare`).
    GitDiff,
}

/// Center 3-mode workflow selector (`阅读` · `审阅` · `编辑`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OfficeInteractionMode {
    /// Distraction-free reading, copying, filtering, and presentation playback.
    Read,
    /// Unified review workflow combining AI lossless proposals and anchored notes.
    Review,
    /// Direct in-place editing, formatting, and element authoring.
    #[default]
    Edit,
}

/// DOCX canvas presentation mode (`阅读流` vs `A4 纸张`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OfficeDocxViewLayout {
    /// Theme-adaptive centered rich reading & editing column.
    #[default]
    AdaptiveFlow,
    /// Paginated print-fidelity rasterized paper sheets.
    PrintPages,
}

/// PPTX canvas presentation mode (`单页画布` / `分镜墙` / `放映`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OfficePptxViewLayout {
    #[default]
    SingleSlide,
    SlideWall,
    Presentation,
}

/// Filter inside the Review floating island & Review bottom capsule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OfficeReviewFilter {
    #[default]
    All,
    Proposals,
    Notes,
}

/// User-authored anchored review note staged for OOXML persistence or batch
/// dispatch to the active Project/Bot conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeReviewNote {
    pub id: u32,
    pub anchor: String,
    pub target_label: String,
    pub text: String,
    pub page_or_slide: Option<usize>,
    pub sheet_index: Option<usize>,
}

/// Active tab inside [`OfficeSurfaceMode::GitDiff`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OfficeGitDiffTab {
    #[default]
    Semantic,
    Visual,
}

/// Backdrop mode for standalone `.emf` / `.wmf` vector metafile inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OfficeMetafileBackdrop {
    #[default]
    Checkerboard,
    Light,
    Dark,
}

/// High-level lifecycle state of the Office surface.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OfficeContentPhase {
    #[default]
    Empty,
    Loading,
    Ready,
    Error {
        code: String,
        message: String,
    },
    Closed,
}

/// Pre-packaged rendered page, slide, or chart PNG ready for O(1) NSH mounting.
#[derive(Debug, Clone)]
pub struct OfficeRenderedPageEntry {
    pub index: usize,
    pub target_key: String,
    pub width_px: u32,
    pub height_px: u32,
    pub page_width_pt: f32,
    pub page_height_pt: f32,
    pub image_src: ImageSrc,
    pub interactive_boxes: Vec<OfficeHitBox>,
}

impl OfficeRenderedPageEntry {
    pub fn from_rendered(index: usize, rendered: &OfficeRenderedImage) -> Self {
        let encoded = base64::engine::general_purpose::STANDARD.encode(&rendered.png_bytes);
        let uri = format!("data:image/png;base64,{encoded}");
        let layout_w = if rendered.page_width_pt > 1.0 {
            rendered.page_width_pt
        } else {
            rendered.width_px.max(1) as f32
        };
        let layout_h = if rendered.page_height_pt > 1.0 {
            rendered.page_height_pt
        } else {
            rendered.height_px.max(1) as f32
        };
        let image_src = ImageSrc::from(uri).size(Size {
            width: Points(layout_w),
            height: Points(layout_h),
        });
        Self {
            index,
            target_key: rendered.target_key.clone(),
            width_px: rendered.width_px,
            height_px: rendered.height_px,
            page_width_pt: layout_w,
            page_height_pt: layout_h,
            image_src,
            interactive_boxes: rendered.interactive_boxes.clone(),
        }
    }
}

/// Pre-packaged before/after visual diff pair for a selected staged proposal.
#[derive(Debug, Clone)]
pub struct OfficePreparedProposalDiff {
    pub proposal_id: OfficeProposalId,
    pub target_key: String,
    pub before_page: Option<OfficeRenderedPageEntry>,
    pub after_page: Option<OfficeRenderedPageEntry>,
}

impl OfficePreparedProposalDiff {
    pub fn from_render(diff: &OfficeProposalDiffRender) -> Self {
        Self {
            proposal_id: diff.proposal_id.clone(),
            target_key: diff.target_key.clone(),
            before_page: diff
                .before_png
                .as_ref()
                .map(|img| OfficeRenderedPageEntry::from_rendered(0, img)),
            after_page: diff
                .after_png
                .as_ref()
                .map(|img| OfficeRenderedPageEntry::from_rendered(0, img)),
        }
    }
}

/// Pre-packaged sanitized SVG markup for `.emf` / `.wmf` metafiles.
#[derive(Debug, Clone)]
pub struct OfficePreparedMetafile {
    pub width_px: u32,
    pub height_px: u32,
    pub omitted_records: u64,
    pub svg_src: ImageSrc,
}

impl OfficePreparedMetafile {
    pub fn from_payload(payload: &OfficeMetafilePayload) -> Self {
        let markup = String::from_utf8_lossy(&payload.svg_bytes);
        let svg_src = ImageSrc::svg_markup(&markup).size(Size {
            width: px(payload.width_px.max(1) as f32),
            height: px(payload.height_px.max(1) as f32),
        });
        Self {
            width_px: payload.width_px,
            height_px: payload.height_px,
            omitted_records: payload.omitted_records,
            svg_src,
        }
    }
}

/// Active selection target inside DOCX, XLSX, PPTX, or Metafile stages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeActiveSelection {
    pub anchor: String,
    pub label: String,
    pub formula_or_raw: Option<String>,
    pub editable: bool,
}

/// Immutable O(1)-clonable state snapshot projected from the host into NSH.
#[derive(Debug, Clone, PartialEq)]
pub struct OfficeUiSnapshot {
    pub revision: u64,
    pub locale: NshLocale,
    pub dark_mode: bool,
    pub theme_palette: Option<NshThemePalette>,
    pub appearance: NshUiAppearance,
    pub compact_mode: bool,
    pub mode: OfficeSurfaceMode,
    pub interaction_mode: OfficeInteractionMode,
    pub docx_layout: OfficeDocxViewLayout,
    pub pptx_layout: OfficePptxViewLayout,
    pub review_filter: OfficeReviewFilter,
    pub phase: OfficeContentPhase,

    pub display_title: String,
    pub relative_path: Option<String>,
    pub system_open_available: bool,

    pub document: Option<PtrEqArc<OfficeDocumentSnapshot>>,
    pub outline: Option<PtrEqArc<OfficeOutlinePage>>,
    pub rendered_pages: PtrEqArc<[OfficeRenderedPageEntry]>,
    pub xlsx_viewport: Option<PtrEqArc<OfficeSheetViewport>>,
    pub metafile: Option<PtrEqArc<OfficePreparedMetafile>>,
    pub search_results: Option<PtrEqArc<OfficeSearchPage>>,
    pub active_proposal_diff: Option<PtrEqArc<OfficePreparedProposalDiff>>,
    pub git_diff: Option<PtrEqArc<OfficeGitDiffSummary>>,
    pub git_base_pages: PtrEqArc<[OfficeRenderedPageEntry]>,
    pub review_notes: PtrEqArc<[OfficeReviewNote]>,

    pub active_page_or_slide: usize,
    pub active_sheet_index: usize,
    pub zoom_percent: u16,
    pub navigator_open: bool,
    pub review_drawer_open: bool,
    pub speaker_notes_open: bool,
    pub form_fill_highlight: bool,
    pub auto_filter_enabled: bool,
    pub find_open: bool,
    pub search_query: String,
    pub active_search_hit: usize,
    pub metafile_backdrop: OfficeMetafileBackdrop,
    pub git_diff_tab: OfficeGitDiffTab,

    pub selection: Option<OfficeActiveSelection>,
    pub reveal_request: Option<(u64, String)>,
    pub h_scroll_request: Option<(u64, f32)>,
    pub selected_proposal_id: Option<OfficeProposalId>,
    pub external_disk_conflict: bool,
    pub edit_refusal: Option<OfficeEditRefusal>,
    pub status_notice: Option<String>,
    pub autosave_enabled: bool,
    pub busy: bool,
}

impl Default for OfficeUiSnapshot {
    fn default() -> Self {
        Self {
            revision: 0,
            locale: NshLocale::En,
            dark_mode: true,
            theme_palette: None,
            appearance: NshUiAppearance::default(),
            compact_mode: false,
            mode: OfficeSurfaceMode::Workbench,
            interaction_mode: OfficeInteractionMode::Edit,
            docx_layout: OfficeDocxViewLayout::AdaptiveFlow,
            pptx_layout: OfficePptxViewLayout::SingleSlide,
            review_filter: OfficeReviewFilter::All,
            phase: OfficeContentPhase::Empty,
            display_title: String::new(),
            relative_path: None,
            system_open_available: false,
            document: None,
            outline: None,
            rendered_pages: PtrEqArc::from_arc(Arc::from([])),
            xlsx_viewport: None,
            metafile: None,
            search_results: None,
            active_proposal_diff: None,
            git_diff: None,
            git_base_pages: PtrEqArc::from_arc(Arc::from([])),
            review_notes: PtrEqArc::from_arc(Arc::from([])),
            active_page_or_slide: 0,
            active_sheet_index: 0,
            zoom_percent: 100,
            navigator_open: true,
            review_drawer_open: false,
            speaker_notes_open: false,
            form_fill_highlight: false,
            auto_filter_enabled: false,
            find_open: false,
            search_query: String::new(),
            active_search_hit: 0,
            metafile_backdrop: OfficeMetafileBackdrop::Checkerboard,
            git_diff_tab: OfficeGitDiffTab::Semantic,
            selection: None,
            reveal_request: None,
            h_scroll_request: None,
            selected_proposal_id: None,
            external_disk_conflict: false,
            edit_refusal: None,
            status_notice: None,
            autosave_enabled: false,
            busy: false,
        }
    }
}

impl OfficeUiSnapshot {
    /// Effective interaction mode after enforcing read-only access constraints.
    pub fn effective_interaction_mode(&self) -> OfficeInteractionMode {
        let Some(doc) = self.document.as_ref() else {
            return self.interaction_mode;
        };
        if self.interaction_mode == OfficeInteractionMode::Edit
            && !doc.access_mode.allows_in_place_save()
        {
            OfficeInteractionMode::Read
        } else {
            self.interaction_mode
        }
    }

    pub fn pending_proposal_count(&self) -> usize {
        self.document
            .as_ref()
            .map(|doc| {
                doc.proposals
                    .iter()
                    .filter(|p| p.status == vibex_core::OfficeProposalStatus::Pending)
                    .count()
            })
            .unwrap_or(0)
    }

    pub fn total_review_item_count(&self) -> usize {
        self.pending_proposal_count() + self.review_notes.len()
    }

    pub fn anchor_has_pending_proposal(&self, anchor: &str) -> bool {
        let Some(doc) = self.document.as_ref() else {
            return false;
        };
        doc.proposals.iter().any(|p| {
            p.status == vibex_core::OfficeProposalStatus::Pending
                && p.hunks.iter().any(|h| anchors_overlap(&h.anchor, anchor))
        })
    }

    pub fn review_note_number_for_anchor(&self, anchor: &str) -> Option<usize> {
        self.review_notes
            .iter()
            .position(|n| anchors_overlap(&n.anchor, anchor))
            .map(|idx| idx + 1)
    }

    /// Formats a clean, human-readable location scope label for AI prompts and
    /// review notes without exposing raw internal OPC/engine anchor IDs.
    pub fn human_selection_scope(&self) -> String {
        let locale = self.locale;
        let Some(doc) = self.document.as_ref() else {
            return self.display_title.clone();
        };
        if let Some(sel) = self.selection.as_ref() {
            let clean = clean_human_label(&sel.label, &sel.anchor, locale);
            match doc.engine {
                OfficeEngineFamily::Pptx => locale.tr_fmt(
                    "Slide {n} · {item}",
                    "第 {n} 页 · {item}",
                    "第 {n} 頁 · {item}",
                    &[
                        ("n", format!("{:02}", self.active_page_or_slide + 1)),
                        ("item", clean),
                    ],
                ),
                OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => {
                    let sheet_name = self
                        .xlsx_viewport
                        .as_ref()
                        .map(|v| v.sheet_name.clone())
                        .unwrap_or_else(|| format!("Sheet {}", self.active_sheet_index + 1));
                    let coord = sel
                        .anchor
                        .rsplit_once('!')
                        .map(|(_, c)| c)
                        .unwrap_or(&sel.anchor);
                    format!("{sheet_name} · {coord}")
                }
                OfficeEngineFamily::Docx => clean,
                _ => clean,
            }
        } else {
            match doc.engine {
                OfficeEngineFamily::Pptx => locale.tr_fmt(
                    "Slide {n}",
                    "第 {n} 页幻灯片",
                    "第 {n} 頁投影片",
                    &[("n", format!("{:02}", self.active_page_or_slide + 1))],
                ),
                OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => self
                    .xlsx_viewport
                    .as_ref()
                    .map(|v| v.sheet_name.clone())
                    .unwrap_or_else(|| self.display_title.clone()),
                _ => {
                    if !self.display_title.is_empty() {
                        self.display_title.clone()
                    } else {
                        locale
                            .tr("Whole document", "整篇文档", "整篇文件")
                            .to_owned()
                    }
                }
            }
        }
    }
}

fn anchors_overlap(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b)
            .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('!'))
        || b.strip_prefix(a)
            .is_some_and(|rest| rest.starts_with('/') || rest.starts_with('!'))
}

pub fn clean_human_label(raw_label: &str, anchor: &str, locale: NshLocale) -> String {
    let trimmed = raw_label.trim();
    if !trimmed.is_empty()
        && !trimmed.starts_with("Shape · ")
        && !trimmed.starts_with("Paragraph · ")
        && !trimmed.starts_with("TableCell · ")
        && !trimmed.contains("shape-slide:")
        && trimmed != anchor
    {
        let stripped = trimmed
            .strip_prefix("H1: ")
            .or_else(|| trimmed.strip_prefix("H2: "))
            .or_else(|| trimmed.strip_prefix("H3: "))
            .or_else(|| trimmed.strip_prefix("H4: "))
            .unwrap_or(trimmed);
        return stripped.to_owned();
    }
    if anchor.starts_with("table:") {
        return locale.tr("Table block", "表格区域", "表格區域").to_owned();
    }
    if anchor.starts_with("sdt:") {
        return locale.tr("Form field", "表单控件", "表單控制項").to_owned();
    }
    if anchor.contains("/notes") {
        return locale
            .tr("Speaker notes", "演讲者备注", "講者備忘稿")
            .to_owned();
    }
    if anchor.starts_with("slide-") {
        return locale
            .tr("Slide element", "幻灯片元素", "投影片元素")
            .to_owned();
    }
    if anchor.starts_with("para:") || anchor.starts_with('p') {
        return locale
            .tr("Selected paragraph", "所选段落", "所選段落")
            .to_owned();
    }
    trimmed.to_owned()
}

/// Strongly-typed commands emitted from `OfficeWorkbenchRoot` back to the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfficeUiCommand {
    SetInteractionMode(OfficeInteractionMode),
    SetDocxLayout(OfficeDocxViewLayout),
    SetPptxLayout(OfficePptxViewLayout),
    SetReviewFilter(OfficeReviewFilter),

    ToggleNavigator,
    ToggleReviewDrawer,
    ToggleSpeakerNotes,
    ToggleFormFillHighlight,
    SetFindOpen(bool),
    SearchQueryChanged(String),
    StepSearchHit {
        forward: bool,
    },
    SetZoomPercent(u16),
    FitZoomWidth,
    FitZoomPage,

    SelectOutlineAnchor(String),
    SelectPageOrSlide(usize),
    SelectSheet(usize),
    SheetViewportChanged {
        sheet_index: usize,
        row_start: u32,
        col_start: u32,
        row_count: u32,
        col_count: u32,
    },
    SelectAnchor {
        anchor: String,
        label: String,
        formula_or_raw: Option<String>,
        editable: bool,
    },
    ClearSelection,

    AddReviewNote {
        anchor: String,
        target_label: String,
        text: String,
    },
    RemoveReviewNote(u32),
    DispatchReviewNotesToChat {
        summary_instruction: Option<String>,
    },

    QuoteSelectionToChat {
        anchor: String,
    },
    AskAgentToEdit {
        anchor: String,
        instruction: String,
    },

    SelectProposal(OfficeProposalId),
    DecideProposal {
        proposal_id: OfficeProposalId,
        decision: OfficeProposalDecision,
    },

    ApplyEdits(Vec<OfficeEditOperation>),
    CreateBlankDocument(OfficeCreateKind),
    JumpToCellOrRange(String),
    StepFormField {
        forward: bool,
    },

    Undo,
    Redo,
    Save,
    SaveAs,
    SaveMacroFreeCopy,
    InstantiateFromTemplate,
    UnlockTemplateInPlace,
    ExportArtifact(OfficeExportFormat),
    VerifyIntegrity,
    OpenInSystemApp,
    RetryLoad,
    CloseDocument,

    SetMetafileBackdrop(OfficeMetafileBackdrop),
    SetGitDiffTab(OfficeGitDiffTab),
    ReloadFromDisk,
    KeepCurrentChanges,
    SaveRefusalAsComment,
    DismissEditRefusal,
    DismissNotice,
}

/// Thread-safe bridge connecting the host and `OfficeWorkbenchRoot`.
pub type OfficeBridge = vibex_nsh_ui::NshBridge<Arc<OfficeUiSnapshot>, OfficeUiCommand>;

/// Parses a single A1 cell coordinate (with optional `Sheet!` prefix and `$`
/// anchors) into zero-based `(row, col)`.
pub fn parse_a1_cell_zero_based(raw: &str) -> Option<(u32, u32)> {
    let coord = raw
        .rsplit_once('!')
        .map(|(_, c)| c.trim())
        .unwrap_or_else(|| raw.trim());
    if coord.is_empty() {
        return None;
    }
    let mut col: u32 = 0;
    let mut seen_letter = false;
    let mut digits = String::new();
    for ch in coord.chars() {
        if ch == '$' {
            continue;
        }
        if ch.is_ascii_alphabetic() && digits.is_empty() {
            seen_letter = true;
            col = col
                .checked_mul(26)?
                .checked_add(u32::from(ch.to_ascii_uppercase() as u8 - b'A' + 1))?;
        } else if ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            return None;
        }
    }
    if !seen_letter || digits.is_empty() {
        return None;
    }
    let row_one_based: u32 = digits.parse().ok()?;
    if row_one_based == 0 {
        return None;
    }
    Some((row_one_based - 1, col - 1))
}

/// Parses an A1 cell or `A1:D10` range (with optional `Sheet!` prefix) into
/// normalized zero-based `(r1, c1, r2, c2)` where `r1 <= r2` and `c1 <= c2`.
pub fn parse_a1_range_zero_based(raw: &str) -> Option<(u32, u32, u32, u32)> {
    let coord = raw
        .rsplit_once('!')
        .map(|(_, c)| c.trim())
        .unwrap_or_else(|| raw.trim());
    if let Some((a, b)) = coord.split_once(':') {
        let (r1, c1) = parse_a1_cell_zero_based(a)?;
        let (r2, c2) = parse_a1_cell_zero_based(b)?;
        Some((r1.min(r2), c1.min(c2), r1.max(r2), c1.max(c2)))
    } else {
        let (r, c) = parse_a1_cell_zero_based(coord)?;
        Some((r, c, r, c))
    }
}

/// Computes `OfficeSelectionStats` (`Count / Numeric / Sum / Avg / Min / Max`)
/// directly from an in-memory [`OfficeSheetViewport`] when `(r1..=r2, c1..=c2)`
/// lies wholly within the loaded viewport window. Returns `None` if the range
/// cannot be parsed or extends outside the cached viewport window.
pub fn compute_viewport_selection_stats(
    vp: &OfficeSheetViewport,
    range_or_anchor: &str,
) -> Option<OfficeSelectionStats> {
    let (r1, c1, r2, c2) = parse_a1_range_zero_based(range_or_anchor)?;
    let vp_r_end = vp.row_start.saturating_add(vp.row_count);
    let vp_c_end = vp.col_start.saturating_add(vp.col_count);
    if r1 < vp.row_start || c1 < vp.col_start || r2 >= vp_r_end || c2 >= vp_c_end {
        return None;
    }

    let mut non_empty_count = 0usize;
    let mut numeric_count = 0usize;
    let mut sum = 0.0_f64;
    let mut min_val: Option<f64> = None;
    let mut max_val: Option<f64> = None;

    for cell in &vp.cells {
        if cell.row < r1 || cell.row > r2 || cell.col < c1 || cell.col > c2 {
            continue;
        }
        match cell.value_kind {
            OfficeCellValueKind::Empty => {}
            OfficeCellValueKind::Number => {
                non_empty_count += 1;
                let parsed = cell.raw_input.trim().parse::<f64>().ok().or_else(|| {
                    cell.display_value
                        .replace(',', "")
                        .trim()
                        .parse::<f64>()
                        .ok()
                });
                if let Some(val) = parsed.filter(|v| v.is_finite()) {
                    numeric_count += 1;
                    sum += val;
                    min_val = Some(min_val.map_or(val, |m| m.min(val)));
                    max_val = Some(max_val.map_or(val, |m| m.max(val)));
                }
            }
            _ => {
                if !cell.display_value.is_empty() || !cell.raw_input.is_empty() {
                    non_empty_count += 1;
                }
            }
        }
    }

    Some(OfficeSelectionStats {
        non_empty_count,
        numeric_count,
        sum: (numeric_count > 0).then_some(sum),
        average: (numeric_count > 0).then(|| sum / (numeric_count as f64)),
        min: min_val,
        max: max_val,
    })
}
