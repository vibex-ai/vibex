use betteroffice_pptx::{
    ColorValue, EditCtx, OpenOptions, PngTarget, PptxExportOptions, Presentation, PresetShapeDraft,
    RenderOptions, ShapeDraft, ShapeFill, ShapeRect, ShapeStroke, TextParagraphDraft, TextRunDraft,
    TextStyle, TextStylePatch, font_substitutions,
};
use vibex_core::{
    OFFICE_MAX_EDIT_BATCH_STEPS, OfficeEditOperation, OfficeEditOutcome, OfficeEditRefusal,
    OfficeEditRequest, OfficeFontSubstitution, OfficeHitBox, OfficeHitBoxKind, OfficeOutlineNode,
    OfficeOutlineNodeKind, OfficeOutlinePage, OfficePptxSlideSummary, OfficePptxSummary,
    OfficeRenderedImage, OfficeSearchHit, OfficeSearchPage, VibexError, VibexResult, office_codes,
};

use crate::error::map_pptx_error;
use crate::fonts::map_font_substitutions;
use crate::limits::validate_render_scale;

const EMU_PER_POINT: f64 = 12_700.0;

pub struct PptxEngineSession {
    presentation: Presentation,
    dirty: bool,
    last_substitutions: Vec<OfficeFontSubstitution>,
}

impl PptxEngineSession {
    pub fn open(bytes: &[u8], options: &OpenOptions) -> VibexResult<Self> {
        let presentation =
            Presentation::open_with_options(bytes, options).map_err(|e| map_pptx_error(&e))?;
        Ok(Self {
            presentation,
            dirty: false,
            last_substitutions: Vec::new(),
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
        self.presentation.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.presentation.can_redo()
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

        let slides = snap
            .slides
            .iter()
            .enumerate()
            .map(|(index, slide)| {
                let title = extract_slide_title(slide);
                let has_notes = !slide.notes.trim().is_empty();
                OfficePptxSlideSummary {
                    index,
                    slide_id: slide.id.clone(),
                    title,
                    shape_count: slide.shapes.len(),
                    has_notes,
                }
            })
            .collect();

        Ok(OfficePptxSummary {
            slide_count: snap.slides.len(),
            width_pt,
            height_pt,
            slides,
            comment_count,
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

        let checkpoint = self
            .presentation
            .fork_session()
            .map_err(|e| map_pptx_error(&e))?;
        let ctx = EditCtx::local("vibex-office");
        self.presentation.add_undo_boundary();

        for (step_idx, op) in request.operations.iter().enumerate() {
            let step_res = self.apply_single_op(&ctx, op);
            if let Err(boxed) = step_res {
                let (anchor, err) = *boxed;
                let _ = self.presentation.replace_session(&checkpoint);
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

    fn apply_single_op(
        &self,
        ctx: &EditCtx,
        op: &OfficeEditOperation,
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

                if let Some(fill) = fill_color {
                    let fill_opt = (!fill.trim().is_empty() && !fill.eq_ignore_ascii_case("none"))
                        .then_some(fill.as_str());
                    self.presentation
                        .set_shape_fill(ctx, &slide.id, &shape.id, fill_opt)
                        .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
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
                        .set_shape_stroke(ctx, &slide.id, &shape.id, &stroke)
                        .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                }

                if let Some(deg) = rotation_deg {
                    let norm_deg = f64::from((*deg).rem_euclid(360));
                    self.presentation
                        .set_shape_rotation(ctx, &slide.id, &shape.id, norm_deg)
                        .map_err(|e| step_err(anchor.clone(), map_pptx_error(&e)))?;
                }

                if let Some(story) = shape.text_stories.first() {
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
                            .map_err(|e| step_err(anchor, map_pptx_error(&e)))?;
                    }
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
            self.presentation.redo()
        } else {
            self.presentation.undo()
        };
        if changed {
            self.dirty = self.presentation.can_undo();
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
                let human_label = if !shape_text.is_empty() {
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
