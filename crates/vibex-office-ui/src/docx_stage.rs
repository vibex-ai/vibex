//! Dual-layout persistent DOCX stage (`docx_stage.rs`):
//! 1. **Adaptive Reading & Authoring Flow (`OfficeDocxViewLayout::AdaptiveFlow`)**:
//!    Mounts a persistent `Scroll` host wrapping a theme-adaptive centered
//!    `680 px` document column. Selecting any paragraph or table anchors a
//!    floating formatting bar via `absolute()` positioning (`0 px` vertical
//!    layout shift) and opens a multiline in-place editor (`input().multiline(true)`)
//!    with blur auto-commit, paragraph alignment (`left`/`center`/`right`), and
//!    table row insertion/deletion.
//! 2. **Paginated Print Pages (`OfficeDocxViewLayout::PrintPages`)**:
//!    Mounts a persistent `Scroll` host over audited A4 rasterized sheets with
//!    interactive hit-boxes and `P` / `#N` review badges.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use vibex_core::{
    OfficeDocumentSnapshot, OfficeDocxFlowBlock, OfficeDocxInlineImage, OfficeDocxNoteItem,
    OfficeDocxTableCell, OfficeEditOperation, OfficeEngineFamily, OfficeFormatSummary,
    OfficeHitBox, OfficeHitBoxKind,
};
use vibex_nsh_ui::{empty_state, ghost_btn, icon_btn, icons, primary_btn, secondary_btn};

use crate::{
    bridge::{
        OfficeBridge, OfficeInteractionMode, OfficeRenderedPageEntry, OfficeUiCommand,
        OfficeUiSnapshot, clean_human_label,
    },
    overlays::build_anchor_text_edit_op,
    status_bar::OfficeDockPopover,
    theme::{
        FLOATING_BOTTOM_CLEARANCE_PX, NAVIGATOR_WIDTH_PX, OfficeTheme, REVIEW_DRAWER_WIDTH_PX,
    },
};

#[allow(clippy::too_many_arguments)]
pub fn render_persistent_docx_flow_stage(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    dock_popover: Signal<OfficeDockPopover>,
    table_style_target: Signal<Option<(String, usize, usize)>>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let h_scroll_ref = element_ref();
    let last_h_scroll_serial = signal(0_u64);
    let last_revealed_serial = signal(0_u64);
    {
        let h_ref = h_scroll_ref;
        effect(move || {
            if let Some((serial, dx)) = effective_snap.with(|s| s.h_scroll_request)
                && serial > last_h_scroll_serial.get_untracked()
            {
                last_h_scroll_serial.set(serial);
                h_ref.scroll_by(Point {
                    x: Points(dx),
                    y: Points::ZERO,
                });
            }
        });
    }

    view()
        .w_full()
        .h_full()
        .bg(move || OfficeTheme::from_snapshot(&effective_snap.get()).stage_well_bg)
        .child(
            scroll().w_full().h_full().child(
                scroll()
                    .horizontal()
                    .element_ref(&h_scroll_ref)
                    .w_full()
                    .child(dynamic(move || {
                        let snap = effective_snap.get();
                        let Some(doc) = snap.document.as_ref() else {
                            return view().w_full().into_element();
                        };
                        let theme = OfficeTheme::from_snapshot(&snap);
                        if snap
                            .outline
                            .as_ref()
                            .is_none_or(|o| o.docx_blocks.is_empty())
                        {
                            return render_print_pages_inner(
                                &snap,
                                doc,
                                inline_edit_open,
                                inline_edit_draft,
                                ai_popover_open,
                                note_popover_open,
                                last_revealed_serial,
                                theme,
                                Arc::clone(&bridge),
                            );
                        }
                        render_adaptive_flow_inner(
                            &snap,
                            doc,
                            inline_edit_open,
                            inline_edit_draft,
                            dock_popover,
                            table_style_target,
                            ai_popover_open,
                            note_popover_open,
                            last_revealed_serial,
                            theme,
                            Arc::clone(&bridge),
                        )
                    })),
            ),
        )
        .into_element()
}

pub fn render_persistent_docx_pages_stage(
    effective_snap: Memo<Arc<OfficeUiSnapshot>>,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let h_scroll_ref = element_ref();
    let last_h_scroll_serial = signal(0_u64);
    let last_revealed_serial = signal(0_u64);
    {
        let h_ref = h_scroll_ref;
        effect(move || {
            if let Some((serial, dx)) = effective_snap.with(|s| s.h_scroll_request)
                && serial > last_h_scroll_serial.get_untracked()
            {
                last_h_scroll_serial.set(serial);
                h_ref.scroll_by(Point {
                    x: Points(dx),
                    y: Points::ZERO,
                });
            }
        });
    }

    let b_header = Arc::clone(&bridge);
    view()
        .w_full()
        .h_full()
        .flex_col()
        .bg(move || OfficeTheme::from_snapshot(&effective_snap.get()).stage_well_bg)
        .child(dynamic(move || {
            let snap = effective_snap.get();
            let Some(doc) = snap.document.as_ref() else {
                return view().into_element();
            };
            let theme = OfficeTheme::from_snapshot(&snap);
            let base = theme.base;
            if let OfficeFormatSummary::Docx(docx) = &doc.summary
                && docx.content_controls > 0
            {
                let b_toggle = Arc::clone(&b_header);
                return view()
                    .w_full()
                    .h(px(28.0))
                    .px(px(12.0))
                    .flex_shrink_0()
                    .bg(base.card_surface)
                    .border_b_1()
                    .border_color(base.divider_border)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(snap.locale.tr_fmt(
                            "Structured form · {n} fillable controls",
                            "结构化表单 · 含 {n} 个可填控件",
                            "結構化表單 · 含 {n} 個可填控制項",
                            &[("n", docx.content_controls.to_string())],
                        ))
                        .text_size(px(11.5))
                        .text_color(base.fg_secondary),
                    )
                    .child(ghost_btn(
                        snap.locale
                            .tr("Highlight fields", "高亮表单域", "醒目提示表單欄位"),
                        Some(icons::check_circle()),
                        snap.form_fill_highlight,
                        false,
                        22.0,
                        base,
                        move || b_toggle.send(OfficeUiCommand::ToggleFormFillHighlight),
                    ))
                    .into_element();
            }
            view().into_element()
        }))
        .child(
            scroll().flex_1().w_full().child(
                scroll()
                    .horizontal()
                    .element_ref(&h_scroll_ref)
                    .w_full()
                    .child(dynamic(move || {
                        let snap = effective_snap.get();
                        let Some(doc) = snap.document.as_ref() else {
                            return view().w_full().into_element();
                        };
                        let theme = OfficeTheme::from_snapshot(&snap);
                        render_print_pages_inner(
                            &snap,
                            doc,
                            inline_edit_open,
                            inline_edit_draft,
                            ai_popover_open,
                            note_popover_open,
                            last_revealed_serial,
                            theme,
                            Arc::clone(&bridge),
                        )
                    })),
            ),
        )
        .into_element()
}

