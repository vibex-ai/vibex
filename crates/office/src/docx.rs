use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine as _;
use betteroffice_docx::{
    BlockContent, ContentControlsOptions, Document, EditRequest as DocxBatchEditRequest,
    ExportOptions, HeaderFooter, InlineNode, OpenOptions, Paragraph, ParagraphContent, PngTarget,
    RenderOptions, RevisionView, RunContent, SectionProperties, content_controls::ControlValue,
    get_paragraph_text,
};
use serde_json::json;
use vibex_core::{
    OFFICE_MAX_EDIT_BATCH_STEPS, OfficeDocxFlowBlock, OfficeDocxInlineImage, OfficeDocxNoteItem,
    OfficeDocxSummary, OfficeDocxTableCell, OfficeEditOperation, OfficeEditOutcome,
    OfficeEditRefusal, OfficeEditRequest, OfficeFontSubstitution, OfficeHitBox, OfficeHitBoxKind,
    OfficeOutlineNode, OfficeOutlineNodeKind, OfficeOutlinePage, OfficeRenderedImage,
    OfficeSearchHit, OfficeSearchPage, VibexError, VibexResult, office_codes,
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
        let model = self.document.model();
        let sec = active_section_properties(model);
        let (page_orientation, page_size_name, margin_preset) = summarize_page_setup(sec);
        let header_text = extract_story_plain_text(model.headers.first().map(|(_, h)| h));
        let (footer_text, has_page_numbers) =
            extract_footer_summary(model.footers.first().map(|(_, f)| f));
        let footnotes = model.footnotes.iter().filter(|n| !n.is_separator()).count();
        let endnotes = model.endnotes.iter().filter(|n| !n.is_separator()).count();

        OfficeDocxSummary {
            body_paragraphs: structure.body_paragraphs,
            body_tables: structure.body_tables,
            sections: structure.sections,
            headers: structure.headers,
            footers: structure.footers,
            footnotes,
            endnotes,
            content_controls,
            page_orientation,
            page_size_name,
            margin_preset,
            header_text,
            footer_text,
            has_page_numbers,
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
        let docx_notes = if cursor == 0 {
            self.extract_notes()
        } else {
            Vec::new()
        };

        OfficeOutlinePage {
            doc_version: self.doc_version(),
            items,
            next_cursor,
            total_items: total,
            docx_blocks,
            docx_notes,
        }
    }

    fn extract_notes(&self) -> Vec<OfficeDocxNoteItem> {
        let model = self.document.model();
        let mut notes = Vec::new();
        for note in &model.footnotes {
            if note.is_separator() {
                continue;
            }
            let text = collect_blocks_plain_text(&note.content);
            notes.push(OfficeDocxNoteItem {
                id: note.id.max(0.0).round() as u32,
                is_endnote: false,
                text,
            });
        }
        for note in &model.endnotes {
            if note.is_separator() {
                continue;
            }
            let text = collect_blocks_plain_text(&note.content);
            notes.push(OfficeDocxNoteItem {
                id: note.id.max(0.0).round() as u32,
                is_endnote: true,
                text,
            });
        }
        notes
    }

    fn extract_flow_blocks(&self, max_blocks: usize) -> Vec<OfficeDocxFlowBlock> {
        let mut blocks = Vec::new();
        let mut global_para_idx = 0usize;
        let mut global_table_idx = 0usize;
        let mut preview_budget = MAX_FLOW_TOTAL_IMAGE_PREVIEW_LEN;
        let model = self.document.model();
        let note_lookup = build_note_lookup(model);
        let rel_media_lookup = build_rel_media_lookup(model);
        collect_flow_blocks_aligned(
            &self.document.body().content,
            max_blocks,
            &note_lookup,
            &rel_media_lookup,
            &mut preview_budget,
            &mut global_para_idx,
            &mut global_table_idx,
            &mut blocks,
        );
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
                if self
                    .document
                    .replace_paragraph_text_at(*paragraph_index, text)
                    .is_ok()
                {
                    return Ok(());
                }
                mutate_paragraph_in_model(
                    &mut self.document.model_mut().body.content,
                    &anchor,
                    |para| set_paragraph_plain_text(para, text),
                )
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
                if self
                    .document
                    .replace_paragraph_text(paragraph_id, text)
                    .is_ok()
                {
                    return Ok(());
                }
                mutate_paragraph_in_model(
                    &mut self.document.model_mut().body.content,
                    &anchor,
                    |para| set_paragraph_plain_text(para, text),
                )
            }
            OfficeEditOperation::DocxInsertParagraph {
                after_anchor,
                text,
                style_id,
            } => {
                if let Ok(para_id) = self.resolve_paragraph_id_for_anchor(after_anchor) {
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
                    if self.run_docx_json_step(after_anchor.clone(), step).is_ok() {
                        return Ok(());
                    }
                }
                insert_paragraph_after_in_model(
                    &mut self.document.model_mut().body.content,
                    after_anchor,
                    text,
                    style_id.as_deref(),
                )
            }
            OfficeEditOperation::DocxSetParagraphStyle { anchor, style_id } => {
                if let Ok(para_id) = self.resolve_paragraph_id_for_anchor(anchor) {
                    let step = json!({
                        "op": "setParagraphStyle",
                        "target": {
                            "story": "body",
                            "paraId": para_id,
                        },
                        "styleId": style_id,
                    });
                    if self.run_docx_json_step(anchor.clone(), step).is_ok() {
                        return Ok(());
                    }
                }
                mutate_paragraph_in_model(
                    &mut self.document.model_mut().body.content,
                    anchor,
                    |para| apply_paragraph_style_in_model(para, style_id),
                )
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
                alignment,
                text_color,
                highlight_color,
                font_size_pt,
                line_spacing_pct,
                indent_delta,
                clear_formatting,
            } => {
                let has_para_level_patch =
                    alignment.is_some() || line_spacing_pct.is_some() || indent_delta.is_some();
                let has_inline_patch = bold.is_some()
                    || italic.is_some()
                    || underline.is_some()
                    || strike.is_some()
                    || text_color.is_some()
                    || highlight_color.is_some()
                    || font_size_pt.is_some()
                    || *clear_formatting;
                if !has_para_level_patch
                    && has_inline_patch
                    && let Ok(para_id) = self.resolve_paragraph_id_for_anchor(anchor)
                {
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
                    if *clear_formatting {
                        clear_vec.extend([
                            "bold",
                            "italic",
                            "underline",
                            "strike",
                            "color",
                            "highlight",
                            "fontSize",
                            "fontFamily",
                        ]);
                    } else {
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
                        if let Some(color) = text_color {
                            let clean = color.trim().trim_start_matches('#');
                            if clean.is_empty() || clean.eq_ignore_ascii_case("none") {
                                clear_vec.push("color");
                            } else {
                                set_map
                                    .insert("color".to_owned(), json!(clean.to_ascii_uppercase()));
                            }
                        }
                        if let Some(hl) = highlight_color {
                            let clean = hl.trim();
                            if clean.is_empty() || clean.eq_ignore_ascii_case("none") {
                                clear_vec.push("highlight");
                            } else {
                                set_map.insert("highlight".to_owned(), json!(clean));
                            }
                        }
                        if let Some(sz) = font_size_pt {
                            set_map.insert(
                                "fontSize".to_owned(),
                                json!(f64::from((*sz).clamp(6, 96))),
                            );
                        }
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
                    if self.run_docx_json_step(anchor.clone(), step).is_ok() {
                        return Ok(());
                    }
                }
                mutate_paragraph_in_model(
                    &mut self.document.model_mut().body.content,
                    anchor,
                    |para| {
                        apply_paragraph_format_in_model(
                            para,
                            *bold,
                            *italic,
                            *underline,
                            *strike,
                            alignment.as_deref(),
                            text_color.as_deref(),
                            highlight_color.as_deref(),
                            *font_size_pt,
                            *line_spacing_pct,
                            *indent_delta,
                            *clear_formatting,
                        );
                    },
                )
            }
            OfficeEditOperation::DocxDeleteParagraph { anchor } => {
                if let Ok(para_id) = self.resolve_paragraph_id_for_anchor(anchor) {
                    let step = json!({
                        "op": "deleteParagraphs",
                        "story": "body",
                        "firstParaId": para_id,
                        "lastParaId": para_id,
                    });
                    if self.run_docx_json_step(anchor.clone(), step).is_ok() {
                        return Ok(());
                    }
                }
                delete_paragraph_in_model(&mut self.document.model_mut().body.content, anchor)
            }
            OfficeEditOperation::DocxAddTableRow {
                table_anchor,
                after_row,
            } => add_table_row_in_model(
                &mut self.document.model_mut().body.content,
                table_anchor,
                *after_row,
            ),
            OfficeEditOperation::DocxDeleteTableRow {
                table_anchor,
                row_index,
            } => delete_table_row_in_model(
                &mut self.document.model_mut().body.content,
                table_anchor,
                *row_index,
            ),
            OfficeEditOperation::DocxInsertTable {
                after_anchor,
                rows,
                cols,
            } => insert_table_after_in_model(
                &mut self.document.model_mut().body.content,
                after_anchor,
                *rows,
                *cols,
            ),
            OfficeEditOperation::DocxAddTableColumn {
                table_anchor,
                after_col,
            } => add_table_column_in_model(
                &mut self.document.model_mut().body.content,
                table_anchor,
                *after_col,
            ),
            OfficeEditOperation::DocxDeleteTableColumn {
                table_anchor,
                col_index,
            } => delete_table_column_in_model(
                &mut self.document.model_mut().body.content,
                table_anchor,
                *col_index,
            ),
            OfficeEditOperation::DocxToggleList { anchor, ordered } => mutate_paragraph_in_model(
                &mut self.document.model_mut().body.content,
                anchor,
                |para| toggle_paragraph_list_in_model(para, *ordered),
            ),
            OfficeEditOperation::DocxInsertPageBreak { after_anchor } => {
                if let Ok(para_id) = self.resolve_paragraph_id_for_anchor(after_anchor) {
                    let step = json!({
                        "op": "insertPageBreakAfter",
                        "target": {
                            "story": "body",
                            "paraId": para_id,
                        },
                    });
                    if self.run_docx_json_step(after_anchor.clone(), step).is_ok() {
                        return Ok(());
                    }
                }
                mutate_paragraph_in_model(
                    &mut self.document.model_mut().body.content,
                    after_anchor,
                    |para| {
                        para.rendered_page_break_before = Some(true);
                    },
                )
            }
            OfficeEditOperation::DocxInsertImage {
                after_anchor,
                image_path,
                data_base64,
                mime_type,
                width_pt,
                height_pt,
                alt_text,
            } => insert_image_after_in_model(
                &mut self.document.model_mut().body.content,
                after_anchor,
                image_path.as_deref(),
                data_base64.as_deref(),
                mime_type.as_deref(),
                *width_pt,
                *height_pt,
                alt_text.as_deref(),
            ),
            OfficeEditOperation::DocxResizeImage {
                paragraph_anchor,
                image_index,
                width_pt,
                height_pt,
                delete,
            } => resize_or_delete_image_in_model(
                &mut self.document.model_mut().body.content,
                paragraph_anchor,
                *image_index,
                *width_pt,
                *height_pt,
                *delete,
            ),
            OfficeEditOperation::DocxMergeTableCells {
                table_anchor,
                row_index,
                col_index,
                direction,
            } => merge_table_cells_in_model(
                &mut self.document.model_mut().body.content,
                table_anchor,
                *row_index,
                *col_index,
                direction,
            ),
            OfficeEditOperation::DocxSplitTableCell {
                table_anchor,
                row_index,
                col_index,
            } => split_table_cell_in_model(
                &mut self.document.model_mut().body.content,
                table_anchor,
                *row_index,
                *col_index,
            ),
            OfficeEditOperation::DocxStyleTableCell {
                table_anchor,
                row_index,
                col_index,
                fill_color,
                border_preset,
                border_color,
                scope,
            } => style_table_cell_in_model(
                &mut self.document.model_mut().body.content,
                table_anchor,
                *row_index,
                *col_index,
                fill_color.as_deref(),
                border_preset.as_deref(),
                border_color.as_deref(),
                scope.as_deref(),
            ),
            OfficeEditOperation::DocxSetHeaderFooter {
                header_text,
                footer_text,
                include_page_numbers,
            } => set_header_footer_in_model(
                self.document.model_mut(),
                header_text.as_deref(),
                footer_text.as_deref(),
                *include_page_numbers,
            ),
            OfficeEditOperation::DocxAddFootnote {
                anchor,
                text,
                is_endnote,
            } => add_note_in_model(self.document.model_mut(), anchor, text, *is_endnote),
            OfficeEditOperation::DocxSetPageSetup {
                orientation,
                page_size,
                margin_preset,
                margin_top_pt,
                margin_bottom_pt,
                margin_left_pt,
                margin_right_pt,
            } => {
                set_page_setup_in_model(
                    self.document.model_mut(),
                    orientation.as_deref(),
                    page_size.as_deref(),
                    margin_preset.as_deref(),
                    *margin_top_pt,
                    *margin_bottom_pt,
                    *margin_left_pt,
                    *margin_right_pt,
                );
                Ok(())
            }
            OfficeEditOperation::DocxSetParagraphHyperlink {
                anchor,
                url,
                display_text,
            } => set_paragraph_hyperlink_in_model(
                &mut self.document.model_mut().body.content,
                anchor,
                url.as_deref(),
                display_text.as_deref(),
            ),
            OfficeEditOperation::ReplaceDocumentText {
                query,
                replacement,
                replace_all,
                match_case,
            } => {
                if !query.is_empty() {
                    let mut done_one = false;
                    replace_text_in_docx_blocks(
                        &mut self.document.model_mut().body.content,
                        query,
                        replacement,
                        *match_case,
                        *replace_all,
                        &mut done_one,
                    );
                }
                Ok(())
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
                rotation_deg: None,
                table_dims: None,
                table_cells: None,
                has_bullets: false,
                line_spacing_pct: None,
                fill_opacity_pct: None,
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

/// Traverses body blocks in the exact document order of `Document::paragraphs()`
/// and `Document::tables()` so `p{idx}` and `table:{idx}` anchors remain 100%
/// aligned across paragraphs, table cells, and block content controls even when
/// `w14:paraId` is absent.
#[allow(clippy::too_many_arguments)]
fn collect_flow_blocks_aligned(
    content: &[BlockContent],
    max_blocks: usize,
    note_lookup: &HashMap<(bool, u32), String>,
    rel_media_lookup: &HashMap<String, String>,
    preview_budget: &mut usize,
    global_para_idx: &mut usize,
    global_table_idx: &mut usize,
    out: &mut Vec<OfficeDocxFlowBlock>,
) {
    for block in content {
        match block {
            BlockContent::Paragraph(para) => {
                let cur_idx = *global_para_idx;
                *global_para_idx = global_para_idx.saturating_add(1);
                if out.len() >= max_blocks {
                    continue;
                }
                let text = get_paragraph_text(para);
                let trimmed = text.trim();
                let heading_level = detect_paragraph_heading_level(para);
                let images = extract_paragraph_images(para, rel_media_lookup, preview_budget);
                let hyperlink = extract_paragraph_hyperlink(para);
                let note_refs = extract_paragraph_note_refs(para, note_lookup);
                if trimmed.is_empty()
                    && heading_level.is_none()
                    && images.is_empty()
                    && hyperlink.is_none()
                    && note_refs.is_empty()
                {
                    continue;
                }
                let anchor = para
                    .para_id
                    .as_deref()
                    .map(|id| format!("para:{id}"))
                    .unwrap_or_else(|| format!("p{cur_idx}"));
                let style_id = para.formatting.as_ref().and_then(|f| f.style_id.clone());
                let alignment = para.formatting.as_ref().and_then(|f| f.alignment.clone());
                let is_list_item = para.list_rendering.is_some();
                let (bold, italic, underline, strike) = inspect_paragraph_run_marks(para);
                let (text_color, highlight_color, font_size_pt) =
                    inspect_paragraph_run_visuals(para);
                let line_spacing_pct = para
                    .formatting
                    .as_ref()
                    .and_then(|f| f.line_spacing)
                    .filter(|&ls| ls.is_finite() && ls > 0.0)
                    .map(|ls| {
                        if ls <= 5.0 {
                            (ls * 100.0).round().clamp(80.0, 400.0) as u16
                        } else {
                            ((ls / 12.0) * 100.0).round().clamp(80.0, 400.0) as u16
                        }
                    });
                let indent_level = para
                    .formatting
                    .as_ref()
                    .and_then(|f| f.indent_left)
                    .filter(|&v| v.is_finite() && v > 0.0)
                    .map(|pt| (pt / 24.0).round().clamp(0.0, 6.0) as u8)
                    .unwrap_or(0);

                out.push(OfficeDocxFlowBlock::Paragraph {
                    anchor,
                    para_id: para.para_id.clone(),
                    text: trimmed.to_owned(),
                    heading_level,
                    style_id,
                    alignment,
                    is_list_item,
                    bold,
                    italic,
                    underline,
                    strike,
                    text_color,
                    highlight_color,
                    font_size_pt,
                    line_spacing_pct,
                    indent_level,
                    hyperlink,
                    images,
                    note_refs,
                });
            }
            BlockContent::Table(table) => {
                let cur_table = *global_table_idx;
                *global_table_idx = global_table_idx.saturating_add(1);
                let emit_table = out.len() < max_blocks;
                let mut rows_out = if emit_table {
                    Vec::with_capacity(table.rows.len().min(64))
                } else {
                    Vec::new()
                };

                for (r_idx, row) in table.rows.iter().enumerate() {
                    let emit_row = emit_table && r_idx < 64;
                    let mut cells_out = if emit_row {
                        Vec::with_capacity(row.cells.len().min(20))
                    } else {
                        Vec::new()
                    };

                    for (c_idx, cell) in row.cells.iter().enumerate() {
                        let emit_cell = emit_row && c_idx < 20;
                        let mut cell_lines = Vec::new();
                        let mut first_anchor: Option<String> = None;
                        let mut any_bold = r_idx == 0;
                        collect_cell_paragraphs_aligned(
                            &cell.content,
                            global_para_idx,
                            global_table_idx,
                            emit_cell,
                            &mut first_anchor,
                            &mut any_bold,
                            &mut cell_lines,
                        );
                        if emit_cell {
                            let (fill_color, border_preset, col_span, v_merge) =
                                inspect_table_cell_visuals(cell);
                            cells_out.push(OfficeDocxTableCell {
                                para_anchor: first_anchor,
                                text: cell_lines.join("\n"),
                                bold: any_bold,
                                fill_color,
                                border_preset,
                                col_span,
                                v_merge,
                            });
                        }
                    }

                    if emit_row {
                        rows_out.push(cells_out);
                    }
                }

                if emit_table {
                    out.push(OfficeDocxFlowBlock::Table {
                        anchor: format!("table:{cur_table}"),
                        rows: rows_out,
                    });
                }
            }
            BlockContent::BlockSdt(sdt) => {
                collect_flow_blocks_aligned(
                    &sdt.content,
                    max_blocks,
                    note_lookup,
                    rel_media_lookup,
                    preview_budget,
                    global_para_idx,
                    global_table_idx,
                    out,
                );
            }
            BlockContent::RawXml(_) => {}
        }
    }
}

fn collect_cell_paragraphs_aligned(
    blocks: &[BlockContent],
    global_para_idx: &mut usize,
    global_table_idx: &mut usize,
    emit_cell: bool,
    first_anchor: &mut Option<String>,
    any_bold: &mut bool,
    cell_lines: &mut Vec<String>,
) {
    for cb in blocks {
        match cb {
            BlockContent::Paragraph(cp) => {
                let cp_idx = *global_para_idx;
                *global_para_idx = global_para_idx.saturating_add(1);
                if emit_cell {
                    if first_anchor.is_none() {
                        *first_anchor = Some(
                            cp.para_id
                                .as_deref()
                                .map(|id| format!("para:{id}"))
                                .unwrap_or_else(|| format!("p{cp_idx}")),
                        );
                    }
                    let (b, _, _, _) = inspect_paragraph_run_marks(cp);
                    if b {
                        *any_bold = true;
                    }
                    let t = get_paragraph_text(cp);
                    let tt = t.trim();
                    if !tt.is_empty() {
                        cell_lines.push(tt.to_owned());
                    }
                }
            }
            BlockContent::Table(nested_table) => {
                *global_table_idx = global_table_idx.saturating_add(1);
                for row in &nested_table.rows {
                    for cell in &row.cells {
                        collect_cell_paragraphs_aligned(
                            &cell.content,
                            global_para_idx,
                            global_table_idx,
                            false,
                            first_anchor,
                            any_bold,
                            cell_lines,
                        );
                    }
                }
            }
            BlockContent::BlockSdt(sdt) => {
                collect_cell_paragraphs_aligned(
                    &sdt.content,
                    global_para_idx,
                    global_table_idx,
                    emit_cell,
                    first_anchor,
                    any_bold,
                    cell_lines,
                );
            }
            BlockContent::RawXml(_) => {}
        }
    }
}

enum AnchorTarget<'a> {
    ParaId(&'a str),
    Index(usize),
}

fn parse_docx_anchor_target(anchor: &str) -> Result<AnchorTarget<'_>, Box<(String, VibexError)>> {
    let trimmed = anchor.trim();
    if let Some(pid) = trimmed.strip_prefix("para:") {
        return Ok(AnchorTarget::ParaId(pid));
    }
    if let Some(idx_s) = trimmed.strip_prefix('p')
        && let Ok(idx) = idx_s.parse::<usize>()
    {
        return Ok(AnchorTarget::Index(idx));
    }
    Err(Box::new((
        trimmed.to_owned(),
        VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            "Unrecognized DOCX paragraph anchor",
        ),
    )))
}

fn mutate_paragraph_in_model<F>(
    blocks: &mut [BlockContent],
    anchor: &str,
    mut f: F,
) -> Result<(), Box<(String, VibexError)>>
where
    F: FnMut(&mut Paragraph),
{
    let target = parse_docx_anchor_target(anchor)?;
    let mut cur_idx = 0usize;
    if mutate_paragraph_walk(blocks, &target, &mut cur_idx, &mut f) {
        Ok(())
    } else {
        Err(Box::new((
            anchor.trim().to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target DOCX paragraph was not found",
            ),
        )))
    }
}

