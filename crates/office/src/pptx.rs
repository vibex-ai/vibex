use std::collections::HashSet;
use std::io::{Cursor, Read as _, Write as _};

use base64::Engine as _;
use betteroffice_pptx::{
    BlipEffect, ColorValue, EditCtx, GraphicFrameData, LineDraft, LineEnd, LineSpacing,
    OpenOptions, PictureDraft, PngTarget, PptxExportOptions, Presentation, PresetShapeDraft,
    RenderOptions, ShapeDraft, ShapeFill, ShapeKind, ShapeNode, ShapePoint, ShapeRect, ShapeStroke,
    TableInsertPosition, TextParagraphDraft, TextRunDraft, TextStyle, TextStylePatch,
    font_substitutions,
};
use vibex_core::{
    OFFICE_MAX_EDIT_BATCH_STEPS, OfficeEditOperation, OfficeEditOutcome, OfficeEditRefusal,
    OfficeEditRequest, OfficeFontSubstitution, OfficeHitBox, OfficeHitBoxKind, OfficeOutlineNode,
    OfficeOutlineNodeKind, OfficeOutlinePage, OfficePptxLayoutOption, OfficePptxSlideSummary,
    OfficePptxSummary, OfficeRenderedImage, OfficeSearchHit, OfficeSearchPage, VibexError,
    VibexResult, office_codes,
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::error::map_pptx_error;
use crate::fonts::map_font_substitutions;
use crate::limits::validate_render_scale;

const EMU_PER_POINT: f64 = 12_700.0;
const MAX_PPTX_INLINE_IMAGE_BYTES: usize = 16 * 1024 * 1024;

pub struct PptxEngineSession {
    presentation: Presentation,
    open_options: OpenOptions,
    dirty: bool,
    last_substitutions: Vec<OfficeFontSubstitution>,
    package_undo_stack: Vec<Vec<u8>>,
    package_redo_stack: Vec<Vec<u8>>,
}

impl PptxEngineSession {
    pub fn open(bytes: &[u8], options: &OpenOptions) -> VibexResult<Self> {
        let presentation =
            Presentation::open_with_options(bytes, options).map_err(|e| map_pptx_error(&e))?;
        Ok(Self {
            presentation,
            open_options: options.clone(),
            dirty: false,
            last_substitutions: Vec::new(),
            package_undo_stack: Vec::new(),
            package_redo_stack: Vec::new(),
        })
    }

    pub fn doc_version(&self) -> String {
        self.presentation.version().to_string()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        self.presentation.can_undo() || !self.package_undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.presentation.can_redo() || !self.package_redo_stack.is_empty()
    }

    pub const fn can_export_pdf(&self) -> bool {
        false
    }

    pub fn font_substitutions(&self) -> &[OfficeFontSubstitution] {
        &self.last_substitutions
    }

    pub fn summary(&self) -> VibexResult<OfficePptxSummary> {
        let snap = self
            .presentation
            .snapshot()
            .map_err(|e| map_pptx_error(&e))?;
        let model = self.presentation.model();
        let width_pt = model.width_emu as f64 / EMU_PER_POINT;
        let height_pt = model.height_emu as f64 / EMU_PER_POINT;
        let comment_count = self.presentation.comments().map(|c| c.len()).unwrap_or(0);

        let layouts: Vec<OfficePptxLayoutOption> = self
            .presentation
            .layouts()
            .iter()
            .enumerate()
            .map(|(idx, layout)| {
                let name = layout
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .or_else(|| layout.layout_type.clone())
                    .unwrap_or_else(|| format!("Layout {}", idx + 1));
                OfficePptxLayoutOption {
                    part_path: layout.part_path.clone(),
                    name,
                    layout_type: layout.layout_type.clone(),
                }
            })
            .collect();

        let parsed_slides = self.presentation.slides();
        let slides = snap
            .slides
            .iter()
            .enumerate()
            .map(|(index, slide)| {
                let title = extract_slide_title(slide);
                let has_notes = !slide.notes.trim().is_empty();
                let hidden = slide
                    .hidden
                    .or_else(|| {
                        slide
                            .source_part_path
                            .as_deref()
                            .and_then(|path| {
                                parsed_slides
                                    .iter()
                                    .find(|ps| ps.part_path == path)
                                    .and_then(|ps| ps.hidden)
                            })
                            .or_else(|| parsed_slides.get(index).and_then(|ps| ps.hidden))
                    })
                    .unwrap_or(false);
                let layout_part_path = slide.layout_part_path.clone();
                let layout_name = slide
                    .layout
                    .as_ref()
                    .and_then(|l| l.name.clone())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        layout_part_path.as_deref().and_then(|path| {
                            layouts
                                .iter()
                                .find(|opt| opt.part_path == path)
                                .map(|opt| opt.name.clone())
                        })
                    });
                OfficePptxSlideSummary {
                    index,
                    slide_id: slide.id.clone(),
                    title,
                    shape_count: slide.shapes.len(),
                    has_notes,
                    hidden,
                    layout_part_path,
                    layout_name,
                }
            })
            .collect();

        Ok(OfficePptxSummary {
            slide_count: snap.slides.len(),
            width_pt,
            height_pt,
            slides,
            comment_count,
            layouts,
        })
    }

    pub fn read_outline(&self, cursor: usize, limit: usize) -> VibexResult<OfficeOutlinePage> {
        let capped_limit = limit.clamp(1, 200);
        let snap = self
            .presentation
            .snapshot()
            .map_err(|e| map_pptx_error(&e))?;
        let mut all_items = Vec::new();

        for (slide_idx, slide) in snap.slides.iter().enumerate() {
            let slide_num = (slide_idx + 1) as u32;
            let title = extract_slide_title(slide);
            all_items.push(OfficeOutlineNode {
                anchor: format!("slide-{slide_num}"),
                kind: OfficeOutlineNodeKind::Slide,
                label: match &title {
                    Some(t) => format!("Slide {slide_num}: {}", truncate(t, 80)),
                    None => format!("Slide {slide_num}"),
                },
                excerpt: title,
                level: Some(1),
                page_or_slide: Some(slide_num),
            });

            for shape in &slide.shapes {
                let text = collect_shape_text(shape);
                let label = if shape.name.trim().is_empty() {
                    format!("Shape {}", shape.id)
                } else {
                    shape.name.clone()
                };
                all_items.push(OfficeOutlineNode {
                    anchor: format!("slide-{slide_num}/shape-{}", shape.id),
                    kind: OfficeOutlineNodeKind::Shape,
                    label,
                    excerpt: (!text.is_empty()).then(|| truncate(&text, 140)),
                    level: Some(2),
                    page_or_slide: Some(slide_num),
                });
            }

            let notes = slide.notes.trim();
            if !notes.is_empty() {
                all_items.push(OfficeOutlineNode {
                    anchor: format!("slide-{slide_num}/notes"),
                    kind: OfficeOutlineNodeKind::SlideNotes,
                    label: format!("Slide {slide_num} Notes"),
                    excerpt: Some(truncate(notes, 160)),
                    level: Some(2),
                    page_or_slide: Some(slide_num),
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

        Ok(OfficeOutlinePage {
            doc_version: self.doc_version(),
            items,
            next_cursor,
            total_items: total,
            docx_blocks: Vec::new(),
            docx_notes: Vec::new(),
        })
    }

    pub fn search(
        &self,
        query: &str,
        case_sensitive: bool,
        limit: usize,
    ) -> VibexResult<OfficeSearchPage> {
        let capped_limit = limit.clamp(1, 200);
        let snap = self
            .presentation
            .snapshot()
            .map_err(|e| map_pptx_error(&e))?;
        let needle = if case_sensitive {
            query.to_owned()
        } else {
            query.to_lowercase()
        };
        let mut hits = Vec::new();
        let mut truncated = false;

        if !needle.is_empty() {
            'outer: for (slide_idx, slide) in snap.slides.iter().enumerate() {
                let slide_num = slide_idx + 1;
                for shape in &slide.shapes {
                    let text = collect_shape_text(shape);
                    if text.is_empty() {
                        continue;
                    }
                    let matched = if case_sensitive {
                        text.contains(&needle)
                    } else {
                        text.to_lowercase().contains(&needle)
                    };
                    if matched {
                        if hits.len() >= capped_limit {
                            truncated = true;
                            break 'outer;
                        }
                        hits.push(OfficeSearchHit {
                            anchor: format!("slide-{slide_num}/shape-{}", shape.id),
                            location_label: format!("Slide {slide_num} · {}", shape.name),
                            excerpt: truncate(&text, 180),
                        });
                    }
                }
                let notes = slide.notes.trim();
                if !notes.is_empty() {
                    let matched = if case_sensitive {
                        notes.contains(&needle)
                    } else {
                        notes.to_lowercase().contains(&needle)
                    };
                    if matched {
                        if hits.len() >= capped_limit {
                            truncated = true;
                            break 'outer;
                        }
                        hits.push(OfficeSearchHit {
                            anchor: format!("slide-{slide_num}/notes"),
                            location_label: format!("Slide {slide_num} Notes"),
                            excerpt: truncate(notes, 180),
                        });
                    }
                }
            }
        }

        Ok(OfficeSearchPage {
            doc_version: self.doc_version(),
            hits,
            truncated,
        })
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
                    message: "Presentation version changed since the edit target was read"
                        .to_owned(),
                    step_index: None,
                    anchor: None,
                }),
            });
        }

        let batch_uses_zip_patch = request.operations.iter().any(op_may_patch_package_xml);
        let zip_checkpoint = if batch_uses_zip_patch {
            Some(self.presentation.save().map_err(|e| map_pptx_error(&e))?)
        } else {
            None
        };
        let checkpoint = self
            .presentation
            .fork_session()
            .map_err(|e| map_pptx_error(&e))?;
        let ctx = EditCtx::local("vibex-office");
        self.presentation.add_undo_boundary();
        let mut reopened_package = false;

        for (step_idx, op) in request.operations.iter().enumerate() {
            let step_res = self.apply_single_op(&ctx, op, &mut reopened_package);
            if let Err(boxed) = step_res {
                let (anchor, err) = *boxed;
                if reopened_package
                    && let Some(prev_bytes) = zip_checkpoint
                    && let Ok(restored) =
                        Presentation::open_with_options(&prev_bytes, &self.open_options)
                {
                    self.presentation = restored;
                } else {
                    let _ = self.presentation.replace_session(&checkpoint);
                }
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

        if reopened_package && let Some(prev_bytes) = zip_checkpoint {
            self.package_undo_stack.push(prev_bytes);
        }
        self.package_redo_stack.clear();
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

    fn apply_slide_xml_patch<F>(
        &mut self,
        slide_index: usize,
        anchor: &str,
        reopened_package: &mut bool,
        patch_fn: F,
    ) -> Result<(), Box<(String, VibexError)>>
    where
        F: FnOnce(&str) -> Result<String, VibexError>,
    {
        let step_err = |err: VibexError| Box::new((anchor.to_owned(), err));
        let preferred_part = self.presentation.snapshot().ok().and_then(|snap| {
            snap.slides
                .get(slide_index)
                .and_then(|s| s.source_part_path.clone())
        });
        let saved_bytes = self
            .presentation
            .save()
            .map_err(|e| step_err(map_pptx_error(&e)))?;
        let slide_part_path =
            resolve_slide_part_path_in_zip(&saved_bytes, slide_index, preferred_part.as_deref())
                .map_err(step_err)?;
        let patched_bytes =
            patch_zip_xml_entry(&saved_bytes, &slide_part_path, patch_fn).map_err(step_err)?;
        let next = Presentation::open_with_options(&patched_bytes, &self.open_options)
            .map_err(|e| step_err(map_pptx_error(&e)))?;
        self.presentation = next;
        *reopened_package = true;
        Ok(())
    }

    fn apply_single_op(
        &mut self,
        ctx: &EditCtx,
        op: &OfficeEditOperation,
        reopened_package: &mut bool,
    ) -> Result<(), Box<(String, VibexError)>> {
        let step_err = |anchor: String, err: VibexError| Box::new((anchor, err));
        match op {
            OfficeEditOperation::PptxSetSlideNotes { slide_index, text } => {
                let snap = self.presentation.snapshot().map_err(|e| {
                    step_err(format!("slide-{}", slide_index + 1), map_pptx_error(&e))
                })?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        format!("slide-{}", slide_index + 1),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                self.presentation
                    .set_slide_notes(ctx, &slide.id, text)
                    .map_err(|e| {
                        step_err(
                            format!("slide-{}/notes", slide_index + 1),
                            map_pptx_error(&e),
                        )
                    })
            }
            OfficeEditOperation::PptxReplaceShapeText {
                slide_index,
                shape_id,
                paragraphs,
            } => {
                let anchor = format!("slide-{}/shape-{shape_id}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let normalized_shape_id = shape_id.strip_prefix("shape-").unwrap_or(shape_id);
                let shape = slide
                    .shapes
                    .iter()
                    .find(|s| s.id == normalized_shape_id || s.name == normalized_shape_id)
                    .ok_or_else(|| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Shape identifier was not found on the target slide",
                            ),
                        )
                    })?;
                let story = shape.text_stories.first().ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::capability(
                            office_codes::EDIT_REFUSED,
                            "Target shape does not carry an editable text story",
                        ),
                    )
                })?;
                let inherited_para = story.paragraphs.first();
                let inherited_align = inherited_para.and_then(|p| p.alignment.clone());
                let inherited_style = inherited_para
                    .and_then(|p| p.runs.first())
                    .map(|r| r.style.clone())
                    .unwrap_or_default();

                let drafts: Vec<TextParagraphDraft> = if paragraphs.is_empty() {
                    vec![TextParagraphDraft {
                        alignment: inherited_align,
                        bullet: None,
                        runs: vec![TextRunDraft {
                            text: String::new(),
                            style: inherited_style,
                        }],
                    }]
                } else {
                    paragraphs
                        .iter()
                        .map(|line| TextParagraphDraft {
                            alignment: inherited_align.clone(),
                            bullet: None,
                            runs: vec![TextRunDraft {
                                text: line.clone(),
                                style: inherited_style.clone(),
                            }],
                        })
                        .collect()
                };
                self.presentation
                    .set_story_paragraphs(ctx, &story.id, &drafts)
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxInsertSlide { index } => self
                .presentation
                .insert_slide_with_placeholders(ctx, *index as u32, None)
                .map(|_| ())
                .map_err(|e| step_err(format!("slide-{}", index + 1), map_pptx_error(&e))),
            OfficeEditOperation::PptxDuplicateSlide { slide_index } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                self.presentation
                    .duplicate_slide(ctx, &slide.id, (*slide_index + 1) as u32)
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxDeleteSlide { slide_index } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                self.presentation
                    .delete_slide(ctx, &slide.id)
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxAddTextBox { slide_index, text } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let model = self.presentation.model();
                let w = model.width_emu.max(1_000_000);
                let h = model.height_emu.max(1_000_000);
                let draft = ShapeDraft {
                    name: format!("TextBox {}", slide.shapes.len() + 1),
                    rect: ShapeRect {
                        x: w / 8,
                        y: h / 5,
                        width: (w * 3) / 4,
                        height: h / 4,
                    },
                    text: text.clone(),
                    style: TextStyle::default(),
                    text_anchor: None,
                    autofit: None,
                    text_insets: None,
                };
                self.presentation
                    .add_text_box(ctx, &slide.id, &draft)
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxAddComment {
                slide_index,
                author,
                text,
            } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let initials: String = author
                    .split_whitespace()
                    .filter_map(|w| w.chars().next())
                    .take(2)
                    .collect();
                let initials = if initials.is_empty() {
                    "VB".to_owned()
                } else {
                    initials.to_ascii_uppercase()
                };
                self.presentation
                    .add_comment(
                        ctx,
                        &slide.id,
                        author,
                        &initials,
                        text,
                        "2027-01-01T00:00:00Z",
                        914_400,
                        914_400,
                    )
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxPatchShapeStyle {
                slide_index,
                shape_id,
                font_size_pt,
                bold,
                italic,
                underline,
                text_color,
                fill_color,
                alignment,
                stroke_color,
                stroke_width_pt,
                rotation_deg,
                fill_opacity_pct,
                bullet,
                line_spacing_pct,
            } => {
                let anchor = format!("slide-{}/shape-{shape_id}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let normalized_shape_id = shape_id.strip_prefix("shape-").unwrap_or(shape_id);
                let shape = slide
                    .shapes
                    .iter()
                    .find(|s| s.id == normalized_shape_id || s.name == normalized_shape_id)
                    .ok_or_else(|| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Shape identifier was not found on the target slide",
                            ),
                        )
                    })?;
                let target_slide_id = slide.id.clone();
                let target_shape_id = shape.id.clone();
                let target_source_id = shape.source_id;
                let target_shape_name = shape.name.clone();
                let target_kind = shape.kind;
                let has_explicit_fill = shape.fill.is_some();
                let fallback_fill = shape
                    .resolved_fill_color
                    .clone()
                    .filter(|c| !c.trim().is_empty())
                    .unwrap_or_else(|| "#EEF2FF".to_owned());

                if let Some(fill) = fill_color {
                    let fill_opt = (!fill.trim().is_empty() && !fill.eq_ignore_ascii_case("none"))
                        .then_some(fill.as_str());
                    self.presentation
                        .set_shape_fill(ctx, &target_slide_id, &target_shape_id, fill_opt)
                        .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                } else if fill_opacity_pct.is_some()
                    && target_kind == ShapeKind::Shape
                    && !has_explicit_fill
                {
                    // Ensure a solidFill element exists on regular shapes before applying alpha.
                    let _ = self.presentation.set_shape_fill(
                        ctx,
                        &target_slide_id,
                        &target_shape_id,
                        Some(&fallback_fill),
                    );
                }

                if stroke_color.is_some() || stroke_width_pt.is_some() {
                    let stroke_col = stroke_color.as_deref().and_then(|raw| {
                        let clean = raw.trim();
                        (!clean.is_empty() && !clean.eq_ignore_ascii_case("none"))
                            .then(|| clean.to_owned())
                    });
                    let stroke_w = if stroke_color
                        .as_deref()
                        .is_some_and(|c| c.trim().eq_ignore_ascii_case("none"))
                    {
                        None
                    } else {
                        stroke_width_pt
                            .map(|w| f64::from(w.clamp(1, 24)))
                            .or_else(|| stroke_col.as_ref().map(|_| 1.5))
                    };
                    let stroke = ShapeStroke {
                        color: stroke_col,
                        width_pt: stroke_w,
                        ..ShapeStroke::default()
                    };
                    self.presentation
                        .set_shape_stroke(ctx, &target_slide_id, &target_shape_id, &stroke)
                        .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                }

                if let Some(deg) = rotation_deg {
                    let norm_deg = f64::from((*deg).rem_euclid(360));
                    self.presentation
                        .set_shape_rotation(ctx, &target_slide_id, &target_shape_id, norm_deg)
                        .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                }

                if let Some(story) = shape.text_stories.first() {
                    if let Some(enable_bullet) = *bullet {
                        let drafts: Vec<TextParagraphDraft> = story
                            .paragraphs
                            .iter()
                            .map(|p| {
                                let runs = if p.runs.is_empty() {
                                    vec![TextRunDraft {
                                        text: String::new(),
                                        style: TextStyle::default(),
                                    }]
                                } else {
                                    p.runs
                                        .iter()
                                        .map(|r| TextRunDraft {
                                            text: r.text.clone(),
                                            style: r.style.clone(),
                                        })
                                        .collect()
                                };
                                TextParagraphDraft {
                                    alignment: p.alignment.clone(),
                                    bullet: Some(enable_bullet),
                                    runs,
                                }
                            })
                            .collect();
                        if !drafts.is_empty() {
                            self.presentation
                                .set_story_paragraphs(ctx, &story.id, &drafts)
                                .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                        }
                    }

                    let total_chars: u32 = story
                        .paragraphs
                        .iter()
                        .enumerate()
                        .map(|(pi, p)| {
                            let run_chars: u32 = p
                                .runs
                                .iter()
                                .map(|r| r.text.encode_utf16().count() as u32)
                                .sum();
                            run_chars + u32::from(pi > 0)
                        })
                        .sum();
                    if total_chars > 0
                        && (font_size_pt.is_some()
                            || bold.is_some()
                            || italic.is_some()
                            || underline.is_some()
                            || text_color.is_some())
                    {
                        let patch = TextStylePatch {
                            bold: *bold,
                            italic: *italic,
                            font_size_pt: font_size_pt.map(f64::from),
                            color: text_color.clone(),
                            font_family: None,
                            underline: underline.map(|u| {
                                if u {
                                    "sng".to_owned()
                                } else {
                                    "none".to_owned()
                                }
                            }),
                            strike: None,
                            spacing_pt: None,
                            baseline_pct: None,
                        };
                        self.presentation
                            .format_text(ctx, &story.id, 0, total_chars, &patch)
                            .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                    }
                    if let Some(align) = alignment {
                        self.presentation
                            .set_paragraph_alignment(
                                ctx,
                                &story.id,
                                0,
                                total_chars,
                                Some(align.as_str()),
                            )
                            .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                    }
                }

                if fill_opacity_pct.is_some() || line_spacing_pct.is_some() {
                    let opacity_opt = *fill_opacity_pct;
                    let line_spc_opt = *line_spacing_pct;
                    self.apply_slide_xml_patch(
                        *slide_index,
                        &anchor,
                        reopened_package,
                        move |xml| {
                            let mut out = xml.to_owned();
                            if let Some(opacity) = opacity_opt {
                                out = patch_slide_xml_shape_opacity(
                                    &out,
                                    target_source_id,
                                    &target_shape_name,
                                    target_kind == ShapeKind::Picture,
                                    opacity,
                                );
                            }
                            if let Some(spc) = line_spc_opt {
                                out = patch_slide_xml_shape_line_spacing(
                                    &out,
                                    target_source_id,
                                    &target_shape_name,
                                    spc,
                                );
                            }
                            Ok(out)
                        },
                    )?;
                }
                Ok(())
            }
            OfficeEditOperation::PptxSetSlideBackground {
                slide_index,
                fill_color,
            } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let bg = fill_color
                    .as_deref()
                    .map(|c| c.trim().trim_start_matches('#'))
                    .filter(|c| !c.is_empty() && !c.eq_ignore_ascii_case("none"))
                    .map(|rgb_hex| ShapeFill {
                        fill_type: "solid".to_owned(),
                        color: Some(ColorValue {
                            rgb: Some(rgb_hex.to_ascii_uppercase()),
                            ..ColorValue::default()
                        }),
                        gradient: None,
                        pattern: None,
                    });
                self.presentation
                    .set_slide_background(ctx, &slide.id, bg.as_ref())
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxAddPresetShape {
                slide_index,
                geometry,
                text,
                fill_color,
            } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let model = self.presentation.model();
                let w = model.width_emu.max(1_000_000);
                let h = model.height_emu.max(1_000_000);
                if geometry.eq_ignore_ascii_case("line")
                    || geometry.eq_ignore_ascii_case("straightConnector1")
                {
                    let line = LineDraft {
                        name: format!("Connector {}", slide.shapes.len() + 1),
                        from: ShapePoint { x: w / 5, y: h / 2 },
                        to: ShapePoint {
                            x: (w * 4) / 5,
                            y: h / 2,
                        },
                        geometry: Some("straightConnector1".to_owned()),
                        stroke: Some(ShapeStroke {
                            color: fill_color.clone().or_else(|| Some("#2563EB".to_owned())),
                            width_pt: Some(2.25),
                            dash: None,
                            head_end: None,
                            tail_end: Some(LineEnd {
                                end_type: "triangle".to_owned(),
                                width: Some("med".to_owned()),
                                length: Some("med".to_owned()),
                            }),
                        }),
                        from_side: None,
                        to_side: None,
                        detour: None,
                        adjust_values: None,
                    };
                    return self
                        .presentation
                        .add_line(ctx, &slide.id, &line)
                        .map(|_| ())
                        .map_err(|e| step_err(anchor, map_pptx_error(&e)));
                }
                let draft = PresetShapeDraft {
                    name: format!("Shape {}", slide.shapes.len() + 1),
                    geometry: geometry.clone(),
                    rect: ShapeRect {
                        x: w / 4,
                        y: h / 4,
                        width: w / 3,
                        height: h / 4,
                    },
                    fill: fill_color.clone().or_else(|| Some("#3B82F6".to_owned())),
                    text: text.clone(),
                    style: None,
                    text_anchor: None,
                };
                self.presentation
                    .add_shape(ctx, &slide.id, &draft)
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxInsertImage {
                slide_index,
                image_path,
                data_base64,
                mime_type,
                x_pt,
                y_pt,
                width_pt,
                height_pt,
                name,
            } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let encoded = data_base64.as_deref().ok_or_else(|| {
                    let hint = image_path
                        .as_deref()
                        .unwrap_or("image");
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::EDIT_REFUSED,
                            format!(
                                "Image `{hint}` must provide readable workspace path or inline base64 data"
                            ),
                        ),
                    )
                })?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(encoded.trim())
                    .map_err(|e| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::EDIT_REFUSED,
                                format!("Invalid base64 image payload: {e}"),
                            ),
                        )
                    })?;
                if bytes.is_empty() || bytes.len() > MAX_PPTX_INLINE_IMAGE_BYTES {
                    return Err(step_err(
                        anchor,
                        VibexError::validation(
                            office_codes::EDIT_REFUSED,
                            "Image payload must be non-empty and under 16 MB",
                        ),
                    ));
                }
                let (detected_mime, natural_dims) = crate::docx::sniff_image_bytes(&bytes)
                    .ok_or_else(|| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::EDIT_REFUSED,
                                "Image must be a valid PNG, JPEG, GIF, WebP, or BMP file",
                            ),
                        )
                    })?;
                let content_type = mime_type
                    .as_deref()
                    .filter(|m| m.starts_with("image/"))
                    .unwrap_or(detected_mime)
                    .to_owned();

                let model = self.presentation.model();
                let slide_w_pt = (model.width_emu as f64 / EMU_PER_POINT).max(320.0);
                let slide_h_pt = (model.height_emu as f64 / EMU_PER_POINT).max(180.0);
                let aspect = natural_dims
                    .filter(|(w, h)| *w > 0 && *h > 0)
                    .map(|(w, h)| f64::from(w) / f64::from(h))
                    .unwrap_or(16.0 / 9.0);
                let (w_pt, h_pt) = match (*width_pt, *height_pt) {
                    (Some(w), Some(h)) => {
                        (f64::from(w.clamp(36, 920)), f64::from(h.clamp(24, 680)))
                    }
                    (Some(w), None) => {
                        let wf = f64::from(w.clamp(36, 920));
                        (wf, (wf / aspect).clamp(24.0, slide_h_pt * 0.85))
                    }
                    (None, Some(h)) => {
                        let hf = f64::from(h.clamp(24, 680));
                        ((hf * aspect).clamp(36.0, slide_w_pt * 0.85), hf)
                    }
                    (None, None) => {
                        let max_w = slide_w_pt * 0.56;
                        let max_h = slide_h_pt * 0.62;
                        if max_w / aspect <= max_h {
                            (max_w, max_w / aspect)
                        } else {
                            (max_h * aspect, max_h)
                        }
                    }
                };
                let x_final = x_pt
                    .map(f64::from)
                    .unwrap_or_else(|| ((slide_w_pt - w_pt) * 0.5).max(16.0));
                let y_final = y_pt
                    .map(f64::from)
                    .unwrap_or_else(|| ((slide_h_pt - h_pt) * 0.5).max(16.0));
                let draft = PictureDraft {
                    name: name
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| format!("Picture {}", slide.shapes.len() + 1)),
                    rect: ShapeRect {
                        x: (x_final * EMU_PER_POINT).round() as i64,
                        y: (y_final * EMU_PER_POINT).round() as i64,
                        width: (w_pt * EMU_PER_POINT).round().max(EMU_PER_POINT * 24.0) as i64,
                        height: (h_pt * EMU_PER_POINT).round().max(EMU_PER_POINT * 18.0) as i64,
                    },
                    content_type,
                    media_bytes: bytes,
                };
                self.presentation
                    .add_picture(ctx, &slide.id, &draft)
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxInsertTable {
                slide_index,
                rows,
                cols,
                headers,
                x_pt,
                y_pt,
                width_pt,
                height_pt,
            } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let row_count = (*rows).clamp(1, 12);
                let col_count = (*cols).clamp(1, 10);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                if *slide_index >= snap.slides.len() {
                    return Err(step_err(
                        anchor,
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    ));
                }
                let model = self.presentation.model();
                let slide_w_pt = (model.width_emu as f64 / EMU_PER_POINT).max(320.0);
                let slide_h_pt = (model.height_emu as f64 / EMU_PER_POINT).max(180.0);
                let w_pt = width_pt
                    .map(|v| f64::from(v.clamp(120, 920)))
                    .unwrap_or_else(|| (slide_w_pt * 0.78).round());
                let h_pt = height_pt
                    .map(|v| f64::from(v.clamp(60, 620)))
                    .unwrap_or_else(|| ((row_count as f64) * 34.0).clamp(96.0, slide_h_pt * 0.62));
                let x_emu = (x_pt
                    .map(f64::from)
                    .unwrap_or_else(|| ((slide_w_pt - w_pt) * 0.5).max(20.0))
                    * EMU_PER_POINT)
                    .round() as i64;
                let y_emu = (y_pt
                    .map(f64::from)
                    .unwrap_or_else(|| ((slide_h_pt - h_pt) * 0.52).max(24.0))
                    * EMU_PER_POINT)
                    .round() as i64;
                let w_emu = (w_pt * EMU_PER_POINT).round() as i64;
                let h_emu = (h_pt * EMU_PER_POINT).round() as i64;
                let hdrs = headers.clone();
                self.apply_slide_xml_patch(*slide_index, &anchor, reopened_package, move |xml| {
                    patch_slide_xml_insert_table(
                        xml,
                        x_emu,
                        y_emu,
                        w_emu,
                        h_emu,
                        row_count,
                        col_count,
                        hdrs.as_deref(),
                    )
                })
            }
            OfficeEditOperation::PptxEditTableCell {
                slide_index,
                shape_id,
                row_index,
                col_index,
                text,
            } => {
                let anchor = format!("slide-{}/shape-{shape_id}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let normalized_shape_id = shape_id.strip_prefix("shape-").unwrap_or(shape_id);
                let shape = slide
                    .shapes
                    .iter()
                    .find(|s| s.id == normalized_shape_id || s.name == normalized_shape_id)
                    .ok_or_else(|| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Table shape was not found on the target slide",
                            ),
                        )
                    })?;
                let (rows, cols) = table_dimensions_of_shape(shape).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::EDIT_REFUSED,
                            "Target shape is not a native PowerPoint table",
                        ),
                    )
                })?;
                if *row_index >= rows || *col_index >= cols {
                    return Err(step_err(
                        anchor,
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Table cell row or column index is out of bounds",
                        ),
                    ));
                }
                let story_idx = row_index * cols + col_index;
                let story = shape.text_stories.get(story_idx).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Table cell text story could not be located",
                        ),
                    )
                })?;
                let inherited_para = story.paragraphs.first();
                let inherited_align = inherited_para.and_then(|p| p.alignment.clone());
                let inherited_style = inherited_para
                    .and_then(|p| p.runs.first())
                    .map(|r| r.style.clone())
                    .unwrap_or_default();
                let lines: Vec<&str> = if text.is_empty() {
                    vec![""]
                } else {
                    text.split('\n').collect()
                };
                let drafts: Vec<TextParagraphDraft> = lines
                    .into_iter()
                    .map(|line| TextParagraphDraft {
                        alignment: inherited_align.clone(),
                        bullet: None,
                        runs: vec![TextRunDraft {
                            text: line.to_owned(),
                            style: inherited_style.clone(),
                        }],
                    })
                    .collect();
                self.presentation
                    .set_story_paragraphs(ctx, &story.id, &drafts)
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxModifyTableStructure {
                slide_index,
                shape_id,
                action,
                index,
            } => {
                let anchor = format!("slide-{}/shape-{shape_id}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let normalized_shape_id = shape_id.strip_prefix("shape-").unwrap_or(shape_id);
                let shape = slide
                    .shapes
                    .iter()
                    .find(|s| s.id == normalized_shape_id || s.name == normalized_shape_id)
                    .ok_or_else(|| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Table shape was not found on the target slide",
                            ),
                        )
                    })?;
                let (rows, cols) = table_dimensions_of_shape(shape).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::EDIT_REFUSED,
                            "Target shape is not a native PowerPoint table",
                        ),
                    )
                })?;
                match action.as_str() {
                    "add_row" => {
                        let target_row =
                            index.unwrap_or(rows.saturating_sub(1)).min(rows - 1) as u32;
                        let cells = vec![String::new(); cols];
                        self.presentation
                            .insert_table_row(
                                ctx,
                                &slide.id,
                                &shape.id,
                                target_row,
                                TableInsertPosition::After,
                                &cells,
                            )
                            .map(|_| ())
                            .map_err(|e| step_err(anchor, map_pptx_error(&e)))
                    }
                    "delete_row" => {
                        if rows <= 1 {
                            return Err(step_err(
                                anchor,
                                VibexError::validation(
                                    office_codes::EDIT_REFUSED,
                                    "Table must keep at least one row",
                                ),
                            ));
                        }
                        let target_row = index.unwrap_or(rows - 1).min(rows - 1) as u32;
                        self.presentation
                            .delete_table_row(ctx, &slide.id, &shape.id, target_row)
                            .map(|_| ())
                            .map_err(|e| step_err(anchor, map_pptx_error(&e)))
                    }
                    "add_col" => {
                        let target_col =
                            index.unwrap_or(cols.saturating_sub(1)).min(cols - 1) as u32;
                        let cells = vec![String::new(); rows];
                        self.presentation
                            .insert_table_column(
                                ctx,
                                &slide.id,
                                &shape.id,
                                target_col,
                                TableInsertPosition::After,
                                &cells,
                            )
                            .map(|_| ())
                            .map_err(|e| step_err(anchor, map_pptx_error(&e)))
                    }
                    "delete_col" => {
                        if cols <= 1 {
                            return Err(step_err(
                                anchor,
                                VibexError::validation(
                                    office_codes::EDIT_REFUSED,
                                    "Table must keep at least one column",
                                ),
                            ));
                        }
                        let target_col = index.unwrap_or(cols - 1).min(cols - 1) as u32;
                        self.presentation
                            .delete_table_column(ctx, &slide.id, &shape.id, target_col)
                            .map(|_| ())
                            .map_err(|e| step_err(anchor, map_pptx_error(&e)))
                    }
                    other => Err(step_err(
                        anchor,
                        VibexError::validation(
                            office_codes::EDIT_REFUSED,
                            format!("Unsupported table structure action `{other}`"),
                        ),
                    )),
                }
            }
            OfficeEditOperation::PptxSetSlideLayout {
                slide_index,
                layout_part_path,
            } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let target_layout = self
                    .presentation
                    .layouts()
                    .iter()
                    .find(|l| {
                        l.part_path == *layout_part_path
                            || l.name
                                .as_deref()
                                .is_some_and(|n| n.eq_ignore_ascii_case(layout_part_path))
                            || l.layout_type
                                .as_deref()
                                .is_some_and(|t| t.eq_ignore_ascii_case(layout_part_path))
                    })
                    .ok_or_else(|| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                format!("Slide layout `{layout_part_path}` was not found"),
                            ),
                        )
                    })?;
                let mapping = build_placeholder_mapping(slide, target_layout);
                let resolved_path = target_layout.part_path.clone();
                self.presentation
                    .set_slide_layout(ctx, &slide.id, &resolved_path, &mapping)
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxSetSlideHidden {
                slide_index,
                hidden,
            } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                if *slide_index >= snap.slides.len() {
                    return Err(step_err(
                        anchor,
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    ));
                }
                let hide = *hidden;
                self.apply_slide_xml_patch(*slide_index, &anchor, reopened_package, move |xml| {
                    patch_slide_xml_set_hidden(xml, hide)
                })
            }
            OfficeEditOperation::PptxAlignShapes {
                slide_index,
                shape_ids,
                alignment,
            } => {
                let anchor = format!("slide-{}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let mut seen = HashSet::new();
                let mut targets: Vec<(String, ShapeRect)> = Vec::new();
                for raw_id in shape_ids {
                    let norm = raw_id.strip_prefix("shape-").unwrap_or(raw_id);
                    if let Some(shape) =
                        slide.shapes.iter().find(|s| s.id == norm || s.name == norm)
                        && seen.insert(shape.id.clone())
                    {
                        targets.push((
                            shape.id.clone(),
                            ShapeRect {
                                x: shape.x,
                                y: shape.y,
                                width: shape.width.max(1),
                                height: shape.height.max(1),
                            },
                        ));
                    }
                }
                if targets.is_empty() {
                    return Err(step_err(
                        anchor,
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "No matching shapes were found on the target slide to align",
                        ),
                    ));
                }
                let model = self.presentation.model();
                let updates = compute_aligned_shape_rects(
                    &targets,
                    alignment,
                    model.width_emu.max(1_000_000),
                    model.height_emu.max(1_000_000),
                )
                .map_err(|err| step_err(anchor.clone(), err))?;
                for (sid, rect) in updates {
                    self.presentation
                        .set_shape_rect(ctx, &slide.id, &sid, rect)
                        .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                }
                Ok(())
            }
            OfficeEditOperation::PptxTransformShape {
                slide_index,
                shape_id,
                x_pt,
                y_pt,
                width_pt,
                height_pt,
            } => {
                let anchor = format!("slide-{}/shape-{shape_id}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let normalized_shape_id = shape_id.strip_prefix("shape-").unwrap_or(shape_id);
                let shape = slide
                    .shapes
                    .iter()
                    .find(|s| s.id == normalized_shape_id || s.name == normalized_shape_id)
                    .ok_or_else(|| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Shape identifier was not found on the target slide",
                            ),
                        )
                    })?;
                let rect = ShapeRect {
                    x: (*x_pt as f64 * EMU_PER_POINT).round() as i64,
                    y: (*y_pt as f64 * EMU_PER_POINT).round() as i64,
                    width: ((*width_pt).max(12) as f64 * EMU_PER_POINT).round() as i64,
                    height: ((*height_pt).max(12) as f64 * EMU_PER_POINT).round() as i64,
                };
                self.presentation
                    .set_shape_rect(ctx, &slide.id, &shape.id, rect)
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxDeleteShape {
                slide_index,
                shape_id,
            } => {
                let anchor = format!("slide-{}/shape-{shape_id}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let normalized_shape_id = shape_id.strip_prefix("shape-").unwrap_or(shape_id);
                let shape = slide
                    .shapes
                    .iter()
                    .find(|s| s.id == normalized_shape_id || s.name == normalized_shape_id)
                    .ok_or_else(|| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Shape identifier was not found on the target slide",
                            ),
                        )
                    })?;
                self.presentation
                    .remove_shape(ctx, &slide.id, &shape.id)
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxDuplicateShape {
                slide_index,
                shape_id,
            } => {
                let anchor = format!("slide-{}/shape-{shape_id}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let normalized_shape_id = shape_id.strip_prefix("shape-").unwrap_or(shape_id);
                let shape = slide
                    .shapes
                    .iter()
                    .find(|s| s.id == normalized_shape_id || s.name == normalized_shape_id)
                    .ok_or_else(|| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Shape identifier was not found on the target slide",
                            ),
                        )
                    })?;
                let model = self.presentation.model();
                let max_w = model.width_emu.max(1_000_000);
                let max_h = model.height_emu.max(1_000_000);
                let offset_emu = (18.0 * EMU_PER_POINT).round() as i64;
                let rect = ShapeRect {
                    x: (shape.x + offset_emu).clamp(0, (max_w - shape.width).max(0)),
                    y: (shape.y + offset_emu).clamp(0, (max_h - shape.height).max(0)),
                    width: shape.width.max((24.0 * EMU_PER_POINT).round() as i64),
                    height: shape.height.max((18.0 * EMU_PER_POINT).round() as i64),
                };
                let text = shape
                    .text_stories
                    .first()
                    .map(|st| st.plain_text())
                    .unwrap_or_default();
                let first_para = shape
                    .text_stories
                    .first()
                    .and_then(|st| st.paragraphs.first());
                let first_style = first_para
                    .and_then(|p| p.runs.first())
                    .map(|r| r.style.clone())
                    .unwrap_or_default();
                let first_align = first_para.and_then(|p| p.alignment.clone());
                let dup_name = format!("{} Copy", shape.name);

                let receipt = if shape.text_box || shape.geometry.trim().is_empty() {
                    let draft = ShapeDraft {
                        name: dup_name,
                        rect,
                        text,
                        style: first_style,
                        text_anchor: shape.text_anchor,
                        autofit: shape.autofit,
                        text_insets: shape.text_insets,
                    };
                    self.presentation
                        .add_text_box(ctx, &slide.id, &draft)
                        .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?
                } else {
                    let draft = PresetShapeDraft {
                        name: dup_name,
                        geometry: shape.geometry.clone(),
                        rect,
                        fill: shape.resolved_fill_color.clone(),
                        text: (!text.is_empty()).then_some(text),
                        style: Some(first_style),
                        text_anchor: shape.text_anchor,
                    };
                    self.presentation
                        .add_shape(ctx, &slide.id, &draft)
                        .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?
                };
                if let Some(align) = first_align
                    && let Ok(next_snap) = self.presentation.snapshot()
                    && let Some(new_shape) = next_snap
                        .slides
                        .get(*slide_index)
                        .and_then(|sl| sl.shapes.iter().find(|s| s.id == receipt.shape_id))
                    && let Some(story) = new_shape.text_stories.first()
                    && story.length > 0
                {
                    let _ = self.presentation.set_paragraph_alignment(
                        ctx,
                        &story.id,
                        0,
                        story.length,
                        Some(align.as_str()),
                    );
                }
                Ok(())
            }
            OfficeEditOperation::PptxReorderShape {
                slide_index,
                shape_id,
                to_front,
                step_only,
            } => {
                let anchor = format!("slide-{}/shape-{shape_id}", slide_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*slide_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Slide index is out of bounds",
                        ),
                    )
                })?;
                let normalized_shape_id = shape_id.strip_prefix("shape-").unwrap_or(shape_id);
                let shape = slide
                    .shapes
                    .iter()
                    .find(|s| s.id == normalized_shape_id || s.name == normalized_shape_id)
                    .ok_or_else(|| {
                        step_err(
                            anchor.clone(),
                            VibexError::validation(
                                office_codes::TARGET_OUT_OF_BOUNDS,
                                "Shape identifier was not found on the target slide",
                            ),
                        )
                    })?;
                match (*to_front, *step_only) {
                    (true, true) => self
                        .presentation
                        .bring_shape_forward(ctx, &slide.id, &shape.id),
                    (false, true) => self
                        .presentation
                        .send_shape_backward(ctx, &slide.id, &shape.id),
                    (true, false) => self
                        .presentation
                        .bring_shape_to_front(ctx, &slide.id, &shape.id),
                    (false, false) => self
                        .presentation
                        .send_shape_to_back(ctx, &slide.id, &shape.id),
                }
                .map(|_| ())
                .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::PptxMoveSlide {
                from_index,
                to_index,
            } => {
                let anchor = format!("slide-{}", from_index + 1);
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                let slide = snap.slides.get(*from_index).ok_or_else(|| {
                    step_err(
                        anchor.clone(),
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Source slide index is out of bounds",
                        ),
                    )
                })?;
                let clamped_to = (*to_index).min(snap.slides.len().saturating_sub(1));
                if clamped_to == *from_index {
                    return Ok(());
                }
                self.presentation
                    .move_slide(ctx, &slide.id, clamped_to as u32)
                    .map(|_| ())
                    .map_err(|e| step_err(anchor, map_pptx_error(&e)))
            }
            OfficeEditOperation::ReplaceDocumentText {
                query,
                replacement,
                replace_all,
                match_case,
            } => {
                if query.is_empty() {
                    return Ok(());
                }
                let snap = self
                    .presentation
                    .snapshot()
                    .map_err(|e| step_err("presentation".to_owned(), map_pptx_error(&e)))?;
                for (slide_idx, slide) in snap.slides.iter().enumerate() {
                    let slide_anchor = format!("slide-{}", slide_idx + 1);
                    for shape in &slide.shapes {
                        let Some(story) = shape.text_stories.first() else {
                            continue;
                        };
                        let mut story_changed = false;
                        let mut drafts = Vec::with_capacity(story.paragraphs.len());
                        for para in &story.paragraphs {
                            let mut runs = Vec::with_capacity(para.runs.len());
                            for run in &para.runs {
                                if (!*replace_all && story_changed) || run.text.is_empty() {
                                    runs.push(TextRunDraft {
                                        text: run.text.clone(),
                                        style: run.style.clone(),
                                    });
                                } else if let Some(updated) =
                                    crate::xlsx::replace_substring_with_case(
                                        &run.text,
                                        query,
                                        replacement,
                                        *match_case,
                                        *replace_all,
                                    )
                                {
                                    story_changed = true;
                                    runs.push(TextRunDraft {
                                        text: updated,
                                        style: run.style.clone(),
                                    });
                                } else {
                                    runs.push(TextRunDraft {
                                        text: run.text.clone(),
                                        style: run.style.clone(),
                                    });
                                }
                            }
                            drafts.push(TextParagraphDraft {
                                alignment: para.alignment.clone(),
                                bullet: None,
                                runs,
                            });
                        }
                        if story_changed {
                            self.presentation
                                .set_story_paragraphs(ctx, &story.id, &drafts)
                                .map_err(|e| step_err(slide_anchor.clone(), map_pptx_error(&e)))?;
                            if !*replace_all {
                                return Ok(());
                            }
                        }
                    }
                    if !slide.notes.is_empty()
                        && let Some(updated_notes) = crate::xlsx::replace_substring_with_case(
                            &slide.notes,
                            query,
                            replacement,
                            *match_case,
                            *replace_all,
                        )
                    {
                        self.presentation
                            .set_slide_notes(ctx, &slide.id, &updated_notes)
                            .map_err(|e| step_err(slide_anchor, map_pptx_error(&e)))?;
                        if !*replace_all {
                            return Ok(());
                        }
                    }
                }
                Ok(())
            }
            _ => Err(step_err(
                String::new(),
                VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    "Edit operation does not apply to a PPTX presentation",
                ),
            )),
        }
    }

    pub fn step_history(&mut self, redo: bool) -> bool {
        let changed = if redo {
            if self.presentation.redo() {
                true
            } else if let Some(next_bytes) = self.package_redo_stack.pop() {
                if let Ok(cur_bytes) = self.presentation.save()
                    && let Ok(next_pres) =
                        Presentation::open_with_options(&next_bytes, &self.open_options)
                {
                    self.package_undo_stack.push(cur_bytes);
                    self.presentation = next_pres;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else if self.presentation.undo() {
            true
        } else if let Some(prev_bytes) = self.package_undo_stack.pop() {
            if let Ok(cur_bytes) = self.presentation.save()
                && let Ok(prev_pres) =
                    Presentation::open_with_options(&prev_bytes, &self.open_options)
            {
                self.package_redo_stack.push(cur_bytes);
                self.presentation = prev_pres;
                true
            } else {
                false
            }
        } else {
            false
        };
        if changed {
            self.dirty = self.can_undo();
        }
        changed
    }

    pub fn render_slide(
        &mut self,
        slide_index: usize,
        scale: f32,
    ) -> VibexResult<OfficeRenderedImage> {
        let scale = validate_render_scale(scale)?;
        let laid_out = self
            .presentation
            .render_slide(slide_index)
            .map_err(|e| map_pptx_error(&e))?;
        let substitutions = map_font_substitutions(&font_substitutions(&laid_out));
        self.last_substitutions.clone_from(&substitutions);

        let rendered = self
            .presentation
            .render_png(
                PngTarget { slide: slide_index },
                &RenderOptions {
                    scale,
                    ..RenderOptions::default()
                },
            )
            .map_err(|e| map_pptx_error(&e))?;

        let model = self.presentation.model();
        let slide_w_emu = (model.width_emu as f64).max(1.0);
        let slide_h_emu = (model.height_emu as f64).max(1.0);
        let page_width_pt = (slide_w_emu / EMU_PER_POINT) as f32;
        let page_height_pt = (slide_h_emu / EMU_PER_POINT) as f32;

        let mut interactive_boxes = Vec::new();
        if let Ok(snap) = self.presentation.snapshot()
            && let Some(slide) = snap.slides.get(slide_index)
        {
            for shape in &slide.shapes {
                let x_px = ((shape.x as f64 / slide_w_emu) * rendered.width as f64) as f32;
                let y_px = ((shape.y as f64 / slide_h_emu) * rendered.height as f64) as f32;
                let width_px =
                    ((shape.width.max(0) as f64 / slide_w_emu) * rendered.width as f64) as f32;
                let height_px =
                    ((shape.height.max(0) as f64 / slide_h_emu) * rendered.height as f64) as f32;
                let shape_text = collect_shape_text(shape);
                let first_run_style = shape
                    .text_stories
                    .first()
                    .and_then(|st| st.paragraphs.first())
                    .and_then(|p| p.runs.first())
                    .map(|r| &r.style);
                let font_size_pt = first_run_style
                    .and_then(|s| s.font_size_pt)
                    .map(|sz| sz as f32);
                let bold = first_run_style.and_then(|s| s.bold).unwrap_or(false);
                let italic = first_run_style.and_then(|s| s.italic).unwrap_or(false);
                let text_color = first_run_style.and_then(|s| s.color.clone());
                let (table_dims, table_cells) = extract_table_snapshot_info(shape);
                let has_bullets = shape.text_stories.first().is_some_and(|st| {
                    st.paragraphs.iter().any(|p| {
                        p.bullet_json
                            .as_deref()
                            .is_some_and(|j| !j.contains("\"none\""))
                    })
                });
                let fill_opacity_pct = extract_shape_opacity_pct(shape);
                let line_spacing_pct = extract_shape_line_spacing_pct(
                    self.presentation.slides(),
                    slide_index,
                    shape.source_id,
                );
                let human_label = if let Some((r, c)) = table_dims {
                    Some(format!("Table ({r}×{c})"))
                } else if !shape_text.is_empty() {
                    Some(truncate(&shape_text, 32))
                } else if !shape.name.trim().is_empty() {
                    Some(shape.name.clone())
                } else {
                    None
                };

                interactive_boxes.push(OfficeHitBox {
                    anchor: format!("slide-{}/shape-{}", slide_index + 1, shape.id),
                    kind: OfficeHitBoxKind::Shape,
                    x_px,
                    y_px,
                    width_px,
                    height_px,
                    editable: !shape.text_stories.is_empty(),
                    label: human_label,
                    text_excerpt: (!shape_text.is_empty()).then(|| truncate(&shape_text, 160)),
                    font_size_pt,
                    bold,
                    italic,
                    text_color,
                    fill_color: shape.resolved_fill_color.clone(),
                    rotation_deg: Some((shape.rotation_deg.round() as i32).rem_euclid(360) as i16),
                    table_dims,
                    table_cells,
                    has_bullets,
                    line_spacing_pct,
                    fill_opacity_pct,
                });
            }
        }

        Ok(OfficeRenderedImage {
            target_key: format!("pptx:slide:{slide_index}"),
            width_px: rendered.width,
            height_px: rendered.height,
            page_width_pt,
            page_height_pt,
            png_bytes: rendered.bytes,
            interactive_boxes,
            font_substitutions: substitutions,
        })
    }

    pub fn export_markdown(&self) -> VibexResult<String> {
        let exported = self
            .presentation
            .export_markdown(&PptxExportOptions::default())
            .map_err(|e| map_pptx_error(&e))?;
        match exported {
            Ok(read) => Ok(read.content.markdown),
            Err(_) => Err(VibexError::capability(
                office_codes::EXPORT_UNSUPPORTED,
                "Presentation could not be exported to Markdown within safety budgets",
            )),
        }
    }

    pub fn save_bytes(&self) -> VibexResult<Vec<u8>> {
        self.presentation.save().map_err(|e| map_pptx_error(&e))
    }

    pub fn read_anchor(&self, anchor: &str) -> VibexResult<String> {
        let trimmed = anchor.trim();
        let Some(rest) = trimmed.strip_prefix("slide-") else {
            return Err(VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Unrecognized PPTX anchor format (expected slide-<N>, slide-<N>/shape-<id>, or slide-<N>/notes)",
            ));
        };
        let (slide_num_str, sub_target) = match rest.split_once('/') {
            Some((num, sub)) => (num, Some(sub)),
            None => (rest, None),
        };
        let slide_num = slide_num_str.parse::<usize>().map_err(|_| {
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "Invalid PPTX slide number in anchor",
            )
        })?;
        if slide_num == 0 {
            return Err(VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "PPTX slide anchors are 1-indexed",
            ));
        }
        let snap = self
            .presentation
            .snapshot()
            .map_err(|e| map_pptx_error(&e))?;
        let slide = snap.slides.get(slide_num - 1).ok_or_else(|| {
            VibexError::validation(
                office_codes::TARGET_OUT_OF_BOUNDS,
                "PPTX slide index is out of bounds",
            )
        })?;

        match sub_target {
            None => {
                let mut out = Vec::new();
                for shape in &slide.shapes {
                    let text = collect_shape_text(shape);
                    if !text.is_empty() {
                        out.push(format!("[shape-{} · {}] {text}", shape.id, shape.name));
                    }
                }
                if !slide.notes.trim().is_empty() {
                    out.push(format!("[notes] {}", slide.notes.trim()));
                }
                Ok(out.join("\n"))
            }
            Some("notes") => Ok(slide.notes.trim().to_owned()),
            Some(shape_part) => {
                let target_id = shape_part.strip_prefix("shape-").unwrap_or(shape_part);
                let shape = slide
                    .shapes
                    .iter()
                    .find(|s| s.id == target_id || s.name == target_id)
                    .ok_or_else(|| {
                        VibexError::validation(
                            office_codes::TARGET_OUT_OF_BOUNDS,
                            "Requested PPTX shape id was not found on slide",
                        )
                    })?;
                Ok(collect_shape_text(shape))
            }
        }
    }
}