fn attach_reveal_if_targeted(
    wrapper: View,
    pending_reveal: Option<(u64, &str)>,
    matches_target: bool,
    last_revealed_serial: Signal<u64>,
    alignment: ScrollAlignment,
) -> View {
    if !matches_target {
        return wrapper;
    }
    let Some((serial, _)) = pending_reveal else {
        return wrapper;
    };
    let target_ref = element_ref();
    wrapper
        .element_ref(&target_ref)
        .on_layout(move |_: &Bounds<Points>| {
            if last_revealed_serial.get_untracked() < serial {
                last_revealed_serial.set(serial);
                target_ref.reveal(
                    RevealOptions::default()
                        .vertical(alignment)
                        .horizontal(ScrollAlignment::Nearest),
                );
            }
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DocxWordStats {
    pub words: usize,
    pub chars: usize,
    pub reading_minutes: usize,
}

fn accumulate_word_stats(text: &str, words: &mut usize, chars: &mut usize) {
    let mut in_latin_word = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            in_latin_word = false;
            continue;
        }
        *chars += 1;
        let is_cjk = matches!(
            ch as u32,
            0x3400..=0x4DBF
                | 0x4E00..=0x9FFF
                | 0xF900..=0xFAFF
                | 0x3040..=0x30FF
                | 0xAC00..=0xD7AF
        );
        if is_cjk {
            *words += 1;
            in_latin_word = false;
        } else if ch.is_alphanumeric() || ch == '\'' || ch == '-' {
            if !in_latin_word {
                *words += 1;
                in_latin_word = true;
            }
        } else {
            in_latin_word = false;
        }
    }
}

pub fn compute_docx_word_stats(blocks: &[OfficeDocxFlowBlock]) -> DocxWordStats {
    let mut words = 0usize;
    let mut chars = 0usize;
    for block in blocks {
        match block {
            OfficeDocxFlowBlock::Paragraph { text, .. } => {
                accumulate_word_stats(text, &mut words, &mut chars);
            }
            OfficeDocxFlowBlock::Table { rows, .. } => {
                for row in rows {
                    for cell in row {
                        accumulate_word_stats(&cell.text, &mut words, &mut chars);
                    }
                }
            }
        }
    }
    let reading_minutes = if words == 0 {
        0
    } else {
        ((words as f64) / 220.0).ceil().max(1.0) as usize
    };
    DocxWordStats {
        words,
        chars,
        reading_minutes,
    }
}

fn parse_docx_hex_color(hex: &str, dark_mode: bool) -> Option<Hsla> {
    let cleaned = hex.trim().trim_start_matches('#');
    let six = if cleaned.len() == 8 {
        &cleaned[2..]
    } else if cleaned.len() == 6 {
        cleaned
    } else {
        return None;
    };
    let val = u32::from_str_radix(six, 16).ok()?;
    let hsla: Hsla = rgb(val).into();
    if dark_mode && hsla.l < 0.25 {
        Some(Hsla {
            h: hsla.h,
            s: (hsla.s * 0.85).min(0.8),
            l: (0.86 - hsla.l * 0.6).clamp(0.65, 0.90),
            a: 1.0,
        })
    } else {
        Some(hsla)
    }
}

fn resolve_docx_highlight_bg(name: &str, dark_mode: bool) -> Option<Hsla> {
    let normalized = name.trim().to_ascii_lowercase();
    if normalized.is_empty() || normalized == "none" {
        return None;
    }
    let hex_code: u32 = match normalized.as_str() {
        "yellow" => 0xFEF08A,
        "green" => 0xBBF7D0,
        "cyan" => 0xA5F3FC,
        "magenta" | "pink" => 0xFBCFE8,
        "blue" => 0xBFDBFE,
        "red" => 0xFECACA,
        "lightgray" | "light_gray" | "gray" => 0xE2E8F0,
        other => u32::from_str_radix(other.trim_start_matches('#'), 16).ok()?,
    };
    let base_hsla: Hsla = rgb(hex_code).into();
    Some(vibex_nsh_ui::with_alpha(
        base_hsla,
        if dark_mode { 0.28 } else { 0.55 },
    ))
}

fn resolve_docx_table_fill_bg(hex: &str, dark_mode: bool) -> Option<Hsla> {
    let cleaned = hex.trim().trim_start_matches('#');
    let six = if cleaned.len() == 8 {
        &cleaned[2..]
    } else if cleaned.len() == 6 {
        cleaned
    } else {
        return None;
    };
    let val = u32::from_str_radix(six, 16).ok()?;
    let hsla: Hsla = rgb(val).into();
    if dark_mode {
        Some(vibex_nsh_ui::with_alpha(
            Hsla {
                h: hsla.h,
                s: (hsla.s * 0.75).min(0.65),
                l: (hsla.l * 0.42).clamp(0.18, 0.36),
                a: 1.0,
            },
            0.78,
        ))
    } else {
        Some(hsla)
    }
}

#[derive(Clone, Copy)]
struct FlowParagraphVisual<'a> {
    alignment: Option<&'a str>,
    heading_level: Option<u8>,
    is_list_item: bool,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    text_color: Option<&'a str>,
    highlight_color: Option<&'a str>,
    font_size_pt: Option<u16>,
    line_spacing_pct: Option<u16>,
    indent_level: u8,
    hyperlink: Option<&'a str>,
    images: &'a [OfficeDocxInlineImage],
    note_refs: &'a [OfficeDocxNoteItem],
}