fn mutate_paragraph_walk<F>(
    blocks: &mut [BlockContent],
    target: &AnchorTarget<'_>,
    cur_idx: &mut usize,
    f: &mut F,
) -> bool
where
    F: FnMut(&mut Paragraph),
{
    for block in blocks {
        match block {
            BlockContent::Paragraph(para) => {
                let idx = *cur_idx;
                *cur_idx = cur_idx.saturating_add(1);
                let matched = match target {
                    AnchorTarget::ParaId(pid) => para.para_id.as_deref() == Some(*pid),
                    AnchorTarget::Index(want) => idx == *want,
                };
                if matched {
                    f(Arc::make_mut(para));
                    return true;
                }
            }
            BlockContent::Table(table) => {
                for row in &mut Arc::make_mut(table).rows {
                    for cell in &mut row.cells {
                        if mutate_paragraph_walk(&mut cell.content, target, cur_idx, f) {
                            return true;
                        }
                    }
                }
            }
            BlockContent::BlockSdt(sdt) => {
                if mutate_paragraph_walk(&mut Arc::make_mut(sdt).content, target, cur_idx, f) {
                    return true;
                }
            }
            BlockContent::RawXml(_) => {}
        }
    }
    false
}

fn set_paragraph_plain_text(para: &mut Paragraph, text: &str) {
    let template_run_fmt = para.content.iter().find_map(|node| match node {
        ParagraphContent::Inline(InlineNode::Run(r)) => r.formatting.clone(),
        _ => None,
    });
    let mut run_content = Vec::new();
    for (line_idx, line) in text.split('\n').enumerate() {
        if line_idx > 0 {
            run_content.push(RunContent::Break {
                break_type: None,
                clear: None,
            });
        }
        if !line.is_empty() || text.is_empty() {
            let preserve = (line.starts_with(' ') || line.ends_with(' ') || line.contains("  "))
                .then_some(true);
            run_content.push(RunContent::Text {
                text: line.to_owned(),
                preserve_space: preserve,
            });
        }
    }
    let run: betteroffice_docx::Run =
        serde_json::from_value(json!({ "type": "run", "content": [] }))
            .expect("construct empty Run");
    let mut run = run;
    run.formatting = template_run_fmt;
    run.content = run_content;
    para.content = vec![ParagraphContent::Inline(InlineNode::Run(run))];
}

