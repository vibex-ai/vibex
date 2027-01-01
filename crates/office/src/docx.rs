use betteroffice_docx::{
    BlockContent, ContentControlsOptions, Document, EditRequest as DocxBatchEditRequest,
    ExportOptions, OpenOptions, ParagraphContent, PngTarget, RenderOptions, RevisionView,
    content_controls::ControlValue, get_paragraph_text,
};
use serde_json::json;
use vibex_core::{
    OFFICE_MAX_EDIT_BATCH_STEPS, OfficeDocxFlowBlock, OfficeDocxSummary, OfficeDocxTableCell,
    OfficeEditOperation, OfficeEditOutcome, OfficeEditRefusal, OfficeEditRequest,
    OfficeFontSubstitution, OfficeHitBox, OfficeHitBoxKind, OfficeOutlineNode,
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
                let excerpt = match &control.value {
                    ControlValue::Text { text } => {
                        let trimmed = text.trim();
                        (!trimmed.is_empty()).then(|| truncate_chars(trimmed, 120))
                    }
                    ControlValue::Checkbox { checked } => Some(if *checked {
                        "[x]".to_owned()
                    } else {
                        "[ ]".to_owned()
                    }),
                    ControlValue::Unavailable { .. } => None,
                };
                all_items.push(OfficeOutlineNode {
                    anchor: format!("sdt:{idx}"),
                    kind: OfficeOutlineNodeKind::ContentControl,
                    label: title.to_owned(),
                    excerpt,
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
        let docx_blocks = if cursor == 0 {
            self.extract_flow_blocks(320)
        } else {
            Vec::new()
        };

        OfficeOutlinePage {
            doc_version: self.doc_version(),
            items,
            next_cursor,
            total_items: total,
            docx_blocks,
        }
    }

    fn extract_flow_blocks(&self, max_blocks: usize) -> Vec<OfficeDocxFlowBlock> {
        let mut blocks = Vec::new();
        let mut body_para_idx = 0usize;
        let mut table_idx = 0usize;

        for block in &self.document.body().content {
            if blocks.len() >= max_blocks {
                break;
            }
            match block {
                BlockContent::Paragraph(para) => {
                    let current_idx = body_para_idx;
                    body_para_idx = body_para_idx.saturating_add(1);
                    let text = get_paragraph_text(para);
                    let trimmed = text.trim();
                    let heading_level = detect_paragraph_heading_level(para);
                    if trimmed.is_empty() && heading_level.is_none() {
                        continue;
                    }
                    let anchor = para
                        .para_id
                        .as_deref()
                        .map(|id| format!("para:{id}"))
                        .unwrap_or_else(|| format!("p{current_idx}"));
                    let style_id = para.formatting.as_ref().and_then(|f| f.style_id.clone());
                    let is_list_item = para.list_rendering.is_some();
                    let (bold, italic, underline, strike) = inspect_paragraph_run_marks(para);

                    blocks.push(OfficeDocxFlowBlock::Paragraph {
                        anchor,
                        para_id: para.para_id.clone(),
                        text: trimmed.to_owned(),
                        heading_level,
                        style_id,
                        is_list_item,
                        bold,
                        italic,
                        underline,
                        strike,
                    });
                }
                BlockContent::Table(table) => {
                    let cur_table = table_idx;
                    table_idx = table_idx.saturating_add(1);
                    let mut rows_out = Vec::with_capacity(table.rows.len().min(64));
                    for (r_idx, row) in table.rows.iter().take(64).enumerate() {
                        let mut cells_out = Vec::with_capacity(row.cells.len().min(20));
                        for cell in row.cells.iter().take(20) {
                            let mut cell_lines = Vec::new();
                            let mut first_anchor: Option<String> = None;
                            let mut any_bold = r_idx == 0;
                            for cb in &cell.content {
                                if let BlockContent::Paragraph(cp) = cb {
                                    if first_anchor.is_none() {
                                        first_anchor =
                                            cp.para_id.as_deref().map(|id| format!("para:{id}"));
                                    }
                                    let (b, _, _, _) = inspect_paragraph_run_marks(cp);
                                    if b {
                                        any_bold = true;
                                    }
                                    let t = get_paragraph_text(cp);
                                    let tt = t.trim();
                                    if !tt.is_empty() {
                                        cell_lines.push(tt.to_owned());
                                    }
                                }
                            }
                            cells_out.push(OfficeDocxTableCell {
                                para_anchor: first_anchor,
                                text: cell_lines.join("\n"),
                                bold: any_bold,
                            });
                        }
                        rows_out.push(cells_out);
                    }
                    blocks.push(OfficeDocxFlowBlock::Table {
                        anchor: format!("table:{cur_table}"),
                        rows: rows_out,
                    });
                }
                _ => {}
            }
        }

        blocks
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
        self.apply_edits_with_suggestion(request, None)
    }

    pub fn apply_edits_with_suggestion(
        &mut self,
        request: &OfficeEditRequest,
        tracked_author: Option<&str>,
    ) -> VibexResult<OfficeEditOutcome> {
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
            let result = self.apply_single_docx_op(op, tracked_author);

            if let Err(boxed) = result {
                let (anchor, err) = *boxed;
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

    fn resolve_paragraph_id_for_anchor(
        &self,
        anchor: &str,
    ) -> Result<String, Box<(String, VibexError)>> {
        let trimmed = anchor.trim();
        if let Some(pid) = trimmed.strip_prefix("para:") {
            return Ok(pid.to_owned());
        }
        if let Some(idx_str) = trimmed.strip_prefix('p')
            && let Ok(idx) = idx_str.parse::<usize>()
        {
            let paragraphs = self.document.paragraphs();
            let para = paragraphs.get(idx).ok_or_else(|| {
                Box::new((
                    trimmed.to_owned(),
                    VibexError::validation(
                        office_codes::TARGET_OUT_OF_BOUNDS,
                        "DOCX paragraph index is out of bounds",
                    ),
                ))
            })?;
            if let Some(pid) = para.para_id.as_deref() {
                return Ok(pid.to_owned());
            }
        }
        Err(Box::new((
            trimmed.to_owned(),
            VibexError::capability(
                office_codes::EDIT_REFUSED,
                "Target paragraph does not expose a stable OOXML w14:paraId for structural editing",
            ),
        )))
    }

    fn run_docx_json_step(
        &mut self,
        anchor: String,
        step_value: serde_json::Value,
    ) -> Result<(), Box<(String, VibexError)>> {
        let payload = json!({
            "expectVersion": self.doc_version(),
            "steps": [step_value],
        });
        let raw = payload.to_string();
        let parsed = DocxBatchEditRequest::from_json(&raw).map_err(|e| {
            Box::new((
                anchor.clone(),
                VibexError::validation(office_codes::EDIT_REFUSED, e.to_string()),
            ))
        })?;
        let batch_req = parsed.map_err(|failure| {
            Box::new((
                anchor.clone(),
                VibexError::validation(office_codes::EDIT_REFUSED, failure.message),
            ))
        })?;
        match self
            .document
            .apply_edits(&batch_req)
            .map_err(|e| Box::new((anchor.clone(), map_docx_error(&e))))?
        {
            Ok(_) => Ok(()),
            Err(refusal) => Err(Box::new((
                anchor,
                VibexError::capability(office_codes::EDIT_REFUSED, refusal.failure.message),
            ))),
        }
    }

    fn apply_single_docx_op(
        &mut self,
        op: &OfficeEditOperation,
        tracked_author: Option<&str>,
    ) -> Result<(), Box<(String, VibexError)>> {
        let suggest_obj = tracked_author.map(|author| {
            json!({
                "author": author,
                "date": "2027-01-01T00:00:00Z",
            })
        });

        match op {
            OfficeEditOperation::DocxReplaceParagraphText {
                paragraph_index,
                text,
            } => {
                let anchor = format!("p{paragraph_index}");
                if let Some(suggest) = suggest_obj
                    && let Ok(para_id) = self.resolve_paragraph_id_for_anchor(&anchor)
                {
                    let step = json!({
                        "op": "replaceText",
                        "target": {
                            "kind": "paragraph",
                            "story": "body",
                            "paraId": para_id,
                        },
                        "text": text,
                        "suggest": suggest,
                    });
                    if self.run_docx_json_step(anchor.clone(), step).is_ok() {
                        return Ok(());
                    }
                }
                self.document
                    .replace_paragraph_text_at(*paragraph_index, text)
                    .map(|_| ())
                    .map_err(|e| Box::new((anchor, map_docx_error(&e))))
            }
            OfficeEditOperation::DocxReplaceParagraphById { paragraph_id, text } => {
                let anchor = format!("para:{paragraph_id}");
                if let Some(suggest) = suggest_obj {
                    let step = json!({
                        "op": "replaceText",
                        "target": {
                            "kind": "paragraph",
                            "story": "body",
                            "paraId": paragraph_id,
                        },
                        "text": text,
                        "suggest": suggest,
                    });
                    if self.run_docx_json_step(anchor.clone(), step).is_ok() {
                        return Ok(());
                    }
                }
                self.document
                    .replace_paragraph_text(paragraph_id, text)
                    .map(|_| ())
                    .map_err(|e| Box::new((anchor, map_docx_error(&e))))
            }
            OfficeEditOperation::DocxInsertParagraph {
                after_anchor,
                text,
                style_id,
            } => {
                let para_id = self.resolve_paragraph_id_for_anchor(after_anchor)?;
                let mut para_input = json!({ "text": text });
                if let Some(style) = style_id.as_deref().filter(|s| !s.trim().is_empty()) {
                    para_input["styleId"] = json!(style);
                }
                let mut step = json!({
                    "op": "insertParagraphs",
                    "target": {
                        "story": "body",
                        "paraId": para_id,
                    },
                    "at": "end",
                    "paragraphs": [para_input],
                });
                if let Some(suggest) = suggest_obj {
                    step["suggest"] = suggest;
                }
                self.run_docx_json_step(after_anchor.clone(), step)
            }
            OfficeEditOperation::DocxSetParagraphStyle { anchor, style_id } => {
                let para_id = self.resolve_paragraph_id_for_anchor(anchor)?;
                let step = json!({
                    "op": "setParagraphStyle",
                    "target": {
                        "story": "body",
                        "paraId": para_id,
                    },
                    "styleId": style_id,
                });
                self.run_docx_json_step(anchor.clone(), step)
            }
            OfficeEditOperation::DocxSetContentControlText {
                control_index,
                text,
            } => {
                let anchor = format!("sdt:{control_index}");
                let controls = self
                    .document
                    .list_content_controls(&ContentControlsOptions::default())
                    .map_err(|e| Box::new((anchor.clone(), map_docx_error(&e))))?;
                let ctrl = controls.controls.get(*control_index).ok_or_else(|| {
                    Box::new((
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Content control index is out of bounds",
                        ),
                    ))
                })?;
                let step = json!({
                    "op": "setContentControlText",
                    "target": {
                        "controlId": ctrl.metadata.control_id,
                    },
                    "text": text,
                });
                self.run_docx_json_step(anchor, step)
            }
            OfficeEditOperation::DocxSetCheckbox {
                control_index,
                checked,
            } => {
                let anchor = format!("sdt:{control_index}");
                let controls = self
                    .document
                    .list_content_controls(&ContentControlsOptions::default())
                    .map_err(|e| Box::new((anchor.clone(), map_docx_error(&e))))?;
                let ctrl = controls.controls.get(*control_index).ok_or_else(|| {
                    Box::new((
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Checkbox content control index is out of bounds",
                        ),
                    ))
                })?;
                let step = json!({
                    "op": "setCheckbox",
                    "target": {
                        "controlId": ctrl.metadata.control_id,
                    },
                    "checked": checked,
                });
                self.run_docx_json_step(anchor, step)
            }
            OfficeEditOperation::DocxFormatParagraph {
                anchor,
                bold,
                italic,
                underline,
                strike,
            } => {
                let para_id = self.resolve_paragraph_id_for_anchor(anchor)?;
                let para_text = self
                    .document
                    .paragraph(&para_id)
                    .map(get_paragraph_text)
                    .unwrap_or_default();
                if para_text.trim().is_empty() {
                    return Ok(());
                }
                let mut set_map = serde_json::Map::new();
                let mut clear_vec: Vec<&str> = Vec::new();
                match bold {
                    Some(true) => {
                        set_map.insert("bold".to_owned(), json!(true));
                    }
                    Some(false) => clear_vec.push("bold"),
                    None => {}
                }
                match italic {
                    Some(true) => {
                        set_map.insert("italic".to_owned(), json!(true));
                    }
                    Some(false) => clear_vec.push("italic"),
                    None => {}
                }
                match underline {
                    Some(true) => {
                        set_map.insert("underline".to_owned(), json!("single"));
                    }
                    Some(false) => clear_vec.push("underline"),
                    None => {}
                }
                match strike {
                    Some(true) => {
                        set_map.insert("strike".to_owned(), json!(true));
                    }
                    Some(false) => clear_vec.push("strike"),
                    None => {}
                }
                let mut step = json!({
                    "op": "formatText",
                    "target": {
                        "kind": "paragraph",
                        "story": "body",
                        "paraId": para_id,
                    },
                    "onUnsupported": "skip",
                });
                if !set_map.is_empty() {
                    step["set"] = serde_json::Value::Object(set_map);
                }
                if !clear_vec.is_empty() {
                    step["clear"] = json!(clear_vec);
                }
                self.run_docx_json_step(anchor.clone(), step)
            }
            OfficeEditOperation::DocxDeleteParagraph { anchor } => {
                let para_id = self.resolve_paragraph_id_for_anchor(anchor)?;
                let step = json!({
                    "op": "deleteParagraphs",
                    "story": "body",
                    "firstParaId": para_id,
                    "lastParaId": para_id,
                });
                self.run_docx_json_step(anchor.clone(), step)
            }
            _ => Err(Box::new((
                String::new(),
                VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    "Edit operation does not apply to a DOCX document",
                ),
            ))),
        }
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
        let interactive_boxes = self.build_page_hit_boxes(page_index, width_px, height_px);

        Ok(OfficeRenderedImage {
            target_key: format!("docx:page:{page_index}"),
            width_px,
            height_px,
            page_width_pt,
            page_height_pt,
            png_bytes: rendered.bytes,
            interactive_boxes,
            font_substitutions: substitutions,
        })
    }

    fn build_page_hit_boxes(
        &self,
        page_index: usize,
        width_px: u32,
        height_px: u32,
    ) -> Vec<OfficeHitBox> {
        let mut boxes = Vec::new();
        let w = width_px.max(1) as f32;
        let h = height_px.max(1) as f32;
        let margin_x = w * 0.10;
        let band_w = (w * 0.80).max(24.0);
        let top_y = h * 0.09;
        let avail_h = (h * 0.80).max(32.0);

        let all_paragraphs = self.document.paragraphs();
        let mut entries: Vec<(String, OfficeHitBoxKind, f32, bool, Option<String>)> = Vec::new();

        if let Ok(pages) = self.document.read_pages(page_index, Some(1))
            && let Some(page) = pages.pages.first()
        {
            let mut fallback_ord = 0usize;
            for para in &page.paragraphs {
                if para.in_table {
                    continue;
                }
                let trimmed = para.text.trim();
                if trimmed.is_empty() && para.outline_level.is_none() {
                    fallback_ord = fallback_ord.saturating_add(1);
                    continue;
                }
                let anchor = if let Some(pid) = para.id.as_deref() {
                    format!("para:{pid}")
                } else {
                    let resolved_idx = all_paragraphs
                        .iter()
                        .enumerate()
                        .skip(fallback_ord)
                        .find(|(_, p)| get_paragraph_text(p).trim() == trimmed)
                        .map(|(i, _)| i)
                        .unwrap_or(fallback_ord);
                    fallback_ord = resolved_idx.saturating_add(1);
                    format!("p{resolved_idx}")
                };
                let est_lines = ((trimmed.chars().count() / 68) + 1).clamp(1, 12) as f32;
                let weight = if para.outline_level.is_some() {
                    (est_lines * 1.35).max(1.4)
                } else {
                    est_lines
                };
                let clean_label = (!trimmed.is_empty()).then(|| truncate_chars(trimmed, 42));
                entries.push((
                    anchor,
                    OfficeHitBoxKind::Paragraph,
                    weight,
                    true,
                    clean_label,
                ));
            }
            for (t_idx, table) in page.tables.iter().enumerate() {
                let rows = table.rows.len().clamp(1, 14) as f32;
                entries.push((
                    format!("table:{t_idx}"),
                    OfficeHitBoxKind::TableCell,
                    rows * 1.25,
                    false,
                    Some(format!("Table {}", t_idx + 1)),
                ));
            }
        }

        if page_index == 0
            && let Ok(controls) = self
                .document
                .list_content_controls(&ContentControlsOptions::default())
        {
            for (idx, ctrl) in controls.controls.iter().enumerate() {
                let editable = !ctrl.effective_lock.content
                    && matches!(
                        ctrl.value,
                        ControlValue::Text { .. } | ControlValue::Checkbox { .. }
                    );
                let ctrl_label = ctrl
                    .metadata
                    .alias
                    .clone()
                    .or_else(|| ctrl.metadata.tag.clone());
                entries.push((
                    format!("sdt:{idx}"),
                    OfficeHitBoxKind::ContentControl,
                    1.15,
                    editable,
                    ctrl_label,
                ));
            }
        }

        if entries.is_empty() {
            return boxes;
        }

        let total_weight: f32 = entries
            .iter()
            .map(|(_, _, w, _, _)| *w)
            .sum::<f32>()
            .max(1.0);
        // Cap vertical coverage when a page has only a few short lines so hit-boxes
        // hug the top reading flow instead of stretching to the bottom margin.
        let natural_unit_px = (h * 0.032).max(18.0);
        let effective_h = (total_weight * natural_unit_px).min(avail_h);

        let mut cursor_y = top_y;
        for (anchor, kind, weight, editable, clean_label) in entries {
            let band_h = ((weight / total_weight) * effective_h).max(16.0);
            boxes.push(OfficeHitBox {
                anchor,
                kind,
                x_px: margin_x,
                y_px: cursor_y,
                width_px: band_w,
                height_px: (band_h - 3.0).max(14.0),
                editable,
                label: clean_label.clone(),
                text_excerpt: clean_label,
                font_size_pt: None,
                bold: false,
                italic: false,
                text_color: None,
                fill_color: None,
            });
            cursor_y += band_h;
        }

        boxes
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
        if let Some(sdt_idx_s) = trimmed.strip_prefix("sdt:")
            && let Ok(sdt_idx) = sdt_idx_s.parse::<usize>()
        {
            let controls = self
                .document
                .list_content_controls(&ContentControlsOptions::default())
                .map_err(|e| map_docx_error(&e))?;
            let ctrl = controls.controls.get(sdt_idx).ok_or_else(|| {
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Requested DOCX content control index is out of bounds",
                )
            })?;
            return Ok(match &ctrl.value {
                ControlValue::Text { text } => text.clone(),
                ControlValue::Checkbox { checked } => {
                    if *checked {
                        "[x]".to_owned()
                    } else {
                        "[ ]".to_owned()
                    }
                }
                ControlValue::Unavailable { .. } => String::new(),
            });
        }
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

fn inspect_paragraph_run_marks(
    paragraph: &betteroffice_docx::Paragraph,
) -> (bool, bool, bool, bool) {
    let mut any_run = false;
    let mut all_bold = true;
    let mut all_italic = true;
    let mut all_underline = true;
    let mut all_strike = true;

    for node in &paragraph.content {
        if let ParagraphContent::Inline(betteroffice_docx::InlineNode::Run(run)) = node {
            any_run = true;
            let fmt = run.formatting.as_ref();
            if !fmt.and_then(|f| f.bold).unwrap_or(false) {
                all_bold = false;
            }
            if !fmt.and_then(|f| f.italic).unwrap_or(false) {
                all_italic = false;
            }
            if fmt.and_then(|f| f.underline.as_ref()).is_none() {
                all_underline = false;
            }
            if !fmt
                .map(|f| f.strike.unwrap_or(false) || f.double_strike.unwrap_or(false))
                .unwrap_or(false)
            {
                all_strike = false;
            }
        }
    }

    if !any_run {
        (false, false, false, false)
    } else {
        (all_bold, all_italic, all_underline, all_strike)
    }
}