fn extract_slide_title(slide: &betteroffice_pptx::SlideSnapshot) -> Option<String> {
    for shape in &slide.shapes {
        if shape.name.to_ascii_lowercase().contains("title") {
            let text = collect_shape_text(shape);
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    for shape in &slide.shapes {
        let text = collect_shape_text(shape);
        if !text.is_empty() {
            return Some(text);
        }
    }
    None
}

fn collect_shape_text(shape: &betteroffice_pptx::ShapeSnapshot) -> String {
    let mut lines = Vec::new();
    for story in &shape.text_stories {
        for para in &story.paragraphs {
            let text: String = para.runs.iter().map(|r| r.text.as_str()).collect();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_owned());
            }
        }
    }
    lines.join(" ")
}

fn truncate(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

fn op_may_patch_package_xml(op: &OfficeEditOperation) -> bool {
    matches!(
        op,
        OfficeEditOperation::PptxInsertTable { .. }
            | OfficeEditOperation::PptxSetSlideHidden { .. }
            | OfficeEditOperation::PptxPatchShapeStyle {
                fill_opacity_pct: Some(_),
                ..
            }
            | OfficeEditOperation::PptxPatchShapeStyle {
                line_spacing_pct: Some(_),
                ..
            }
    )
}

fn table_dimensions_of_shape(shape: &betteroffice_pptx::ShapeSnapshot) -> Option<(usize, usize)> {
    if let Some(structure) = shape.table_structure.as_ref() {
        let rows = structure.rows.len();
        let cols = structure.columns.len().max(structure.grid.len());
        if rows > 0 && cols > 0 {
            return Some((rows, cols));
        }
    }
    if let Some(GraphicFrameData::Table(table)) = shape.graphic.as_ref() {
        let rows = table.rows.len();
        let cols = table
            .grid
            .len()
            .max(table.rows.first().map(|r| r.cells.len()).unwrap_or(0));
        if rows > 0 && cols > 0 {
            return Some((rows, cols));
        }
    }
    None
}

type TableSnapshotInfo = (Option<(u16, u16)>, Option<Vec<Vec<String>>>);

fn extract_table_snapshot_info(shape: &betteroffice_pptx::ShapeSnapshot) -> TableSnapshotInfo {
    let Some((rows, cols)) = table_dimensions_of_shape(shape) else {
        return (None, None);
    };
    let mut grid = Vec::with_capacity(rows);
    for r in 0..rows {
        let mut row_cells = Vec::with_capacity(cols);
        for c in 0..cols {
            let text = shape
                .text_stories
                .get(r * cols + c)
                .map(|st| st.plain_text())
                .unwrap_or_default();
            row_cells.push(text);
        }
        grid.push(row_cells);
    }
    (Some((rows as u16, cols as u16)), Some(grid))
}

fn extract_shape_opacity_pct(shape: &betteroffice_pptx::ShapeSnapshot) -> Option<u8> {
    if shape.kind == ShapeKind::Picture {
        for effect in &shape.blip_effects {
            if let BlipEffect::Alpha { amount } = effect {
                return Some((amount.clamp(0.05, 1.0) * 100.0).round() as u8);
            }
        }
    }
    if let Some(fill) = shape.fill.as_ref()
        && let Some(color) = fill.color.as_ref()
    {
        if !color.transforms.is_empty() {
            let mut alpha = 1.0_f64;
            let mut saw_alpha = false;
            for tr in color.drawingml_transforms() {
                let debug_str = format!("{tr:?}");
                if let Some(inner) = debug_str
                    .strip_prefix("Alpha(")
                    .and_then(|s| s.strip_suffix(')'))
                    && let Ok(val) = inner.parse::<f64>()
                {
                    alpha = val.clamp(0.0, 1.0);
                    saw_alpha = true;
                }
            }
            if saw_alpha && alpha < 0.999 {
                return Some((alpha.clamp(0.05, 1.0) * 100.0).round() as u8);
            }
        }
        if let Some(alpha) = color.alpha
            && alpha < 0.999
        {
            return Some((alpha.clamp(0.05, 1.0) * 100.0).round() as u8);
        }
    }
    None
}

fn extract_shape_line_spacing_pct(
    slides: &[betteroffice_pptx::Slide],
    slide_index: usize,
    source_id: u32,
) -> Option<u16> {
    let slide = slides.get(slide_index)?;
    for node in &slide.shapes {
        if let ShapeNode::Shape(sp) = node
            && sp.base.id == source_id
            && let Some(tb) = sp.text.as_ref()
        {
            for para in &tb.paragraphs {
                if let Some(LineSpacing::Percent { value }) = para.properties.line_spacing {
                    let pct = if value <= 10.0 {
                        (value * 100.0).round()
                    } else {
                        value.round()
                    };
                    return Some(pct.clamp(80.0, 300.0) as u16);
                }
            }
        }
    }
    None
}

fn build_placeholder_mapping(
    slide: &betteroffice_pptx::SlideSnapshot,
    target_layout: &betteroffice_pptx::SlideLayout,
) -> Vec<(String, u32)> {
    let mut target_placeholders: Vec<(u32, Option<&str>, Option<u32>)> = Vec::new();
    for node in &target_layout.shapes {
        if let ShapeNode::Shape(sp) = node
            && let Some(ph) = sp.base.placeholder.as_ref()
        {
            target_placeholders.push((sp.base.id, ph.placeholder_type.as_deref(), ph.index));
        }
    }
    let mut used_targets = HashSet::new();
    let mut mapping = Vec::new();
    for shape in &slide.shapes {
        let Some(src_ph) = shape.placeholder.as_ref() else {
            continue;
        };
        let src_type = src_ph.placeholder_type.as_deref();
        let matched = target_placeholders
            .iter()
            .find(|(tid, t_type, t_idx)| {
                !used_targets.contains(tid)
                    && ((*t_type == src_type && src_type.is_some())
                        || (src_type.is_none() && t_type.is_none() && *t_idx == src_ph.index))
            })
            .or_else(|| {
                // Map title <-> ctrTitle gracefully across Title Slide / Title and Content layouts.
                let is_title = matches!(src_type, Some("title" | "ctrTitle"));
                if is_title {
                    target_placeholders.iter().find(|(tid, t_type, _)| {
                        !used_targets.contains(tid) && matches!(*t_type, Some("title" | "ctrTitle"))
                    })
                } else {
                    target_placeholders.iter().find(|(tid, t_type, _)| {
                        !used_targets.contains(tid)
                            && !matches!(*t_type, Some("title" | "ctrTitle"))
                    })
                }
            });
        if let Some((tid, _, _)) = matched {
            used_targets.insert(*tid);
            mapping.push((shape.id.clone(), *tid));
        }
    }
    mapping
}

fn compute_aligned_shape_rects(
    targets: &[(String, ShapeRect)],
    alignment: &str,
    slide_w_emu: i64,
    slide_h_emu: i64,
) -> VibexResult<Vec<(String, ShapeRect)>> {
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    let margin_emu = (24.0 * EMU_PER_POINT).round() as i64;
    if targets.len() == 1 {
        let (id, r) = &targets[0];
        let mut next = *r;
        match alignment {
            "left" => next.x = margin_emu,
            "center_h" => next.x = ((slide_w_emu - r.width) / 2).max(0),
            "right" => next.x = (slide_w_emu - r.width - margin_emu).max(0),
            "top" => next.y = margin_emu,
            "center_v" => next.y = ((slide_h_emu - r.height) / 2).max(0),
            "bottom" => next.y = (slide_h_emu - r.height - margin_emu).max(0),
            "distribute_h" | "distribute_v" => {}
            other => {
                return Err(VibexError::validation(
                    office_codes::EDIT_REFUSED,
                    format!("Unsupported alignment mode `{other}`"),
                ));
            }
        }
        return Ok(vec![(id.clone(), next)]);
    }

    let min_x = targets.iter().map(|(_, r)| r.x).min().unwrap_or(0);
    let max_right = targets
        .iter()
        .map(|(_, r)| r.x + r.width)
        .max()
        .unwrap_or(0);
    let center_x = (min_x + max_right) / 2;
    let min_y = targets.iter().map(|(_, r)| r.y).min().unwrap_or(0);
    let max_bottom = targets
        .iter()
        .map(|(_, r)| r.y + r.height)
        .max()
        .unwrap_or(0);
    let center_y = (min_y + max_bottom) / 2;

    match alignment {
        "left" => Ok(targets
            .iter()
            .map(|(id, r)| {
                let mut next = *r;
                next.x = min_x;
                (id.clone(), next)
            })
            .collect()),
        "center_h" => Ok(targets
            .iter()
            .map(|(id, r)| {
                let mut next = *r;
                next.x = (center_x - r.width / 2).clamp(0, (slide_w_emu - r.width).max(0));
                (id.clone(), next)
            })
            .collect()),
        "right" => Ok(targets
            .iter()
            .map(|(id, r)| {
                let mut next = *r;
                next.x = (max_right - r.width).max(0);
                (id.clone(), next)
            })
            .collect()),
        "top" => Ok(targets
            .iter()
            .map(|(id, r)| {
                let mut next = *r;
                next.y = min_y;
                (id.clone(), next)
            })
            .collect()),
        "center_v" => Ok(targets
            .iter()
            .map(|(id, r)| {
                let mut next = *r;
                next.y = (center_y - r.height / 2).clamp(0, (slide_h_emu - r.height).max(0));
                (id.clone(), next)
            })
            .collect()),
        "bottom" => Ok(targets
            .iter()
            .map(|(id, r)| {
                let mut next = *r;
                next.y = (max_bottom - r.height).max(0);
                (id.clone(), next)
            })
            .collect()),
        "distribute_h" => {
            if targets.len() < 3 {
                return Ok(targets.to_vec());
            }
            let mut sorted = targets.to_vec();
            sorted.sort_by_key(|(_, r)| r.x);
            let total_widths: i64 = sorted.iter().map(|(_, r)| r.width).sum();
            let span = (max_right - min_x) - total_widths;
            let gap = span as f64 / (sorted.len() - 1) as f64;
            let mut cursor = min_x as f64;
            for (_, r) in &mut sorted {
                r.x = cursor
                    .round()
                    .clamp(0.0, (slide_w_emu - r.width).max(0) as f64) as i64;
                cursor += r.width as f64 + gap;
            }
            Ok(sorted)
        }
        "distribute_v" => {
            if targets.len() < 3 {
                return Ok(targets.to_vec());
            }
            let mut sorted = targets.to_vec();
            sorted.sort_by_key(|(_, r)| r.y);
            let total_heights: i64 = sorted.iter().map(|(_, r)| r.height).sum();
            let span = (max_bottom - min_y) - total_heights;
            let gap = span as f64 / (sorted.len() - 1) as f64;
            let mut cursor = min_y as f64;
            for (_, r) in &mut sorted {
                r.y = cursor
                    .round()
                    .clamp(0.0, (slide_h_emu - r.height).max(0) as f64)
                    as i64;
                cursor += r.height as f64 + gap;
            }
            Ok(sorted)
        }
        other => Err(VibexError::validation(
            office_codes::EDIT_REFUSED,
            format!("Unsupported alignment mode `{other}`"),
        )),
    }
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn resolve_slide_part_path_in_zip(
    zip_bytes: &[u8],
    slide_index: usize,
    preferred: Option<&str>,
) -> VibexResult<String> {
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| {
        VibexError::storage(
            office_codes::ARCHIVE_INVALID,
            format!("Failed to open PPTX archive: {e}"),
        )
    })?;
    if let Some(raw) = preferred {
        let norm = raw.trim_start_matches('/').to_owned();
        if archive.by_name(&norm).is_ok() {
            return Ok(norm);
        }
    }

    let pres_xml = read_zip_text_entry(&mut archive, "ppt/presentation.xml")?;
    let rels_xml = read_zip_text_entry(&mut archive, "ppt/_rels/presentation.xml.rels")?;

    let mut rids = Vec::new();
    let mut rest = pres_xml.as_str();
    while let Some(pos) = rest.find("<p:sldId ") {
        rest = &rest[pos + 9..];
        let Some(end) = rest.find('>') else {
            break;
        };
        let tag = &rest[..end];
        if let Some(rid) = extract_xml_attr(tag, "r:id") {
            rids.push(rid.to_owned());
        }
        rest = &rest[end + 1..];
    }
    let target_rid = rids.get(slide_index).ok_or_else(|| {
        VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            "Could not locate target slide relationship in presentation.xml",
        )
    })?;

    let mut rel_rest = rels_xml.as_str();
    while let Some(pos) = rel_rest.find("<Relationship ") {
        rel_rest = &rel_rest[pos + 14..];
        let Some(end) = rel_rest.find('>') else {
            break;
        };
        let tag = &rel_rest[..end];
        if extract_xml_attr(tag, "Id") == Some(target_rid.as_str())
            && let Some(target) = extract_xml_attr(tag, "Target")
        {
            let clean = target.trim_start_matches('/');
            let full = if clean.starts_with("ppt/") {
                clean.to_owned()
            } else {
                format!("ppt/{clean}")
            };
            return Ok(full);
        }
        rel_rest = &rel_rest[end + 1..];
    }

    Err(VibexError::validation(
        office_codes::TARGET_OUT_OF_BOUNDS,
        "Slide XML part path could not be resolved in PPTX archive",
    ))
}