fn apply_paragraph_style_in_model(para: &mut Paragraph, style_id: &str) {
    let fmt = para.formatting.get_or_insert_with(Default::default);
    fmt.style_id = Some(style_id.to_owned());
    let lower = style_id.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("heading")
        && let Ok(lvl) = rest.trim().parse::<u8>()
        && (1..=6).contains(&lvl)
    {
        fmt.outline_level = Some(f64::from(lvl - 1));
    } else if lower == "normal" {
        fmt.outline_level = None;
    }
}

fn inspect_paragraph_run_visuals(
    paragraph: &betteroffice_docx::Paragraph,
) -> (Option<String>, Option<String>, Option<u16>) {
    for node in &paragraph.content {
        if let ParagraphContent::Inline(InlineNode::Run(run)) = node
            && let Some(fmt) = run.formatting.as_ref()
        {
            let text_color = fmt
                .color
                .as_ref()
                .and_then(|c| c.rgb.as_deref())
                .filter(|s| !s.trim().is_empty())
                .map(|rgb| {
                    if rgb.starts_with('#') {
                        rgb.to_owned()
                    } else {
                        format!("#{rgb}")
                    }
                });
            let highlight_color = fmt.highlight.clone();
            let font_size_pt = fmt
                .font_size
                .filter(|&sz| sz.is_finite() && sz >= 6.0)
                .map(|sz| sz.round().clamp(6.0, 96.0) as u16);
            if text_color.is_some() || highlight_color.is_some() || font_size_pt.is_some() {
                return (text_color, highlight_color, font_size_pt);
            }
        }
    }
    (None, None, None)
}

#[allow(clippy::too_many_arguments)]
fn apply_paragraph_format_in_model(
    para: &mut Paragraph,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    alignment: Option<&str>,
    text_color: Option<&str>,
    highlight_color: Option<&str>,
    font_size_pt: Option<u16>,
    line_spacing_pct: Option<u16>,
    indent_delta: Option<i8>,
    clear_formatting: bool,
) {
    if let Some(align) = alignment {
        let fmt = para.formatting.get_or_insert_with(Default::default);
        if align.trim().is_empty() || align.eq_ignore_ascii_case("none") {
            fmt.alignment = None;
        } else {
            fmt.alignment = Some(align.to_owned());
        }
    }
    if let Some(pct) = line_spacing_pct {
        let fmt = para.formatting.get_or_insert_with(Default::default);
        let mult = f64::from(pct.clamp(80, 400)) / 100.0;
        fmt.line_spacing = Some(mult);
        fmt.line_spacing_rule = Some("auto".to_owned());
    }
    if let Some(delta) = indent_delta
        && delta != 0
    {
        let fmt = para.formatting.get_or_insert_with(Default::default);
        let cur = fmt.indent_left.unwrap_or(0.0);
        let next = (cur + f64::from(delta) * 24.0).clamp(0.0, 144.0);
        fmt.indent_left = (next > 0.5).then_some(next);
    }
    if clear_formatting {
        if let Some(fmt) = para.formatting.as_mut() {
            fmt.line_spacing = None;
            fmt.line_spacing_rule = None;
            fmt.indent_left = None;
        }
        for node in &mut para.content {
            if let ParagraphContent::Inline(InlineNode::Run(run)) = node {
                run.formatting = None;
            }
        }
        return;
    }
    if bold.is_none()
        && italic.is_none()
        && underline.is_none()
        && strike.is_none()
        && text_color.is_none()
        && highlight_color.is_none()
        && font_size_pt.is_none()
    {
        return;
    }
    for node in &mut para.content {
        if let ParagraphContent::Inline(InlineNode::Run(run)) = node {
            let rfmt = run.formatting.get_or_insert_with(Default::default);
            if let Some(b) = bold {
                rfmt.bold = b.then_some(true);
            }
            if let Some(i) = italic {
                rfmt.italic = i.then_some(true);
            }
            if let Some(u) = underline {
                rfmt.underline = if u {
                    serde_json::from_value(json!({ "style": "single" })).ok()
                } else {
                    None
                };
            }
            if let Some(s) = strike {
                rfmt.strike = s.then_some(true);
                if !s {
                    rfmt.double_strike = None;
                }
            }
            if let Some(color) = text_color {
                let clean = color.trim().trim_start_matches('#');
                if clean.is_empty() || clean.eq_ignore_ascii_case("none") {
                    rfmt.color = None;
                } else {
                    rfmt.color = serde_json::from_value(json!({
                        "rgb": clean.to_ascii_uppercase(),
                    }))
                    .ok();
                }
            }
            if let Some(hl) = highlight_color {
                let clean = hl.trim();
                if clean.is_empty() || clean.eq_ignore_ascii_case("none") {
                    rfmt.highlight = None;
                } else {
                    rfmt.highlight = Some(clean.to_owned());
                }
            }
            if let Some(sz) = font_size_pt {
                rfmt.font_size = Some(f64::from(sz.clamp(6, 96)));
            }
        }
    }
}

fn insert_paragraph_after_in_model(
    blocks: &mut Vec<BlockContent>,
    after_anchor: &str,
    text: &str,
    style_id: Option<&str>,
) -> Result<(), Box<(String, VibexError)>> {
    let target = parse_docx_anchor_target(after_anchor)?;
    let mut cur_idx = 0usize;
    if insert_paragraph_walk(blocks, &target, &mut cur_idx, text, style_id) {
        Ok(())
    } else {
        Err(Box::new((
            after_anchor.trim().to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target DOCX paragraph for insertion was not found",
            ),
        )))
    }
}

fn insert_paragraph_walk(
    blocks: &mut Vec<BlockContent>,
    target: &AnchorTarget<'_>,
    cur_idx: &mut usize,
    text: &str,
    style_id: Option<&str>,
) -> bool {
    let mut insert_at: Option<(usize, Paragraph)> = None;
    for (pos, block) in blocks.iter_mut().enumerate() {
        match block {
            BlockContent::Paragraph(para) => {
                let idx = *cur_idx;
                *cur_idx = cur_idx.saturating_add(1);
                let matched = match target {
                    AnchorTarget::ParaId(pid) => para.para_id.as_deref() == Some(*pid),
                    AnchorTarget::Index(want) => idx == *want,
                };
                if matched {
                    let mut cloned = (**para).clone();
                    cloned.para_id = None;
                    cloned.source_ordinal = None;
                    set_paragraph_plain_text(&mut cloned, text);
                    if let Some(sid) = style_id.filter(|s| !s.trim().is_empty()) {
                        apply_paragraph_style_in_model(&mut cloned, sid);
                    }
                    insert_at = Some((pos + 1, cloned));
                    break;
                }
            }
            BlockContent::Table(table) => {
                for row in &mut Arc::make_mut(table).rows {
                    for cell in &mut row.cells {
                        if insert_paragraph_walk(&mut cell.content, target, cur_idx, text, style_id)
                        {
                            return true;
                        }
                    }
                }
            }
            BlockContent::BlockSdt(sdt) => {
                if insert_paragraph_walk(
                    &mut Arc::make_mut(sdt).content,
                    target,
                    cur_idx,
                    text,
                    style_id,
                ) {
                    return true;
                }
            }
            BlockContent::RawXml(_) => {}
        }
    }
    if let Some((pos, new_para)) = insert_at {
        blocks.insert(pos, BlockContent::Paragraph(Arc::new(new_para)));
        return true;
    }
    false
}

fn delete_paragraph_in_model(
    blocks: &mut Vec<BlockContent>,
    anchor: &str,
) -> Result<(), Box<(String, VibexError)>> {
    let target = parse_docx_anchor_target(anchor)?;
    let mut cur_idx = 0usize;
    if delete_paragraph_walk(blocks, &target, &mut cur_idx) {
        Ok(())
    } else {
        Err(Box::new((
            anchor.trim().to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target DOCX paragraph for deletion was not found",
            ),
        )))
    }
}

fn delete_paragraph_walk(
    blocks: &mut Vec<BlockContent>,
    target: &AnchorTarget<'_>,
    cur_idx: &mut usize,
) -> bool {
    let mut remove_pos: Option<usize> = None;
    for (pos, block) in blocks.iter_mut().enumerate() {
        match block {
            BlockContent::Paragraph(para) => {
                let idx = *cur_idx;
                *cur_idx = cur_idx.saturating_add(1);
                let matched = match target {
                    AnchorTarget::ParaId(pid) => para.para_id.as_deref() == Some(*pid),
                    AnchorTarget::Index(want) => idx == *want,
                };
                if matched {
                    remove_pos = Some(pos);
                    break;
                }
            }
            BlockContent::Table(table) => {
                for row in &mut Arc::make_mut(table).rows {
                    for cell in &mut row.cells {
                        if delete_paragraph_walk(&mut cell.content, target, cur_idx) {
                            // Keep at least one empty paragraph inside a table cell per OOXML schema!
                            if cell.content.is_empty() {
                                let blank: Paragraph = serde_json::from_value(json!({
                                    "type": "paragraph",
                                    "content": []
                                }))
                                .expect("construct blank Paragraph");
                                cell.content.push(BlockContent::Paragraph(Arc::new(blank)));
                            }
                            return true;
                        }
                    }
                }
            }
            BlockContent::BlockSdt(sdt) => {
                if delete_paragraph_walk(&mut Arc::make_mut(sdt).content, target, cur_idx) {
                    return true;
                }
            }
            BlockContent::RawXml(_) => {}
        }
    }
    if let Some(pos) = remove_pos {
        if blocks.len() <= 1 {
            if let BlockContent::Paragraph(p) = &mut blocks[pos] {
                set_paragraph_plain_text(Arc::make_mut(p), "");
            }
        } else {
            blocks.remove(pos);
        }
        return true;
    }
    false
}

fn parse_table_index(table_anchor: &str) -> Result<usize, Box<(String, VibexError)>> {
    let trimmed = table_anchor.trim();
    trimmed
        .strip_prefix("table:")
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or_else(|| {
            Box::new((
                trimmed.to_owned(),
                VibexError::validation(
                    office_codes::TARGET_OUT_OF_BOUNDS,
                    "Invalid DOCX table anchor (expected table:<index>)",
                ),
            ))
        })
}

fn find_table_mut_walk<'a>(
    blocks: &'a mut [BlockContent],
    want_idx: usize,
    cur_idx: &mut usize,
) -> Option<&'a mut betteroffice_docx::Table> {
    for block in blocks {
        match block {
            BlockContent::Table(table) => {
                let idx = *cur_idx;
                *cur_idx = cur_idx.saturating_add(1);
                if idx == want_idx {
                    return Some(Arc::make_mut(table));
                }
                for row in &mut Arc::make_mut(table).rows {
                    for cell in &mut row.cells {
                        if let Some(found) =
                            find_table_mut_walk(&mut cell.content, want_idx, cur_idx)
                        {
                            return Some(found);
                        }
                    }
                }
            }
            BlockContent::BlockSdt(sdt) => {
                if let Some(found) =
                    find_table_mut_walk(&mut Arc::make_mut(sdt).content, want_idx, cur_idx)
                {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn add_table_row_in_model(
    blocks: &mut [BlockContent],
    table_anchor: &str,
    after_row: Option<usize>,
) -> Result<(), Box<(String, VibexError)>> {
    let want = parse_table_index(table_anchor)?;
    let mut cur = 0usize;
    let table = find_table_mut_walk(blocks, want, &mut cur).ok_or_else(|| {
        Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target DOCX table was not found",
            ),
        ))
    })?;
    let template_idx = after_row
        .unwrap_or_else(|| table.rows.len().saturating_sub(1))
        .min(table.rows.len().saturating_sub(1));
    let Some(template_row) = table.rows.get(template_idx) else {
        return Err(Box::new((
            table_anchor.to_owned(),
            VibexError::validation(office_codes::EDIT_REFUSED, "DOCX table has no template row"),
        )));
    };
    let mut new_row = template_row.clone();
    new_row.leading_bookmarks = None;
    for cell in &mut new_row.cells {
        cell.leading_bookmarks = None;
        let mut blank_para = cell
            .content
            .iter()
            .find_map(|b| match b {
                BlockContent::Paragraph(p) => Some((**p).clone()),
                _ => None,
            })
            .unwrap_or_else(|| {
                serde_json::from_value(json!({ "type": "paragraph", "content": [] }))
                    .expect("construct blank Paragraph")
            });
        blank_para.para_id = None;
        blank_para.source_ordinal = None;
        set_paragraph_plain_text(&mut blank_para, "");
        cell.content = vec![BlockContent::Paragraph(Arc::new(blank_para))];
    }
    let insert_pos = after_row
        .map(|r| (r + 1).min(table.rows.len()))
        .unwrap_or(table.rows.len());
    table.rows.insert(insert_pos, new_row);
    Ok(())
}

fn delete_table_row_in_model(
    blocks: &mut [BlockContent],
    table_anchor: &str,
    row_index: usize,
) -> Result<(), Box<(String, VibexError)>> {
    let want = parse_table_index(table_anchor)?;
    let mut cur = 0usize;
    let table = find_table_mut_walk(blocks, want, &mut cur).ok_or_else(|| {
        Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target DOCX table was not found",
            ),
        ))
    })?;
    if table.rows.len() <= 1 {
        return Err(Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::EDIT_REFUSED,
                "Cannot delete the final remaining row of a DOCX table",
            ),
        )));
    }
    if row_index >= table.rows.len() {
        return Err(Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "DOCX table row index is out of bounds",
            ),
        )));
    }
    table.rows.remove(row_index);
    Ok(())
}

