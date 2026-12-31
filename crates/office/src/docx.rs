use betteroffice_docx::{
    ContentControlsOptions, Document, ExportOptions, OpenOptions, PngTarget, RenderOptions,
    RevisionView, get_paragraph_text,
};
use vibex_core::{
    OFFICE_MAX_EDIT_BATCH_STEPS, OfficeDocxSummary, OfficeEditOperation, OfficeEditOutcome,
    OfficeEditRefusal, OfficeEditRequest, OfficeFontSubstitution, OfficeOutlineNode,
    OfficeOutlineNodeKind, OfficeOutlinePage, OfficeRenderedImage, OfficeSearchHit,
    OfficeSearchPage, VibexError, VibexResult, office_codes,
};

use crate::error::map_docx_error;
use crate::fonts::map_font_substitutions;
use crate::limits::validate_render_scale;

const MAX_DOCX_HISTORY_DEPTH: usize = 32;

pub struct DocxEngineSession {
    document: Document,
    undo_stack: Vec<Document>,
    redo_stack: Vec<Document>,
    dirty: bool,
    last_substitutions: Vec<OfficeFontSubstitution>,
}

impl DocxEngineSession {
    pub fn open(bytes: &[u8], options: &OpenOptions) -> VibexResult<Self> {
        let document =
            Document::open_with_options(bytes, options).map_err(|e| map_docx_error(&e))?;
        Ok(Self {
            document,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            dirty: false,
            last_substitutions: Vec::new(),
        })
    }

