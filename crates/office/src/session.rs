use std::path::Path;

use sha2::{Digest, Sha256};
use vibex_core::{
    OfficeAccessMode, OfficeCreateKind, OfficeDocumentSnapshot, OfficeEditOutcome,
    OfficeEditRequest, OfficeEngineFamily, OfficeFormatSummary, OfficeMetafilePayload,
    OfficeOutlinePage, OfficeProposalSummary, OfficeRenderTarget, OfficeRenderedImage,
    OfficeSearchPage, OfficeSessionId, OfficeSheetViewport, OfficeUnsupportedSummary,
    OfficeVariantRole, OfficeVerifyReport, VibexError, VibexResult, WorkspaceId, office_codes,
};

use crate::blank::{generate_blank_ooxml, instantiate_from_template};
use crate::docx::DocxEngineSession;
use crate::fonts::{HybridFontProvider, OfficeFontConfig};
use crate::metafile::{convert_metafile_to_svg, summarize_metafile};
use crate::ods_fallback::OdsReadOnlyWorkbook;
use crate::pptx::PptxEngineSession;
use crate::variants::{
    DetectedOfficeFormat, DetectedOoxmlPackage, export_macro_free_copy_bytes,
    prepare_ooxml_engine_bytes, restore_authored_main_content_type, sniff_office_bytes,
};
use crate::verify::verify_ooxml_round_trip;
use crate::xlsx::XlsxEngineSession;

enum SessionEngineBackend {
    Docx(Box<DocxEngineSession>),
    Xlsx(Box<XlsxEngineSession>),
    Pptx(Box<PptxEngineSession>),
    Ods(Box<OdsReadOnlyWorkbook>),
    Metafile(OfficeMetafilePayload),
    Unsupported {
        version: String,
        reason_code: String,
        system_open_available: bool,
    },
}

pub struct OfficeDocumentSession {
    session_id: OfficeSessionId,
    workspace_id: Option<WorkspaceId>,
    path: Option<String>,
    fs_revision: Option<String>,
    source_bytes: Vec<u8>,
    detected_extension: String,
    engine: OfficeEngineFamily,
    role: OfficeVariantRole,
    access_mode: OfficeAccessMode,
    ooxml_package: Option<DetectedOoxmlPackage>,
    backend: SessionEngineBackend,
    proposals: Vec<OfficeProposalSummary>,
}