fn make_docx_cell_paragraph(text: &str, bold: bool) -> BlockContent {
    let mut para: Paragraph = serde_json::from_value(json!({ "type": "paragraph", "content": [] }))
        .expect("construct blank Paragraph");
    set_paragraph_plain_text(&mut para, text);
    if bold {
        apply_paragraph_format_in_model(
            &mut para,
            Some(true),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            false,
        );
    }
    BlockContent::Paragraph(Arc::new(para))
}

fn insert_table_after_in_model(
    blocks: &mut Vec<BlockContent>,
    after_anchor: &str,
    rows: usize,
    cols: usize,
) -> Result<(), Box<(String, VibexError)>> {
    let r_count = rows.clamp(1, 20);
    let c_count = cols.clamp(1, 10);
    let mut table_rows = Vec::with_capacity(r_count);
    for r in 0..r_count {
        let mut cells = Vec::with_capacity(c_count);
        for c in 0..c_count {
            let seed = if r == 0 {
                format!("列 {}", c + 1)
            } else {
                String::new()
            };
            let cell: betteroffice_docx::TableCell = serde_json::from_value(json!({
                "type": "tableCell",
                "content": []
            }))
            .expect("construct TableCell");
            let mut cell = cell;
            cell.content = vec![make_docx_cell_paragraph(&seed, r == 0)];
            cells.push(cell);
        }
        let row: betteroffice_docx::TableRow = serde_json::from_value(json!({
            "type": "tableRow",
            "cells": []
        }))
        .expect("construct TableRow");
        let mut row = row;
        row.cells = cells;
        table_rows.push(row);
    }
    let mut table = betteroffice_docx::Table::empty();
    table.rows = table_rows;
    let new_block = BlockContent::Table(Arc::new(table));

    if let Ok(target) = parse_docx_anchor_target(after_anchor) {
        let mut cur_idx = 0usize;
        let mut insert_pos = None;
        for (pos, block) in blocks.iter().enumerate() {
            if let BlockContent::Paragraph(para) = block {
                let idx = cur_idx;
                cur_idx = cur_idx.saturating_add(1);
                let matched = match &target {
                    AnchorTarget::ParaId(pid) => para.para_id.as_deref() == Some(*pid),
                    AnchorTarget::Index(want) => idx == *want,
                };
                if matched {
                    insert_pos = Some(pos + 1);
                    break;
                }
            }
        }
        if let Some(pos) = insert_pos {
            blocks.insert(pos, new_block);
            return Ok(());
        }
    }
    blocks.push(new_block);
    Ok(())
}

fn add_table_column_in_model(
    blocks: &mut [BlockContent],
    table_anchor: &str,
    after_col: Option<usize>,
) -> Result<(), Box<(String, VibexError)>> {
    let want = parse_table_index(table_anchor)?;
    let mut cur = 0usize;
    let table = find_table_mut_walk(blocks, want, &mut cur).ok_or_else(|| {
        Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target DOCX table was not found",
            ),
        ))
    })?;
    for (r_idx, row) in table.rows.iter_mut().enumerate() {
        let template_col = after_col
            .unwrap_or_else(|| row.cells.len().saturating_sub(1))
            .min(row.cells.len().saturating_sub(1));
        let mut new_cell = row.cells.get(template_col).cloned().unwrap_or_else(|| {
            serde_json::from_value(json!({ "type": "tableCell", "content": [] }))
                .expect("construct TableCell")
        });
        new_cell.leading_bookmarks = None;
        let insert_pos = after_col
            .map(|c| (c + 1).min(row.cells.len()))
            .unwrap_or(row.cells.len());
        let label = if r_idx == 0 {
            format!("列 {}", insert_pos + 1)
        } else {
            String::new()
        };
        new_cell.content = vec![make_docx_cell_paragraph(&label, r_idx == 0)];
        row.cells.insert(insert_pos, new_cell);
    }
    if let Some(widths) = table.column_widths.as_mut()
        && !widths.is_empty()
    {
        let avg = widths.iter().copied().sum::<f64>() / (widths.len() as f64);
        let insert_pos = after_col
            .map(|c| (c + 1).min(widths.len()))
            .unwrap_or(widths.len());
        widths.insert(insert_pos, avg);
    }
    Ok(())
}

fn delete_table_column_in_model(
    blocks: &mut [BlockContent],
    table_anchor: &str,
    col_index: usize,
) -> Result<(), Box<(String, VibexError)>> {
    let want = parse_table_index(table_anchor)?;
    let mut cur = 0usize;
    let table = find_table_mut_walk(blocks, want, &mut cur).ok_or_else(|| {
        Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target DOCX table was not found",
            ),
        ))
    })?;
    let col_count = table.rows.first().map_or(0, |r| r.cells.len());
    if col_count <= 1 {
        return Err(Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::EDIT_REFUSED,
                "Cannot delete the final remaining column of a DOCX table",
            ),
        )));
    }
    for row in &mut table.rows {
        let target = col_index.min(row.cells.len().saturating_sub(1));
        if row.cells.len() > 1 {
            row.cells.remove(target);
        }
    }
    if let Some(widths) = table.column_widths.as_mut()
        && widths.len() > 1
    {
        let target = col_index.min(widths.len() - 1);
        widths.remove(target);
    }
    Ok(())
}

fn toggle_paragraph_list_in_model(para: &mut Paragraph, ordered: bool) {
    let cur = get_paragraph_text(para);
    let trimmed = cur.trim_start();
    let bullet_rest = trimmed
        .strip_prefix("• ")
        .or_else(|| trimmed.strip_prefix("- "));
    let ordered_rest = trimmed.find(". ").and_then(|dot_pos| {
        let head = &trimmed[..dot_pos];
        (!head.is_empty() && head.chars().all(|c| c.is_ascii_digit()))
            .then_some(&trimmed[dot_pos + 2..])
    });
    let next_text = if ordered {
        if let Some(rest) = ordered_rest {
            rest.to_owned()
        } else if let Some(rest) = bullet_rest {
            format!("1. {rest}")
        } else {
            format!("1. {trimmed}")
        }
    } else if let Some(rest) = bullet_rest {
        rest.to_owned()
    } else if let Some(rest) = ordered_rest {
        format!("• {rest}")
    } else {
        format!("• {trimmed}")
    };
    set_paragraph_plain_text(para, &next_text);
}

fn replace_text_in_docx_blocks(
    blocks: &mut [BlockContent],
    query: &str,
    replacement: &str,
    match_case: bool,
    replace_all: bool,
    done_one: &mut bool,
) {
    for block in blocks {
        if !replace_all && *done_one {
            return;
        }
        match block {
            BlockContent::Paragraph(para) => {
                let cur = get_paragraph_text(para);
                if let Some(updated) = crate::xlsx::replace_substring_with_case(
                    &cur,
                    query,
                    replacement,
                    match_case,
                    replace_all,
                ) {
                    set_paragraph_plain_text(Arc::make_mut(para), &updated);
                    *done_one = true;
                }
            }
            BlockContent::Table(table) => {
                for row in &mut Arc::make_mut(table).rows {
                    for cell in &mut row.cells {
                        replace_text_in_docx_blocks(
                            &mut cell.content,
                            query,
                            replacement,
                            match_case,
                            replace_all,
                            done_one,
                        );
                        if !replace_all && *done_one {
                            return;
                        }
                    }
                }
            }
            BlockContent::BlockSdt(sdt) => {
                replace_text_in_docx_blocks(
                    &mut Arc::make_mut(sdt).content,
                    query,
                    replacement,
                    match_case,
                    replace_all,
                    done_one,
                );
            }
            BlockContent::RawXml(_) => {}
        }
    }
}

const EMU_PER_PT: f64 = 12_700.0;
const TWIPS_PER_PT: f64 = 20.0;
const MAX_INLINE_IMAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_FLOW_IMAGE_PREVIEW_URL_LEN: usize = 540_000;
const MAX_FLOW_TOTAL_IMAGE_PREVIEW_LEN: usize = 2_800_000;

const REL_TYPE_HEADER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
const REL_TYPE_FOOTER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";

pub(crate) fn sniff_image_bytes(bytes: &[u8]) -> Option<(&'static str, Option<(u32, u32)>)> {
    if bytes.len() >= 24 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(("image/png", parse_png_ihdr_dimensions(bytes)));
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(("image/jpeg", parse_jpeg_sof_dimensions(bytes)));
    }
    if bytes.len() >= 10 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        let w = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
        let h = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
        return Some(("image/gif", (w > 0 && h > 0).then_some((w, h))));
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("image/webp", None));
    }
    if bytes.len() >= 26 && &bytes[..2] == b"BM" {
        let w = i32::from_le_bytes(bytes[18..22].try_into().ok()?).unsigned_abs();
        let h = i32::from_le_bytes(bytes[22..26].try_into().ok()?).unsigned_abs();
        return Some(("image/bmp", (w > 0 && h > 0).then_some((w, h))));
    }
    None
}

fn parse_jpeg_sof_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 4 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xD8 || marker == 0xD9 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if i + 2 > bytes.len() {
            break;
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[i], bytes[i + 1]]));
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        let is_sof = matches!(
            marker,
            0xC0 | 0xC1
                | 0xC2
                | 0xC3
                | 0xC5
                | 0xC6
                | 0xC7
                | 0xC9
                | 0xCA
                | 0xCB
                | 0xCD
                | 0xCE
                | 0xCF
        );
        if is_sof && seg_len >= 7 && i + 7 <= bytes.len() {
            let h = u32::from(u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]));
            let w = u32::from(u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]));
            if w > 0 && h > 0 {
                return Some((w, h));
            }
        }
        i += seg_len;
    }
    None
}

fn active_section_properties(
    model: &betteroffice_docx::DocumentModel,
) -> Option<&SectionProperties> {
    model.body.final_section_properties.as_ref().or_else(|| {
        model
            .body
            .sections
            .as_deref()?
            .last()
            .map(|s| &s.properties)
    })
}

fn summarize_page_setup(
    sec: Option<&SectionProperties>,
) -> (Option<String>, Option<String>, Option<String>) {
    let Some(sec) = sec else {
        return (
            Some("portrait".to_owned()),
            Some("Letter".to_owned()),
            Some("normal".to_owned()),
        );
    };
    let w = sec.page_width.unwrap_or(12_240.0);
    let h = sec.page_height.unwrap_or(15_840.0);
    let orientation = if sec.orientation.as_deref() == Some("landscape") || w > h + 100.0 {
        "landscape"
    } else {
        "portrait"
    };
    let (short_side, long_side) = if w <= h { (w, h) } else { (h, w) };
    let page_size = if (short_side - 11_906.0).abs() < 260.0 && (long_side - 16_838.0).abs() < 260.0
    {
        "A4"
    } else if (short_side - 12_240.0).abs() < 260.0 && (long_side - 15_840.0).abs() < 260.0 {
        "Letter"
    } else {
        "Custom"
    };
    let ml = sec.margin_left.unwrap_or(1_440.0);
    let mt = sec.margin_top.unwrap_or(1_440.0);
    let margin_preset = if (ml - 720.0).abs() < 120.0 && (mt - 720.0).abs() < 120.0 {
        "narrow"
    } else if (ml - 2_880.0).abs() < 180.0 {
        "wide"
    } else if (ml - 1_440.0).abs() < 220.0 && (mt - 1_440.0).abs() < 220.0 {
        "normal"
    } else {
        "custom"
    };
    (
        Some(orientation.to_owned()),
        Some(page_size.to_owned()),
        Some(margin_preset.to_owned()),
    )
}

