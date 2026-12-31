//! Single-row `38 px` adaptive Office header toolbar & overflow menu trigger.
//!
//! Enforces Vibex copy & control discipline:
//! - Zero trailing ellipses (`…` or `...`) on any command or menu item.
//! - One context-primary CTA at most; quiet `ghost_btn` / `icon_btn` for tools.
//! - Semantic status pills pair color dots with explicit localized text.

use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;
use vibex_core::{
    OfficeAccessMode, OfficeDocumentSnapshot, OfficeEngineFamily, OfficeExportFormat,
};
use vibex_nsh_ui::{
    ghost_btn, icon_btn, icons, muted_pill, primary_btn, secondary_btn, status_pill,
};

use crate::{
    bridge::{OfficeBridge, OfficeSurfaceMode, OfficeUiCommand, OfficeUiSnapshot},
    theme::{OfficeTheme, TOOLBAR_HEIGHT_PX},
};

pub fn render_toolbar(
    snap: &OfficeUiSnapshot,
    theme: OfficeTheme,
    more_anchor: &ElementRef,
    more_open: Signal<bool>,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;

    let mut left = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .min_w(px(0.0))
        .flex_1();

    if snap.mode == OfficeSurfaceMode::Workbench && !is_metafile_only(snap) {
        let b_nav = Arc::clone(&bridge);
        left = left.child(ghost_btn(
            locale.tr("Outline", "导航", "導覽"),
            Some(icons::layers()),
            snap.navigator_open && !snap.compact_mode,
            false,
            28.0,
            base,
            move || b_nav.send(OfficeUiCommand::ToggleNavigator),
        ));
    }

    let title = if !snap.display_title.is_empty() {
        snap.display_title.clone()
    } else {
        snap.relative_path.clone().unwrap_or_else(|| {
            locale
                .tr("Untitled document", "未命名文档", "未命名文件")
                .to_owned()
        })
    };
    left = left.child(
        text(title)
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(base.fg)
            .truncate(),
    );

    if let Some(doc) = snap.document.as_ref() {
        left = left.child(render_access_or_dirty_pill(snap, doc, theme));
    }

    let pending_count = snap.pending_proposal_count();
    if pending_count > 0 {
        let label = locale.tr_fmt(
            "{n} pending",
            "{n} 项待审阅",
            "{n} 項待審閱",
            &[("n", pending_count.to_string())],
        );
        left = left.child(status_pill(label, base.warning, true, base));
    }

    let mut right = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .flex_shrink_0();

    if snap.mode == OfficeSurfaceMode::GitDiff {
        if snap.system_open_available {
            let b_open = Arc::clone(&bridge);
            right = right.child(secondary_btn(
                locale.tr("Open in system app", "系统打开", "系統開啟"),
                Some(icons::external_link()),
                false,
                false,
                28.0,
                base,
                move || b_open.send(OfficeUiCommand::OpenInSystemApp),
            ));
        }
        return toolbar_shell(left, right, theme);
    }

    if let Some(doc) = snap.document.as_ref() {
        // Undo / Redo for editable sessions.
        if doc.access_mode.allows_in_place_save() && !snap.compact_mode {
            let b_undo = Arc::clone(&bridge);
            let b_redo = Arc::clone(&bridge);
            right = right
                .child(icon_btn(
                    icons::rotate_ccw(),
                    28.0,
                    14.0,
                    base.fg_secondary,
                    !doc.can_undo || snap.busy,
                    base,
                    move || b_undo.send(OfficeUiCommand::Undo),
                ))
                .child(icon_btn(
                    icons::refresh(),
                    28.0,
                    14.0,
                    base.fg_secondary,
                    !doc.can_redo || snap.busy,
                    base,
                    move || b_redo.send(OfficeUiCommand::Redo),
                ));
        }

        // Zoom cluster (`-`, `100%`, `+`) for paginated/slide/metafile views.
        if matches!(
            doc.engine,
            OfficeEngineFamily::Docx | OfficeEngineFamily::Pptx | OfficeEngineFamily::Metafile
        ) {
            let cur_zoom = snap.zoom_percent;
            let b_out = Arc::clone(&bridge);
            let b_reset = Arc::clone(&bridge);
            let b_in = Arc::clone(&bridge);
            right = right
                .child(icon_btn(
                    icons::minus(),
                    26.0,
                    13.0,
                    base.fg_secondary,
                    cur_zoom <= 50,
                    base,
                    move || {
                        b_out.send(OfficeUiCommand::SetZoomPercent(
                            cur_zoom.saturating_sub(25).max(50),
                        ))
                    },
                ))
                .child(
                    button()
                        .on_press(move || b_reset.send(OfficeUiCommand::FitZoomWidth))
                        .h(px(26.0))
                        .px(px(6.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .hover(move |s| s.bg(base.surface_hover))
                        .child(
                            text(format!("{cur_zoom}%"))
                                .text_size(px(11.5))
                                .tabular_nums()
                                .text_color(base.fg_secondary),
                        ),
                )
                .child(icon_btn(
                    icons::plus(),
                    26.0,
                    13.0,
                    base.fg_secondary,
                    cur_zoom >= 300,
                    base,
                    move || b_in.send(OfficeUiCommand::SetZoomPercent((cur_zoom + 25).min(300))),
                ));
        }

        // Find toggle (`Cmd/Ctrl+F`).
        if !matches!(doc.engine, OfficeEngineFamily::Metafile) {
            let b_find = Arc::clone(&bridge);
            let next_find = !snap.find_open;
            right = right.child(icon_btn(
                icons::search(),
                28.0,
                14.0,
                if snap.find_open {
                    base.primary
                } else {
                    base.fg_secondary
                },
                false,
                base,
                move || b_find.send(OfficeUiCommand::SetFindOpen(next_find)),
            ));
        }

        // Review proposals drawer toggle.
        if !doc.proposals.is_empty() {
            let b_rev = Arc::clone(&bridge);
            let label = if pending_count > 0 {
                format!(
                    "{} ({pending_count})",
                    locale.tr("Review proposals", "审阅提案", "審閱提案")
                )
            } else {
                locale
                    .tr("Review proposals", "审阅提案", "審閱提案")
                    .to_owned()
            };
            right = right.child(ghost_btn(
                label,
                Some(icons::sparkles()),
                snap.review_drawer_open,
                false,
                28.0,
                base,
                move || b_rev.send(OfficeUiCommand::ToggleReviewDrawer),
            ));
        }

        // Context-primary CTA (at most one primary commitment per surface).
        right = right.child(render_context_primary_cta(
            snap,
            doc,
            theme,
            Arc::clone(&bridge),
        ));

        // Quiet `More` dropdown trigger.
        let more_is_open = more_open.get();
        right = right.child(view().element_ref(more_anchor).child(icon_btn(
            icons::more_horizontal(),
            28.0,
            15.0,
            if more_is_open {
                base.fg
            } else {
                base.fg_secondary
            },
            false,
            base,
            move || more_open.set(!more_open.get_untracked()),
        )));
    } else if snap.system_open_available {
        let b_sys = Arc::clone(&bridge);
        right = right.child(secondary_btn(
            locale.tr("Open in system app", "系统打开", "系統開啟"),
            Some(icons::external_link()),
            false,
            false,
            28.0,
            base,
            move || b_sys.send(OfficeUiCommand::OpenInSystemApp),
        ));
    }

    toolbar_shell(left, right, theme)
}

fn toolbar_shell(left: View, right: View, theme: OfficeTheme) -> AnyElement {
    let base = theme.base;
    view()
        .w_full()
        .h(px(TOOLBAR_HEIGHT_PX))
        .px(px(12.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .bg(base.card_surface)
        .border_b_1()
        .border_color(base.divider_border)
        .child(left)
        .child(right)
        .into_element()
}

fn render_access_or_dirty_pill(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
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
            if doc.dirty {
                status_pill(
                    locale.tr("Unsaved", "未保存", "未儲存"),
                    base.info,
                    true,
                    base,
                )
                .into_element()
            } else {
                muted_pill(doc.detected_extension.to_ascii_uppercase(), true, base).into_element()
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
                "Read-only · Macro protected",
                "只读 · 含宏保护",
                "唯讀 · 含巨集保護",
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

fn render_context_primary_cta(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    match doc.access_mode {
        OfficeAccessMode::Editable => {
            if doc.dirty {
                primary_btn(
                    locale.tr("Save", "保存", "儲存"),
                    Some(icons::check()),
                    snap.busy,
                    28.0,
                    base,
                    move || bridge.send(OfficeUiCommand::Save),
                )
            } else if doc.can_export_pdf {
                secondary_btn(
                    locale.tr("Export PDF", "导出 PDF", "匯出 PDF"),
                    Some(icons::download()),
                    snap.busy,
                    false,
                    28.0,
                    base,
                    move || bridge.send(OfficeUiCommand::ExportArtifact(OfficeExportFormat::Pdf)),
                )
            } else {
                secondary_btn(
                    locale.tr("Open in system app", "系统打开", "系統開啟"),
                    Some(icons::external_link()),
                    !snap.system_open_available,
                    false,
                    28.0,
                    base,
                    move || bridge.send(OfficeUiCommand::OpenInSystemApp),
                )
            }
        }
        OfficeAccessMode::TemplateDefaultNew { .. } => primary_btn(
            locale.tr("New from template", "以此模板新建", "以此範本新建"),
            Some(icons::plus()),
            snap.busy,
            28.0,
            base,
            move || bridge.send(OfficeUiCommand::InstantiateFromTemplate),
        ),
        OfficeAccessMode::ReadOnlyMacroPackage => primary_btn(
            locale.tr("Save macro-free copy", "另存为无宏副本", "另存為無巨集副本"),
            Some(icons::shield()),
            snap.busy,
            28.0,
            base,
            move || bridge.send(OfficeUiCommand::SaveMacroFreeCopy),
        ),
        OfficeAccessMode::ReadOnlySignedPackage | OfficeAccessMode::ReadOnlyFormat => {
            if doc.engine == OfficeEngineFamily::Metafile {
                secondary_btn(
                    locale.tr("Export SVG", "导出 SVG", "匯出 SVG"),
                    Some(icons::download()),
                    snap.busy,
                    false,
                    28.0,
                    base,
                    move || bridge.send(OfficeUiCommand::ExportArtifact(OfficeExportFormat::Svg)),
                )
            } else {
                secondary_btn(
                    locale.tr("Open in system app", "系统打开", "系統開啟"),
                    Some(icons::external_link()),
                    !snap.system_open_available,
                    false,
                    28.0,
                    base,
                    move || bridge.send(OfficeUiCommand::OpenInSystemApp),
                )
            }
        }
    }
}

fn is_metafile_only(snap: &OfficeUiSnapshot) -> bool {
    snap.document
        .as_ref()
        .is_some_and(|d| d.engine == OfficeEngineFamily::Metafile)
}