impl OfficeDocumentSession {
    pub fn open_bytes(
        workspace_id: Option<WorkspaceId>,
        path: Option<String>,
        fs_revision: Option<String>,
        bytes: Vec<u8>,
        instantiate_template_as_new: bool,
        font_config: Option<&OfficeFontConfig>,
    ) -> VibexResult<Self> {
        let path_ref = path.as_deref().map(Path::new);
        let sniffed = sniff_office_bytes(&bytes, path_ref)?;
        let open_options = match font_config {
            Some(cfg) => HybridFontProvider::open_options_for_config(cfg),
            None => HybridFontProvider::default_open_options(),
        };
        let session_id = OfficeSessionId::new();

        match sniffed {
            DetectedOfficeFormat::Ooxml(pkg_info) => {
                let (engine_bytes, effective_pkg) =
                    prepare_ooxml_engine_bytes(&bytes, &pkg_info, instantiate_template_as_new)?;
                let effective_path = if instantiate_template_as_new
                    && matches!(
                        pkg_info.role,
                        OfficeVariantRole::Template | OfficeVariantRole::Slideshow
                    ) {
                    None
                } else {
                    path
                };
                let effective_source = if effective_path.is_none() {
                    engine_bytes.clone()
                } else {
                    bytes
                };

                let backend = match effective_pkg.engine {
                    OfficeEngineFamily::Docx => SessionEngineBackend::Docx(Box::new(
                        DocxEngineSession::open(&engine_bytes, &open_options)?,
                    )),
                    OfficeEngineFamily::Xlsx => SessionEngineBackend::Xlsx(Box::new(
                        XlsxEngineSession::open(&engine_bytes, &open_options)?,
                    )),
                    OfficeEngineFamily::Pptx => SessionEngineBackend::Pptx(Box::new(
                        PptxEngineSession::open(&engine_bytes, &open_options)?,
                    )),
                    _ => unreachable!("OOXML classification only yields Docx, Xlsx, or Pptx"),
                };

                Ok(Self {
                    session_id,
                    workspace_id,
                    path: effective_path,
                    fs_revision,
                    source_bytes: effective_source,
                    detected_extension: effective_pkg.detected_extension.clone(),
                    engine: effective_pkg.engine,
                    role: effective_pkg.role,
                    access_mode: effective_pkg.access_mode,
                    ooxml_package: Some(effective_pkg),
                    backend,
                    proposals: Vec::new(),
                })
            }
            DetectedOfficeFormat::Metafile {
                detected_extension, ..
            } => {
                let payload = convert_metafile_to_svg(&bytes)?;
                Ok(Self {
                    session_id,
                    workspace_id,
                    path,
                    fs_revision,
                    source_bytes: bytes,
                    detected_extension,
                    engine: OfficeEngineFamily::Metafile,
                    role: OfficeVariantRole::Document,
                    access_mode: OfficeAccessMode::ReadOnlyFormat,
                    ooxml_package: None,
                    backend: SessionEngineBackend::Metafile(payload),
                    proposals: Vec::new(),
                })
            }
            DetectedOfficeFormat::OdsReadOnly => {
                let version = hash_version(&bytes);
                let ods = OdsReadOnlyWorkbook::open(&bytes, version)?;
                Ok(Self {
                    session_id,
                    workspace_id,
                    path,
                    fs_revision,
                    source_bytes: bytes,
                    detected_extension: "ods".to_owned(),
                    engine: OfficeEngineFamily::OdsReadOnly,
                    role: OfficeVariantRole::Document,
                    access_mode: OfficeAccessMode::ReadOnlyFormat,
                    ooxml_package: None,
                    backend: SessionEngineBackend::Ods(Box::new(ods)),
                    proposals: Vec::new(),
                })
            }
            DetectedOfficeFormat::VsdxReserved { detected_extension } => {
                let version = hash_version(&bytes);
                Ok(Self {
                    session_id,
                    workspace_id,
                    path,
                    fs_revision,
                    source_bytes: bytes,
                    detected_extension,
                    engine: OfficeEngineFamily::VsdxReserved,
                    role: OfficeVariantRole::Document,
                    access_mode: OfficeAccessMode::ReadOnlyFormat,
                    ooxml_package: None,
                    backend: SessionEngineBackend::Unsupported {
                        version,
                        reason_code: office_codes::VSDX_RESERVED.to_owned(),
                        system_open_available: true,
                    },
                    proposals: Vec::new(),
                })
            }
            DetectedOfficeFormat::LegacyUnsupported {
                detected_extension,
                reason_code,
            } => {
                let version = hash_version(&bytes);
                Ok(Self {
                    session_id,
                    workspace_id,
                    path,
                    fs_revision,
                    source_bytes: bytes,
                    detected_extension,
                    engine: OfficeEngineFamily::LegacyUnsupported,
                    role: OfficeVariantRole::Document,
                    access_mode: OfficeAccessMode::ReadOnlyFormat,
                    ooxml_package: None,
                    backend: SessionEngineBackend::Unsupported {
                        version,
                        reason_code: reason_code.to_owned(),
                        system_open_available: true,
                    },
                    proposals: Vec::new(),
                })
            }
        }
    }

    pub fn create_new(
        workspace_id: Option<WorkspaceId>,
        kind: OfficeCreateKind,
        template_bytes: Option<&[u8]>,
        font_config: Option<&OfficeFontConfig>,
    ) -> VibexResult<Self> {
        let bytes = match template_bytes {
            Some(tpl) => instantiate_from_template(tpl, Some(kind))?.1,
            None => generate_blank_ooxml(kind)?,
        };
        Self::open_bytes(workspace_id, None, None, bytes, false, font_config)
    }

    pub fn session_id(&self) -> &OfficeSessionId {
        &self.session_id
    }

    pub fn access_mode(&self) -> OfficeAccessMode {
        self.access_mode
    }

    pub fn engine(&self) -> OfficeEngineFamily {
        self.engine
    }