fn collect_blocks_plain_text(blocks: &[BlockContent]) -> String {
    let mut parts = Vec::new();
    for block in blocks {
        match block {
            BlockContent::Paragraph(p) => {
                let t = get_paragraph_text(p);
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    parts.push(trimmed.to_owned());
                }
            }
            BlockContent::Table(tbl) => {
                for row in &tbl.rows {
                    for cell in &row.cells {
                        let sub = collect_blocks_plain_text(&cell.content);
                        if !sub.is_empty() {
                            parts.push(sub);
                        }
                    }
                }
            }
            BlockContent::BlockSdt(sdt) => {
                let sub = collect_blocks_plain_text(&sdt.content);
                if !sub.is_empty() {
                    parts.push(sub);
                }
            }
            BlockContent::RawXml(_) => {}
        }
    }
    parts.join(" ")
}

fn story_has_page_number_field(blocks: &[BlockContent]) -> bool {
    for block in blocks {
        if let BlockContent::Paragraph(p) = block {
            for content in &p.content {
                let ParagraphContent::Inline(inline) = content else {
                    continue;
                };
                match inline {
                    InlineNode::SimpleField(f)
                        if f.field_type.eq_ignore_ascii_case("PAGE")
                            || f.instruction.to_ascii_uppercase().contains("PAGE") =>
                    {
                        return true;
                    }
                    InlineNode::ComplexField(f)
                        if f.field_type.eq_ignore_ascii_case("PAGE")
                            || f.instruction.to_ascii_uppercase().contains("PAGE") =>
                    {
                        return true;
                    }
                    InlineNode::Run(r) => {
                        for rc in &r.content {
                            if let RunContent::InstrText { text } = rc
                                && text.to_ascii_uppercase().contains("PAGE")
                            {
                                return true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    false
}

fn extract_story_plain_text(story: Option<&HeaderFooter>) -> Option<String> {
    let story = story?;
    let text = collect_blocks_plain_text(&story.content);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn extract_footer_summary(story: Option<&HeaderFooter>) -> (Option<String>, bool) {
    let Some(story) = story else {
        return (None, false);
    };
    let has_page_numbers = story_has_page_number_field(&story.content);
    // Collect non-field run text so the footer text box doesn't repeat "1 / 1".
    let mut text_parts = Vec::new();
    for block in &story.content {
        if let BlockContent::Paragraph(p) = block {
            let mut para_buf = String::new();
            for content in &p.content {
                if let ParagraphContent::Inline(InlineNode::Run(r)) = content {
                    for rc in &r.content {
                        if let RunContent::Text { text, .. } = rc {
                            para_buf.push_str(text);
                        }
                    }
                }
            }
            let cleaned = para_buf.trim().trim_end_matches([' ', '/', '·']).trim();
            if !cleaned.is_empty() && cleaned != "/" {
                text_parts.push(cleaned.to_owned());
            }
        }
    }
    let joined = text_parts.join(" ");
    let clean = joined.trim();
    (
        (!clean.is_empty()).then(|| clean.to_owned()),
        has_page_numbers,
    )
}

fn build_note_lookup(model: &betteroffice_docx::DocumentModel) -> HashMap<(bool, u32), String> {
    let mut map = HashMap::new();
    for note in &model.footnotes {
        if !note.is_separator() {
            map.insert(
                (false, note.id.max(0.0).round() as u32),
                collect_blocks_plain_text(&note.content),
            );
        }
    }
    for note in &model.endnotes {
        if !note.is_separator() {
            map.insert(
                (true, note.id.max(0.0).round() as u32),
                collect_blocks_plain_text(&note.content),
            );
        }
    }
    map
}

fn build_rel_media_lookup(model: &betteroffice_docx::DocumentModel) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for (rid, rel) in &model.relationships {
        let target = rel.target.trim_start_matches('/');
        for (media_key, media_file) in &model.media {
            let norm_key = media_key.trim_start_matches('/');
            if norm_key.eq_ignore_ascii_case(target)
                || norm_key.eq_ignore_ascii_case(&format!("word/{target}"))
                || media_file
                    .path
                    .trim_start_matches('/')
                    .eq_ignore_ascii_case(target)
            {
                let url = if !media_file.data_url.is_empty() {
                    media_file.data_url.clone()
                } else if !media_file.base64.is_empty() {
                    format!("data:{};base64,{}", media_file.mime_type, media_file.base64)
                } else {
                    continue;
                };
                map.insert(rid.clone(), url);
                break;
            }
        }
    }
    map
}

fn extract_paragraph_images(
    para: &Paragraph,
    rel_media_lookup: &HashMap<String, String>,
    preview_budget: &mut usize,
) -> Vec<OfficeDocxInlineImage> {
    let mut out = Vec::new();
    let mut image_idx = 0usize;
    for content in &para.content {
        let ParagraphContent::Inline(InlineNode::Run(run)) = content else {
            continue;
        };
        for rc in &run.content {
            if let RunContent::Drawing { image, .. } = rc {
                let width_pt = if image.size.width.is_finite() && image.size.width > 0.0 {
                    (image.size.width / EMU_PER_PT).round().clamp(16.0, 960.0) as u16
                } else {
                    240
                };
                let height_pt = if image.size.height.is_finite() && image.size.height > 0.0 {
                    (image.size.height / EMU_PER_PT).round().clamp(16.0, 960.0) as u16
                } else {
                    160
                };
                let candidate_url = image
                    .src
                    .as_deref()
                    .filter(|s| s.starts_with("data:"))
                    .map(str::to_owned)
                    .or_else(|| rel_media_lookup.get(&image.relationship_id).cloned());
                let preview_data_url = candidate_url.and_then(|url| {
                    let len = url.len();
                    if len <= MAX_FLOW_IMAGE_PREVIEW_URL_LEN && *preview_budget >= len {
                        *preview_budget = preview_budget.saturating_sub(len);
                        Some(url)
                    } else {
                        None
                    }
                });
                out.push(OfficeDocxInlineImage {
                    image_index: image_idx,
                    width_pt,
                    height_pt,
                    alt_text: image.alt.clone().or_else(|| image.name.clone()),
                    filename: image.filename.clone(),
                    preview_data_url,
                });
                image_idx = image_idx.saturating_add(1);
            }
        }
    }
    out
}

fn extract_paragraph_hyperlink(para: &Paragraph) -> Option<String> {
    for content in &para.content {
        if let ParagraphContent::Inline(InlineNode::Hyperlink(link)) = content {
            if let Some(href) = link.href.as_deref().filter(|s| !s.trim().is_empty()) {
                return Some(href.to_owned());
            }
            if let Some(anchor) = link.anchor.as_deref().filter(|s| !s.trim().is_empty()) {
                return Some(format!("#{anchor}"));
            }
        }
    }
    None
}

fn extract_paragraph_note_refs(
    para: &Paragraph,
    note_lookup: &HashMap<(bool, u32), String>,
) -> Vec<OfficeDocxNoteItem> {
    let mut out = Vec::new();
    for content in &para.content {
        let ParagraphContent::Inline(InlineNode::Run(run)) = content else {
            continue;
        };
        for rc in &run.content {
            match rc {
                RunContent::FootnoteRef { id, .. } => {
                    let nid = id.max(0.0).round() as u32;
                    let text = note_lookup.get(&(false, nid)).cloned().unwrap_or_default();
                    out.push(OfficeDocxNoteItem {
                        id: nid,
                        is_endnote: false,
                        text,
                    });
                }
                RunContent::EndnoteRef { id, .. } => {
                    let nid = id.max(0.0).round() as u32;
                    let text = note_lookup.get(&(true, nid)).cloned().unwrap_or_default();
                    out.push(OfficeDocxNoteItem {
                        id: nid,
                        is_endnote: true,
                        text,
                    });
                }
                _ => {}
            }
        }
    }
    out
}

fn inspect_table_cell_visuals(
    cell: &betteroffice_docx::TableCell,
) -> (Option<String>, Option<String>, u16, Option<String>) {
    let Some(fmt) = cell.formatting.as_ref() else {
        return (None, None, 1, None);
    };
    let fill_color = fmt
        .shading
        .as_ref()
        .and_then(|s| s.fill.as_ref())
        .and_then(|c| c.rgb.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        .map(|rgb| {
            if rgb.starts_with('#') {
                rgb.to_owned()
            } else {
                format!("#{rgb}")
            }
        });
    let border_preset = fmt.borders.as_ref().map(|b| {
        let is_visible =
            |style: Option<&str>| style.is_some_and(|s| !s.is_empty() && s != "none" && s != "nil");
        let top = is_visible(b.top.as_ref().map(|x| x.style.as_str()));
        let bottom = is_visible(b.bottom.as_ref().map(|x| x.style.as_str()));
        let left = is_visible(b.left.as_ref().map(|x| x.style.as_str()));
        let right = is_visible(b.right.as_ref().map(|x| x.style.as_str()));
        if top && bottom && left && right {
            "all".to_owned()
        } else if bottom && !top && !left && !right {
            "bottom".to_owned()
        } else if !top && !bottom && !left && !right {
            "none".to_owned()
        } else {
            "outer".to_owned()
        }
    });
    let col_span = fmt
        .grid_span
        .filter(|v| v.is_finite() && *v >= 1.0)
        .map(|v| v.round().clamp(1.0, 32.0) as u16)
        .unwrap_or(1);
    let v_merge = fmt.v_merge.clone();
    (fill_color, border_preset, col_span, v_merge)
}

#[allow(clippy::too_many_arguments)]
fn insert_image_after_in_model(
    blocks: &mut Vec<BlockContent>,
    after_anchor: &str,
    image_path: Option<&str>,
    data_base64: Option<&str>,
    mime_type: Option<&str>,
    width_pt: Option<u16>,
    height_pt: Option<u16>,
    alt_text: Option<&str>,
) -> Result<(), Box<(String, VibexError)>> {
    let raw_b64 = data_base64
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            Box::new((
                after_anchor.to_owned(),
                VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    "DOCX image insertion requires image_path or data_base64 payload",
                ),
            ))
        })?;
    let stripped_b64 = raw_b64
        .split_once(";base64,")
        .map(|(_, payload)| payload)
        .unwrap_or(raw_b64);
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(stripped_b64)
        .map_err(|_| {
            Box::new((
                after_anchor.to_owned(),
                VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    "DOCX image data_base64 is not valid base64",
                ),
            ))
        })?;
    if decoded.is_empty() || decoded.len() > MAX_INLINE_IMAGE_BYTES {
        return Err(Box::new((
            after_anchor.to_owned(),
            VibexError::validation(
                office_codes::EDIT_REFUSED,
                "DOCX inline image must be between 1 byte and 16 MiB",
            ),
        )));
    }
    let (detected_mime, natural_px) = sniff_image_bytes(&decoded).ok_or_else(|| {
        Box::new((
            after_anchor.to_owned(),
            VibexError::validation(
                office_codes::EDIT_REFUSED,
                "Unsupported image payload (expected PNG, JPEG, GIF, WebP, or BMP)",
            ),
        ))
    })?;
    let effective_mime = mime_type
        .map(str::trim)
        .filter(|s| s.starts_with("image/"))
        .unwrap_or(detected_mime);

    let (nat_w_pt, nat_h_pt) = match natural_px {
        Some((w, h)) if w > 0 && h > 0 => (f64::from(w) * 72.0 / 96.0, f64::from(h) * 72.0 / 96.0),
        _ => (280.0, 180.0),
    };
    let aspect = (nat_w_pt / nat_h_pt).clamp(0.1, 10.0);
    let (target_w_pt, target_h_pt) = match (width_pt, height_pt) {
        (Some(w), Some(h)) => (f64::from(w.clamp(24, 540)), f64::from(h.clamp(24, 680))),
        (Some(w), None) => {
            let wf = f64::from(w.clamp(24, 540));
            (wf, (wf / aspect).clamp(24.0, 680.0))
        }
        (None, Some(h)) => {
            let hf = f64::from(h.clamp(24, 680));
            ((hf * aspect).clamp(24.0, 540.0), hf)
        }
        (None, None) => {
            let scale = if nat_w_pt > 360.0 {
                360.0 / nat_w_pt
            } else if nat_w_pt < 96.0 {
                (160.0 / nat_w_pt).min(4.0)
            } else {
                1.0
            };
            (
                (nat_w_pt * scale).clamp(48.0, 420.0),
                (nat_h_pt * scale).clamp(36.0, 520.0),
            )
        }
    };

    let filename = image_path
        .and_then(|p| p.rsplit(['/', '\\']).next())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let ext = match effective_mime {
                "image/jpeg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                "image/bmp" => "bmp",
                _ => "png",
            };
            format!("image.{ext}")
        });
    let canonical_b64 = base64::engine::general_purpose::STANDARD.encode(&decoded);
    let data_url = format!("data:{effective_mime};base64,{canonical_b64}");

    let drawing_run: betteroffice_docx::Run = serde_json::from_value(json!({
        "type": "run",
        "content": [{
            "type": "drawing",
            "image": {
                "type": "image",
                "rId": "",
                "src": data_url,
                "mimeType": effective_mime,
                "filename": filename,
                "name": alt_text.unwrap_or("Image"),
                "alt": alt_text.unwrap_or("Image"),
                "size": {
                    "width": (target_w_pt * EMU_PER_PT).round(),
                    "height": (target_h_pt * EMU_PER_PT).round(),
                },
                "wrap": { "type": "inline" },
                "noChangeAspect": true
            }
        }]
    }))
    .map_err(|e| {
        Box::new((
            after_anchor.to_owned(),
            VibexError::validation(office_codes::EDIT_REFUSED, e.to_string()),
        ))
    })?;

    let mut img_para: Paragraph = serde_json::from_value(json!({
        "type": "paragraph",
        "formatting": { "alignment": "center" },
        "content": []
    }))
    .expect("construct image Paragraph");
    img_para.content = vec![ParagraphContent::Inline(InlineNode::Run(drawing_run))];
    let new_block = BlockContent::Paragraph(Arc::new(img_para));

    if let Ok(target) = parse_docx_anchor_target(after_anchor) {
        let mut cur_idx = 0usize;
        let mut insert_pos = None;
        for (pos, block) in blocks.iter().enumerate() {
            if let BlockContent::Paragraph(para) = block {
                let idx = cur_idx;
                cur_idx = cur_idx.saturating_add(1);
                let matched = match &target {
                    AnchorTarget::ParaId(pid) => para.para_id.as_deref() == Some(*pid),
                    AnchorTarget::Index(want) => idx == *want,
                };
                if matched {
                    insert_pos = Some(pos + 1);
                    break;
                }
            }
        }
        if let Some(pos) = insert_pos {
            blocks.insert(pos, new_block);
            return Ok(());
        }
    }
    blocks.push(new_block);
    Ok(())
}

fn resize_or_delete_image_in_model(
    blocks: &mut Vec<BlockContent>,
    paragraph_anchor: &str,
    image_index: usize,
    width_pt: Option<u16>,
    height_pt: Option<u16>,
    delete: bool,
) -> Result<(), Box<(String, VibexError)>> {
    let mut found = false;
    let mut should_prune_empty_para = false;
    mutate_paragraph_in_model(blocks, paragraph_anchor, |para| {
        let mut seen = 0usize;
        for content in &mut para.content {
            let ParagraphContent::Inline(InlineNode::Run(run)) = content else {
                continue;
            };
            let mut remove_idx: Option<usize> = None;
            for (rc_idx, rc) in run.content.iter_mut().enumerate() {
                if let RunContent::Drawing { image, .. } = rc {
                    if seen == image_index {
                        found = true;
                        if delete {
                            remove_idx = Some(rc_idx);
                        } else {
                            let cur_w = (image.size.width / EMU_PER_PT).max(16.0);
                            let cur_h = (image.size.height / EMU_PER_PT).max(16.0);
                            let aspect = (cur_w / cur_h).clamp(0.1, 10.0);
                            let (next_w, next_h) = match (width_pt, height_pt) {
                                (Some(w), Some(h)) => {
                                    (f64::from(w.clamp(24, 560)), f64::from(h.clamp(24, 680)))
                                }
                                (Some(w), None) => {
                                    let wf = f64::from(w.clamp(24, 560));
                                    (wf, (wf / aspect).clamp(24.0, 680.0))
                                }
                                (None, Some(h)) => {
                                    let hf = f64::from(h.clamp(24, 680));
                                    ((hf * aspect).clamp(24.0, 560.0), hf)
                                }
                                (None, None) => (cur_w, cur_h),
                            };
                            image.size.width = (next_w * EMU_PER_PT).round();
                            image.size.height = (next_h * EMU_PER_PT).round();
                        }
                        break;
                    }
                    seen = seen.saturating_add(1);
                }
            }
            if let Some(rm) = remove_idx {
                run.content.remove(rm);
                break;
            }
        }
        if delete && found {
            para.content.retain(|c| match c {
                ParagraphContent::Inline(InlineNode::Run(r)) => !r.content.is_empty(),
                _ => true,
            });
            let remaining_text = get_paragraph_text(para);
            let remaining_drawings = para.content.iter().any(|c| match c {
                ParagraphContent::Inline(InlineNode::Run(r)) => r
                    .content
                    .iter()
                    .any(|rc| matches!(rc, RunContent::Drawing { .. })),
                _ => false,
            });
            if remaining_text.trim().is_empty() && !remaining_drawings {
                should_prune_empty_para = true;
            }
        }
    })?;
    if !found {
        return Err(Box::new((
            paragraph_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target inline image index was not found in paragraph",
            ),
        )));
    }
    if should_prune_empty_para && blocks.len() > 1 {
        let _ = delete_paragraph_in_model(blocks, paragraph_anchor);
    }
    Ok(())
}

fn cell_logical_grid_col(row: &betteroffice_docx::TableRow, cell_idx: usize) -> usize {
    row.cells
        .iter()
        .take(cell_idx)
        .map(|c| {
            c.formatting
                .as_ref()
                .and_then(|f| f.grid_span)
                .filter(|v| v.is_finite() && *v >= 1.0)
                .map(|v| v.round() as usize)
                .unwrap_or(1)
        })
        .sum()
}

fn find_cell_index_at_logical_col(
    row: &betteroffice_docx::TableRow,
    target_grid_col: usize,
) -> Option<usize> {
    let mut col = 0usize;
    for (idx, cell) in row.cells.iter().enumerate() {
        if col == target_grid_col {
            return Some(idx);
        }
        let span = cell
            .formatting
            .as_ref()
            .and_then(|f| f.grid_span)
            .filter(|v| v.is_finite() && *v >= 1.0)
            .map(|v| v.round() as usize)
            .unwrap_or(1);
        col = col.saturating_add(span);
    }
    None
}

fn merge_table_cells_in_model(
    blocks: &mut [BlockContent],
    table_anchor: &str,
    row_index: usize,
    col_index: usize,
    direction: &str,
) -> Result<(), Box<(String, VibexError)>> {
    let want = parse_table_index(table_anchor)?;
    let mut cur = 0usize;
    let table = find_table_mut_walk(blocks, want, &mut cur).ok_or_else(|| {
        Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target DOCX table was not found",
            ),
        ))
    })?;
    if row_index >= table.rows.len() || col_index >= table.rows[row_index].cells.len() {
        return Err(Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "DOCX table cell coordinates are out of bounds",
            ),
        )));
    }

    if direction.eq_ignore_ascii_case("down") {
        if row_index + 1 >= table.rows.len() {
            return Err(Box::new((
                table_anchor.to_owned(),
                VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    "Cannot merge down from the final row of a DOCX table",
                ),
            )));
        }
        let grid_col = cell_logical_grid_col(&table.rows[row_index], col_index);
        let top_span = table.rows[row_index].cells[col_index]
            .formatting
            .as_ref()
            .and_then(|f| f.grid_span)
            .unwrap_or(1.0)
            .max(1.0);
        let bottom_idx = find_cell_index_at_logical_col(&table.rows[row_index + 1], grid_col)
            .ok_or_else(|| {
                Box::new((
                    table_anchor.to_owned(),
                    VibexError::validation(
                        office_codes::EDIT_REFUSED,
                        "No aligned cell directly below to merge vertically",
                    ),
                ))
            })?;
        let bottom_span = table.rows[row_index + 1].cells[bottom_idx]
            .formatting
            .as_ref()
            .and_then(|f| f.grid_span)
            .unwrap_or(1.0)
            .max(1.0);
        if (top_span - bottom_span).abs() > 0.5 {
            return Err(Box::new((
                table_anchor.to_owned(),
                VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    "Vertical merge requires matching column spans",
                ),
            )));
        }

        let bottom_text =
            collect_blocks_plain_text(&table.rows[row_index + 1].cells[bottom_idx].content);
        if !bottom_text.is_empty() {
            let mut moved = table.rows[row_index + 1].cells[bottom_idx].content.clone();
            table.rows[row_index].cells[col_index]
                .content
                .append(&mut moved);
        }
        table.rows[row_index + 1].cells[bottom_idx].content =
            vec![make_docx_cell_paragraph("", false)];
        let top_fmt = table.rows[row_index].cells[col_index]
            .formatting
            .get_or_insert_with(Default::default);
        if top_fmt.v_merge.as_deref() != Some("continue") {
            top_fmt.v_merge = Some("restart".to_owned());
        }
        let bottom_fmt = table.rows[row_index + 1].cells[bottom_idx]
            .formatting
            .get_or_insert_with(Default::default);
        bottom_fmt.v_merge = Some("continue".to_owned());
        return Ok(());
    }

    // Default: merge horizontally with the cell immediately to the right.
    let row = &mut table.rows[row_index];
    if col_index + 1 >= row.cells.len() {
        return Err(Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::EDIT_REFUSED,
                "Cannot merge right from the final column of a DOCX table row",
            ),
        )));
    }
    let right_cell = row.cells.remove(col_index + 1);
    let left_cell = &mut row.cells[col_index];
    let left_span = left_cell
        .formatting
        .as_ref()
        .and_then(|f| f.grid_span)
        .unwrap_or(1.0)
        .max(1.0);
    let right_span = right_cell
        .formatting
        .as_ref()
        .and_then(|f| f.grid_span)
        .unwrap_or(1.0)
        .max(1.0);
    let right_width = right_cell.formatting.as_ref().and_then(|f| f.width.clone());
    let left_fmt = left_cell.formatting.get_or_insert_with(Default::default);
    left_fmt.grid_span = Some(left_span + right_span);
    if let (Some(lw), Some(rw)) = (left_fmt.width.as_mut(), right_width)
        && lw.kind == rw.kind
    {
        lw.value += rw.value;
    }

    let left_text = collect_blocks_plain_text(&left_cell.content);
    let right_text = collect_blocks_plain_text(&right_cell.content);
    if !right_text.is_empty() {
        if left_text.is_empty() {
            left_cell.content = right_cell.content;
        } else {
            left_cell.content.extend(right_cell.content);
        }
    }
    Ok(())
}

