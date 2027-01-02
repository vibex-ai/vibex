use std::sync::Arc;

use betteroffice_docx::{
    BlockContent, ContentControlsOptions, Document, EditRequest as DocxBatchEditRequest,
    ExportOptions, InlineNode, OpenOptions, Paragraph, ParagraphContent, PngTarget, RenderOptions,
    RevisionView, RunContent, content_controls::ControlValue, get_paragraph_text,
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
        let mut global_para_idx = 0usize;
        let mut global_table_idx = 0usize;
        collect_flow_blocks_aligned(
            &self.document.body().content,
            max_blocks,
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
fn collect_flow_blocks_aligned(
    content: &[BlockContent],
    max_blocks: usize,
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
                if trimmed.is_empty() && heading_level.is_none() {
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
                            cells_out.push(OfficeDocxTableCell {
                                para_anchor: first_anchor,
                                text: cell_lines.join("\n"),
                                bold: any_bold,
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
                    serde_json::from_value(json!("single")).ok()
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
