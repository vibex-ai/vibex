use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{VibexError, VibexResult};
use crate::ids::{OfficeProposalId, OfficeSessionId, WorkspaceId};
use crate::remote::RemoteAuthProof;

pub const OFFICE_MCP_SERVER_ID: &str = "Office";
pub const OFFICE_MCP_TOKEN_PREFIX: &str = "otok";

pub const OFFICE_MAX_OOXML_SOURCE_BYTES: usize = 128 * 1024 * 1024;
pub const OFFICE_MAX_COMPACT_SOURCE_BYTES: usize = 32 * 1024 * 1024;
pub const OFFICE_MAX_OOXML_ARCHIVE_ENTRIES: usize = 5_000;
pub const OFFICE_MAX_ODS_ARCHIVE_ENTRIES: usize = 512;
pub const OFFICE_MAX_COMPRESSION_RATIO: u64 = 100;
pub const OFFICE_MAX_DECODED_OOXML_BYTES: u64 = 512 * 1024 * 1024;
pub const OFFICE_MAX_DECODED_ODS_BYTES: u64 = 32 * 1024 * 1024;
pub const OFFICE_MAX_XML_DEPTH: usize = 256;
pub const OFFICE_MAX_XML_EVENTS: usize = 4_000_000;
pub const OFFICE_MAX_RENDER_SIDE_PX: u32 = 4_096;
pub const OFFICE_MAX_RENDER_PIXELS: u64 = 16_777_216;
pub const OFFICE_MAX_METAFILE_SVG_BYTES: usize = 8 * 1024 * 1024;
pub const OFFICE_MAX_SHEET_VIEWPORT_CELLS: usize = 4_000;
pub const OFFICE_MAX_EDIT_BATCH_STEPS: usize = 128;

/// Clamps requested `(row_count, col_count)` spreadsheet window dimensions so
/// `row_count * col_count` never exceeds [`OFFICE_MAX_SHEET_VIEWPORT_CELLS`].
pub const fn clamp_xlsx_viewport_dimensions(row_count: u32, col_count: u32) -> (u32, u32) {
    let cols = if col_count == 0 {
        1
    } else if col_count > 64 {
        64
    } else {
        col_count
    };
    let max_rows = (OFFICE_MAX_SHEET_VIEWPORT_CELLS / (cols as usize)) as u32;
    let max_rows = if max_rows == 0 { 1 } else { max_rows };
    let rows = if row_count == 0 {
        1
    } else if row_count > max_rows {
        max_rows
    } else {
        row_count
    };
    (rows, cols)
}
pub const OFFICE_MAX_ACTIVE_SESSIONS: usize = 16;
pub const OFFICE_SESSION_IDLE_TTL_SECS: u64 = 300;
pub const OFFICE_WORKER_TIMEOUT_MS: u64 = 15_000;
pub const OFFICE_EDIT_TIMEOUT_MS: u64 = 10_000;