fn split_table_cell_in_model(
    blocks: &mut [BlockContent],
    table_anchor: &str,
    row_index: usize,
    col_index: usize,
) -> Result<(), Box<(String, VibexError)>> {
    let want = parse_table_index(table_anchor)?;
    let mut cur = 0usize;
    let table = find_table_mut_walk(blocks, want, &mut cur).ok_or_else(|| {
        Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target DOCX table was not found",
            ),
        ))
    })?;
    if row_index >= table.rows.len() || col_index >= table.rows[row_index].cells.len() {
        return Err(Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "DOCX table cell coordinates are out of bounds",
            ),
        )));
    }

    let span = table.rows[row_index].cells[col_index]
        .formatting
        .as_ref()
        .and_then(|f| f.grid_span)
        .unwrap_or(1.0)
        .round() as usize;
    let is_v_restart = table.rows[row_index].cells[col_index]
        .formatting
        .as_ref()
        .and_then(|f| f.v_merge.as_deref())
        == Some("restart");

    if span <= 1 && !is_v_restart {
        return Err(Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::EDIT_REFUSED,
                "Selected table cell is not merged",
            ),
        )));
    }

    if is_v_restart {
        let grid_col = cell_logical_grid_col(&table.rows[row_index], col_index);
        if let Some(fmt) = table.rows[row_index].cells[col_index].formatting.as_mut() {
            fmt.v_merge = None;
        }
        for r in (row_index + 1)..table.rows.len() {
            let Some(c_idx) = find_cell_index_at_logical_col(&table.rows[r], grid_col) else {
                break;
            };
            let is_cont = table.rows[r].cells[c_idx]
                .formatting
                .as_ref()
                .and_then(|f| f.v_merge.as_deref())
                == Some("continue");
            if !is_cont {
                break;
            }
            if let Some(fmt) = table.rows[r].cells[c_idx].formatting.as_mut() {
                fmt.v_merge = None;
            }
        }
    }

    if span > 1 {
        let row = &mut table.rows[row_index];
        let mut template_cell = row.cells[col_index].clone();
        template_cell.leading_bookmarks = None;
        if let Some(fmt) = row.cells[col_index].formatting.as_mut() {
            fmt.grid_span = None;
            if let Some(w) = fmt.width.as_mut() {
                w.value = (w.value / (span as f64)).max(120.0);
            }
        }
        if let Some(fmt) = template_cell.formatting.as_mut() {
            fmt.grid_span = None;
            fmt.v_merge = None;
            if let Some(w) = fmt.width.as_mut() {
                w.value = (w.value / (span as f64)).max(120.0);
            }
        }
        for offset in 1..span {
            let mut blank = template_cell.clone();
            blank.content = vec![make_docx_cell_paragraph("", false)];
            row.cells.insert(col_index + offset, blank);
        }
    }
    Ok(())
}