    pub fn snapshot(&self) -> VibexResult<OfficeDocumentSnapshot> {
        let (doc_version, dirty, can_undo, can_redo, can_export_pdf, summary, font_substitutions) =
            match &self.backend {
                SessionEngineBackend::Docx(docx) => (
                    docx.doc_version(),
                    docx.is_dirty(),
                    docx.can_undo(),
                    docx.can_redo(),
                    docx.can_export_pdf(),
                    OfficeFormatSummary::Docx(docx.summary()),
                    docx.font_substitutions().to_vec(),
                ),
                SessionEngineBackend::Xlsx(xlsx) => (
                    xlsx.doc_version(),
                    xlsx.is_dirty(),
                    xlsx.can_undo(),
                    xlsx.can_redo(),
                    xlsx.can_export_pdf(),
                    OfficeFormatSummary::Xlsx(xlsx.summary()?),
                    xlsx.font_substitutions().to_vec(),
                ),
                SessionEngineBackend::Pptx(pptx) => (
                    pptx.doc_version(),
                    pptx.is_dirty(),
                    pptx.can_undo(),
                    pptx.can_redo(),
                    pptx.can_export_pdf(),
                    OfficeFormatSummary::Pptx(pptx.summary()?),
                    pptx.font_substitutions().to_vec(),
                ),
                SessionEngineBackend::Ods(ods) => (
                    ods.doc_version.clone(),
                    false,
                    false,
                    false,
                    false,
                    OfficeFormatSummary::Ods(ods.summary()),
                    Vec::new(),
                ),
                SessionEngineBackend::Metafile(payload) => (
                    hash_version(&payload.svg_bytes),
                    false,
                    false,
                    false,
                    false,
                    OfficeFormatSummary::Metafile(summarize_metafile(payload)),
                    Vec::new(),
                ),
                SessionEngineBackend::Unsupported {
                    version,
                    reason_code,
                    system_open_available,
                } => (
                    version.clone(),
                    false,
                    false,
                    false,
                    false,
                    OfficeFormatSummary::Unsupported(OfficeUnsupportedSummary {
                        reason_code: reason_code.clone(),
                        system_open_available: *system_open_available,
                    }),
                    Vec::new(),
                ),
            };

        Ok(OfficeDocumentSnapshot {
            session_id: self.session_id.clone(),
            workspace_id: self.workspace_id.clone(),
            path: self.path.clone(),
            detected_extension: self.detected_extension.clone(),
            engine: self.engine,
            role: self.role,
            access_mode: self.access_mode,
            doc_version,
            fs_revision: self.fs_revision.clone(),
            dirty,
            can_undo,
            can_redo,
            can_export_pdf,
            summary,
            proposals: self.proposals.clone(),
            font_substitutions,
        })
    }

    pub fn unlock_template_in_place(&mut self) -> VibexResult<OfficeDocumentSnapshot> {
        match self.access_mode {
            OfficeAccessMode::TemplateDefaultNew {
                can_unlock_in_place: true,
            } => {
                self.access_mode = OfficeAccessMode::Editable;
                if let Some(pkg) = &mut self.ooxml_package {
                    pkg.access_mode = OfficeAccessMode::Editable;
                }
                self.snapshot()
            }
            OfficeAccessMode::Editable => self.snapshot(),
            OfficeAccessMode::ReadOnlyMacroPackage => Err(VibexError::capability(
                office_codes::MACRO_PACKAGE_READ_ONLY,
                "Macro-enabled packages cannot be unlocked for in-place editing",
            )),
            OfficeAccessMode::ReadOnlySignedPackage => Err(VibexError::capability(
                office_codes::SIGNED_PACKAGE_READ_ONLY,
                "Digitally signed packages cannot be unlocked for in-place editing",
            )),
            _ => Err(VibexError::capability(
                office_codes::READ_ONLY_FORMAT,
                "Format is read-only and cannot be unlocked for editing",
            )),
        }
    }

    pub fn read_outline(&self, cursor: usize, limit: usize) -> VibexResult<OfficeOutlinePage> {
        match &self.backend {
            SessionEngineBackend::Docx(docx) => Ok(docx.read_outline(cursor, limit)),
            SessionEngineBackend::Xlsx(xlsx) => xlsx.read_outline(cursor, limit),
            SessionEngineBackend::Pptx(pptx) => pptx.read_outline(cursor, limit),
            SessionEngineBackend::Ods(ods) => Ok(ods.read_outline(cursor, limit)),
            _ => Err(VibexError::capability(
                office_codes::EXPORT_UNSUPPORTED,
                "Outline navigation is only available for document, workbook, and presentation formats",
            )),
        }
    }