pub mod office_codes {
    pub const SOURCE_SIZE_INVALID: &str = "office_source_size_invalid";
    pub const SOURCE_NOT_REGULAR_FILE: &str = "office_source_not_regular_file";
    pub const SOURCE_READ_FAILED: &str = "office_source_read_failed";
    pub const ARCHIVE_INVALID: &str = "office_archive_invalid";
    pub const ARCHIVE_ENTRY_COUNT_INVALID: &str = "office_archive_entry_count_invalid";
    pub const ARCHIVE_ZIP_BOMB: &str = "office_archive_zip_bomb";
    pub const ARCHIVE_DECODED_SIZE_EXCEEDED: &str = "office_archive_decoded_size_exceeded";
    pub const ARCHIVE_PATH_INVALID: &str = "office_archive_path_invalid";
    pub const XML_MALFORMED: &str = "office_xml_malformed";
    pub const XML_DOCTYPE_UNSUPPORTED: &str = "office_xml_doctype_unsupported";
    pub const XML_ENTITY_UNSUPPORTED: &str = "office_xml_entity_unsupported";
    pub const XML_DEPTH_EXCEEDED: &str = "office_xml_depth_exceeded";
    pub const XML_EVENT_LIMIT_EXCEEDED: &str = "office_xml_event_limit_exceeded";
    pub const FORMAT_UNRECOGNIZED: &str = "office_format_unrecognized";
    pub const LEGACY_BINARY_UNSUPPORTED: &str = "office_legacy_binary_unsupported";
    pub const VSDX_RESERVED: &str = "office_vsdx_reserved";
    pub const MACRO_PACKAGE_READ_ONLY: &str = "office_macro_package_read_only";
    pub const SIGNED_PACKAGE_READ_ONLY: &str = "office_signed_package_read_only";
    pub const TEMPLATE_LOCKED: &str = "office_template_locked";
    pub const READ_ONLY_FORMAT: &str = "office_read_only_format";
    pub const RENDER_EXCEEDS_BUDGET: &str = "office_render_exceeds_budget";
    pub const METAFILE_EXCEEDS_BUDGET: &str = "office_metafile_exceeds_budget";
    pub const METAFILE_INVALID: &str = "office_metafile_invalid";
    pub const VIEWPORT_EXCEEDS_BUDGET: &str = "office_viewport_exceeds_budget";
    pub const EDIT_BATCH_TOO_LARGE: &str = "office_edit_batch_too_large";
    pub const EDIT_REFUSED: &str = "office_edit_refused";
    pub const STALE_VERSION: &str = "office_stale_version";
    pub const TARGET_OUT_OF_BOUNDS: &str = "office_target_out_of_bounds";
    pub const SESSION_LIMIT_REACHED: &str = "office_session_limit_reached";
    pub const SESSION_NOT_FOUND: &str = "office_session_not_found";
    pub const EXPORT_UNSUPPORTED: &str = "office_export_unsupported";
    pub const CANCELLED: &str = "office_cancelled";
    pub const WORKER_TIMEOUT: &str = "office_worker_timeout";
    pub const WORKER_CRASHED: &str = "office_worker_crashed";
    pub const WORKER_RESTARTED: &str = "office_worker_restarted";
    pub const WORKER_PROTOCOL_FAILED: &str = "office_worker_protocol_failed";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeEngineFamily {
    Docx,
    Xlsx,
    Pptx,
    Metafile,
    OdsReadOnly,
    VsdxReserved,
    LegacyUnsupported,
}

impl OfficeEngineFamily {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Xlsx => "xlsx",
            Self::Pptx => "pptx",
            Self::Metafile => "metafile",
            Self::OdsReadOnly => "ods_read_only",
            Self::VsdxReserved => "vsdx_reserved",
            Self::LegacyUnsupported => "legacy_unsupported",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeVariantRole {
    Document,
    Template,
    Slideshow,
    AddIn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeAccessMode {
    Editable,
    TemplateDefaultNew { can_unlock_in_place: bool },
    ReadOnlyMacroPackage,
    ReadOnlySignedPackage,
    ReadOnlyFormat,
}

impl OfficeAccessMode {
    pub const fn allows_in_place_save(self) -> bool {
        matches!(self, Self::Editable)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeCreateKind {
    Docx,
    Xlsx,
    Pptx,
}

impl OfficeCreateKind {
    pub const fn default_extension(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Xlsx => "xlsx",
            Self::Pptx => "pptx",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeMetafileKind {
    Emf,
    Wmf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeFontSubstitutionReason {
    MetricCompatible,
    Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeFontSubstitution {
    pub requested: String,
    pub used: String,
    pub reason: OfficeFontSubstitutionReason,
    pub runs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeDocxSummary {
    pub body_paragraphs: usize,
    pub body_tables: usize,
    pub sections: usize,
    pub headers: usize,
    pub footers: usize,
    pub footnotes: usize,
    pub endnotes: usize,
    pub content_controls: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_orientation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_size_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer_text: Option<String>,
    #[serde(default)]
    pub has_page_numbers: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeXlsxSheetSummary {
    pub index: usize,
    pub sheet_id: String,
    pub name: String,
    pub total_rows: u32,
    pub total_cols: u32,
    pub frozen_rows: u32,
    pub frozen_cols: u32,
    pub chart_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeXlsxSummary {
    pub active_sheet_index: usize,
    pub sheets: Vec<OfficeXlsxSheetSummary>,
    pub defined_name_count: usize,
    pub unevaluated_formula_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficePptxLayoutOption {
    pub part_path: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficePptxSlideSummary {
    pub index: usize,
    pub slide_id: String,
    pub title: Option<String>,
    pub shape_count: usize,
    pub has_notes: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_part_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficePptxSummary {
    pub slide_count: usize,
    pub width_pt: f64,
    pub height_pt: f64,
    pub slides: Vec<OfficePptxSlideSummary>,
    pub comment_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layouts: Vec<OfficePptxLayoutOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeMetafileSummary {
    pub kind: OfficeMetafileKind,
    pub width_px: u32,
    pub height_px: u32,
    pub omitted_records: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeOdsSummary {
    pub sheet_names: Vec<String>,
    pub active_sheet_rows: usize,
    pub active_sheet_cols: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeUnsupportedSummary {
    pub reason_code: String,
    pub system_open_available: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OfficeFormatSummary {
    Docx(OfficeDocxSummary),
    Xlsx(OfficeXlsxSummary),
    Pptx(OfficePptxSummary),
    Metafile(OfficeMetafileSummary),
    Ods(OfficeOdsSummary),
    Unsupported(OfficeUnsupportedSummary),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeDocumentSnapshot {
    pub session_id: OfficeSessionId,
    pub workspace_id: Option<WorkspaceId>,
    pub path: Option<String>,
    pub detected_extension: String,
    pub engine: OfficeEngineFamily,
    pub role: OfficeVariantRole,
    pub access_mode: OfficeAccessMode,
    pub doc_version: String,
    pub fs_revision: Option<String>,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub can_export_pdf: bool,
    pub summary: OfficeFormatSummary,
    pub proposals: Vec<OfficeProposalSummary>,
    pub font_substitutions: Vec<OfficeFontSubstitution>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeOutlineNodeKind {
    Heading,
    Paragraph,
    Table,
    ContentControl,
    Comment,
    Sheet,
    DefinedName,
    Chart,
    Slide,
    Shape,
    SlideNotes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeOutlineNode {
    pub anchor: String,
    pub kind: OfficeOutlineNodeKind,
    pub label: String,
    pub excerpt: Option<String>,
    pub level: Option<u8>,
    pub page_or_slide: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeDocxTableCell {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub para_anchor: Option<String>,
    pub text: String,
    #[serde(default)]
    pub bold: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_preset: Option<String>,
    #[serde(default)]
    pub col_span: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub v_merge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeDocxInlineImage {
    pub image_index: usize,
    pub width_pt: u16,
    pub height_pt: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_data_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeDocxNoteItem {
    pub id: u32,
    pub is_endnote: bool,
    pub text: String,
}

#[allow(clippy::large_enum_variant)] // Most DOCX flow blocks are Paragraph; boxing adds per-paragraph heap indirection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OfficeDocxFlowBlock {
    Paragraph {
        anchor: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        para_id: Option<String>,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        heading_level: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alignment: Option<String>,
        #[serde(default)]
        is_list_item: bool,
        #[serde(default)]
        bold: bool,
        #[serde(default)]
        italic: bool,
        #[serde(default)]
        underline: bool,
        #[serde(default)]
        strike: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        highlight_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font_size_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_spacing_pct: Option<u16>,
        #[serde(default)]
        indent_level: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hyperlink: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<OfficeDocxInlineImage>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        note_refs: Vec<OfficeDocxNoteItem>,
    },
    Table {
        anchor: String,
        rows: Vec<Vec<OfficeDocxTableCell>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeOutlinePage {
    pub doc_version: String,
    pub items: Vec<OfficeOutlineNode>,
    pub next_cursor: Option<usize>,
    pub total_items: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub docx_blocks: Vec<OfficeDocxFlowBlock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub docx_notes: Vec<OfficeDocxNoteItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeCellValueKind {
    Empty,
    Text,
    Number,
    Boolean,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeViewportCell {
    pub row: u32,
    pub col: u32,
    pub a1: String,
    pub display_value: String,
    pub raw_input: String,
    pub formula: Option<String>,
    pub value_kind: OfficeCellValueKind,
    pub bold: bool,
    pub italic: bool,
    pub text_color: Option<String>,
    pub fill_color: Option<String>,
    pub horizontal_align: Option<String>,
    pub merge_span: Option<(u32, u32)>,
    #[serde(default)]
    pub wrap_text: bool,
    #[serde(default)]
    pub has_border: bool,
    #[serde(default)]
    pub underline: bool,
    #[serde(default)]
    pub strikethrough: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size_pt: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical_align: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hyperlink: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_options: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeSelectionStats {
    pub non_empty_count: usize,
    pub numeric_count: usize,
    pub sum: Option<f64>,
    pub average: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeSheetChartMeta {
    pub chart_index: usize,
    pub title: Option<String>,
    pub chart_kind: String,
    pub anchor_from_a1: String,
    pub anchor_to_a1: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeColumnFilterValue {
    pub value: String,
    pub total_count: u32,
    pub visible_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeColumnFilterSummary {
    pub col: u32,
    pub col_letter: String,
    pub header_label: String,
    pub header_row: u32,
    pub data_row_start: u32,
    pub data_row_end: u32,
    pub values: Vec<OfficeColumnFilterValue>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeSheetViewport {
    pub doc_version: String,
    pub sheet_index: usize,
    pub sheet_name: String,
    pub total_rows: u32,
    pub total_cols: u32,
    pub frozen_rows: u32,
    pub frozen_cols: u32,
    pub row_start: u32,
    pub col_start: u32,
    pub row_count: u32,
    pub col_count: u32,
    pub column_widths_pt: Vec<f32>,
    pub row_heights_pt: Vec<f32>,
    pub cells: Vec<OfficeViewportCell>,
    pub selection_stats: Option<OfficeSelectionStats>,
    pub charts: Vec<OfficeSheetChartMeta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_rows: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_cols: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_filter_range: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_column_filter: Option<OfficeColumnFilterSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeHitBoxKind {
    Paragraph,
    TableCell,
    ContentControl,
    Shape,
    Chart,
    Hyperlink,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeHitBox {
    pub anchor: String,
    pub kind: OfficeHitBoxKind,
    pub x_px: f32,
    pub y_px: f32,
    pub width_px: f32,
    pub height_px: f32,
    pub editable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size_pt: Option<f32>,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_deg: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_dims: Option<(u16, u16)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_cells: Option<Vec<Vec<String>>>,
    #[serde(default)]
    pub has_bullets: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_spacing_pct: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_opacity_pct: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OfficeRenderTarget {
    DocxPage {
        page_index: usize,
    },
    PptxSlide {
        slide_index: usize,
    },
    XlsxSheetUsedRange {
        sheet_index: usize,
    },
    XlsxRange {
        sheet_index: usize,
        range_a1: String,
    },
}

impl OfficeRenderTarget {
    pub fn target_key(&self) -> String {
        match self {
            Self::DocxPage { page_index } => format!("docx:page:{page_index}"),
            Self::PptxSlide { slide_index } => format!("pptx:slide:{slide_index}"),
            Self::XlsxSheetUsedRange { sheet_index } => format!("xlsx:sheet:{sheet_index}:used"),
            Self::XlsxRange {
                sheet_index,
                range_a1,
            } => format!("xlsx:sheet:{sheet_index}:range:{range_a1}"),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeRenderedImage {
    pub target_key: String,
    pub width_px: u32,
    pub height_px: u32,
    pub page_width_pt: f32,
    pub page_height_pt: f32,
    pub png_bytes: Vec<u8>,
    pub interactive_boxes: Vec<OfficeHitBox>,
    pub font_substitutions: Vec<OfficeFontSubstitution>,
}

impl fmt::Debug for OfficeRenderedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfficeRenderedImage")
            .field("target_key", &self.target_key)
            .field("width_px", &self.width_px)
            .field("height_px", &self.height_px)
            .field("page_width_pt", &self.page_width_pt)
            .field("page_height_pt", &self.page_height_pt)
            .field("png_byte_len", &self.png_bytes.len())
            .field("interactive_boxes", &self.interactive_boxes.len())
            .field("font_substitutions", &self.font_substitutions)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeMetafilePayload {
    pub kind: OfficeMetafileKind,
    pub width_px: u32,
    pub height_px: u32,
    pub svg_bytes: Vec<u8>,
    pub omitted_records: u64,
}

impl fmt::Debug for OfficeMetafilePayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfficeMetafilePayload")
            .field("kind", &self.kind)
            .field("width_px", &self.width_px)
            .field("height_px", &self.height_px)
            .field("svg_byte_len", &self.svg_bytes.len())
            .field("omitted_records", &self.omitted_records)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeXlsxSortKey {
    pub col_offset: u32,
    pub ascending: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum OfficeEditOperation {
    DocxReplaceParagraphText {
        paragraph_index: usize,
        text: String,
    },
    DocxReplaceParagraphById {
        paragraph_id: String,
        text: String,
    },
    DocxInsertParagraph {
        after_anchor: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style_id: Option<String>,
    },
    DocxSetParagraphStyle {
        anchor: String,
        style_id: String,
    },
    DocxSetContentControlText {
        control_index: usize,
        text: String,
    },
    DocxSetCheckbox {
        control_index: usize,
        checked: bool,
    },
    DocxFormatParagraph {
        anchor: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bold: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        italic: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        underline: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strike: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alignment: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        highlight_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font_size_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_spacing_pct: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        indent_delta: Option<i8>,
        #[serde(default)]
        clear_formatting: bool,
    },
    DocxDeleteParagraph {
        anchor: String,
    },
    DocxAddTableRow {
        table_anchor: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after_row: Option<usize>,
    },
    DocxDeleteTableRow {
        table_anchor: String,
        row_index: usize,
    },
    DocxInsertTable {
        after_anchor: String,
        rows: usize,
        cols: usize,
    },
    DocxAddTableColumn {
        table_anchor: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after_col: Option<usize>,
    },
    DocxDeleteTableColumn {
        table_anchor: String,
        col_index: usize,
    },
    DocxToggleList {
        anchor: String,
        #[serde(default)]
        ordered: bool,
    },
    DocxInsertPageBreak {
        after_anchor: String,
    },
    DocxInsertImage {
        after_anchor: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_base64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alt_text: Option<String>,
    },
    DocxResizeImage {
        paragraph_anchor: String,
        #[serde(default)]
        image_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height_pt: Option<u16>,
        #[serde(default)]
        delete: bool,
    },
    DocxMergeTableCells {
        table_anchor: String,
        row_index: usize,
        col_index: usize,
        #[serde(default)]
        direction: String,
    },
    DocxSplitTableCell {
        table_anchor: String,
        row_index: usize,
        col_index: usize,
    },
    DocxStyleTableCell {
        table_anchor: String,
        row_index: usize,
        col_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        border_preset: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        border_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<String>,
    },
    DocxSetHeaderFooter {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        header_text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        footer_text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        include_page_numbers: Option<bool>,
    },
    DocxAddFootnote {
        anchor: String,
        text: String,
        #[serde(default)]
        is_endnote: bool,
    },
    DocxSetPageSetup {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        orientation: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page_size: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin_preset: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin_top_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin_bottom_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin_left_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        margin_right_pt: Option<u16>,
    },
    DocxSetParagraphHyperlink {
        anchor: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_text: Option<String>,
    },
    XlsxSetCellInput {
        sheet_index: usize,
        cell_a1: String,
        input: String,
    },
    XlsxSetRangeInputs {
        sheet_index: usize,
        range_a1: String,
        inputs: Vec<Vec<String>>,
    },
    XlsxSetRangeValues {
        sheet_index: usize,
        range_a1: String,
        values: Vec<Vec<String>>,
    },
    XlsxApplyFormat {
        sheet_index: usize,
        source_range_a1: String,
        target_range_a1: String,
    },
    XlsxMoveRange {
        source_sheet_index: usize,
        source_range_a1: String,
        target_sheet_index: usize,
        target_cell_a1: String,
    },
    XlsxFillRange {
        sheet_index: usize,
        source_range_a1: String,
        target_range_a1: String,
    },
    XlsxClearRange {
        sheet_index: usize,
        range_a1: String,
    },
    XlsxSetRangeNumberFormat {
        sheet_index: usize,
        range_a1: String,
        format_pattern: String,
    },
    XlsxSetFreezePanes {
        sheet_index: usize,
        frozen_rows: u32,
        frozen_cols: u32,
    },
    XlsxAddSheet {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    XlsxRenameSheet {
        sheet_index: usize,
        name: String,
    },
    XlsxDeleteSheet {
        sheet_index: usize,
    },
    XlsxMoveSheet {
        from_index: usize,
        to_index: usize,
    },
    XlsxDuplicateSheet {
        sheet_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_name: Option<String>,
    },
    XlsxAddConditionalFormat {
        sheet_index: usize,
        range_a1: String,
        rule_type: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operator: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        formulas: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bold: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        italic: Option<bool>,
    },
    XlsxClearConditionalFormats {
        sheet_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range_a1: Option<String>,
    },
    XlsxMergeCells {
        sheet_index: usize,
        range_a1: String,
    },
    XlsxUnmergeCells {
        sheet_index: usize,
        range_a1: String,
    },
    XlsxPatchRangeStyle {
        sheet_index: usize,
        range_a1: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bold: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        italic: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        underline: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strikethrough: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font_size_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        border_preset: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        horizontal_align: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vertical_align: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wrap_text: Option<bool>,
        #[serde(default)]
        clear_formatting: bool,
    },
    XlsxSetAutoFilter {
        sheet_index: usize,
        range_a1: String,
        enabled: bool,
    },
    XlsxSortRange {
        sheet_index: usize,
        range_a1: String,
        ascending: bool,
    },
    XlsxSortRangeMulti {
        sheet_index: usize,
        range_a1: String,
        #[serde(default)]
        has_header: bool,
        keys: Vec<OfficeXlsxSortKey>,
    },
    XlsxSplitTextToColumns {
        sheet_index: usize,
        range_a1: String,
        delimiter: String,
        #[serde(default)]
        merge_consecutive: bool,
        #[serde(default = "default_true")]
        trim_whitespace: bool,
    },
    XlsxSetCellComment {
        sheet_index: usize,
        cell_a1: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<String>,
    },
    XlsxSetDataValidation {
        sheet_index: usize,
        range_a1: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        options: Option<Vec<String>>,
        #[serde(default = "default_true")]
        allow_blank: bool,
    },
    XlsxSetSheetTabColor {
        sheet_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color: Option<String>,
    },
    XlsxInsertChart {
        sheet_index: usize,
        data_range_a1: String,
        chart_kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        anchor_cell_a1: Option<String>,
    },
    XlsxInsertRows {
        sheet_index: usize,
        range_a1: String,
        before: bool,
    },
    XlsxInsertColumns {
        sheet_index: usize,
        range_a1: String,
        before: bool,
    },
    XlsxDeleteRows {
        sheet_index: usize,
        range_a1: String,
    },
    XlsxDeleteColumns {
        sheet_index: usize,
        range_a1: String,
    },
    XlsxSetColumnWidth {
        sheet_index: usize,
        range_a1: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_pt: Option<u16>,
    },
    XlsxAutoFitColumns {
        sheet_index: usize,
        range_a1: String,
    },
    XlsxSetRowHeight {
        sheet_index: usize,
        range_a1: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height_pt: Option<u16>,
    },
    XlsxAutoFitRows {
        sheet_index: usize,
        range_a1: String,
    },
    XlsxSetHyperlink {
        sheet_index: usize,
        cell_a1: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_text: Option<String>,
    },
    XlsxRemoveDuplicates {
        sheet_index: usize,
        range_a1: String,
        #[serde(default)]
        has_header: bool,
    },
    XlsxSetRowsHidden {
        sheet_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range_a1: Option<String>,
        hidden: bool,
    },
    XlsxSetColumnsHidden {
        sheet_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range_a1: Option<String>,
        hidden: bool,
    },
    XlsxFilterColumnValues {
        sheet_index: usize,
        col: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range_a1: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allowed_values: Option<Vec<String>>,
    },
    PptxSetSlideNotes {
        slide_index: usize,
        text: String,
    },
    PptxReplaceShapeText {
        slide_index: usize,
        shape_id: String,
        paragraphs: Vec<String>,
    },
    PptxInsertSlide {
        index: usize,
    },
    PptxDuplicateSlide {
        slide_index: usize,
    },
    PptxDeleteSlide {
        slide_index: usize,
    },
    PptxAddTextBox {
        slide_index: usize,
        text: String,
    },
    PptxAddComment {
        slide_index: usize,
        author: String,
        text: String,
    },
    PptxPatchShapeStyle {
        slide_index: usize,
        shape_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font_size_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bold: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        italic: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        underline: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alignment: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stroke_color: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stroke_width_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rotation_deg: Option<i16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_opacity_pct: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bullet: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_spacing_pct: Option<u16>,
    },
    PptxSetSlideBackground {
        slide_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_color: Option<String>,
    },
    PptxAddPresetShape {
        slide_index: usize,
        geometry: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fill_color: Option<String>,
    },
    PptxInsertImage {
        slide_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_base64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x_pt: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y_pt: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    PptxInsertTable {
        slide_index: usize,
        rows: usize,
        cols: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        headers: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x_pt: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y_pt: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width_pt: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height_pt: Option<u16>,
    },
    PptxEditTableCell {
        slide_index: usize,
        shape_id: String,
        row_index: usize,
        col_index: usize,
        text: String,
    },
    PptxModifyTableStructure {
        slide_index: usize,
        shape_id: String,
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
    },
    PptxSetSlideLayout {
        slide_index: usize,
        layout_part_path: String,
    },
    PptxSetSlideHidden {
        slide_index: usize,
        hidden: bool,
    },
    PptxAlignShapes {
        slide_index: usize,
        shape_ids: Vec<String>,
        alignment: String,
    },
    PptxTransformShape {
        slide_index: usize,
        shape_id: String,
        x_pt: i32,
        y_pt: i32,
        width_pt: i32,
        height_pt: i32,
    },
    PptxDeleteShape {
        slide_index: usize,
        shape_id: String,
    },
    PptxDuplicateShape {
        slide_index: usize,
        shape_id: String,
    },
    PptxReorderShape {
        slide_index: usize,
        shape_id: String,
        to_front: bool,
        #[serde(default)]
        step_only: bool,
    },
    PptxMoveSlide {
        from_index: usize,
        to_index: usize,
    },
    ReplaceDocumentText {
        query: String,
        replacement: String,
        #[serde(default)]
        replace_all: bool,
        #[serde(default)]
        match_case: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeEditRequest {
    pub expect_version: String,
    pub operations: Vec<OfficeEditOperation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeEditRefusal {
    pub code: String,
    pub message: String,
    pub step_index: Option<usize>,
    pub anchor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeEditOutcome {
    pub applied: bool,
    pub doc_version: String,
    pub recalculated_cells: usize,
    pub cycle_cells: usize,
    pub unevaluated_cells: usize,
    pub refusal: Option<OfficeEditRefusal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeProposalStatus {
    Pending,
    Accepted,
    AcceptedTracked,
    Rejected,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeProposalChangeHunk {
    pub anchor: String,
    pub before_excerpt: String,
    pub after_excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeVerifyReport {
    pub passed: bool,
    pub total_source_parts: usize,
    pub untouched_identical_parts: usize,
    pub modified_parts: Vec<String>,
    pub added_parts: Vec<String>,
    pub removed_parts: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeProposalSummary {
    pub proposal_id: OfficeProposalId,
    pub author: String,
    pub note: Option<String>,
    pub status: OfficeProposalStatus,
    pub base_version: String,
    pub hunks: Vec<OfficeProposalChangeHunk>,
    pub recalculated_cells: usize,
    pub verify_report: Option<OfficeVerifyReport>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeProposalDiffRender {
    pub proposal_id: OfficeProposalId,
    pub target_key: String,
    pub before_png: Option<OfficeRenderedImage>,
    pub after_png: Option<OfficeRenderedImage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeGitDiffSummary {
    pub engine: OfficeEngineFamily,
    pub changed_anchors: Vec<OfficeProposalChangeHunk>,
    pub recalculated_deltas: Vec<OfficeProposalChangeHunk>,
    pub affected_slides: Vec<usize>,
    pub untouched_identical_parts: usize,
    pub modified_parts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeSearchHit {
    pub anchor: String,
    pub location_label: String,
    pub excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeSearchPage {
    pub doc_version: String,
    pub hits: Vec<OfficeSearchHit>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeExportFormat {
    Pdf,
    Svg,
    Png,
    Markdown,
    MacroFreeOoxml,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeSaveReceipt {
    pub saved_path: String,
    pub bytes_written: u64,
    pub doc_version: String,
    pub fs_revision: Option<String>,
    pub verify_report: OfficeVerifyReport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeExportReceipt {
    pub output_path: String,
    pub format: OfficeExportFormat,
    pub bytes_written: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenOfficeSessionRequest {
    pub workspace_id: Option<WorkspaceId>,
    pub path: String,
    pub instantiate_from_template: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateOfficeDocumentRequest {
    pub workspace_id: Option<WorkspaceId>,
    pub kind: OfficeCreateKind,
    pub template_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnlockOfficeTemplateRequest {
    pub session_id: OfficeSessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadOfficeOutlineRequest {
    pub session_id: OfficeSessionId,
    pub cursor: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadXlsxViewportRequest {
    pub session_id: OfficeSessionId,
    pub sheet_index: usize,
    pub row_start: u32,
    pub col_start: u32,
    pub row_count: u32,
    pub col_count: u32,
    pub selection_range_a1: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderOfficePageRequest {
    pub session_id: OfficeSessionId,
    pub target: OfficeRenderTarget,
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadOfficeMetafileRequest {
    pub session_id: OfficeSessionId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderOfficeProposalDiffRequest {
    pub session_id: OfficeSessionId,
    pub proposal_id: OfficeProposalId,
    pub target: OfficeRenderTarget,
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffOfficeGitFileRequest {
    pub workspace_id: WorkspaceId,
    pub path: String,
    pub base_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchOfficeDocumentRequest {
    pub session_id: OfficeSessionId,
    pub query: String,
    pub case_sensitive: bool,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyOfficeEditsRequest {
    pub session_id: OfficeSessionId,
    pub edit: OfficeEditRequest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposeOfficeEditsRequest {
    pub session_id: OfficeSessionId,
    pub author: String,
    pub note: Option<String>,
    pub edit: OfficeEditRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeProposalDecision {
    Accept,
    AcceptTracked,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecideOfficeProposalRequest {
    pub session_id: OfficeSessionId,
    pub proposal_id: OfficeProposalId,
    pub decision: OfficeProposalDecision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepOfficeHistoryRequest {
    pub session_id: OfficeSessionId,
    pub redo: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveOfficeDocumentRequest {
    pub session_id: OfficeSessionId,
    pub target_path: Option<String>,
    pub expected_fs_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportOfficeArtifactRequest {
    pub session_id: OfficeSessionId,
    pub format: OfficeExportFormat,
    pub output_path: String,
    pub render_target: Option<OfficeRenderTarget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeContextAnchor {
    pub path: String,
    pub anchor: Option<String>,
}

impl OfficeContextAnchor {
    pub fn parse(raw: &str) -> VibexResult<Self> {
        let trimmed = raw.trim();
        let body = trimmed.strip_prefix('@').unwrap_or(trimmed);
        if body.is_empty() || body.chars().any(char::is_control) {
            return Err(VibexError::validation(
                "office_invalid_anchor",
                "Office context reference must include a non-empty file path",
            ));
        }
        if let Some((path, anchor)) = body.split_once('#') {
            let path = path.trim();
            let anchor = anchor.trim();
            if path.is_empty() || anchor.is_empty() {
                return Err(VibexError::validation(
                    "office_invalid_anchor",
                    "Office context reference has an empty path or fragment",
                ));
            }
            Ok(Self {
                path: path.to_owned(),
                anchor: Some(anchor.to_owned()),
            })
        } else {
            Ok(Self {
                path: body.to_owned(),
                anchor: None,
            })
        }
    }

    pub fn format_chip(&self) -> String {
        match &self.anchor {
            Some(anchor) => format!("@{}#{}", self.path, anchor),
            None => format!("@{}", self.path),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeReadContentRequest {
    pub session_id: OfficeSessionId,
    pub anchor: Option<String>,
    pub max_chars: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeReadContentResponse {
    pub doc_version: String,
    pub anchor: Option<String>,
    pub content: String,
    pub truncated: bool,
}

/// Mints the Office MCP bearer token for one Agent or Bot session.
pub fn office_mcp_session_token(global_secret: &str, session_id: &str) -> String {
    format!(
        "{OFFICE_MCP_TOKEN_PREFIX}_{session_id}_{}",
        office_mcp_session_mac(global_secret, session_id)
    )
}

/// Verifies an Office MCP bearer token and returns the session id it authenticates.
pub fn verify_office_mcp_session_token(global_secret: &str, token: &str) -> Option<String> {
    let rest = token
        .strip_prefix(OFFICE_MCP_TOKEN_PREFIX)?
        .strip_prefix('_')?;
    let (session_id, presented_mac) = rest.rsplit_once('_')?;
    if session_id.is_empty() || presented_mac.is_empty() {
        return None;
    }
    let expected = office_mcp_session_mac(global_secret, session_id);
    if !constant_time_eq_bytes(expected.as_bytes(), presented_mac.as_bytes()) {
        return None;
    }
    Some(session_id.to_owned())
}

fn office_mcp_session_mac(global_secret: &str, session_id: &str) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(b"vibex-office-mcp-v1\0");
    hasher.update(global_secret.as_bytes());
    hasher.update([0u8]);
    hasher.update(session_id.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn constant_time_eq_bytes(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Typed Remote Protocol v2 Office operations routed over `RemoteWorkbenchRequest::OfficeRpc`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum RemoteOfficeAction {
    OpenSession(OpenOfficeSessionRequest),
    GetSession { session_id: OfficeSessionId },
    CreateDocument(CreateOfficeDocumentRequest),
    UnlockTemplate(UnlockOfficeTemplateRequest),
    CloseSession { session_id: OfficeSessionId },
    ReadOutline(ReadOfficeOutlineRequest),
    ReadContent(OfficeReadContentRequest),
    ReadXlsxViewport(ReadXlsxViewportRequest),
    RenderPage(RenderOfficePageRequest),
    ReadMetafile(ReadOfficeMetafileRequest),
    RenderProposalDiff(RenderOfficeProposalDiffRequest),
    DiffGitFile(DiffOfficeGitFileRequest),
    SearchDocument(SearchOfficeDocumentRequest),
    VerifySession { session_id: OfficeSessionId },
    ApplyEdits(ApplyOfficeEditsRequest),
    ProposeEdits(ProposeOfficeEditsRequest),
    DecideProposal(DecideOfficeProposalRequest),
    StepHistory(StepOfficeHistoryRequest),
    SaveDocument(SaveOfficeDocumentRequest),
    ExportArtifact(ExportOfficeArtifactRequest),
}

impl RemoteOfficeAction {
    pub const fn is_read_only(&self) -> bool {
        matches!(
            self,
            Self::GetSession { .. }
                | Self::ReadOutline(_)
                | Self::ReadContent(_)
                | Self::ReadXlsxViewport(_)
                | Self::RenderPage(_)
                | Self::ReadMetafile(_)
                | Self::RenderProposalDiff(_)
                | Self::DiffGitFile(_)
                | Self::SearchDocument(_)
                | Self::VerifySession { .. }
        )
    }

    pub const fn requires_file_mutation_grant(&self) -> bool {
        matches!(
            self,
            Self::CreateDocument(_)
                | Self::UnlockTemplate(_)
                | Self::ApplyEdits(_)
                | Self::ProposeEdits(_)
                | Self::DecideProposal(_)
                | Self::StepHistory(_)
                | Self::SaveDocument(_)
                | Self::ExportArtifact(_)
        )
    }

    pub const fn requires_mutation_idempotency(&self) -> bool {
        matches!(
            self,
            Self::UnlockTemplate(_)
                | Self::ApplyEdits(_)
                | Self::ProposeEdits(_)
                | Self::DecideProposal(_)
                | Self::StepHistory(_)
                | Self::SaveDocument(_)
        )
    }

    pub const fn action_name(&self) -> &'static str {
        match self {
            Self::OpenSession(_) => "open_session",
            Self::GetSession { .. } => "get_session",
            Self::CreateDocument(_) => "create_document",
            Self::UnlockTemplate(_) => "unlock_template",
            Self::CloseSession { .. } => "close_session",
            Self::ReadOutline(_) => "read_outline",
            Self::ReadContent(_) => "read_content",
            Self::ReadXlsxViewport(_) => "read_xlsx_viewport",
            Self::RenderPage(_) => "render_page",
            Self::ReadMetafile(_) => "read_metafile",
            Self::RenderProposalDiff(_) => "render_proposal_diff",
            Self::DiffGitFile(_) => "diff_git_file",
            Self::SearchDocument(_) => "search_document",
            Self::VerifySession { .. } => "verify_session",
            Self::ApplyEdits(_) => "apply_edits",
            Self::ProposeEdits(_) => "propose_edits",
            Self::DecideProposal(_) => "decide_proposal",
            Self::StepHistory(_) => "step_history",
            Self::SaveDocument(_) => "save_document",
            Self::ExportArtifact(_) => "export_artifact",
        }
    }
}

impl fmt::Debug for RemoteOfficeAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteOfficeAction")
            .field("kind", &self.action_name())
            .finish()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOfficeRpcRequest {
    pub auth: RemoteAuthProof,
    pub action: RemoteOfficeAction,
}

impl fmt::Debug for RemoteOfficeRpcRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteOfficeRpcRequest")
            .field("auth", &self.auth)
            .field("action", &self.action.action_name())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_anchor_round_trips_sheet_paragraph_and_slide_fragments() {
        let xlsx = OfficeContextAnchor::parse("@reports/q1.xlsx#Revenue!B2:F20").unwrap();
        assert_eq!(xlsx.path, "reports/q1.xlsx");
        assert_eq!(xlsx.anchor.as_deref(), Some("Revenue!B2:F20"));
        assert_eq!(xlsx.format_chip(), "@reports/q1.xlsx#Revenue!B2:F20");

        let docx = OfficeContextAnchor::parse("specs/design.docx#p12").unwrap();
        assert_eq!(docx.path, "specs/design.docx");
        assert_eq!(docx.anchor.as_deref(), Some("p12"));
        assert_eq!(docx.format_chip(), "@specs/design.docx#p12");

        let pptx = OfficeContextAnchor::parse("@deck.pptx#slide-3/shape-4").unwrap();
        assert_eq!(pptx.anchor.as_deref(), Some("slide-3/shape-4"));

        assert!(OfficeContextAnchor::parse("@#p1").is_err());
        assert!(OfficeContextAnchor::parse("@deck.pptx#").is_err());
    }

    #[test]
    fn rendered_image_and_metafile_debug_redact_raw_payload_bytes() {
        let img = OfficeRenderedImage {
            target_key: "docx:page:0".to_owned(),
            width_px: 800,
            height_px: 1000,
            page_width_pt: 612.0,
            page_height_pt: 792.0,
            png_bytes: vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4],
            interactive_boxes: Vec::new(),
            font_substitutions: Vec::new(),
        };
        let debug_img = format!("{img:?}");
        assert!(debug_img.contains("png_byte_len: 8"));
        assert!(!debug_img.contains("137"));

        let metafile = OfficeMetafilePayload {
            kind: OfficeMetafileKind::Emf,
            width_px: 320,
            height_px: 240,
            svg_bytes: b"<svg>SECRET_MARKER</svg>".to_vec(),
            omitted_records: 0,
        };
        let debug_meta = format!("{metafile:?}");
        assert!(debug_meta.contains("svg_byte_len: 24"));
        assert!(!debug_meta.contains("SECRET_MARKER"));
    }

    #[test]
    fn snapshot_wire_shape_round_trips_as_camel_case_json() {
        let snapshot = OfficeDocumentSnapshot {
            session_id: OfficeSessionId::new(),
            workspace_id: Some(WorkspaceId::new()),
            path: Some("docs/budget.xlsm".to_owned()),
            detected_extension: "xlsm".to_owned(),
            engine: OfficeEngineFamily::Xlsx,
            role: OfficeVariantRole::Document,
            access_mode: OfficeAccessMode::ReadOnlyMacroPackage,
            doc_version: "v1".to_owned(),
            fs_revision: Some("rev_1".to_owned()),
            dirty: false,
            can_undo: false,
            can_redo: false,
            can_export_pdf: false,
            summary: OfficeFormatSummary::Xlsx(OfficeXlsxSummary {
                active_sheet_index: 0,
                sheets: vec![OfficeXlsxSheetSummary {
                    index: 0,
                    sheet_id: "sheet1".to_owned(),
                    name: "Summary".to_owned(),
                    total_rows: 10,
                    total_cols: 4,
                    frozen_rows: 1,
                    frozen_cols: 0,
                    chart_count: 1,
                    tab_color: None,
                }],
                defined_name_count: 2,
                unevaluated_formula_count: 0,
            }),
            proposals: Vec::new(),
            font_substitutions: Vec::new(),
        };
        let value = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(value["detectedExtension"], "xlsm");
        assert_eq!(value["engine"], "xlsx");
        assert_eq!(value["accessMode"], "read_only_macro_package");
        let decoded: OfficeDocumentSnapshot = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, snapshot);
        assert!(!decoded.access_mode.allows_in_place_save());
    }

    #[test]
    fn office_mcp_session_token_verifies_and_rejects_tampering() {
        let secret = "runtime_secret_123";
        let session_id = "session_abcdef012345";
        let token = office_mcp_session_token(secret, session_id);
        assert!(token.starts_with("otok_session_abcdef012345_"));
        assert_eq!(
            verify_office_mcp_session_token(secret, &token).as_deref(),
            Some(session_id)
        );
        assert!(verify_office_mcp_session_token("wrong_secret", &token).is_none());
        assert!(
            verify_office_mcp_session_token(
                secret,
                &token.replace("session_abcdef012345", "session_other")
            )
            .is_none()
        );
    }
}