fn read_zip_text_entry(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> VibexResult<String> {
    let mut file = archive.by_name(name).map_err(|e| {
        VibexError::storage(
            office_codes::ARCHIVE_INVALID,
            format!("Missing expected PPTX entry `{name}`: {e}"),
        )
    })?;
    let mut out = String::new();
    file.read_to_string(&mut out).map_err(|e| {
        VibexError::storage(
            office_codes::ARCHIVE_INVALID,
            format!("Failed to read PPTX entry `{name}`: {e}"),
        )
    })?;
    Ok(out)
}

fn extract_xml_attr<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let pat = format!("{attr}=\"");
    let start = tag.find(&pat)? + pat.len();
    let end = tag[start..].find('"')?;
    Some(&tag[start..start + end])
}

fn patch_zip_xml_entry<F>(zip_bytes: &[u8], target_entry: &str, patch_fn: F) -> VibexResult<Vec<u8>>
where
    F: FnOnce(&str) -> VibexResult<String>,
{
    let norm_target = target_entry.trim_start_matches('/');
    let mut archive = ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| {
        VibexError::storage(
            office_codes::ARCHIVE_INVALID,
            format!("Failed to open PPTX archive for patching: {e}"),
        )
    })?;
    let mut out_cursor = Cursor::new(Vec::with_capacity(zip_bytes.len() + 2048));
    let mut found = false;
    let mut patch_opt = Some(patch_fn);
    {
        let mut writer = ZipWriter::new(&mut out_cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| {
                VibexError::storage(
                    office_codes::ARCHIVE_INVALID,
                    format!("Failed to read PPTX archive entry #{i}: {e}"),
                )
            })?;
            let entry_name = entry
                .name()
                .map_err(|e| {
                    VibexError::storage(
                        office_codes::ARCHIVE_INVALID,
                        format!("Invalid PPTX archive entry name #{i}: {e}"),
                    )
                })?
                .into_owned();
            if entry_name.trim_start_matches('/') == norm_target
                && let Some(f) = patch_opt.take()
            {
                found = true;
                let mut xml = String::new();
                entry.read_to_string(&mut xml).map_err(|e| {
                    VibexError::storage(
                        office_codes::XML_MALFORMED,
                        format!("Failed to read slide XML `{entry_name}`: {e}"),
                    )
                })?;
                let patched = f(&xml)?;
                writer.start_file(&entry_name, opts).map_err(|e| {
                    VibexError::storage(
                        office_codes::ARCHIVE_INVALID,
                        format!("Failed to write slide XML `{entry_name}`: {e}"),
                    )
                })?;
                writer.write_all(patched.as_bytes()).map_err(|e| {
                    VibexError::storage(
                        office_codes::ARCHIVE_INVALID,
                        format!("Failed to write patched slide XML `{entry_name}`: {e}"),
                    )
                })?;
            } else {
                writer.raw_copy_file(entry).map_err(|e| {
                    VibexError::storage(
                        office_codes::ARCHIVE_INVALID,
                        format!("Failed to copy untouched PPTX entry `{entry_name}`: {e}"),
                    )
                })?;
            }
        }
        writer.finish().map_err(|e| {
            VibexError::storage(
                office_codes::ARCHIVE_INVALID,
                format!("Failed to finalize patched PPTX archive: {e}"),
            )
        })?;
    }
    if !found {
        return Err(VibexError::validation(
            office_codes::TARGET_OUT_OF_BOUNDS,
            format!("Target slide XML `{norm_target}` was not found in PPTX archive"),
        ));
    }
    Ok(out_cursor.into_inner())
}