    pub fn read_xlsx_viewport(
        &self,
        sheet_index: usize,
        row_start: u32,
        col_start: u32,
        row_count: u32,
        col_count: u32,
        selection_range_a1: Option<&str>,
    ) -> VibexResult<OfficeSheetViewport> {
        match &self.backend {
            SessionEngineBackend::Xlsx(xlsx) => xlsx.read_viewport(
                sheet_index,
                row_start,
                col_start,
                row_count,
                col_count,
                selection_range_a1,
            ),
            SessionEngineBackend::Ods(ods) => {
                ods.read_viewport(sheet_index, row_start, col_start, row_count, col_count)
            }
            _ => Err(VibexError::validation(
                office_codes::FORMAT_UNRECOGNIZED,
                "Spreadsheet viewport reading requires an XLSX or ODS session",
            )),
        }
    }

    pub fn read_metafile(&self) -> VibexResult<OfficeMetafilePayload> {
        match &self.backend {
            SessionEngineBackend::Metafile(payload) => Ok(payload.clone()),
            _ => Err(VibexError::validation(
                office_codes::FORMAT_UNRECOGNIZED,
                "Metafile SVG reading requires an EMF or WMF session",
            )),
        }
    }

    pub fn search(
        &self,
        query: &str,
        case_sensitive: bool,
        limit: usize,
    ) -> VibexResult<OfficeSearchPage> {
        match &self.backend {
            SessionEngineBackend::Docx(docx) => Ok(docx.search(query, case_sensitive, limit)),
            SessionEngineBackend::Xlsx(xlsx) => Ok(xlsx.search(query, case_sensitive, limit)),
            SessionEngineBackend::Pptx(pptx) => pptx.search(query, case_sensitive, limit),
            SessionEngineBackend::Ods(ods) => Ok(ods.search(query, case_sensitive, limit)),
            _ => Err(VibexError::capability(
                office_codes::EXPORT_UNSUPPORTED,
                "Text search is unsupported for this Office format",
            )),
        }
    }

    pub fn render_target(
        &mut self,
        target: &OfficeRenderTarget,
        scale: f32,
    ) -> VibexResult<OfficeRenderedImage> {
        match (&mut self.backend, target) {
            (SessionEngineBackend::Docx(docx), OfficeRenderTarget::DocxPage { page_index }) => {
                docx.render_page(*page_index, scale)
            }
            (SessionEngineBackend::Pptx(pptx), OfficeRenderTarget::PptxSlide { slide_index }) => {
                pptx.render_slide(*slide_index, scale)
            }
            (
                SessionEngineBackend::Xlsx(xlsx),
                OfficeRenderTarget::XlsxSheetUsedRange { .. }
                | OfficeRenderTarget::XlsxRange { .. },
            ) => xlsx.render_target(target, scale),
            _ => Err(VibexError::validation(
                office_codes::FORMAT_UNRECOGNIZED,
                "Render target does not match the active Office document engine",
            )),
        }
    }

    pub fn apply_edits(&mut self, request: &OfficeEditRequest) -> VibexResult<OfficeEditOutcome> {
        self.ensure_editable_in_place()?;
        match &mut self.backend {
            SessionEngineBackend::Docx(docx) => docx.apply_edits(request),
            SessionEngineBackend::Xlsx(xlsx) => xlsx.apply_edits(request),
            SessionEngineBackend::Pptx(pptx) => pptx.apply_edits(request),
            _ => Err(VibexError::capability(
                office_codes::READ_ONLY_FORMAT,
                "Active Office format is read-only",
            )),
        }
    }

    pub fn step_history(&mut self, redo: bool) -> VibexResult<OfficeDocumentSnapshot> {
        self.ensure_editable_in_place()?;
        let _ = match &mut self.backend {
            SessionEngineBackend::Docx(docx) => docx.step_history(redo),
            SessionEngineBackend::Xlsx(xlsx) => xlsx.step_history(redo)?,
            SessionEngineBackend::Pptx(pptx) => pptx.step_history(redo),
            _ => false,
        };
        self.snapshot()
    }

    pub fn verify(&self) -> VibexResult<OfficeVerifyReport> {
        let (saved, warnings) = self.serialize_working_ooxml_bytes()?;
        verify_ooxml_round_trip(&self.source_bytes, &saved, self.engine, warnings)
    }