fn make_border_spec_json(style: &str, size: Option<f64>, hex: Option<&str>) -> serde_json::Value {
    let mut obj = json!({ "style": style });
    if let Some(sz) = size {
        obj["size"] = json!(sz);
    }
    if let Some(color) = hex {
        obj["color"] = json!({ "rgb": color });
    }
    obj
}

#[allow(clippy::too_many_arguments)]
fn style_table_cell_in_model(
    blocks: &mut [BlockContent],
    table_anchor: &str,
    row_index: usize,
    col_index: usize,
    fill_color: Option<&str>,
    border_preset: Option<&str>,
    border_color: Option<&str>,
    scope: Option<&str>,
) -> Result<(), Box<(String, VibexError)>> {
    let want = parse_table_index(table_anchor)?;
    let mut cur = 0usize;
    let table = find_table_mut_walk(blocks, want, &mut cur).ok_or_else(|| {
        Box::new((
            table_anchor.to_owned(),
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Target DOCX table was not found",
            ),
        ))
    })?;
    if table.rows.is_empty() {
        return Err(Box::new((
            table_anchor.to_owned(),
            VibexError::validation(office_codes::EDIT_REFUSED, "DOCX table has no rows"),
        )));
    }
    let scope_norm = scope.unwrap_or("cell").trim().to_ascii_lowercase();
    let b_hex = border_color
        .map(|s| s.trim().trim_start_matches('#').to_ascii_uppercase())
        .filter(|s| s.len() == 6 && s.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or_else(|| "94A3B8".to_owned());

    let row_range: Vec<usize> = match scope_norm.as_str() {
        "table" => (0..table.rows.len()).collect(),
        _ => {
            if row_index >= table.rows.len() {
                return Err(Box::new((
                    table_anchor.to_owned(),
                    VibexError::validation(
                        office_codes::TARGET_OUT_OF_BOUNDS,
                        "DOCX table row index is out of bounds",
                    ),
                )));
            }
            vec![row_index]
        }
    };

    if scope_norm == "table"
        && let Some(preset) = border_preset
    {
        let p = preset.trim().to_ascii_lowercase();
        let single = make_border_spec_json("single", Some(6.0), Some(&b_hex));
        let nil = make_border_spec_json("nil", None, None);
        let borders_val = match p.as_str() {
            "none" => json!({
                "top": nil, "bottom": nil, "left": nil, "right": nil,
                "insideH": nil, "insideV": nil
            }),
            "outer" => json!({
                "top": single, "bottom": single, "left": single, "right": single,
                "insideH": nil, "insideV": nil
            }),
            "bottom" => json!({
                "top": nil, "bottom": single, "left": nil, "right": nil,
                "insideH": single, "insideV": nil
            }),
            _ => json!({
                "top": single, "bottom": single, "left": single, "right": single,
                "insideH": single, "insideV": single
            }),
        };
        let tf = table.formatting.get_or_insert_with(Default::default);
        tf.borders = serde_json::from_value(borders_val).ok();
    }

    let min_r = *row_range.first().unwrap_or(&0);
    let max_r = *row_range.last().unwrap_or(&0);

    for r in row_range {
        let cell_indices: Vec<usize> = match scope_norm.as_str() {
            "table" | "row" => (0..table.rows[r].cells.len()).collect(),
            _ => {
                if col_index >= table.rows[r].cells.len() {
                    return Err(Box::new((
                        table_anchor.to_owned(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "DOCX table column index is out of bounds",
                        ),
                    )));
                }
                vec![col_index]
            }
        };
        let min_c = *cell_indices.first().unwrap_or(&0);
        let max_c = *cell_indices.last().unwrap_or(&0);
        for c in cell_indices {
            let fmt = table.rows[r].cells[c]
                .formatting
                .get_or_insert_with(Default::default);
            if let Some(raw_fill) = fill_color {
                let clean = raw_fill.trim().trim_start_matches('#');
                if clean.is_empty() || clean.eq_ignore_ascii_case("none") {
                    fmt.shading = None;
                } else if clean.len() == 6 && clean.chars().all(|ch| ch.is_ascii_hexdigit()) {
                    fmt.shading = serde_json::from_value(json!({
                        "fill": { "rgb": clean.to_ascii_uppercase() },
                        "pattern": "clear"
                    }))
                    .ok();
                }
            }
            if let Some(preset) = border_preset {
                let p = preset.trim().to_ascii_lowercase();
                let single = make_border_spec_json("single", Some(6.0), Some(&b_hex));
                let nil = make_border_spec_json("nil", None, None);
                let borders_val = match p.as_str() {
                    "none" => json!({
                        "top": nil, "bottom": nil, "left": nil, "right": nil
                    }),
                    "bottom" => json!({
                        "top": nil, "bottom": single, "left": nil, "right": nil
                    }),
                    "outer" => json!({
                        "top": if r == min_r { single.clone() } else { nil.clone() },
                        "bottom": if r == max_r { single.clone() } else { nil.clone() },
                        "left": if c == min_c { single.clone() } else { nil.clone() },
                        "right": if c == max_c { single } else { nil },
                    }),
                    _ => json!({
                        "top": single, "bottom": single, "left": single, "right": single
                    }),
                };
                fmt.borders = serde_json::from_value(borders_val).ok();
            }
        }
    }
    Ok(())
}

fn allocate_next_relationship_id(model: &betteroffice_docx::DocumentModel) -> String {
    // Keep header/footer rIds above low sequential ids (rId1..rId8999) so S13 save passes
    // for newly inserted images/hyperlinks never collide with header/footer ids.
    let max_num = model
        .relationships
        .iter()
        .filter_map(|(id, _)| id.strip_prefix("rId")?.parse::<u64>().ok())
        .max()
        .unwrap_or(0)
        .max(9_000);
    format!("rId{}", max_num + 1)
}

fn allocate_next_story_target(model: &betteroffice_docx::DocumentModel, prefix: &str) -> String {
    let mut n = 1u32;
    loop {
        let candidate = format!("{prefix}{n}.xml");
        let used = model
            .relationships
            .iter()
            .any(|(_, rel)| rel.target.eq_ignore_ascii_case(&candidate));
        if !used {
            return candidate;
        }
        n = n.saturating_add(1);
    }
}

fn build_header_footer_paragraph(text: &str, include_page_numbers: bool) -> BlockContent {
    let mut content: Vec<ParagraphContent> = Vec::new();
    let trimmed = text.trim();
    if !trimmed.is_empty() {
        let mut run: betteroffice_docx::Run = serde_json::from_value(json!({
            "type": "run",
            "formatting": {
                "fontSize": 9.5,
                "color": { "rgb": "64748B" }
            },
            "content": [{
                "type": "text",
                "text": if include_page_numbers { format!("{trimmed}  ·  ") } else { trimmed.to_owned() },
                "preserveSpace": true
            }]
        }))
        .expect("construct header/footer Run");
        if !include_page_numbers {
            run.content = vec![RunContent::Text {
                text: trimmed.to_owned(),
                preserve_space: Some(true),
            }];
        }
        content.push(ParagraphContent::Inline(InlineNode::Run(run)));
    }
    if include_page_numbers {
        let page_field: InlineNode = serde_json::from_value(json!({
            "type": "simpleField",
            "instruction": " PAGE ",
            "fieldType": "PAGE",
            "content": [{
                "type": "run",
                "formatting": {
                    "fontSize": 9.5,
                    "color": { "rgb": "64748B" }
                },
                "content": [{ "type": "text", "text": "1" }]
            }]
        }))
        .expect("construct PAGE simpleField");
        let sep_run: betteroffice_docx::Run = serde_json::from_value(json!({
            "type": "run",
            "formatting": {
                "fontSize": 9.5,
                "color": { "rgb": "64748B" }
            },
            "content": [{ "type": "text", "text": " / ", "preserveSpace": true }]
        }))
        .expect("construct separator Run");
        let numpages_field: InlineNode = serde_json::from_value(json!({
            "type": "simpleField",
            "instruction": " NUMPAGES ",
            "fieldType": "NUMPAGES",
            "content": [{
                "type": "run",
                "formatting": {
                    "fontSize": 9.5,
                    "color": { "rgb": "64748B" }
                },
                "content": [{ "type": "text", "text": "1" }]
            }]
        }))
        .expect("construct NUMPAGES simpleField");
        content.push(ParagraphContent::Inline(page_field));
        content.push(ParagraphContent::Inline(InlineNode::Run(sep_run)));
        content.push(ParagraphContent::Inline(numpages_field));
    }
    let mut para: Paragraph = serde_json::from_value(json!({
        "type": "paragraph",
        "formatting": { "alignment": "center" },
        "content": []
    }))
    .expect("construct header/footer Paragraph");
    para.content = content;
    BlockContent::Paragraph(Arc::new(para))
}

fn ensure_default_section_properties(model: &mut betteroffice_docx::DocumentModel) {
    if model.body.final_section_properties.is_none() {
        let fallback = model
            .body
            .sections
            .as_deref()
            .and_then(|s| s.last())
            .map(|s| s.properties.clone())
            .unwrap_or_else(|| {
                serde_json::from_value(json!({
                    "pageWidth": 11906.0,
                    "pageHeight": 16838.0,
                    "orientation": "portrait",
                    "marginTop": 1440.0,
                    "marginBottom": 1440.0,
                    "marginLeft": 1440.0,
                    "marginRight": 1440.0,
                    "headerDistance": 720.0,
                    "footerDistance": 720.0
                }))
                .expect("construct default SectionProperties")
            });
        model.body.final_section_properties = Some(fallback);
    }
}