#[allow(clippy::too_many_arguments)]
fn render_adaptive_flow_inner(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    dock_popover: Signal<OfficeDockPopover>,
    table_style_target: Signal<Option<(String, usize, usize)>>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    last_revealed_serial: Signal<u64>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scale = (snap.zoom_percent.clamp(50, 300) as f32) / 100.0;
    let col_width = if snap.compact_mode {
        (340.0 * scale).clamp(240.0, 960.0)
    } else {
        (680.0 * scale).clamp(380.0, 1800.0)
    };
    let pending_reveal: Option<(u64, &str)> = snap
        .reveal_request
        .as_ref()
        .filter(|(s, _)| *s > last_revealed_serial.get_untracked())
        .map(|(s, a)| (*s, a.as_str()));
    let left_pad = if snap.navigator_open && !snap.compact_mode {
        NAVIGATOR_WIDTH_PX + 28.0
    } else {
        24.0
    };
    let right_pad = if snap.review_drawer_open && !snap.compact_mode {
        REVIEW_DRAWER_WIDTH_PX + 28.0
    } else {
        24.0
    };

    let mode = snap.effective_interaction_mode();
    let can_edit = mode == OfficeInteractionMode::Edit && doc.access_mode.allows_in_place_save();

    let mut doc_col = view().w(px(col_width)).flex_col().gap(px(10.0));

    if let OfficeFormatSummary::Docx(summary) = &doc.summary {
        let mut meta_parts = Vec::new();
        if !snap.display_title.is_empty() {
            meta_parts.push(snap.display_title.clone());
        }
        meta_parts.push(locale.tr_fmt(
            "{p} paragraphs · {t} tables",
            "{p} 段落 · {t} 表格",
            "{p} 段落 · {t} 表格",
            &[
                ("p", summary.body_paragraphs.to_string()),
                ("t", summary.body_tables.to_string()),
            ],
        ));
        if summary.content_controls > 0 {
            meta_parts.push(locale.tr_fmt(
                "{n} form controls",
                "{n} 个表单控件",
                "{n} 個表單控制項",
                &[("n", summary.content_controls.to_string())],
            ));
        }
        if let Some(outline) = snap.outline.as_ref() {
            let stats = compute_docx_word_stats(&outline.docx_blocks);
            if stats.words > 0 {
                meta_parts.push(locale.tr_fmt(
                    "{w} words · ~{m} min",
                    "{w} 字 · 约 {m} 分钟",
                    "{w} 字 · 約 {m} 分鐘",
                    &[
                        ("w", stats.words.to_string()),
                        ("m", stats.reading_minutes.to_string()),
                    ],
                ));
            }
        }
        let page_size = summary.page_size_name.as_deref().unwrap_or("A4");
        let orient_lbl = if summary.page_orientation.as_deref() == Some("landscape") {
            locale.tr("Landscape", "横向", "橫向")
        } else {
            locale.tr("Portrait", "纵向", "縱向")
        };
        let margin_lbl = match summary.margin_preset.as_deref() {
            Some("narrow") => locale.tr("Narrow", "窄边距", "窄邊距"),
            Some("wide") => locale.tr("Wide", "宽边距", "寬邊距"),
            _ => locale.tr("Normal", "标准边距", "標準邊距"),
        };
        let page_setup_badge = format!("{page_size} {orient_lbl} · {margin_lbl}");

        doc_col = doc_col.child(
            view()
                .w_full()
                .pb(px(8.0))
                .mb(px(4.0))
                .border_b_1()
                .border_color(base.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(meta_parts.join("  ·  "))
                        .text_size(px(11.5))
                        .text_color(base.fg_muted)
                        .truncate()
                        .flex_1(),
                )
                .child(
                    text(page_setup_badge)
                        .text_size(px(10.5))
                        .text_color(base.fg_muted)
                        .flex_shrink_0(),
                ),
        );

        if let Some(hdr) = summary
            .header_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            doc_col = doc_col.child(
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .bg(theme.sub_well_bg)
                    .border_1()
                    .border_color(base.divider_border)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        text(locale.tr("Header", "页眉", "頁首"))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(base.fg_muted),
                    )
                    .child(
                        text(hdr.to_owned())
                            .text_size(px(11.0))
                            .text_color(base.fg_secondary)
                            .text_center()
                            .flex_1()
                            .truncate(),
                    ),
            );
        }
    }

    if let Some(outline) = snap.outline.as_ref() {
        for block in &outline.docx_blocks {
            match block {
                OfficeDocxFlowBlock::Paragraph {
                    anchor,
                    para_id: _,
                    text: para_text,
                    style_id: _,
                    alignment,
                    heading_level,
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
                } => {
                    if para_text.trim().is_empty()
                        && heading_level.is_none()
                        && images.is_empty()
                        && hyperlink.is_none()
                        && note_refs.is_empty()
                    {
                        continue;
                    }
                    doc_col = doc_col.child(render_flow_paragraph_block(
                        snap,
                        anchor,
                        para_text,
                        col_width,
                        FlowParagraphVisual {
                            alignment: alignment.as_deref(),
                            heading_level: *heading_level,
                            is_list_item: *is_list_item,
                            bold: *bold,
                            italic: *italic,
                            underline: *underline,
                            strikethrough: *strike,
                            text_color: text_color.as_deref(),
                            highlight_color: highlight_color.as_deref(),
                            font_size_pt: *font_size_pt,
                            line_spacing_pct: *line_spacing_pct,
                            indent_level: *indent_level,
                            hyperlink: hyperlink.as_deref(),
                            images,
                            note_refs,
                        },
                        can_edit,
                        inline_edit_open,
                        inline_edit_draft,
                        ai_popover_open,
                        note_popover_open,
                        pending_reveal,
                        last_revealed_serial,
                        theme,
                        Arc::clone(&bridge),
                    ));
                }
                OfficeDocxFlowBlock::Table { anchor, rows } => {
                    doc_col = doc_col.child(render_flow_table_block(
                        snap,
                        anchor,
                        rows,
                        can_edit,
                        inline_edit_open,
                        inline_edit_draft,
                        dock_popover,
                        table_style_target,
                        ai_popover_open,
                        note_popover_open,
                        pending_reveal,
                        last_revealed_serial,
                        theme,
                        Arc::clone(&bridge),
                    ));
                }
            }
        }

        if !outline.docx_notes.is_empty() {
            let mut notes_section = view()
                .w_full()
                .mt(px(14.0))
                .pt(px(10.0))
                .border_t_1()
                .border_color(base.divider_border)
                .flex_col()
                .gap(px(5.0))
                .child(
                    text(locale.tr("Footnotes & Endnotes", "脚注与尾注", "註腳與章節附註"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg_muted),
                );
            for note in &outline.docx_notes {
                let badge = if note.is_endnote {
                    format!("[E{}]", note.id)
                } else {
                    format!("[{}]", note.id)
                };
                notes_section = notes_section.child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_start()
                        .gap(px(6.0))
                        .child(
                            text(badge)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.primary)
                                .flex_shrink_0(),
                        )
                        .child(
                            text(note.text.clone())
                                .text_size(px(12.0))
                                .text_color(base.fg_secondary)
                                .flex_1(),
                        ),
                );
            }
            doc_col = doc_col.child(notes_section);
        }
    }

    if let OfficeFormatSummary::Docx(summary) = &doc.summary
        && (summary.footer_text.is_some() || summary.has_page_numbers)
    {
        let mut ftr_parts = Vec::new();
        if let Some(ft) = summary
            .footer_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            ftr_parts.push(ft.to_owned());
        }
        if summary.has_page_numbers {
            ftr_parts.push(
                locale
                    .tr("Page 1 / N", "第 1 页 / 共 N 页", "第 1 頁 / 共 N 頁")
                    .to_owned(),
            );
        }
        doc_col = doc_col.child(
            view()
                .w_full()
                .mt(px(8.0))
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(6.0))
                .bg(theme.sub_well_bg)
                .border_1()
                .border_color(base.divider_border)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(locale.tr("Footer", "页脚", "頁尾"))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(base.fg_muted),
                )
                .child(
                    text(ftr_parts.join("  ·  "))
                        .text_size(px(11.0))
                        .text_color(base.fg_secondary)
                        .text_center()
                        .flex_1()
                        .truncate(),
                ),
        );
    }

    view()
        .min_w(relative(1.0))
        .pt(px(34.0))
        .pb(px(FLOATING_BOTTOM_CLEARANCE_PX + 28.0))
        .pl(px(left_pad))
        .pr(px(right_pad))
        .flex_col()
        .items_center()
        .child(doc_col)
        .into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_flow_paragraph_block(
    snap: &OfficeUiSnapshot,
    anchor: &str,
    para_text: &str,
    col_width: f32,
    visual: FlowParagraphVisual<'_>,
    can_edit: bool,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    pending_reveal: Option<(u64, &str)>,
    last_revealed_serial: Signal<u64>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scale = (snap.zoom_percent.clamp(50, 300) as f32) / 100.0;

    let is_selected = snap.selection.as_ref().is_some_and(|s| s.anchor == anchor);
    let has_pending = snap.anchor_has_pending_proposal(anchor);
    let note_num = snap.review_note_number_for_anchor(anchor);
    let is_inline_editing = is_selected && can_edit && inline_edit_open.get();
    let is_reveal_target = pending_reveal.is_some_and(|(_, target)| target == anchor);

    let (font_px, weight, top_space) = match visual.heading_level {
        Some(1) => (21.0 * scale, FontWeight::BOLD, 12.0),
        Some(2) => (17.5 * scale, FontWeight::SEMIBOLD, 8.0),
        Some(3) => (15.5 * scale, FontWeight::SEMIBOLD, 6.0),
        Some(_) => (14.5 * scale, FontWeight::SEMIBOLD, 4.0),
        None => (
            visual
                .font_size_pt
                .map(|pt| (pt as f32 * 1.18).clamp(11.0, 34.0) * scale)
                .unwrap_or(14.0 * scale),
            if visual.bold {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            },
            0.0,
        ),
    };
    let indent_px = (visual.indent_level.min(6) as f32) * 24.0 * scale;

    let mut wrapper = attach_reveal_if_targeted(
        view().w_full().pt(px(top_space)).relative(),
        pending_reveal,
        is_reveal_target,
        last_revealed_serial,
        ScrollAlignment::Center,
    );

    if is_inline_editing {
        let orig_text = para_text.to_owned();
        let a_blur = anchor.to_owned();
        let b_blur = Arc::clone(&bridge);
        let a_save = anchor.to_owned();
        let b_save = Arc::clone(&bridge);

        let editor_box = view()
            .w_full()
            .p(px(10.0))
            .rounded(px(9.0))
            .bg(theme.island_bg)
            .border_2()
            .border_color(base.primary)
            .shadow_md()
            .flex_col()
            .gap(px(8.0))
            .child(
                input()
                    .multiline(true)
                    .value(move || inline_edit_draft.get())
                    .placeholder(locale.tr(
                        "Edit paragraph text (Esc to cancel)",
                        "直接编辑段落内容（支持多行换行，点击外部自动生效，Esc 取消）",
                        "直接編輯段落內容（支援多行換行，點擊外部自動生效，Esc 取消）",
                    ))
                    .placeholder_color(base.fg_muted)
                    .caret_color(base.primary)
                    .text_size(px(font_px.clamp(12.5, 22.0)))
                    .text_color(base.fg)
                    .auto_focus(true)
                    .w_full()
                    .on_change(move |v: &str| inline_edit_draft.set(v.to_owned()))
                    .on_key_press(move |k: &str| {
                        if k == "Escape" {
                            inline_edit_open.set(false);
                        }
                    })
                    .on_blur(move || {
                        if inline_edit_open.get_untracked() {
                            let next_val = inline_edit_draft.get_untracked();
                            inline_edit_open.set(false);
                            if next_val != orig_text
                                && let Some(op) = build_anchor_text_edit_op(
                                    &a_blur,
                                    Some(OfficeEngineFamily::Docx),
                                    next_val,
                                )
                            {
                                b_blur.send(OfficeUiCommand::ApplyEdits(vec![op]));
                            }
                        }
                    }),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(secondary_btn(
                        locale.tr("Cancel", "取消", "取消"),
                        None,
                        false,
                        false,
                        24.0,
                        base,
                        move || inline_edit_open.set(false),
                    ))
                    .child(primary_btn(
                        locale.tr("Apply", "完成修改", "完成修改"),
                        Some(icons::check()),
                        false,
                        24.0,
                        base,
                        move || {
                            let next_val = inline_edit_draft.get_untracked();
                            inline_edit_open.set(false);
                            if let Some(op) = build_anchor_text_edit_op(
                                &a_save,
                                Some(OfficeEngineFamily::Docx),
                                next_val,
                            ) {
                                b_save.send(OfficeUiCommand::ApplyEdits(vec![op]));
                            }
                        },
                    )),
            );

        return wrapper.child(editor_box).into_element();
    }

    let highlight_bg = visual
        .highlight_color
        .and_then(|h| resolve_docx_highlight_bg(h, base.dark));
    let (bg, border) = if is_selected {
        (theme.selection_wash, theme.selection_border)
    } else if has_pending {
        (theme.proposal_wash, theme.proposal_border)
    } else if let Some(hl) = highlight_bg {
        (hl, rgba(0x00000000).into())
    } else {
        (rgba(0x00000000).into(), rgba(0x00000000).into())
    };

    let display_str = if visual.is_list_item {
        format!("•  {para_text}")
    } else {
        para_text.to_owned()
    };

    let resolved_fg = if visual.hyperlink.is_some() {
        base.primary
    } else {
        visual
            .text_color
            .and_then(|c| parse_docx_hex_color(c, base.dark))
            .unwrap_or_else(|| {
                if visual.heading_level.is_some() {
                    base.fg
                } else {
                    vibex_nsh_ui::mix_hsla(base.fg, base.fg_secondary, 0.14)
                }
            })
    };

    let mut label_el = text(display_str)
        .text_size(px(font_px))
        .font_weight(weight)
        .text_color(resolved_fg)
        .flex_1();
    if let Some(pct) = visual.line_spacing_pct {
        let lh = (font_px * (pct as f32 / 100.0) * 1.35).clamp(font_px * 1.1, font_px * 3.0);
        label_el = label_el.line_height(nsh_core::LineHeight::from(px(lh)));
    }
    label_el = match visual.alignment {
        Some("center") => label_el.text_center(),
        Some("right" | "end") => label_el.text_right(),
        Some("both" | "distribute") => label_el.text_justify(),
        _ => label_el.text_left(),
    };
    if visual.italic {
        label_el = label_el.italic();
    }
    if visual.underline || visual.hyperlink.is_some() {
        label_el = label_el.underline();
    }
    if visual.strikethrough {
        label_el = label_el.line_through();
    }

    let a_press = anchor.to_owned();
    let raw_seed = para_text.to_owned();
    let human_lbl = clean_human_label(para_text, anchor, locale);
    let editable_doc = snap
        .document
        .as_ref()
        .is_some_and(|d| d.access_mode.allows_in_place_save());
    let has_no_images = visual.images.is_empty();
    let enter_inline_on_click = is_selected && can_edit && has_no_images;
    let b_click = Arc::clone(&bridge);

    let mut inner_col = view().flex_1().min_w(px(0.0)).flex_col().gap(px(6.0));
    if !para_text.trim().is_empty() || visual.images.is_empty() {
        let mut text_line = view()
            .w_full()
            .flex_row()
            .items_start()
            .gap(px(6.0))
            .child(label_el);
        for note_ref in visual.note_refs {
            let ref_lbl = if note_ref.is_endnote {
                format!("[E{}]", note_ref.id)
            } else {
                format!("[{}]", note_ref.id)
            };
            text_line = text_line.child(
                view()
                    .px(px(4.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(theme.selection_wash)
                    .flex_shrink_0()
                    .child(
                        text(ref_lbl)
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .font_family(SharedString::from("monospace"))
                            .text_color(base.primary),
                    ),
            );
        }
        inner_col = inner_col.child(text_line);
    }

    if let Some(href) = visual.hyperlink {
        inner_col = inner_col.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    svg(icons::link())
                        .size(px(11.0))
                        .flex_shrink_0()
                        .text_color(base.primary),
                )
                .child(
                    text(href.to_owned())
                        .text_size(px(10.5))
                        .text_color(base.primary)
                        .truncate(),
                ),
        );
    }

    if !visual.images.is_empty() {
        let max_img_w = (col_width - 36.0).max(120.0);
        for img in visual.images {
            let raw_w = (img.width_pt as f32 * scale).max(36.0);
            let raw_h = (img.height_pt as f32 * scale).max(24.0);
            let fit_scale = (max_img_w / raw_w).min(1.0);
            let disp_w = (raw_w * fit_scale).round();
            let disp_h = (raw_h * fit_scale).round();
            let caption = img
                .alt_text
                .as_deref()
                .or(img.filename.as_deref())
                .unwrap_or_else(|| locale.tr("Image", "图片", "圖片"));

            let preview_el: AnyElement = if let Some(url) = img.preview_data_url.as_ref() {
                let src = ImageSrc::from(url.clone()).size(Size {
                    width: Points(disp_w),
                    height: Points(disp_h),
                });
                view()
                    .w(px(disp_w))
                    .h(px(disp_h))
                    .rounded(px(6.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme.paper_border)
                    .child(image(src).w(px(disp_w)).h(px(disp_h)))
                    .into_element()
            } else {
                view()
                    .w(px(disp_w.min(340.0)))
                    .h(px(disp_h.clamp(64.0, 180.0)))
                    .rounded(px(8.0))
                    .bg(theme.sub_well_bg)
                    .border_1()
                    .border_color(base.card_border)
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .child(
                        svg(icons::file_text())
                            .size(px(18.0))
                            .text_color(base.fg_muted),
                    )
                    .child(
                        text(format!("{caption} ({}×{} pt)", img.width_pt, img.height_pt))
                            .text_size(px(11.0))
                            .text_color(base.fg_secondary),
                    )
                    .into_element()
            };

            let mut img_wrap = view()
                .w_full()
                .flex_col()
                .items_center()
                .gap(px(5.0))
                .child(preview_el);

            if is_selected && can_edit {
                let img_idx = img.image_index;
                let cur_w = img.width_pt;
                let mut img_bar = view()
                    .p(px(2.5))
                    .rounded(px(8.0))
                    .bg(theme.sub_well_bg)
                    .border_1()
                    .border_color(base.divider_border)
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        text(format!("{}×{} pt", img.width_pt, img.height_pt))
                            .text_size(px(10.0))
                            .font_family(SharedString::from("monospace"))
                            .text_color(base.fg_muted)
                            .px(px(4.0)),
                    );

                for (lbl, target_w) in [
                    ("−", cur_w.saturating_sub(40).max(48)),
                    ("180pt", 180),
                    ("280pt", 280),
                    ("400pt", 400),
                    ("+", cur_w.saturating_add(40).min(520)),
                ] {
                    let b_rsz = Arc::clone(&bridge);
                    let a_rsz = anchor.to_owned();
                    img_bar = img_bar.child(mini_bar_btn(
                        lbl,
                        None,
                        cur_w.abs_diff(target_w) <= 6 && lbl.ends_with("pt"),
                        theme,
                        move || {
                            b_rsz.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::DocxResizeImage {
                                    paragraph_anchor: a_rsz.clone(),
                                    image_index: img_idx,
                                    width_pt: Some(target_w),
                                    height_pt: None,
                                    delete: false,
                                },
                            ]));
                        },
                    ));
                }

                let b_rm = Arc::clone(&bridge);
                let a_rm = anchor.to_owned();
                img_bar = img_bar.child(mini_bar_btn(
                    locale.tr("Remove", "删除图片", "刪除圖片"),
                    Some(icons::trash()),
                    false,
                    theme,
                    move || {
                        b_rm.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxResizeImage {
                                paragraph_anchor: a_rm.clone(),
                                image_index: img_idx,
                                width_pt: None,
                                height_pt: None,
                                delete: true,
                            },
                        ]));
                    },
                ));
                img_wrap = img_wrap.child(img_bar);
            }

            inner_col = inner_col.child(img_wrap);
        }
    }

    let mut row = view()
        .on_press(move |e: &PressEvent| {
            if can_edit && (enter_inline_on_click || (e.clicks >= 2 && has_no_images)) {
                if !is_selected {
                    b_click.send(OfficeUiCommand::SelectAnchor {
                        anchor: a_press.clone(),
                        label: human_lbl.clone(),
                        formula_or_raw: Some(raw_seed.clone()),
                        editable: editable_doc,
                    });
                }
                inline_edit_draft.set(raw_seed.clone());
                inline_edit_open.set(true);
            } else {
                inline_edit_open.set(false);
                b_click.send(OfficeUiCommand::SelectAnchor {
                    anchor: a_press.clone(),
                    label: human_lbl.clone(),
                    formula_or_raw: Some(raw_seed.clone()),
                    editable: editable_doc,
                });
            }
        })
        .w_full()
        .pl(px(10.0 + indent_px))
        .pr(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(move |s| {
            if is_selected {
                s
            } else {
                s.bg(base.surface_hover)
            }
        })
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .child(inner_col);

    if has_pending {
        row = row.child(flow_review_badge("P", base.primary, base.primary_fg));
    } else if let Some(n) = note_num {
        row = row.child(flow_review_badge(
            &format!("#{n}"),
            base.warning,
            base.canvas_bg,
        ));
    }

    wrapper = wrapper.child(row);

    // Floating target-anchored action bar positioned via `absolute()` so selecting
    // any paragraph causes 0 px vertical shift in the document flow!
    if is_selected {
        let bar_top = (top_space - 31.0).max(-31.0);
        wrapper = wrapper.child(view().absolute().right(px(2.0)).top(px(bar_top)).child(
            render_block_action_bar(
                snap,
                anchor,
                para_text,
                visual.alignment,
                visual.bold,
                visual.italic,
                visual.underline,
                can_edit,
                inline_edit_open,
                inline_edit_draft,
                ai_popover_open,
                note_popover_open,
                theme,
                bridge,
            ),
        ));
    }

    wrapper.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_flow_table_block(
    snap: &OfficeUiSnapshot,
    table_anchor: &str,
    rows: &[Vec<OfficeDocxTableCell>],
    can_edit: bool,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    dock_popover: Signal<OfficeDockPopover>,
    table_style_target: Signal<Option<(String, usize, usize)>>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    pending_reveal: Option<(u64, &str)>,
    last_revealed_serial: Signal<u64>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scale = (snap.zoom_percent.clamp(50, 300) as f32) / 100.0;

    let is_table_reveal_target = pending_reveal.is_some_and(|(_, target)| {
        if target == table_anchor {
            return true;
        }
        rows.iter().enumerate().any(|(r_idx, row)| {
            row.iter().enumerate().any(|(c_idx, cell)| {
                cell.para_anchor.as_deref() == Some(target)
                    || target == format!("{table_anchor}:r{r_idx}c{c_idx}")
            })
        })
    });

    let selected_cell = snap.selection.as_ref().and_then(|sel| {
        if sel.anchor == table_anchor {
            return Some((sel.anchor.as_str(), false, None));
        }
        for (r_idx, row) in rows.iter().enumerate() {
            for (c_idx, cell) in row.iter().enumerate() {
                let fallback = format!("{table_anchor}:r{r_idx}c{c_idx}");
                if cell.para_anchor.as_deref() == Some(sel.anchor.as_str())
                    || sel.anchor == fallback
                {
                    return Some((
                        sel.anchor.as_str(),
                        cell.para_anchor.is_some(),
                        Some((r_idx, c_idx)),
                    ));
                }
            }
        }
        None
    });

    let mut wrapper = attach_reveal_if_targeted(
        view().w_full().py(px(8.0)).relative(),
        pending_reveal,
        is_table_reveal_target,
        last_revealed_serial,
        ScrollAlignment::Center,
    );

    let mut table_card = view()
        .w_full()
        .rounded(px(10.0))
        .bg(base.card_surface)
        .border_1()
        .border_color(base.card_border)
        .overflow_hidden()
        .flex_col();

    let editable_doc = snap
        .document
        .as_ref()
        .is_some_and(|d| d.access_mode.allows_in_place_save());

    for (r_idx, row_cells) in rows.iter().enumerate() {
        let is_header_row = r_idx == 0 && rows.len() > 1;
        let mut row_el = view().w_full().flex_row().bg(if is_header_row {
            theme.sub_well_bg
        } else {
            rgba(0x00000000).into()
        });
        if r_idx > 0 {
            row_el = row_el.border_t_1().border_color(base.divider_border);
        }

        for (c_idx, cell) in row_cells.iter().enumerate() {
            let cell_anchor = cell
                .para_anchor
                .clone()
                .unwrap_or_else(|| format!("{table_anchor}:r{r_idx}c{c_idx}"));
            let cell_has_para = cell.para_anchor.is_some();
            let cell_selected = snap
                .selection
                .as_ref()
                .is_some_and(|s| s.anchor == cell_anchor);
            let cell_pending = snap.anchor_has_pending_proposal(&cell_anchor);
            let cell_note = snap.review_note_number_for_anchor(&cell_anchor);
            let cell_inline_editing =
                cell_selected && can_edit && cell_has_para && inline_edit_open.get();

            let authored_fill = cell
                .fill_color
                .as_deref()
                .and_then(|hex| resolve_docx_table_fill_bg(hex, base.dark));
            let cell_bg = if cell_selected {
                theme.selection_wash
            } else if cell_pending {
                theme.proposal_wash
            } else if let Some(fill) = authored_fill {
                fill
            } else {
                rgba(0x00000000).into()
            };

            let span = cell.col_span.max(1);
            let border_is_none = cell.border_preset.as_deref() == Some("none");
            let is_vmerge_continue = cell.v_merge.as_deref() == Some("continue");

            let mut cell_container = view()
                .flex_1()
                .min_w(px(72.0 * f32::from(span)))
                .bg(cell_bg)
                .border_color(if cell_selected {
                    base.primary
                } else {
                    base.divider_border
                });
            if c_idx > 0 && !border_is_none {
                cell_container = cell_container.border_l_1();
            }
            if cell.border_preset.as_deref() == Some("bottom") {
                cell_container = cell_container.border_b_1();
            }

            if cell_inline_editing {
                let orig_cell = cell.text.clone();
                let a_blur = cell_anchor.clone();
                let b_blur = Arc::clone(&bridge);
                let a_apply = cell_anchor.clone();
                let b_apply = Arc::clone(&bridge);

                cell_container = cell_container.p(px(6.0)).child(
                    view()
                        .w_full()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            input()
                                .multiline(true)
                                .value(move || inline_edit_draft.get())
                                .placeholder(locale.tr(
                                    "Cell text",
                                    "输入单元格内容",
                                    "輸入儲存格內容",
                                ))
                                .placeholder_color(base.fg_muted)
                                .caret_color(base.primary)
                                .text_size(px(12.5 * scale))
                                .text_color(base.fg)
                                .auto_focus(true)
                                .w_full()
                                .on_change(move |v: &str| inline_edit_draft.set(v.to_owned()))
                                .on_key_press(move |k: &str| {
                                    if k == "Escape" {
                                        inline_edit_open.set(false);
                                    }
                                })
                                .on_blur(move || {
                                    if inline_edit_open.get_untracked() {
                                        let val = inline_edit_draft.get_untracked();
                                        inline_edit_open.set(false);
                                        if val != orig_cell
                                            && let Some(op) = build_anchor_text_edit_op(
                                                &a_blur,
                                                Some(OfficeEngineFamily::Docx),
                                                val,
                                            )
                                        {
                                            b_blur.send(OfficeUiCommand::ApplyEdits(vec![op]));
                                        }
                                    }
                                }),
                        )
                        .child(view().w_full().flex_row().justify_end().gap(px(4.0)).child(
                            primary_btn(
                                locale.tr("OK", "确定", "確定"),
                                Some(icons::check()),
                                false,
                                20.0,
                                base,
                                move || {
                                    let val = inline_edit_draft.get_untracked();
                                    inline_edit_open.set(false);
                                    if let Some(op) = build_anchor_text_edit_op(
                                        &a_apply,
                                        Some(OfficeEngineFamily::Docx),
                                        val,
                                    ) {
                                        b_apply.send(OfficeUiCommand::ApplyEdits(vec![op]));
                                    }
                                },
                            ),
                        )),
                );
            } else {
                let cell_text = cell.text.clone();
                let cell_label = if cell_text.trim().is_empty() {
                    locale.tr_fmt(
                        "Row {r} · Col {c}",
                        "第 {r} 行 · 第 {c} 列",
                        "第 {r} 列 · 第 {c} 欄",
                        &[
                            ("r", (r_idx + 1).to_string()),
                            ("c", (c_idx + 1).to_string()),
                        ],
                    )
                } else {
                    clean_human_label(&cell_text, &cell_anchor, locale)
                };
                let b_cell = Arc::clone(&bridge);
                let open_inline_now = cell_selected && can_edit && cell_has_para;

                let cell_display_text = if is_vmerge_continue && cell.text.trim().is_empty() {
                    "↑".to_owned()
                } else {
                    cell.text.clone()
                };
                let mut inner_row = view()
                    .on_press(move |e: &PressEvent| {
                        if can_edit && cell_has_para && (open_inline_now || e.clicks >= 2) {
                            if !cell_selected {
                                b_cell.send(OfficeUiCommand::SelectAnchor {
                                    anchor: cell_anchor.clone(),
                                    label: cell_label.clone(),
                                    formula_or_raw: Some(cell_text.clone()),
                                    editable: true,
                                });
                            }
                            inline_edit_draft.set(cell_text.clone());
                            inline_edit_open.set(true);
                        } else {
                            inline_edit_open.set(false);
                            b_cell.send(OfficeUiCommand::SelectAnchor {
                                anchor: cell_anchor.clone(),
                                label: cell_label.clone(),
                                formula_or_raw: Some(cell_text.clone()),
                                editable: editable_doc && cell_has_para,
                            });
                        }
                    })
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .hover(move |s| {
                        if cell_selected {
                            s
                        } else {
                            s.bg(base.surface_hover)
                        }
                    })
                    .flex_row()
                    .items_start()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        text(cell_display_text)
                            .text_size(px(12.5 * scale))
                            .font_weight(if is_header_row || cell.bold {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if is_vmerge_continue {
                                base.fg_muted
                            } else if is_header_row {
                                base.fg
                            } else {
                                base.fg_secondary
                            })
                            .flex_1(),
                    );

                if span > 1 {
                    inner_row = inner_row.child(
                        text(format!("×{span}"))
                            .text_size(px(9.5))
                            .font_family(SharedString::from("monospace"))
                            .text_color(base.fg_muted)
                            .flex_shrink_0(),
                    );
                }

                if cell_pending {
                    inner_row =
                        inner_row.child(flow_review_badge("P", base.primary, base.primary_fg));
                } else if let Some(n) = cell_note {
                    inner_row = inner_row.child(flow_review_badge(
                        &format!("#{n}"),
                        base.warning,
                        base.canvas_bg,
                    ));
                }
                cell_container = cell_container.child(inner_row);
            }

            row_el = row_el.child(cell_container);
        }

        table_card = table_card.child(row_el);
    }

    wrapper = wrapper.child(table_card);

    // Zero-shift floating table action bar anchored above the table's top-right edge!
    if let Some((sel_anchor, has_editable_para, active_coords)) = selected_cell {
        let active_row_idx = active_coords.map(|(r, _)| r);
        let sel_raw = snap
            .selection
            .as_ref()
            .and_then(|s| s.formula_or_raw.clone())
            .unwrap_or_default();
        let b_quote = Arc::clone(&bridge);
        let a_quote = sel_anchor.to_owned();

        let mut bar = view()
            .p(px(3.0))
            .rounded(px(10.0))
            .bg(theme.island_bg)
            .border_1()
            .border_color(theme.island_rim)
            .shadow_md()
            .flex_row()
            .items_center()
            .gap(px(4.0));

        if can_edit {
            if has_editable_para {
                let seed = sel_raw;
                bar = bar.child(mini_bar_btn(
                    locale.tr("Edit", "编辑", "編輯"),
                    Some(icons::pencil()),
                    inline_edit_open.get(),
                    theme,
                    move || {
                        let next = !inline_edit_open.get_untracked();
                        if next {
                            inline_edit_draft.set(seed.clone());
                        }
                        inline_edit_open.set(next);
                    },
                ));
            }

            let b_add_row = Arc::clone(&bridge);
            let t_add = table_anchor.to_owned();
            bar = bar.child(mini_bar_btn(
                locale.tr("+ Row", "+ 行", "+ 列"),
                Some(icons::plus()),
                false,
                theme,
                move || {
                    b_add_row.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::DocxAddTableRow {
                            table_anchor: t_add.clone(),
                            after_row: active_row_idx,
                        },
                    ]));
                },
            ));

            let col_count = rows.first().map_or(0, |r| r.len());
            let b_add_col = Arc::clone(&bridge);
            let t_add_col = table_anchor.to_owned();
            bar = bar.child(mini_bar_btn(
                locale.tr("+ Col", "+ 列", "+ 欄"),
                Some(icons::plus()),
                false,
                theme,
                move || {
                    b_add_col.send(OfficeUiCommand::ApplyEdits(vec![
                        OfficeEditOperation::DocxAddTableColumn {
                            table_anchor: t_add_col.clone(),
                            after_col: None,
                        },
                    ]));
                },
            ));

            if let Some((r_sel, c_sel)) = active_coords
                && let Some(cell_obj) = rows.get(r_sel).and_then(|r| r.get(c_sel))
            {
                let row_len = rows[r_sel].len();
                if c_sel + 1 < row_len {
                    let b_mr = Arc::clone(&bridge);
                    let t_mr = table_anchor.to_owned();
                    bar = bar.child(mini_bar_btn(
                        locale.tr("Merge →", "合并右格", "合併右格"),
                        None,
                        false,
                        theme,
                        move || {
                            b_mr.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::DocxMergeTableCells {
                                    table_anchor: t_mr.clone(),
                                    row_index: r_sel,
                                    col_index: c_sel,
                                    direction: "right".to_owned(),
                                },
                            ]));
                        },
                    ));
                }
                if r_sel + 1 < rows.len() {
                    let b_md = Arc::clone(&bridge);
                    let t_md = table_anchor.to_owned();
                    bar = bar.child(mini_bar_btn(
                        locale.tr("Merge ↓", "合并下格", "合併下格"),
                        None,
                        false,
                        theme,
                        move || {
                            b_md.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::DocxMergeTableCells {
                                    table_anchor: t_md.clone(),
                                    row_index: r_sel,
                                    col_index: c_sel,
                                    direction: "down".to_owned(),
                                },
                            ]));
                        },
                    ));
                }
                if cell_obj.col_span > 1 || cell_obj.v_merge.as_deref() == Some("restart") {
                    let b_sp = Arc::clone(&bridge);
                    let t_sp = table_anchor.to_owned();
                    bar = bar.child(mini_bar_btn(
                        locale.tr("Split", "拆分", "分割"),
                        None,
                        false,
                        theme,
                        move || {
                            b_sp.send(OfficeUiCommand::ApplyEdits(vec![
                                OfficeEditOperation::DocxSplitTableCell {
                                    table_anchor: t_sp.clone(),
                                    row_index: r_sel,
                                    col_index: c_sel,
                                },
                            ]));
                        },
                    ));
                }
                let t_style = table_anchor.to_owned();
                bar = bar.child(mini_bar_btn(
                    locale.tr("Style ▾", "底色/边框 ▾", "底色/框線 ▾"),
                    Some(icons::palette()),
                    dock_popover.get() == OfficeDockPopover::DocxTableStyle,
                    theme,
                    move || {
                        table_style_target.set(Some((t_style.clone(), r_sel, c_sel)));
                        ai_popover_open.set(false);
                        note_popover_open.set(false);
                        let next =
                            if dock_popover.get_untracked() == OfficeDockPopover::DocxTableStyle {
                                OfficeDockPopover::None
                            } else {
                                OfficeDockPopover::DocxTableStyle
                            };
                        dock_popover.set(next);
                    },
                ));
            }

            if rows.len() > 1
                && let Some(r_del) = active_row_idx
            {
                let b_del_row = Arc::clone(&bridge);
                let t_del = table_anchor.to_owned();
                bar = bar.child(mini_bar_btn(
                    locale.tr("Del row", "删行", "刪列"),
                    Some(icons::trash()),
                    false,
                    theme,
                    move || {
                        inline_edit_open.set(false);
                        b_del_row.send(OfficeUiCommand::ClearSelection);
                        b_del_row.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxDeleteTableRow {
                                table_anchor: t_del.clone(),
                                row_index: r_del,
                            },
                        ]));
                    },
                ));
            }

            if col_count > 1 {
                let b_del_col = Arc::clone(&bridge);
                let t_del_col = table_anchor.to_owned();
                let last_col = col_count - 1;
                bar = bar.child(mini_bar_btn(
                    locale.tr("Del col", "删列", "刪欄"),
                    None,
                    false,
                    theme,
                    move || {
                        inline_edit_open.set(false);
                        b_del_col.send(OfficeUiCommand::ApplyEdits(vec![
                            OfficeEditOperation::DocxDeleteTableColumn {
                                table_anchor: t_del_col.clone(),
                                col_index: last_col,
                            },
                        ]));
                    },
                ));
            }
        }

        bar = bar
            .child(mini_bar_btn(
                locale.tr("Pin note", "批注", "註解"),
                Some(icons::message_square()),
                note_popover_open.get(),
                theme,
                move || {
                    ai_popover_open.set(false);
                    note_popover_open.set(!note_popover_open.get_untracked());
                },
            ))
            .child(mini_bar_btn(
                locale.tr("Quote", "引用", "引用"),
                Some(icons::message_circle()),
                false,
                theme,
                move || {
                    b_quote.send(OfficeUiCommand::QuoteSelectionToChat {
                        anchor: a_quote.clone(),
                    });
                },
            ))
            .child(mini_bar_btn(
                locale.tr("AI edit", "AI 修改", "AI 修改"),
                Some(icons::sparkles()),
                ai_popover_open.get(),
                theme,
                move || {
                    note_popover_open.set(false);
                    ai_popover_open.set(!ai_popover_open.get_untracked());
                },
            ));

        wrapper = wrapper.child(view().absolute().right(px(2.0)).top(px(-26.0)).child(bar));
    }

    wrapper.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_block_action_bar(
    snap: &OfficeUiSnapshot,
    anchor: &str,
    raw_text: &str,
    alignment: Option<&str>,
    bold: bool,
    italic: bool,
    underline: bool,
    can_edit: bool,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let mut bar = view()
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .flex_row()
        .items_center()
        .gap(px(2.5));

    if can_edit {
        let seed = raw_text.to_owned();
        bar = bar.child(mini_bar_btn(
            locale.tr("Edit", "编辑", "編輯"),
            Some(icons::pencil()),
            inline_edit_open.get(),
            theme,
            move || {
                let next = !inline_edit_open.get_untracked();
                if next {
                    inline_edit_draft.set(seed.clone());
                }
                inline_edit_open.set(next);
            },
        ));

        for (sid, label) in [
            ("Normal", locale.tr("Body", "正文", "內文")),
            ("Heading1", "H1"),
            ("Heading2", "H2"),
            ("Heading3", "H3"),
        ] {
            let b_st = Arc::clone(&bridge);
            let a_st = anchor.to_owned();
            let style = sid.to_owned();
            bar = bar.child(mini_bar_btn(label, None, false, theme, move || {
                b_st.send(OfficeUiCommand::ApplyEdits(vec![
                    OfficeEditOperation::DocxSetParagraphStyle {
                        anchor: a_st.clone(),
                        style_id: style.clone(),
                    },
                ]));
            }));
        }

        let b_b = Arc::clone(&bridge);
        let a_b = anchor.to_owned();
        let b_i = Arc::clone(&bridge);
        let a_i = anchor.to_owned();
        let b_u = Arc::clone(&bridge);
        let a_u = anchor.to_owned();

        bar = bar
            .child(mini_bar_btn("B", None, bold, theme, move || {
                b_b.send(OfficeUiCommand::ApplyEdits(vec![
                    OfficeEditOperation::DocxFormatParagraph {
                        anchor: a_b.clone(),
                        bold: Some(!bold),
                        italic: None,
                        underline: None,
                        strike: None,
                        alignment: None,
                        text_color: None,
                        highlight_color: None,
                        font_size_pt: None,
                        line_spacing_pct: None,
                        indent_delta: None,
                        clear_formatting: false,
                    },
                ]));
            }))
            .child(mini_bar_btn("I", None, italic, theme, move || {
                b_i.send(OfficeUiCommand::ApplyEdits(vec![
                    OfficeEditOperation::DocxFormatParagraph {
                        anchor: a_i.clone(),
                        bold: None,
                        italic: Some(!italic),
                        underline: None,
                        strike: None,
                        alignment: None,
                        text_color: None,
                        highlight_color: None,
                        font_size_pt: None,
                        line_spacing_pct: None,
                        indent_delta: None,
                        clear_formatting: false,
                    },
                ]));
            }))
            .child(mini_bar_btn("U", None, underline, theme, move || {
                b_u.send(OfficeUiCommand::ApplyEdits(vec![
                    OfficeEditOperation::DocxFormatParagraph {
                        anchor: a_u.clone(),
                        bold: None,
                        italic: None,
                        underline: Some(!underline),
                        strike: None,
                        alignment: None,
                        text_color: None,
                        highlight_color: None,
                        font_size_pt: None,
                        line_spacing_pct: None,
                        indent_delta: None,
                        clear_formatting: false,
                    },
                ]));
            }));

        for (align_val, align_lbl) in [
            ("left", locale.tr("L", "左", "左")),
            ("center", locale.tr("C", "中", "中")),
            ("right", locale.tr("R", "右", "右")),
        ] {
            let is_align = match align_val {
                "left" => alignment.is_none_or(|a| a == "left" || a == "start"),
                other => alignment == Some(other),
            };
            let b_al = Arc::clone(&bridge);
            let a_al = anchor.to_owned();
            let av = align_val.to_owned();
            bar = bar.child(mini_bar_btn(align_lbl, None, is_align, theme, move || {
                b_al.send(OfficeUiCommand::ApplyEdits(vec![
                    OfficeEditOperation::DocxFormatParagraph {
                        anchor: a_al.clone(),
                        bold: None,
                        italic: None,
                        underline: None,
                        strike: None,
                        alignment: Some(av.clone()),
                        text_color: None,
                        highlight_color: None,
                        font_size_pt: None,
                        line_spacing_pct: None,
                        indent_delta: None,
                        clear_formatting: false,
                    },
                ]));
            }));
        }

        let b_del = Arc::clone(&bridge);
        let a_del = anchor.to_owned();
        bar = bar.child(icon_btn(
            icons::trash(),
            22.0,
            12.0,
            theme.base.fg_muted,
            false,
            theme.base,
            move || {
                inline_edit_open.set(false);
                b_del.send(OfficeUiCommand::ClearSelection);
                b_del.send(OfficeUiCommand::ApplyEdits(vec![
                    OfficeEditOperation::DocxDeleteParagraph {
                        anchor: a_del.clone(),
                    },
                ]));
            },
        ));
    }

    let b_quote = Arc::clone(&bridge);
    let a_quote = anchor.to_owned();
    let b_clear = bridge;

    bar = bar
        .child(mini_bar_btn(
            locale.tr("Note", "批注", "註解"),
            Some(icons::message_square()),
            note_popover_open.get(),
            theme,
            move || {
                ai_popover_open.set(false);
                note_popover_open.set(!note_popover_open.get_untracked());
            },
        ))
        .child(mini_bar_btn(
            locale.tr("Quote", "引用", "引用"),
            Some(icons::message_circle()),
            false,
            theme,
            move || {
                b_quote.send(OfficeUiCommand::QuoteSelectionToChat {
                    anchor: a_quote.clone(),
                });
            },
        ))
        .child(mini_bar_btn(
            locale.tr("AI", "AI 润色", "AI 潤飾"),
            Some(icons::sparkles()),
            ai_popover_open.get(),
            theme,
            move || {
                note_popover_open.set(false);
                ai_popover_open.set(!ai_popover_open.get_untracked());
            },
        ))
        .child(icon_btn(
            icons::x_mark(),
            22.0,
            11.5,
            theme.base.fg_muted,
            false,
            theme.base,
            move || {
                inline_edit_open.set(false);
                b_clear.send(OfficeUiCommand::ClearSelection);
            },
        ));

    bar.into_element()
}