    pub fn save_in_place_bytes(&mut self) -> VibexResult<(Vec<u8>, OfficeVerifyReport)> {
        self.ensure_editable_in_place()?;
        let (saved, warnings) = self.serialize_working_ooxml_bytes()?;
        let report = verify_ooxml_round_trip(&self.source_bytes, &saved, self.engine, warnings)?;
        self.source_bytes.clone_from(&saved);
        match &mut self.backend {
            SessionEngineBackend::Docx(docx) => docx.mark_clean(),
            SessionEngineBackend::Xlsx(xlsx) => xlsx.mark_clean(),
            SessionEngineBackend::Pptx(pptx) => pptx.mark_clean(),
            _ => {}
        }
        Ok((saved, report))
    }

    pub fn save_macro_free_copy_bytes(&self) -> VibexResult<(String, Vec<u8>, OfficeVerifyReport)> {
        let Some(pkg) = &self.ooxml_package else {
            return Err(VibexError::capability(
                office_codes::EXPORT_UNSUPPORTED,
                "Macro-free copy export requires an OOXML package",
            ));
        };
        if !pkg.is_macro_package {
            return Err(VibexError::validation(
                office_codes::EXPORT_UNSUPPORTED,
                "Source package does not carry macros; use standard Save instead",
            ));
        }
        let (ext, sanitized) = export_macro_free_copy_bytes(&self.source_bytes, pkg)?;
        let report =
            verify_ooxml_round_trip(&self.source_bytes, &sanitized, self.engine, Vec::new())?;
        Ok((ext, sanitized, report))
    }

    pub fn export_pdf_bytes(&self) -> VibexResult<(Vec<u8>, Vec<String>)> {
        match &self.backend {
            SessionEngineBackend::Docx(docx) => docx.export_pdf(),
            _ => Err(VibexError::capability(
                office_codes::EXPORT_UNSUPPORTED,
                "Direct vector PDF export is currently supported for DOCX documents only",
            )),
        }
    }

    pub fn export_markdown(&self) -> VibexResult<String> {
        match &self.backend {
            SessionEngineBackend::Docx(docx) => docx.export_markdown(),
            SessionEngineBackend::Xlsx(xlsx) => xlsx.export_markdown(),
            SessionEngineBackend::Pptx(pptx) => pptx.export_markdown(),
            _ => Err(VibexError::capability(
                office_codes::EXPORT_UNSUPPORTED,
                "Markdown export is supported for DOCX, XLSX, and PPTX documents",
            )),
        }
    }

    fn serialize_working_ooxml_bytes(&self) -> VibexResult<(Vec<u8>, Vec<String>)> {
        let (raw_saved, warnings) = match &self.backend {
            SessionEngineBackend::Docx(docx) => (docx.save_bytes()?, Vec::new()),
            SessionEngineBackend::Xlsx(xlsx) => xlsx.save_bytes()?,
            SessionEngineBackend::Pptx(pptx) => (pptx.save_bytes()?, Vec::new()),
            _ => {
                return Err(VibexError::capability(
                    office_codes::READ_ONLY_FORMAT,
                    "Only OOXML sessions support package serialization",
                ));
            }
        };
        let restored = match &self.ooxml_package {
            Some(pkg) => restore_authored_main_content_type(&raw_saved, pkg)?,
            None => raw_saved,
        };
        Ok((restored, warnings))
    }

    fn ensure_editable_in_place(&self) -> VibexResult<()> {
        match self.access_mode {
            OfficeAccessMode::Editable => Ok(()),
            OfficeAccessMode::TemplateDefaultNew { .. } => Err(VibexError::capability(
                office_codes::TEMPLATE_LOCKED,
                "Template is opened in new-document protection mode; instantiate a new file or explicitly unlock template editing first",
            )),
            OfficeAccessMode::ReadOnlyMacroPackage => Err(VibexError::capability(
                office_codes::MACRO_PACKAGE_READ_ONLY,
                "Macro-enabled packages are read-only in Vibex; save a macro-free copy to edit",
            )),
            OfficeAccessMode::ReadOnlySignedPackage => Err(VibexError::capability(
                office_codes::SIGNED_PACKAGE_READ_ONLY,
                "Digitally signed OOXML packages are read-only to preserve signature integrity",
            )),
            OfficeAccessMode::ReadOnlyFormat => Err(VibexError::capability(
                office_codes::READ_ONLY_FORMAT,
                "This Office format is read-only",
            )),
        }
    }
}

fn hash_version(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}