    pub fn doc_version(&self) -> String {
        self.document.version().to_string()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub const fn can_export_pdf(&self) -> bool {
        cfg!(feature = "pdf")
    }

    pub fn font_substitutions(&self) -> &[OfficeFontSubstitution] {
        &self.last_substitutions
    }

    pub fn summary(&self) -> OfficeDocxSummary {
        let structure = self.document.structure();
        let content_controls = self
            .document
            .list_content_controls(&ContentControlsOptions::default())
            .map(|snap| snap.controls.len())
            .unwrap_or(0);
        OfficeDocxSummary {
            body_paragraphs: structure.body_paragraphs,
            body_tables: structure.body_tables,
            sections: structure.sections,
            headers: structure.headers,
            footers: structure.footers,
            footnotes: structure.footnotes,
            endnotes: structure.endnotes,
            content_controls,
        }
    }

    pub fn read_outline(&self, cursor: usize, limit: usize) -> OfficeOutlinePage {
        let capped_limit = limit.clamp(1, 200);
        let mut all_items = Vec::new();

        for (idx, paragraph) in self.document.paragraphs().into_iter().enumerate() {
            let text = get_paragraph_text(paragraph);
            let trimmed = text.trim();
            let heading_level = detect_paragraph_heading_level(paragraph);
            if trimmed.is_empty() && heading_level.is_none() {
                continue;
            }
            let kind = if heading_level.is_some() {
                OfficeOutlineNodeKind::Heading
            } else {
                OfficeOutlineNodeKind::Paragraph
            };
            let anchor = paragraph
                .para_id
                .as_deref()
                .map(|id| format!("para:{id}"))
                .unwrap_or_else(|| format!("p{idx}"));
            let label = if let Some(level) = heading_level {
                format!("H{level}: {}", truncate_chars(trimmed, 80))
            } else {
                format!("Paragraph {}", idx + 1)
            };
            all_items.push(OfficeOutlineNode {
                anchor,
                kind,
                label,
                excerpt: (!trimmed.is_empty()).then(|| truncate_chars(trimmed, 160)),
                level: heading_level,
                page_or_slide: None,
            });
        }

        for (idx, table) in self.document.tables().into_iter().enumerate() {
            let row_count = table.rows.len();
            let col_count = table.rows.first().map_or(0, |row| row.cells.len());
            all_items.push(OfficeOutlineNode {
                anchor: format!("table:{idx}"),
                kind: OfficeOutlineNodeKind::Table,
                label: format!("Table {} ({row_count}x{col_count})", idx + 1),
                excerpt: None,
                level: None,
                page_or_slide: None,
            });
        }

        if let Ok(controls) = self
            .document
            .list_content_controls(&ContentControlsOptions::default())
        {
            for (idx, control) in controls.controls.iter().enumerate() {
                let title = control
                    .metadata
                    .alias
                    .as_deref()
                    .or(control.metadata.tag.as_deref())
                    .unwrap_or("Content Control");
                all_items.push(OfficeOutlineNode {
                    anchor: format!("sdt:{idx}"),
                    kind: OfficeOutlineNodeKind::ContentControl,
                    label: title.to_owned(),
                    excerpt: None,
                    level: None,
                    page_or_slide: None,
                });
            }
        }

        let total = all_items.len();
        let items: Vec<OfficeOutlineNode> = all_items
            .into_iter()
            .skip(cursor)
            .take(capped_limit)
            .collect();
        let next_cursor = (cursor + items.len() < total).then_some(cursor + items.len());

        OfficeOutlinePage {
            doc_version: self.doc_version(),
            items,
            next_cursor,
            total_items: total,
        }
    }

    pub fn search(&self, query: &str, case_sensitive: bool, limit: usize) -> OfficeSearchPage {
        let capped_limit = limit.clamp(1, 200);
        let needle = if case_sensitive {
            query.to_owned()
        } else {
            query.to_lowercase()
        };
        let mut hits = Vec::new();
        let mut truncated = false;

        if !needle.is_empty() {
            for (idx, paragraph) in self.document.paragraphs().into_iter().enumerate() {
                let text = get_paragraph_text(paragraph);
                let matched = if case_sensitive {
                    text.contains(&needle)
                } else {
                    text.to_lowercase().contains(&needle)
                };
                if matched {
                    if hits.len() >= capped_limit {
                        truncated = true;
                        break;
                    }
                    let anchor = paragraph
                        .para_id
                        .as_deref()
                        .map(|id| format!("para:{id}"))
                        .unwrap_or_else(|| format!("p{idx}"));
                    hits.push(OfficeSearchHit {
                        anchor,
                        location_label: format!("Paragraph {}", idx + 1),
                        excerpt: truncate_chars(text.trim(), 200),
                    });
                }
            }
        }

        OfficeSearchPage {
            doc_version: self.doc_version(),
            hits,
            truncated,
        }
    }

    pub fn apply_edits(&mut self, request: &OfficeEditRequest) -> VibexResult<OfficeEditOutcome> {
        if request.operations.is_empty() || request.operations.len() > OFFICE_MAX_EDIT_BATCH_STEPS {
            return Err(VibexError::validation(
                office_codes::EDIT_BATCH_TOO_LARGE,
                "Office edit batch must contain between 1 and 128 operations",
            ));
        }

        let current_version = self.doc_version();
        if request.expect_version != current_version {
            return Ok(OfficeEditOutcome {
                applied: false,
                doc_version: current_version,
                recalculated_cells: 0,
                cycle_cells: 0,
                unevaluated_cells: 0,
                refusal: Some(OfficeEditRefusal {
                    code: office_codes::STALE_VERSION.to_owned(),
                    message: "Document version changed since the edit target was read".to_owned(),
                    step_index: None,
                    anchor: None,
                }),
            });
        }

        let checkpoint = self.document.fork();
        for (step_idx, op) in request.operations.iter().enumerate() {
            let result = match op {
                OfficeEditOperation::DocxReplaceParagraphText {
                    paragraph_index,
                    text,
                } => self
                    .document
                    .replace_paragraph_text_at(*paragraph_index, text)
                    .map(|_| ())
                    .map_err(|e| (format!("p{paragraph_index}"), map_docx_error(&e))),
                OfficeEditOperation::DocxReplaceParagraphById { paragraph_id, text } => self
                    .document
                    .replace_paragraph_text(paragraph_id, text)
                    .map(|_| ())
                    .map_err(|e| (format!("para:{paragraph_id}"), map_docx_error(&e))),
                _ => Err((
                    String::new(),
                    VibexError::validation(
                        office_codes::EDIT_REFUSED,
                        "Edit operation does not apply to a DOCX document",
                    ),
                )),
            };

            if let Err((anchor, err)) = result {
                self.document.replace_state(&checkpoint);
                return Ok(OfficeEditOutcome {
                    applied: false,
                    doc_version: self.doc_version(),
                    recalculated_cells: 0,
                    cycle_cells: 0,
                    unevaluated_cells: 0,
                    refusal: Some(OfficeEditRefusal {
                        code: err.code,
                        message: err.message,
                        step_index: Some(step_idx),
                        anchor: (!anchor.is_empty()).then_some(anchor),
                    }),
                });
            }
        }

        if self.undo_stack.len() >= MAX_DOCX_HISTORY_DEPTH {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(checkpoint);
        self.redo_stack.clear();
        self.dirty = true;

        Ok(OfficeEditOutcome {
            applied: true,
            doc_version: self.doc_version(),
            recalculated_cells: 0,
            cycle_cells: 0,
            unevaluated_cells: 0,
            refusal: None,
        })
    }

    pub fn step_history(&mut self, redo: bool) -> bool {
        if redo {
            let Some(next) = self.redo_stack.pop() else {
                return false;
            };
            let current = self.document.fork();
            self.undo_stack.push(current);
            self.document.replace_state(&next);
            self.dirty = true;
            true
        } else {
            let Some(prev) = self.undo_stack.pop() else {
                return false;
            };
            let current = self.document.fork();
            self.redo_stack.push(current);
            self.document.replace_state(&prev);
            self.dirty = !self.undo_stack.is_empty();
            true
        }
    }

    pub fn render_page(
        &mut self,
        page_index: usize,
        scale: f32,
    ) -> VibexResult<OfficeRenderedImage> {
        let scale = validate_render_scale(scale)?;
        let rendered = self
            .document
            .render_png(
                PngTarget { page: page_index },
                &RenderOptions {
                    scale,
                    ..RenderOptions::default()
                },
            )
            .map_err(|e| map_docx_error(&e))?;

        let substitutions = map_font_substitutions(&rendered.substitutions);
        self.last_substitutions.clone_from(&substitutions);

        let (width_px, height_px) = parse_png_ihdr_dimensions(&rendered.bytes).unwrap_or((1, 1));
        let page_width_pt = (width_px as f32 / scale) * 72.0 / 96.0;
        let page_height_pt = (height_px as f32 / scale) * 72.0 / 96.0;

        Ok(OfficeRenderedImage {
            target_key: format!("docx:page:{page_index}"),
            width_px,
            height_px,
            page_width_pt,
            page_height_pt,
            png_bytes: rendered.bytes,
            interactive_boxes: Vec::new(),
            font_substitutions: substitutions,
        })
    }

    #[cfg(feature = "pdf")]
    pub fn export_pdf(&self) -> VibexResult<(Vec<u8>, Vec<String>)> {
        let options = betteroffice_docx::PdfOptions::default().max_bytes(128 * 1024 * 1024);
        let export = self
            .document
            .export_pdf(&options)
            .map_err(|e| map_docx_error(&e))?;
        let warnings = export
            .warnings
            .into_iter()
            .map(|w| format!("{w:?}"))
            .collect();
        Ok((export.bytes, warnings))
    }

    #[cfg(not(feature = "pdf"))]
    pub fn export_pdf(&self) -> VibexResult<(Vec<u8>, Vec<String>)> {
        Err(VibexError::capability(
            office_codes::EXPORT_UNSUPPORTED,
            "DOCX PDF export is not compiled into this build",
        ))
    }

    pub fn export_markdown(&self) -> VibexResult<String> {
        let options = ExportOptions::new(RevisionView::Accepted);
        let md = self
            .document
            .export_markdown(&options)
            .map_err(|e| map_docx_error(&e))?;
        Ok(md.markdown)
    }

    pub fn read_anchor(&self, anchor: &str) -> VibexResult<String> {
        let trimmed = anchor.trim();
        if let Some(para_id) = trimmed.strip_prefix("para:") {
            let paragraph = self.document.paragraph(para_id).ok_or_else(|| {
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Requested DOCX paragraph id was not found",
                )
            })?;
            return Ok(get_paragraph_text(paragraph));
        }
        if let Some(rest) = trimmed.strip_prefix('p') {
            if let Some((start_s, end_s)) = rest.split_once("..") {
                let start = start_s.parse::<usize>().map_err(|_| {
                    VibexError::validation(
                        office_codes::TARGET_OUT_OF_BOUNDS,
                        "Invalid DOCX paragraph range start",
                    )
                })?;
                let end = end_s
                    .strip_prefix('p')
                    .unwrap_or(end_s)
                    .parse::<usize>()
                    .map_err(|_| {
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Invalid DOCX paragraph range end",
                        )
                    })?;
                let paragraphs = self.document.paragraphs();
                if start > end || end >= paragraphs.len() {
                    return Err(VibexError::validation(
                        office_codes::TARGET_OUT_OF_BOUNDS,
                        "DOCX paragraph range is out of bounds",
                    ));
                }
                let lines: Vec<String> = paragraphs[start..=end]
                    .iter()
                    .map(|p| get_paragraph_text(p))
                    .collect();
                return Ok(lines.join("\n\n"));
            }
            if let Ok(index) = rest.parse::<usize>() {
                let paragraphs = self.document.paragraphs();
                let paragraph = paragraphs.get(index).ok_or_else(|| {
                    VibexError::validation(
                        office_codes::TARGET_OUT_OF_BOUNDS,
                        "DOCX paragraph index is out of bounds",
                    )
                })?;
                return Ok(get_paragraph_text(paragraph));
            }
        }
        Err(VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            "Unrecognized DOCX anchor format (expected p<index>, p<start>..p<end>, or para:<id>)",
        ))
    }

    pub fn save_bytes(&self) -> VibexResult<Vec<u8>> {
        self.document.save().map_err(|e| map_docx_error(&e))
    }
}

fn parse_png_ihdr_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let width = u32::from_be_bytes(png[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(png[20..24].try_into().ok()?);
    Some((width, height))
}

fn detect_paragraph_heading_level(paragraph: &betteroffice_docx::Paragraph) -> Option<u8> {
    let fmt = paragraph.formatting.as_ref()?;
    if let Some(level) = fmt.outline_level
        && level.is_finite()
        && (0.0..=5.0).contains(&level)
    {
        return Some((level as u8) + 1);
    }
    let style_id = fmt.style_id.as_deref()?;
    let lower = style_id.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("heading") {
        let level = rest.trim().parse::<u8>().ok()?;
        if (1..=6).contains(&level) {
            return Some(level);
        }
    }
    None
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}