// ---------------------------------------------------------------------------
// Paginated Print-Layout Inner Stage (`OfficeDocxViewLayout::PrintPages`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_print_pages_inner(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    ai_popover_open: Signal<bool>,
    note_popover_open: Signal<bool>,
    last_revealed_serial: Signal<u64>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let scale = (snap.zoom_percent.clamp(50, 300) as f32) / 100.0;
    let can_edit = snap.effective_interaction_mode() == OfficeInteractionMode::Edit
        && doc.access_mode.allows_in_place_save();
    let pending_reveal: Option<(u64, &str)> = snap
        .reveal_request
        .as_ref()
        .filter(|(s, _)| *s > last_revealed_serial.get_untracked())
        .map(|(s, a)| (*s, a.as_str()));

    if snap.rendered_pages.is_empty() {
        return view()
            .min_w(relative(1.0))
            .p(px(24.0))
            .child(empty_state(
                icons::file_text(),
                locale.tr(
                    "Rendering document pages",
                    "正在渲染文档纸张页面",
                    "正在彩現文件紙張頁面",
                ),
                None,
                None,
                base,
            ))
            .into_element();
    }

    let mut pages_stack = view()
        .min_w(relative(1.0))
        .pt(px(24.0))
        .pb(px(FLOATING_BOTTOM_CLEARANCE_PX + 20.0))
        .px(px(20.0))
        .flex_col()
        .items_center()
        .gap(px(20.0));

    if let Some(sel) = snap.selection.as_ref() {
        let raw = sel.formula_or_raw.clone().unwrap_or_default();
        pages_stack = pages_stack.child(render_block_action_bar(
            snap,
            &sel.anchor,
            &raw,
            None,
            false,
            false,
            false,
            can_edit && sel.editable,
            inline_edit_open,
            inline_edit_draft,
            ai_popover_open,
            note_popover_open,
            theme,
            Arc::clone(&bridge),
        ));

        if can_edit && sel.editable && inline_edit_open.get() {
            let a_save = sel.anchor.clone();
            let b_save = Arc::clone(&bridge);
            pages_stack = pages_stack.child(
                view()
                    .w(px(540.0))
                    .p(px(10.0))
                    .rounded(px(10.0))
                    .bg(theme.island_bg)
                    .border_2()
                    .border_color(base.primary)
                    .shadow_lg()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        input()
                            .multiline(true)
                            .value(move || inline_edit_draft.get())
                            .placeholder(locale.tr(
                                "Edit selected block",
                                "直接修改所选段落或控件文本",
                                "直接修改所選段落或控制項文字",
                            ))
                            .placeholder_color(base.fg_muted)
                            .caret_color(base.primary)
                            .text_size(px(12.5))
                            .text_color(base.fg)
                            .auto_focus(true)
                            .w_full()
                            .on_change(move |v: &str| inline_edit_draft.set(v.to_owned()))
                            .on_key_press(move |k: &str| {
                                if k == "Escape" {
                                    inline_edit_open.set(false);
                                }
                            }),
                    )
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .justify_end()
                            .gap(px(6.0))
                            .child(secondary_btn(
                                locale.tr("Cancel", "取消", "取消"),
                                None,
                                false,
                                false,
                                24.0,
                                base,
                                move || inline_edit_open.set(false),
                            ))
                            .child(primary_btn(
                                locale.tr("Apply", "确定", "確定"),
                                Some(icons::check()),
                                false,
                                24.0,
                                base,
                                move || {
                                    let val = inline_edit_draft.get_untracked();
                                    inline_edit_open.set(false);
                                    if let Some(op) = build_anchor_text_edit_op(
                                        &a_save,
                                        Some(OfficeEngineFamily::Docx),
                                        val,
                                    ) {
                                        b_save.send(OfficeUiCommand::ApplyEdits(vec![op]));
                                    }
                                },
                            )),
                    ),
            );
        }
    }

    let any_hitbox_matches_reveal = pending_reveal.is_some_and(|(_, target)| {
        snap.rendered_pages
            .iter()
            .any(|p| p.interactive_boxes.iter().any(|b| b.anchor == target))
    });

    for page in snap.rendered_pages.iter() {
        pages_stack = pages_stack.child(render_docx_page_card(
            snap,
            page,
            scale,
            pending_reveal,
            any_hitbox_matches_reveal,
            last_revealed_serial,
            theme,
            Arc::clone(&bridge),
        ));
    }

    pages_stack.into_element()
}

