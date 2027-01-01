//! Slim `40 px` 3-zone spatial header bar (`toolbar.rs`):
//! - Left: Unified Outline/Storyboard toggle + Section/Sheet/Slide Jump Capsule + Lossless Sync status
//! - Center: Concentric 3-Mode Workflow Capsule (`阅读` · `审阅` · `编辑`)
//! - Right: Format view toggle (`放映` / `纸张页`), Search, Export/Primary CTA, and `More` menu

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    OfficeAccessMode, OfficeDocumentSnapshot, OfficeEngineFamily, OfficeExportFormat,
    OfficeFormatSummary, OfficeOutlineNodeKind,
};
use vibex_nsh_ui::{
    ghost_btn, icon_btn, icons, muted_pill, primary_btn, secondary_btn, status_pill, tonal_tooltip,
};

use crate::{
    bridge::{
        OfficeBridge, OfficeDocxViewLayout, OfficeInteractionMode, OfficePptxViewLayout,
        OfficeSurfaceMode, OfficeUiCommand, OfficeUiSnapshot, clean_human_label,
    },
    theme::{OfficeTheme, TOOLBAR_HEIGHT_PX},
};

pub fn render_toolbar(
    snap: &OfficeUiSnapshot,
    theme: OfficeTheme,
    place_anchor: &ElementRef,
    place_open: Signal<bool>,
    more_anchor: &ElementRef,
    more_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;

    if snap.mode == OfficeSurfaceMode::GitDiff {
        return render_git_diff_toolbar(snap, theme, bridge);
    }

    // 1. Leading Zone: Unified Nav + Jump Capsule & Sync Status Pill.
    let mut left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(8.0));

    if let Some(doc) = snap.document.as_ref() {
        if !matches!(
            doc.engine,
            OfficeEngineFamily::Metafile
                | OfficeEngineFamily::VsdxReserved
                | OfficeEngineFamily::LegacyUnsupported
        ) {
            left = left.child(render_nav_jump_capsule(
                snap,
                doc,
                place_anchor,
                place_open,
                theme,
                Arc::clone(&bridge),
            ));
        }
        left = left.child(render_sync_or_access_pill(
            snap,
            doc,
            theme,
            Arc::clone(&bridge),
        ));
    } else if !snap.display_title.is_empty() {
        left = left.child(
            text(snap.display_title.clone())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(base.fg_secondary)
                .truncate(),
        );
    }

    // 2. Center Zone: Concentric 3-Mode Capsule (`阅读` · `审阅` · `编辑`).
    let center: AnyElement = if let Some(doc) = snap.document.as_ref()
        && !matches!(
            doc.engine,
            OfficeEngineFamily::VsdxReserved | OfficeEngineFamily::LegacyUnsupported
        ) {
        render_mode_capsule(snap, doc, theme, Arc::clone(&bridge))
    } else {
        view().into_element()
    };

    // 3. Trailing Zone: View layout action + Search + Export/Context CTA + More.
    let mut right = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(5.0));

    if let Some(doc) = snap.document.as_ref() {
        if doc.access_mode.allows_in_place_save() && !snap.compact_mode {
            right = right.child(render_history_stepper(
                snap,
                doc,
                theme,
                Arc::clone(&bridge),
            ));
        }

        if !snap.compact_mode {
            match doc.engine {
                OfficeEngineFamily::Pptx => {
                    let in_present = snap.pptx_layout == OfficePptxViewLayout::Presentation;
                    let b_pres = Arc::clone(&bridge);
                    let next_layout = if in_present {
                        OfficePptxViewLayout::SingleSlide
                    } else {
                        OfficePptxViewLayout::Presentation
                    };
                    right = right.child(ghost_btn(
                        if in_present {
                            locale.tr("Exit show", "退出放映", "結束放映")
                        } else {
                            locale.tr("Present", "放映", "放映")
                        },
                        Some(icons::play()),
                        in_present,
                        false,
                        27.0,
                        base,
                        move || b_pres.send(OfficeUiCommand::SetPptxLayout(next_layout)),
                    ));
                }
                OfficeEngineFamily::Docx => {
                    let is_paper = snap.docx_layout == OfficeDocxViewLayout::PrintPages;
                    let b_layout = Arc::clone(&bridge);
                    let next_layout = if is_paper {
                        OfficeDocxViewLayout::AdaptiveFlow
                    } else {
                        OfficeDocxViewLayout::PrintPages
                    };
                    right = right.child(ghost_btn(
                        if is_paper {
                            locale.tr("Reading flow", "切回自适应流", "切回自適應流")
                        } else {
                            locale.tr("Paper pages", "纸张页版式", "紙張頁版式")
                        },
                        Some(icons::book_open()),
                        is_paper,
                        false,
                        27.0,
                        base,
                        move || b_layout.send(OfficeUiCommand::SetDocxLayout(next_layout)),
                    ));
                }
                _ => {}
            }
        }

        if !matches!(doc.engine, OfficeEngineFamily::Metafile) {
            let b_find = Arc::clone(&bridge);
            let next_find = !snap.find_open;
            let find_tip = locale.tr(
                "Find (Cmd/Ctrl+F)",
                "查找 (Cmd/Ctrl+F)",
                "尋找 (Cmd/Ctrl+F)",
            );
            right = right.child(
                view()
                    .tooltip(tonal_tooltip(find_tip, base))
                    .child(icon_btn(
                        icons::search(),
                        27.0,
                        13.5,
                        if snap.find_open {
                            base.primary
                        } else {
                            base.fg_secondary
                        },
                        false,
                        base,
                        move || b_find.send(OfficeUiCommand::SetFindOpen(next_find)),
                    )),
            );
        }

        right = right.child(render_trailing_cta(snap, doc, theme, Arc::clone(&bridge)));

        let more_is_open = more_open.get();
        let more_tip = locale.tr("More actions", "更多操作", "更多操作");
        right = right.child(
            view()
                .element_ref(more_anchor)
                .tooltip(tonal_tooltip(more_tip, base))
                .child(icon_btn(
                    icons::more_horizontal(),
                    27.0,
                    15.0,
                    if more_is_open {
                        base.fg
                    } else {
                        base.fg_secondary
                    },
                    false,
                    base,
                    move || {
                        place_open.set(false);
                        more_open.set(!more_open.get_untracked());
                    },
                )),
        );
    } else if snap.system_open_available {
        let b_sys = bridge;
        right = right.child(secondary_btn(
            locale.tr("Open in system app", "系统打开", "系統開啟"),
            Some(icons::external_link()),
            false,
            false,
            27.0,
            base,
            move || b_sys.send(OfficeUiCommand::OpenInSystemApp),
        ));
    }

    view()
        .w_full()
        .h(px(TOOLBAR_HEIGHT_PX))
        .px(px(12.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .bg(base.canvas_bg)
        .border_b_1()
        .border_color(base.divider_border)
        .child(left)
        .child(center)
        .child(right)
        .into_element()
}

fn render_nav_jump_capsule(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    place_anchor: &ElementRef,
    place_open: Signal<bool>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let base = theme.base;
    let b_rail = bridge;
    let (place_title, place_counter) = current_place_badge(snap, doc);
    let nav_active = snap.navigator_open && !snap.compact_mode;

    let rail_bg = if nav_active {
        theme.selection_wash
    } else {
        rgba(0x00000000).into()
    };
    let rail_fg = if nav_active {
        base.primary
    } else {
        base.fg_secondary
    };

    let file_mark = match doc.engine {
        OfficeEngineFamily::Docx => Some(icons::file_type_word()),
        OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => {
            Some(icons::file_type_excel())
        }
        OfficeEngineFamily::Pptx => Some(icons::file_type_powerpoint()),
        _ => None,
    };

    let mut jump_btn = button()
        .on_press(move || place_open.set(!place_open.get_untracked()))
        .h(px(22.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .hover(move |s| s.bg(base.surface_hover))
        .flex_row()
        .items_center()
        .gap(px(5.5))
        .min_w(px(0.0))
        .max_w(px(if snap.compact_mode { 164.0 } else { 252.0 }))
        .overflow_hidden();

    if let Some(mark) = file_mark {
        jump_btn = jump_btn.child(image(mark).size(px(13.5)).flex_shrink_0());
    }

    jump_btn = jump_btn.child(
        text(place_title)
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(base.fg)
            .flex_1()
            .min_w(px(0.0))
            .number_of_lines(1)
            .truncate(),
    );

    if let Some(counter) = place_counter {
        jump_btn = jump_btn.child(
            text(counter)
                .text_size(px(10.5))
                .tabular_nums()
                .font_family(SharedString::from("monospace"))
                .text_color(base.fg_muted)
                .flex_shrink_0(),
        );
    }

    jump_btn = jump_btn.child(
        svg(icons::chevron_down())
            .size(px(11.0))
            .flex_shrink_0()
            .text_color(base.fg_muted),
    );

    view()
        .element_ref(place_anchor)
        .h(px(28.0))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(theme.sub_well_bg)
        .border_1()
        .border_color(base.card_border)
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .flex_shrink_0()
        .child(
            button()
                .on_press(move || b_rail.send(OfficeUiCommand::ToggleNavigator))
                .w(px(24.0))
                .h(px(22.0))
                .rounded(px(6.0))
                .bg(rail_bg)
                .hover(move |s| s.bg(base.surface_hover))
                .flex_row()
                .items_center()
                .justify_center()
                .child(svg(icons::panel_left()).size(px(13.0)).text_color(rail_fg)),
        )
        .child(jump_btn)
        .into_element()
}

fn current_place_badge(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
) -> (String, Option<String>) {
    let locale = snap.locale;
    match &doc.summary {
        OfficeFormatSummary::Pptx(pptx) => {
            let total = pptx.slide_count.max(1);
            let cur = (snap.active_page_or_slide + 1).min(total);
            let title = pptx
                .slides
                .get(snap.active_page_or_slide)
                .and_then(|s| s.title.clone())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| {
                    locale.tr_fmt(
                        "Slide {n}",
                        "幻灯片 {n}",
                        "投影片 {n}",
                        &[("n", format!("{cur:02}"))],
                    )
                });
            (title, Some(format!("{cur:02}/{total:02}")))
        }
        OfficeFormatSummary::Xlsx(xlsx) => {
            let total = xlsx.sheets.len().max(1);
            let cur = (snap.active_sheet_index + 1).min(total);
            let name = xlsx
                .sheets
                .get(snap.active_sheet_index)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| locale.tr("Worksheet", "工作表", "工作表").to_owned());
            (name, Some(format!("{cur}/{total}")))
        }
        OfficeFormatSummary::Ods(ods) => {
            let total = ods.sheet_names.len().max(1);
            let cur = (snap.active_sheet_index + 1).min(total);
            let name = ods
                .sheet_names
                .get(snap.active_sheet_index)
                .cloned()
                .unwrap_or_else(|| "ODS".to_owned());
            (name, Some(format!("{cur}/{total}")))
        }
        OfficeFormatSummary::Docx(_) => {
            if let Some(outline) = snap.outline.as_ref() {
                let headings: Vec<(&str, String)> = outline
                    .items
                    .iter()
                    .filter(|n| n.kind == OfficeOutlineNodeKind::Heading)
                    .map(|n| {
                        (
                            n.anchor.as_str(),
                            clean_human_label(&n.label, &n.anchor, locale),
                        )
                    })
                    .collect();
                if !headings.is_empty() {
                    let active_heading = snap
                        .selection
                        .as_ref()
                        .and_then(|sel| {
                            let mut current: Option<&str> = None;
                            for item in &outline.items {
                                if item.kind == OfficeOutlineNodeKind::Heading {
                                    current = Some(item.anchor.as_str());
                                }
                                if item.anchor == sel.anchor {
                                    return current;
                                }
                            }
                            None
                        })
                        .and_then(|ha| {
                            headings
                                .iter()
                                .find(|(a, _)| *a == ha)
                                .map(|(_, title)| title.clone())
                        })
                        .unwrap_or_else(|| headings[0].1.clone());
                    return (active_heading, Some(format!("{}§", headings.len())));
                }
            }
            if !snap.display_title.is_empty() {
                (snap.display_title.clone(), None)
            } else {
                (
                    locale.tr("Chapters", "章节目录", "章節目錄").to_owned(),
                    None,
                )
            }
        }
        _ => (snap.display_title.clone(), None),
    }
}

fn render_mode_capsule(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let active_mode = snap.effective_interaction_mode();
    let can_edit = doc.access_mode.allows_in_place_save();
    let review_total = snap.total_review_item_count();

    let mut capsule = view()
        .h(px(30.0))
        .p(px(3.0))
        .rounded(px(10.0))
        .bg(theme.sub_well_bg)
        .border_1()
        .border_color(base.card_border)
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .flex_shrink_0();

    for (mode, icon, label, disabled, badge) in [
        (
            OfficeInteractionMode::Read,
            icons::book_open(),
            locale.tr("Read", "阅读", "閱讀"),
            false,
            None,
        ),
        (
            OfficeInteractionMode::Review,
            icons::message_square(),
            locale.tr("Review", "审阅", "審閱"),
            false,
            (review_total > 0).then_some(review_total),
        ),
        (
            OfficeInteractionMode::Edit,
            icons::pencil(),
            locale.tr("Edit", "编辑", "編輯"),
            !can_edit,
            None,
        ),
    ] {
        let is_on = active_mode == mode;
        let b_mode = Arc::clone(&bridge);
        let seg_bg = if is_on {
            theme.island_bg
        } else {
            rgba(0x00000000).into()
        };
        let seg_border = if is_on {
            theme.island_rim
        } else {
            rgba(0x00000000).into()
        };
        let fg = if disabled {
            with_alpha_muted(base.fg_muted)
        } else if is_on {
            base.fg
        } else {
            base.fg_secondary
        };

        let mut seg = button()
            .disabled(disabled)
            .on_press(move || b_mode.send(OfficeUiCommand::SetInteractionMode(mode)))
            .h(px(22.0))
            .px(px(if snap.compact_mode { 8.0 } else { 11.0 }))
            .rounded(px(7.0))
            .bg(seg_bg)
            .border_1()
            .border_color(seg_border)
            .hover(move |s| {
                if is_on || disabled {
                    s
                } else {
                    s.bg(base.surface_hover)
                }
            })
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(svg(icon).size(px(12.5)).flex_shrink_0().text_color(fg))
            .child(
                text(label)
                    .text_size(px(12.0))
                    .font_weight(if is_on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(fg),
            );

        if let Some(count) = badge {
            seg = seg.child(
                view()
                    .h(px(15.0))
                    .px(px(4.5))
                    .rounded(px(5.0))
                    .bg(theme.ai_pill_bg)
                    .flex_row()
                    .items_center()
                    .child(
                        text(if count > 99 {
                            "99+".to_owned()
                        } else {
                            count.to_string()
                        })
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .tabular_nums()
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.primary),
                    ),
            );
        }

        capsule = capsule.child(seg);
    }

    capsule.into_element()
}

fn with_alpha_muted(c: Hsla) -> Hsla {
    vibex_nsh_ui::with_alpha(c, 0.42)
}

fn render_history_stepper(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let undo_disabled = !doc.can_undo || snap.busy;
    let redo_disabled = !doc.can_redo || snap.busy;
    let b_undo = Arc::clone(&bridge);
    let b_redo = bridge;

    let undo_fg = if undo_disabled {
        with_alpha_muted(base.fg_muted)
    } else {
        base.fg_secondary
    };
    let redo_fg = if redo_disabled {
        with_alpha_muted(base.fg_muted)
    } else {
        base.fg_secondary
    };

    let undo_tip = locale.tr(
        "Undo (Cmd/Ctrl+Z)",
        "撤销 (Cmd/Ctrl+Z)",
        "復原 (Cmd/Ctrl+Z)",
    );
    let redo_tip = locale.tr(
        "Redo (Cmd/Ctrl+Shift+Z / Ctrl+Y)",
        "恢复 (Cmd/Ctrl+Shift+Z / Ctrl+Y)",
        "重做 (Cmd/Ctrl+Shift+Z / Ctrl+Y)",
    );

    view()
        .h(px(27.0))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(theme.sub_well_bg)
        .border_1()
        .border_color(base.card_border)
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .flex_shrink_0()
        .child(
            view().tooltip(tonal_tooltip(undo_tip, base)).child(
                button()
                    .disabled(undo_disabled)
                    .on_press(move || b_undo.send(OfficeUiCommand::Undo))
                    .size(px(22.0))
                    .rounded(px(6.0))
                    .hover(move |s| {
                        if undo_disabled {
                            s
                        } else {
                            s.bg(base.surface_hover)
                        }
                    })
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .child(svg(icons::rotate_ccw()).size(px(12.5)).text_color(undo_fg)),
            ),
        )
        .child(
            view().tooltip(tonal_tooltip(redo_tip, base)).child(
                button()
                    .disabled(redo_disabled)
                    .on_press(move || b_redo.send(OfficeUiCommand::Redo))
                    .size(px(22.0))
                    .rounded(px(6.0))
                    .hover(move |s| {
                        if redo_disabled {
                            s
                        } else {
                            s.bg(base.surface_hover)
                        }
                    })
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .child(svg(icons::rotate_cw()).size(px(12.5)).text_color(redo_fg)),
            ),
        )
        .into_element()
}

fn render_sync_or_access_pill(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    if snap.external_disk_conflict {
        return status_pill(
            locale.tr("External update", "外部已更新", "外部已更新"),
            base.warning,
            true,
            base,
        )
        .into_element();
    }
    match doc.access_mode {
        OfficeAccessMode::Editable => {
            if snap.busy && doc.dirty {
                status_pill(
                    locale.tr("Saving", "正在保存", "正在儲存"),
                    base.info,
                    true,
                    base,
                )
                .into_element()
            } else if doc.dirty && snap.autosave_enabled {
                button()
                    .on_press(move || bridge.send(OfficeUiCommand::Save))
                    .rounded(px(999.0))
                    .flex_shrink_0()
                    .child(status_pill(
                        locale.tr(
                            "Autosave pending · Save",
                            "待自动保存 · 立即保存",
                            "待自動儲存 · 立即儲存",
                        ),
                        base.info,
                        true,
                        base,
                    ))
                    .into_element()
            } else if doc.dirty {
                button()
                    .on_press(move || bridge.send(OfficeUiCommand::Save))
                    .rounded(px(999.0))
                    .flex_shrink_0()
                    .child(status_pill(
                        locale.tr("Unsaved · Save", "未保存 · 点击落盘", "未儲存 · 點擊落盤"),
                        base.warning,
                        true,
                        base,
                    ))
                    .into_element()
            } else if snap.autosave_enabled {
                status_pill(
                    locale.tr("Auto-saved", "已自动保存", "已自動儲存"),
                    base.success,
                    true,
                    base,
                )
                .into_element()
            } else {
                status_pill(
                    locale.tr("Synced", "已同步", "已同步"),
                    base.success,
                    true,
                    base,
                )
                .into_element()
            }
        }
        OfficeAccessMode::TemplateDefaultNew { .. } => status_pill(
            locale.tr("Template", "模板保护", "範本保護"),
            base.info,
            true,
            base,
        )
        .into_element(),
        OfficeAccessMode::ReadOnlyMacroPackage => status_pill(
            locale.tr(
                "Read-only · Macro isolated",
                "只读 · 宏隔离保护",
                "唯讀 · 巨集隔離保護",
            ),
            base.warning,
            true,
            base,
        )
        .into_element(),
        OfficeAccessMode::ReadOnlySignedPackage => status_pill(
            locale.tr("Read-only · Signed", "只读 · 已签名", "唯讀 · 已簽章"),
            base.info,
            true,
            base,
        )
        .into_element(),
        OfficeAccessMode::ReadOnlyFormat => {
            muted_pill(locale.tr("Read-only", "只读预览", "唯讀預覽"), false, base).into_element()
        }
    }
}

fn render_trailing_cta(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    match doc.access_mode {
        OfficeAccessMode::TemplateDefaultNew { .. } => primary_btn(
            locale.tr("New from template", "以此模板新建", "以此範本新建"),
            Some(icons::plus()),
            snap.busy,
            27.0,
            base,
            move || bridge.send(OfficeUiCommand::InstantiateFromTemplate),
        ),
        OfficeAccessMode::ReadOnlyMacroPackage => primary_btn(
            locale.tr("Save macro-free copy", "另存为无宏副本", "另存為無巨集副本"),
            Some(icons::shield()),
            snap.busy,
            27.0,
            base,
            move || bridge.send(OfficeUiCommand::SaveMacroFreeCopy),
        ),
        _ => {
            if doc.can_export_pdf {
                secondary_btn(
                    locale.tr("Export PDF", "导出 PDF", "匯出 PDF"),
                    Some(icons::download()),
                    snap.busy,
                    false,
                    27.0,
                    base,
                    move || bridge.send(OfficeUiCommand::ExportArtifact(OfficeExportFormat::Pdf)),
                )
            } else if doc.engine == OfficeEngineFamily::Metafile {
                secondary_btn(
                    locale.tr("Export SVG", "导出 SVG", "匯出 SVG"),
                    Some(icons::download()),
                    snap.busy,
                    false,
                    27.0,
                    base,
                    move || bridge.send(OfficeUiCommand::ExportArtifact(OfficeExportFormat::Svg)),
                )
            } else {
                secondary_btn(
                    locale.tr("Save as", "另存为", "另存新檔"),
                    Some(icons::download()),
                    snap.busy,
                    false,
                    27.0,
                    base,
                    move || bridge.send(OfficeUiCommand::SaveAs),
                )
            }
        }
    }
}

fn render_git_diff_toolbar(
    snap: &OfficeUiSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let title = if !snap.display_title.is_empty() {
        snap.display_title.clone()
    } else {
        snap.relative_path.clone().unwrap_or_default()
    };

    let left = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_w(px(0.0))
        .flex_1()
        .child(
            text(title)
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(base.fg)
                .truncate(),
        );

    let mut right = view().flex_row().items_center().gap(px(6.0));
    if snap.system_open_available {
        right = right.child(secondary_btn(
            locale.tr("Open in system app", "系统打开", "系統開啟"),
            Some(icons::external_link()),
            false,
            false,
            27.0,
            base,
            move || bridge.send(OfficeUiCommand::OpenInSystemApp),
        ));
    }

    view()
        .w_full()
        .h(px(TOOLBAR_HEIGHT_PX))
        .px(px(12.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .bg(base.card_surface)
        .border_b_1()
        .border_color(base.divider_border)
        .child(left)
        .child(right)
        .into_element()
}