fn set_header_footer_in_model(
    model: &mut betteroffice_docx::DocumentModel,
    header_text: Option<&str>,
    footer_text: Option<&str>,
    include_page_numbers: Option<bool>,
) -> Result<(), Box<(String, VibexError)>> {
    ensure_default_section_properties(model);

    if let Some(h_text) = header_text {
        let para = build_header_footer_paragraph(h_text, false);
        let existing_rid = model
            .body
            .final_section_properties
            .as_ref()
            .and_then(|sp| sp.header_references.as_ref())
            .and_then(|refs| refs.iter().find(|r| r.reference_type == "default"))
            .map(|r| r.relationship_id.clone())
            .or_else(|| model.headers.first().map(|(rid, _)| rid.clone()));

        if let Some(rid) = existing_rid
            && let Some((_, story)) = model.headers.iter_mut().find(|(id, _)| id == &rid)
        {
            story.content = vec![para];
        } else if !h_text.trim().is_empty() {
            let rid = allocate_next_relationship_id(model);
            let target = allocate_next_story_target(model, "header");
            let rel = serde_json::from_value(json!({
                "id": rid,
                "type": REL_TYPE_HEADER,
                "target": target
            }))
            .expect("construct header Relationship");
            model.relationships.push((rid.clone(), rel));
            let story: HeaderFooter = serde_json::from_value(json!({
                "type": "header",
                "hdrFtrType": "default",
                "content": []
            }))
            .expect("construct HeaderFooter");
            let mut story = story;
            story.content = vec![para];
            model.headers.push((rid.clone(), story));
            let story_ref = serde_json::from_value(json!({
                "type": "default",
                "rId": rid
            }))
            .expect("construct StoryReference");
            if let Some(sp) = model.body.final_section_properties.as_mut() {
                sp.header_references
                    .get_or_insert_with(Vec::new)
                    .push(story_ref);
            }
            if let Some(sections) = model.body.sections.as_mut() {
                let final_refs = model
                    .body
                    .final_section_properties
                    .as_ref()
                    .and_then(|sp| sp.header_references.clone());
                for sec in sections {
                    sec.properties.header_references.clone_from(&final_refs);
                }
            }
        }
    }

    if footer_text.is_some() || include_page_numbers.is_some() {
        let (cur_footer_text, cur_has_pages) =
            extract_footer_summary(model.footers.first().map(|(_, f)| f));
        let eff_text = footer_text
            .map(str::to_owned)
            .unwrap_or_else(|| cur_footer_text.unwrap_or_default());
        let eff_pages = include_page_numbers.unwrap_or(cur_has_pages);
        let para = build_header_footer_paragraph(&eff_text, eff_pages);

        let existing_rid = model
            .body
            .final_section_properties
            .as_ref()
            .and_then(|sp| sp.footer_references.as_ref())
            .and_then(|refs| refs.iter().find(|r| r.reference_type == "default"))
            .map(|r| r.relationship_id.clone())
            .or_else(|| model.footers.first().map(|(rid, _)| rid.clone()));

        if let Some(rid) = existing_rid
            && let Some((_, story)) = model.footers.iter_mut().find(|(id, _)| id == &rid)
        {
            story.content = vec![para];
        } else if !eff_text.trim().is_empty() || eff_pages {
            let rid = allocate_next_relationship_id(model);
            let target = allocate_next_story_target(model, "footer");
            let rel = serde_json::from_value(json!({
                "id": rid,
                "type": REL_TYPE_FOOTER,
                "target": target
            }))
            .expect("construct footer Relationship");
            model.relationships.push((rid.clone(), rel));
            let story: HeaderFooter = serde_json::from_value(json!({
                "type": "footer",
                "hdrFtrType": "default",
                "content": []
            }))
            .expect("construct HeaderFooter");
            let mut story = story;
            story.content = vec![para];
            model.footers.push((rid.clone(), story));
            let story_ref = serde_json::from_value(json!({
                "type": "default",
                "rId": rid
            }))
            .expect("construct StoryReference");
            if let Some(sp) = model.body.final_section_properties.as_mut() {
                sp.footer_references
                    .get_or_insert_with(Vec::new)
                    .push(story_ref);
            }
            if let Some(sections) = model.body.sections.as_mut() {
                let final_refs = model
                    .body
                    .final_section_properties
                    .as_ref()
                    .and_then(|sp| sp.footer_references.clone());
                for sec in sections {
                    sec.properties.footer_references.clone_from(&final_refs);
                }
            }
        }
    }

    Ok(())
}

fn add_note_in_model(
    model: &mut betteroffice_docx::DocumentModel,
    anchor: &str,
    text: &str,
    is_endnote: bool,
) -> Result<(), Box<(String, VibexError)>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(Box::new((
            anchor.to_owned(),
            VibexError::validation(
                office_codes::EDIT_REFUSED,
                "Footnote or endnote text cannot be empty",
            ),
        )));
    }

    let existing_max = if is_endnote {
        model
            .endnotes
            .iter()
            .filter(|n| !n.is_separator())
            .map(|n| n.id.max(0.0).round() as u32)
            .max()
            .unwrap_or(0)
    } else {
        model
            .footnotes
            .iter()
            .filter(|n| !n.is_separator())
            .map(|n| n.id.max(0.0).round() as u32)
            .max()
            .unwrap_or(0)
    };
    let next_id = f64::from(existing_max + 1);

    let ref_run: betteroffice_docx::Run = if is_endnote {
        serde_json::from_value(json!({
            "type": "run",
            "formatting": {
                "styleId": "EndnoteReference",
                "vertAlign": "superscript",
                "fontSize": 8.0
            },
            "content": [{ "type": "endnoteRef", "id": next_id }]
        }))
        .expect("construct endnoteRef Run")
    } else {
        serde_json::from_value(json!({
            "type": "run",
            "formatting": {
                "styleId": "FootnoteReference",
                "vertAlign": "superscript",
                "fontSize": 8.0
            },
            "content": [{ "type": "footnoteRef", "id": next_id }]
        }))
        .expect("construct footnoteRef Run")
    };

    mutate_paragraph_in_model(&mut model.body.content, anchor, |para| {
        para.content
            .push(ParagraphContent::Inline(InlineNode::Run(ref_run.clone())));
    })?;

    let note_type_name = if is_endnote { "endnote" } else { "footnote" };
    let mark_type = if is_endnote {
        "endnoteRefMark"
    } else {
        "footnoteRefMark"
    };
    let text_style = if is_endnote {
        "EndnoteText"
    } else {
        "FootnoteText"
    };
    let ref_style = if is_endnote {
        "EndnoteReference"
    } else {
        "FootnoteReference"
    };
    let note = serde_json::from_value(json!({
        "type": note_type_name,
        "id": next_id,
        "noteType": "normal",
        "content": [{
            "type": "paragraph",
            "formatting": { "styleId": text_style },
            "content": [
                {
                    "type": "run",
                    "formatting": { "styleId": ref_style, "vertAlign": "superscript" },
                    "content": [{ "type": mark_type }]
                },
                {
                    "type": "run",
                    "content": [{ "type": "text", "text": format!(" {trimmed}"), "preserveSpace": true }]
                }
            ]
        }]
    }))
    .expect("construct Note");

    if is_endnote {
        model.endnotes.push(note);
    } else {
        model.footnotes.push(note);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn set_page_setup_in_model(
    model: &mut betteroffice_docx::DocumentModel,
    orientation: Option<&str>,
    page_size: Option<&str>,
    margin_preset: Option<&str>,
    margin_top_pt: Option<u16>,
    margin_bottom_pt: Option<u16>,
    margin_left_pt: Option<u16>,
    margin_right_pt: Option<u16>,
) {
    ensure_default_section_properties(model);
    let apply_to_sec = |sp: &mut SectionProperties| {
        let cur_w = sp.page_width.unwrap_or(11_906.0);
        let cur_h = sp.page_height.unwrap_or(16_838.0);
        let cur_landscape = sp.orientation.as_deref() == Some("landscape") || cur_w > cur_h + 100.0;
        let target_landscape = match orientation.map(str::trim) {
            Some(o) if o.eq_ignore_ascii_case("landscape") => true,
            Some(o) if o.eq_ignore_ascii_case("portrait") => false,
            _ => cur_landscape,
        };
        let (base_short, base_long) = match page_size.map(str::trim) {
            Some(sz) if sz.eq_ignore_ascii_case("a4") => (11_906.0, 16_838.0),
            Some(sz) if sz.eq_ignore_ascii_case("letter") => (12_240.0, 15_840.0),
            _ => {
                if cur_w <= cur_h {
                    (cur_w, cur_h)
                } else {
                    (cur_h, cur_w)
                }
            }
        };
        if orientation.is_some() || page_size.is_some() {
            if target_landscape {
                sp.page_width = Some(base_long);
                sp.page_height = Some(base_short);
                sp.orientation = Some("landscape".to_owned());
            } else {
                sp.page_width = Some(base_short);
                sp.page_height = Some(base_long);
                sp.orientation = Some("portrait".to_owned());
            }
        }
        if let Some(preset) = margin_preset {
            let (tb, lr) = match preset.trim().to_ascii_lowercase().as_str() {
                "narrow" => (720.0, 720.0),
                "wide" => (1_440.0, 2_880.0),
                _ => (1_440.0, 1_440.0),
            };
            sp.margin_top = Some(tb);
            sp.margin_bottom = Some(tb);
            sp.margin_left = Some(lr);
            sp.margin_right = Some(lr);
        }
        if let Some(pt) = margin_top_pt {
            sp.margin_top = Some(f64::from(pt.clamp(12, 216)) * TWIPS_PER_PT);
        }
        if let Some(pt) = margin_bottom_pt {
            sp.margin_bottom = Some(f64::from(pt.clamp(12, 216)) * TWIPS_PER_PT);
        }
        if let Some(pt) = margin_left_pt {
            sp.margin_left = Some(f64::from(pt.clamp(12, 216)) * TWIPS_PER_PT);
        }
        if let Some(pt) = margin_right_pt {
            sp.margin_right = Some(f64::from(pt.clamp(12, 216)) * TWIPS_PER_PT);
        }
    };

    if let Some(sp) = model.body.final_section_properties.as_mut() {
        apply_to_sec(sp);
    }
    if let Some(sections) = model.body.sections.as_mut() {
        for sec in sections {
            apply_to_sec(&mut sec.properties);
        }
    }
}

fn validate_docx_hyperlink_url(raw: &str) -> Result<(Option<String>, Option<String>), String> {
    let trimmed = raw.trim();
    if let Some(anchor) = trimmed.strip_prefix('#') {
        if anchor.is_empty() {
            return Err("Bookmark anchor cannot be empty".to_owned());
        }
        return Ok((None, Some(anchor.to_owned())));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
    {
        return Ok((Some(trimmed.to_owned()), None));
    }
    if !trimmed.contains(':') && trimmed.contains('.') {
        return Ok((Some(format!("https://{trimmed}")), None));
    }
    Err("Hyperlink URL must use http://, https://, mailto:, or #bookmark".to_owned())
}

fn set_paragraph_hyperlink_in_model(
    blocks: &mut [BlockContent],
    anchor: &str,
    url: Option<&str>,
    display_text: Option<&str>,
) -> Result<(), Box<(String, VibexError)>> {
    let target_url = url.map(str::trim).filter(|s| !s.is_empty());
    let validated = match target_url {
        Some(raw) => Some(validate_docx_hyperlink_url(raw).map_err(|msg| {
            Box::new((
                anchor.to_owned(),
                VibexError::validation(office_codes::EDIT_REFUSED, msg),
            ))
        })?),
        None => None,
    };

    mutate_paragraph_in_model(blocks, anchor, |para| {
        let existing_text = get_paragraph_text(para);
        // Preserve any non-text runs (drawings, footnote/endnote refs).
        let preserved_non_text: Vec<ParagraphContent> = para
            .content
            .iter()
            .filter(|c| match c {
                ParagraphContent::Inline(InlineNode::Run(r)) => r.content.iter().any(|rc| {
                    matches!(
                        rc,
                        RunContent::Drawing { .. }
                            | RunContent::FootnoteRef { .. }
                            | RunContent::EndnoteRef { .. }
                    )
                }),
                _ => false,
            })
            .cloned()
            .collect();

        match &validated {
            None => {
                let plain = display_text
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| existing_text.trim());
                set_paragraph_plain_text(para, plain);
                for node in &mut para.content {
                    if let ParagraphContent::Inline(InlineNode::Run(r)) = node
                        && let Some(fmt) = r.formatting.as_mut()
                    {
                        fmt.underline = None;
                        fmt.color = None;
                    }
                }
                para.content.extend(preserved_non_text);
            }
            Some((href_opt, bookmark_opt)) => {
                let label = display_text
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| {
                        let t = existing_text.trim();
                        (!t.is_empty()).then(|| t.to_owned())
                    })
                    .unwrap_or_else(|| {
                        href_opt
                            .clone()
                            .or_else(|| bookmark_opt.as_ref().map(|a| format!("#{a}")))
                            .unwrap_or_else(|| "Link".to_owned())
                    });
                let mut link_json = json!({
                    "type": "hyperlink",
                    "children": [{
                        "type": "run",
                        "formatting": {
                            "color": { "rgb": "2563EB" },
                            "underline": { "style": "single" }
                        },
                        "content": [{
                            "type": "text",
                            "text": label,
                            "preserveSpace": true
                        }]
                    }]
                });
                if let Some(href) = href_opt {
                    link_json["href"] = json!(href);
                }
                if let Some(bm) = bookmark_opt {
                    link_json["anchor"] = json!(bm);
                }
                let hyperlink_node: InlineNode =
                    serde_json::from_value(link_json).expect("construct Hyperlink InlineNode");
                let mut next = vec![ParagraphContent::Inline(hyperlink_node)];
                next.extend(preserved_non_text);
                para.content = next;
            }
        }
    })
}