#[allow(clippy::too_many_arguments)]
fn render_docx_page_card(
    snap: &OfficeUiSnapshot,
    page: &OfficeRenderedPageEntry,
    scale: f32,
    pending_reveal: Option<(u64, &str)>,
    any_hitbox_matches_reveal: bool,
    last_revealed_serial: Signal<u64>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let base = theme.base;
    let display_w = (page.page_width_pt * scale).round().max(180.0);
    let display_h = (page.page_height_pt * scale).round().max(220.0);
    let px_to_display_x = if page.width_px > 0 {
        display_w / (page.width_px as f32)
    } else {
        scale
    };
    let px_to_display_y = if page.height_px > 0 {
        display_h / (page.height_px as f32)
    } else {
        scale
    };

    let mut card = view()
        .w(px(display_w))
        .h(px(display_h))
        .relative()
        .rounded(px(6.0))
        .bg(theme.paper_surface)
        .border_1()
        .border_color(theme.paper_border)
        .shadow_md()
        .overflow_hidden()
        .child(
            image(page.image_src.clone())
                .w(px(display_w))
                .h(px(display_h)),
        );

    for hit in &page.interactive_boxes {
        card = card.child(render_hit_box_overlay(
            snap,
            hit,
            px_to_display_x,
            px_to_display_y,
            pending_reveal,
            last_revealed_serial,
            theme,
            Arc::clone(&bridge),
        ));
    }

    let page_num = page.index + 1;
    let b_focus = bridge;
    let idx = page.index;
    let is_page_reveal = pending_reveal.is_some_and(|(_, target)| {
        target == format!("page:{idx}")
            || (!any_hitbox_matches_reveal
                && !target.starts_with("page:")
                && idx == snap.active_page_or_slide)
    });
    attach_reveal_if_targeted(
        view()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .on_press(move |_: &PressEvent| {
                b_focus.send(OfficeUiCommand::SelectPageOrSlide(idx));
            })
            .child(card)
            .child(
                text(format!("{page_num}"))
                    .text_size(px(11.0))
                    .tabular_nums()
                    .text_color(base.fg_muted),
            ),
        pending_reveal,
        is_page_reveal,
        last_revealed_serial,
        ScrollAlignment::Start,
    )
    .into_element()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_hit_box_overlay(
    snap: &OfficeUiSnapshot,
    hit: &OfficeHitBox,
    scale_x: f32,
    scale_y: f32,
    pending_reveal: Option<(u64, &str)>,
    last_revealed_serial: Signal<u64>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let base = theme.base;
    let is_selected = snap
        .selection
        .as_ref()
        .is_some_and(|s| s.anchor == hit.anchor);
    let has_pending = snap.anchor_has_pending_proposal(&hit.anchor);
    let note_num = snap.review_note_number_for_anchor(&hit.anchor);
    let is_highlighted_form =
        snap.form_fill_highlight && hit.kind == OfficeHitBoxKind::ContentControl;

    let (bg, border) = if is_selected {
        (theme.selection_wash, theme.selection_border)
    } else if has_pending {
        (theme.proposal_wash, theme.proposal_border)
    } else if note_num.is_some() {
        (vibex_nsh_ui::with_alpha(base.warning, 0.14), base.warning)
    } else if is_highlighted_form {
        (theme.form_field_wash, theme.form_field_border)
    } else {
        (rgba(0x00000000).into(), rgba(0x00000000).into())
    };
    let hover_wash = theme.selection_wash;
    let hover_border = theme.selection_border;

    let x = (hit.x_px * scale_x).max(0.0);
    let y = (hit.y_px * scale_y).max(0.0);
    let w = (hit.width_px * scale_x).max(16.0);
    let h = (hit.height_px * scale_y).max(14.0);

    let anchor = hit.anchor.clone();
    let label = hit
        .label
        .clone()
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| clean_human_label(&hit.anchor, &hit.anchor, snap.locale));
    let raw_excerpt = hit.text_excerpt.clone();
    let editable = hit.editable;

    let mut btn = button()
        .on_press(move || {
            bridge.send(OfficeUiCommand::SelectAnchor {
                anchor: anchor.clone(),
                label: label.clone(),
                formula_or_raw: raw_excerpt.clone(),
                editable,
            });
        })
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .rounded(px(3.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .hover(move |s| s.bg(hover_wash).border_color(hover_border));

    if has_pending {
        btn = btn.child(
            view()
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .child(flow_review_badge("P", base.primary, base.primary_fg)),
        );
    } else if let Some(n) = note_num {
        btn = btn.child(
            view()
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .child(flow_review_badge(
                    &format!("#{n}"),
                    base.warning,
                    base.canvas_bg,
                )),
        );
    }

    let is_hit_reveal = pending_reveal.is_some_and(|(_, target)| target == hit.anchor);
    if is_hit_reveal && let Some((serial, _)) = pending_reveal {
        let hit_ref = element_ref();
        return btn
            .element_ref(&hit_ref)
            .on_layout(move |_: &Bounds<Points>| {
                if last_revealed_serial.get_untracked() < serial {
                    last_revealed_serial.set(serial);
                    hit_ref.reveal(
                        RevealOptions::default()
                            .vertical(ScrollAlignment::Center)
                            .horizontal(ScrollAlignment::Nearest),
                    );
                }
            })
            .into_element();
    }

    btn.into_element()
}

pub(crate) fn flow_review_badge(label: &str, bg: Hsla, fg: Hsla) -> AnyElement {
    view()
        .h(px(15.0))
        .px(px(4.5))
        .rounded(px(4.5))
        .bg(bg)
        .flex_row()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(
            text(label.to_owned())
                .text_size(px(9.5))
                .font_weight(FontWeight::BOLD)
                .font_family(SharedString::from("monospace"))
                .text_color(fg),
        )
        .into_element()
}

pub(crate) fn mini_bar_btn(
    label: &str,
    icon: Option<nsh_core::element::ImageSrc>,
    active: bool,
    theme: OfficeTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    let bg = if active {
        theme.selection_wash
    } else {
        rgba(0x00000000).into()
    };
    let fg = if active {
        base.primary
    } else {
        base.fg_secondary
    };
    let mut btn = button()
        .on_press(on_press)
        .h(px(22.0))
        .px(px(6.5))
        .rounded(px(6.5))
        .bg(bg)
        .hover(move |s| if active { s } else { s.bg(base.surface_hover) })
        .flex_row()
        .items_center()
        .gap(px(3.5));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(11.5)).flex_shrink_0().text_color(fg));
    }

    btn.child(
        text(label.to_owned())
            .text_size(px(11.0))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .text_color(fg),
    )
    .into_element()
}