fn next_free_cnvpr_id(xml: &str) -> u32 {
    let mut max_id = 1u32;
    let mut rest = xml;
    while let Some(pos) = rest.find("<p:cNvPr ") {
        rest = &rest[pos + 9..];
        let Some(end) = rest.find('>') else {
            break;
        };
        if let Some(id_str) = extract_xml_attr(&rest[..end], "id")
            && let Ok(val) = id_str.parse::<u32>()
        {
            max_id = max_id.max(val);
        }
        rest = &rest[end + 1..];
    }
    max_id.saturating_add(1)
}

#[allow(clippy::too_many_arguments)]
fn patch_slide_xml_insert_table(
    xml: &str,
    x_emu: i64,
    y_emu: i64,
    w_emu: i64,
    h_emu: i64,
    rows: usize,
    cols: usize,
    headers: Option<&[String]>,
) -> VibexResult<String> {
    let Some(insert_pos) = xml.rfind("</p:spTree>") else {
        return Err(VibexError::validation(
            office_codes::XML_MALFORMED,
            "Target slide XML does not contain </p:spTree>",
        ));
    };
    let next_id = next_free_cnvpr_id(xml);
    let col_w = (w_emu / (cols as i64).max(1)).max(457_200);
    let row_h = (h_emu / (rows as i64).max(1)).max(285_750);

    let mut frame = String::with_capacity(1024 + rows * cols * 220);
    frame.push_str(&format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{next_id}" name="Table {next_id}"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{x_emu}" y="{y_emu}"/><a:ext cx="{w_emu}" cy="{h_emu}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr firstRow="1" bandRow="1"/><a:tblGrid>"#
    ));
    for _ in 0..cols {
        frame.push_str(&format!(r#"<a:gridCol w="{col_w}"/>"#));
    }
    frame.push_str("</a:tblGrid>");

    let border_xml = r#"<a:lnL w="12700" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:srgbClr val="CBD5E1"/></a:solidFill></a:lnL><a:lnR w="12700" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:srgbClr val="CBD5E1"/></a:solidFill></a:lnR><a:lnT w="12700" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:srgbClr val="CBD5E1"/></a:solidFill></a:lnT><a:lnB w="12700" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:srgbClr val="CBD5E1"/></a:solidFill></a:lnB>"#;

    for r in 0..rows {
        frame.push_str(&format!(r#"<a:tr h="{row_h}">"#));
        for c in 0..cols {
            let cell_text = if r == 0 {
                headers
                    .and_then(|h| h.get(c))
                    .map(|s| s.as_str())
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| format!("Column {}", c + 1))
            } else {
                format!("Item {r}-{}", c + 1)
            };
            let fill_hex = if r == 0 {
                "EEF2FF"
            } else if r % 2 == 0 {
                "F8FAFC"
            } else {
                "FFFFFF"
            };
            let bold_attr = if r == 0 { r#" b="1""# } else { "" };
            let escaped = xml_escape(&cell_text);
            frame.push_str(&format!(
                r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="1300"{bold_attr}><a:solidFill><a:srgbClr val="0F172A"/></a:solidFill></a:rPr><a:t>{escaped}</a:t></a:r></a:p></a:txBody><a:tcPr anchor="ctr">{border_xml}<a:solidFill><a:srgbClr val="{fill_hex}"/></a:solidFill></a:tcPr></a:tc>"#
            ));
        }
        frame.push_str("</a:tr>");
    }
    frame.push_str("</a:tbl></a:graphicData></a:graphic></p:graphicFrame>");

    let mut out = String::with_capacity(xml.len() + frame.len());
    out.push_str(&xml[..insert_pos]);
    out.push_str(&frame);
    out.push_str(&xml[insert_pos..]);
    Ok(out)
}

fn patch_slide_xml_set_hidden(xml: &str, hidden: bool) -> VibexResult<String> {
    let Some(start) = xml.find("<p:sld") else {
        return Err(VibexError::validation(
            office_codes::XML_MALFORMED,
            "Target slide XML does not contain <p:sld>",
        ));
    };
    let Some(rel_end) = xml[start..].find('>') else {
        return Err(VibexError::validation(
            office_codes::XML_MALFORMED,
            "Malformed <p:sld> opening tag",
        ));
    };
    let end = start + rel_end;
    let mut open_tag = xml[start..end].to_owned();
    for existing in [
        r#" show="0""#,
        r#" show="1""#,
        r#" show="false""#,
        r#" show="true""#,
    ] {
        open_tag = open_tag.replace(existing, "");
    }
    if hidden {
        open_tag.push_str(r#" show="0""#);
    }
    let mut out = String::with_capacity(xml.len() + 12);
    out.push_str(&xml[..start]);
    out.push_str(&open_tag);
    out.push_str(&xml[end..]);
    Ok(out)
}

fn find_shape_element_span(
    xml: &str,
    source_id: u32,
    shape_name: &str,
    is_picture: bool,
) -> Option<(usize, usize)> {
    let open_pat = if is_picture { "<p:pic" } else { "<p:sp" };
    let close_pat = if is_picture { "</p:pic>" } else { "</p:sp>" };
    let id_pos = if source_id > 0 {
        let id_needle = format!(r#"<p:cNvPr id="{source_id}""#);
        xml.find(&id_needle)
    } else {
        None
    }
    .or_else(|| {
        if shape_name.trim().is_empty() {
            return None;
        }
        let escaped_name = xml_escape(shape_name);
        let name_needle = format!(r#"name="{escaped_name}""#);
        let mut cursor = 0usize;
        while let Some(rel) = xml[cursor..].find("<p:cNvPr ") {
            let tag_start = cursor + rel;
            let tag_end_rel = xml[tag_start..].find('>')?;
            let tag = &xml[tag_start..tag_start + tag_end_rel];
            if tag.contains(&name_needle) {
                return Some(tag_start);
            }
            cursor = tag_start + tag_end_rel + 1;
        }
        None
    })?;

    // Walk backward from `id_pos` to find the nearest enclosing `<p:sp` or `<p:pic` tag.
    let prefix = &xml[..id_pos];
    let mut search_from = prefix.len();
    let start = loop {
        let pos = prefix[..search_from].rfind(open_pat)?;
        let next_ch = prefix.as_bytes().get(pos + open_pat.len()).copied();
        if matches!(next_ch, Some(b' ' | b'>' | b'\t' | b'\n' | b'\r')) {
            break pos;
        }
        if pos == 0 {
            return None;
        }
        search_from = pos;
    };
    let end_rel = xml[id_pos..].find(close_pat)?;
    Some((start, id_pos + end_rel + close_pat.len()))
}

fn patch_slide_xml_shape_opacity(
    xml: &str,
    source_id: u32,
    shape_name: &str,
    is_picture: bool,
    opacity_pct: u8,
) -> String {
    let Some((start, end)) = find_shape_element_span(xml, source_id, shape_name, is_picture) else {
        return xml.to_owned();
    };
    let alpha_val = u32::from(opacity_pct.clamp(10, 100)) * 1000;
    let fragment = &xml[start..end];
    let updated = if is_picture {
        patch_blip_alpha_fragment(fragment, alpha_val)
    } else {
        patch_solid_fill_alpha_fragment(fragment, alpha_val)
    };
    let mut out = String::with_capacity(xml.len() + 48);
    out.push_str(&xml[..start]);
    out.push_str(&updated);
    out.push_str(&xml[end..]);
    out
}

fn patch_blip_alpha_fragment(fragment: &str, alpha_val: u32) -> String {
    let cleaned = remove_xml_tag_occurrences(fragment, "<a:alphaModFix", "/>");
    if alpha_val >= 100_000 {
        return cleaned;
    }
    let Some(blip_start) = cleaned.find("<a:blip") else {
        return cleaned;
    };
    let Some(blip_rel_end) = cleaned[blip_start..].find('>') else {
        return cleaned;
    };
    let tag_end = blip_start + blip_rel_end;
    let alpha_tag = format!(r#"<a:alphaModFix amt="{alpha_val}"/>"#);
    if cleaned.as_bytes().get(tag_end.saturating_sub(1)) == Some(&b'/') {
        let mut out = String::with_capacity(cleaned.len() + alpha_tag.len() + 12);
        out.push_str(&cleaned[..tag_end - 1]);
        out.push('>');
        out.push_str(&alpha_tag);
        out.push_str("</a:blip>");
        out.push_str(&cleaned[tag_end + 1..]);
        out
    } else {
        let mut out = String::with_capacity(cleaned.len() + alpha_tag.len());
        out.push_str(&cleaned[..tag_end + 1]);
        out.push_str(&alpha_tag);
        out.push_str(&cleaned[tag_end + 1..]);
        out
    }
}

fn patch_solid_fill_alpha_fragment(fragment: &str, alpha_val: u32) -> String {
    let Some(sp_pr_start) = fragment.find("<p:spPr") else {
        return fragment.to_owned();
    };
    let Some(sp_pr_end_rel) = fragment[sp_pr_start..].find("</p:spPr>") else {
        return fragment.to_owned();
    };
    let sp_pr_end = sp_pr_start + sp_pr_end_rel + "</p:spPr>".len();
    let sp_pr = &fragment[sp_pr_start..sp_pr_end];
    let Some(fill_start) = sp_pr.find("<a:solidFill>") else {
        return fragment.to_owned();
    };
    let Some(fill_end_rel) = sp_pr[fill_start..].find("</a:solidFill>") else {
        return fragment.to_owned();
    };
    let fill_end = fill_start + fill_end_rel + "</a:solidFill>".len();
    let fill_slice = &sp_pr[fill_start..fill_end];
    let cleaned_fill = remove_xml_tag_occurrences(fill_slice, "<a:alpha", "/>");

    let new_fill = if alpha_val >= 100_000 {
        cleaned_fill
    } else if let Some(clr_pos) = cleaned_fill
        .find("<a:srgbClr ")
        .or_else(|| cleaned_fill.find("<a:schemeClr "))
    {
        let close_tag = if cleaned_fill[clr_pos..].starts_with("<a:srgbClr ") {
            "</a:srgbClr>"
        } else {
            "</a:schemeClr>"
        };
        if let Some(gt_rel) = cleaned_fill[clr_pos..].find('>') {
            let gt = clr_pos + gt_rel;
            let alpha_tag = format!(r#"<a:alpha val="{alpha_val}"/>"#);
            if cleaned_fill.as_bytes().get(gt.saturating_sub(1)) == Some(&b'/') {
                let mut f = String::with_capacity(cleaned_fill.len() + alpha_tag.len() + 16);
                f.push_str(&cleaned_fill[..gt - 1]);
                f.push('>');
                f.push_str(&alpha_tag);
                f.push_str(close_tag);
                f.push_str(&cleaned_fill[gt + 1..]);
                f
            } else {
                let mut f = String::with_capacity(cleaned_fill.len() + alpha_tag.len());
                f.push_str(&cleaned_fill[..gt + 1]);
                f.push_str(&alpha_tag);
                f.push_str(&cleaned_fill[gt + 1..]);
                f
            }
        } else {
            cleaned_fill
        }
    } else {
        cleaned_fill
    };

    let mut out = String::with_capacity(fragment.len() + 48);
    out.push_str(&fragment[..sp_pr_start + fill_start]);
    out.push_str(&new_fill);
    out.push_str(&fragment[sp_pr_start + fill_end..]);
    out
}

fn patch_slide_xml_shape_line_spacing(
    xml: &str,
    source_id: u32,
    shape_name: &str,
    line_spacing_pct: u16,
) -> String {
    let Some((start, end)) = find_shape_element_span(xml, source_id, shape_name, false) else {
        return xml.to_owned();
    };
    let fragment = &xml[start..end];
    let Some(tx_start) = fragment.find("<p:txBody") else {
        return xml.to_owned();
    };
    let Some(tx_end_rel) = fragment[tx_start..].find("</p:txBody>") else {
        return xml.to_owned();
    };
    let tx_end = tx_start + tx_end_rel + "</p:txBody>".len();
    let tx_body = &fragment[tx_start..tx_end];

    let spc_val = u32::from(line_spacing_pct.clamp(80, 300)) * 1000;
    let ln_spc_xml = format!(r#"<a:lnSpc><a:spcPct val="{spc_val}"/></a:lnSpc>"#);
    let stripped = remove_xml_tag_occurrences(tx_body, "<a:lnSpc>", "</a:lnSpc>");

    let mut rebuilt = String::with_capacity(stripped.len() + 128);
    let mut cursor = 0usize;
    while let Some(rel) = stripped[cursor..].find("<a:p>") {
        let p_pos = cursor + rel;
        rebuilt.push_str(&stripped[cursor..p_pos + 5]);
        let after_p = &stripped[p_pos + 5..];
        if after_p.starts_with("<a:pPr")
            && let Some(gt) = after_p.find('>')
        {
            if after_p.as_bytes().get(gt.saturating_sub(1)) == Some(&b'/') {
                rebuilt.push_str(&after_p[..gt - 1]);
                rebuilt.push('>');
                rebuilt.push_str(&ln_spc_xml);
                rebuilt.push_str("</a:pPr>");
            } else {
                rebuilt.push_str(&after_p[..gt + 1]);
                rebuilt.push_str(&ln_spc_xml);
            }
            cursor = p_pos + 5 + gt + 1;
        } else {
            rebuilt.push_str("<a:pPr>");
            rebuilt.push_str(&ln_spc_xml);
            rebuilt.push_str("</a:pPr>");
            cursor = p_pos + 5;
        }
    }
    rebuilt.push_str(&stripped[cursor..]);

    let mut out = String::with_capacity(xml.len() + 128);
    out.push_str(&xml[..start + tx_start]);
    out.push_str(&rebuilt);
    out.push_str(&xml[start + tx_end..]);
    out
}

fn remove_xml_tag_occurrences(src: &str, open_prefix: &str, close_suffix: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut cursor = 0usize;
    while let Some(rel) = src[cursor..].find(open_prefix) {
        let start = cursor + rel;
        out.push_str(&src[cursor..start]);
        if let Some(end_rel) = src[start..].find(close_suffix) {
            cursor = start + end_rel + close_suffix.len();
        } else {
            out.push_str(&src[start..]);
            return out;
        }
    }
    out.push_str(&src[cursor..]);
    out
}
