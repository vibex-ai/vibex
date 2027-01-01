//! Cross-platform Native Shell (`nsh`) Spatial Office Workbench (`vibex-office-ui`).
//!
//! # Architectural Invariants
//! - `#![forbid(unsafe_code)]` with zero `gpui`, `nsh-platform-gpui`,
//!   `vibex-office`, or `vibex-desktop-runtime` dependencies so the exact same
//!   views mount inside Desktop (`apps/desktop`) and Native Mobile (`apps/mobile`).
//! - O(1) pointer-equality `PtrEqArc` snapshots across [`OfficeBridge`].
//! - Concentric floating-island spatial layout (`Left Structural Island`,
//!   `Top 3-Mode Header`, `Right Review Stream Island`, and `Bottom Concentric
//!   Floating Capsules`) with semantic tokens across all 36 light/dark themes,
//!   zero trailing ellipses (`…`) on commands, and LIFO `Escape` dismissal.

#![forbid(unsafe_code)]

pub mod bridge;
pub mod diff_view;
pub mod docx_stage;
pub mod metafile_stage;
pub mod navigator;
pub mod overlays;
pub mod pptx_stage;
pub mod review_drawer;
pub mod status_bar;
pub mod theme;
pub mod toolbar;
pub mod xlsx_grid;

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_core::prelude::*;
use vibex_core::{
    OfficeCreateKind, OfficeDocumentSnapshot, OfficeEngineFamily, OfficeFormatSummary,
};
use vibex_nsh_ui::{bottom_sheet_drawer, empty_state, icons, primary_btn, secondary_btn};

pub use crate::bridge::{
    OFFICE_FAST_CANVAS_COMPONENT, OfficeActiveSelection, OfficeBridge, OfficeContentPhase,
    OfficeDocxViewLayout, OfficeGitDiffTab, OfficeInteractionMode, OfficeMetafileBackdrop,
    OfficePptxViewLayout, OfficePreparedMetafile, OfficePreparedProposalDiff,
    OfficeRenderedPageEntry, OfficeReviewFilter, OfficeReviewNote, OfficeSurfaceMode,
    OfficeUiCommand, OfficeUiSnapshot, PtrEqArc,
};
pub use crate::status_bar::OfficeDockPopover;
pub use crate::theme::{
    COMPACT_BREAKPOINT_PX, FLOATING_BOTTOM_CLEARANCE_PX, FLOATING_EDGE_INSET_PX,
    FORMULA_BAR_HEIGHT_PX, NAVIGATOR_WIDTH_PX, OfficeTheme, REVIEW_DRAWER_WIDTH_PX,
    STATUS_BAR_HEIGHT_PX, TOOLBAR_HEIGHT_PX,
};

use crate::{
    diff_view::render_git_diff_stage,
    docx_stage::render_docx_stage,
    metafile_stage::render_metafile_stage,
    navigator::render_navigator,
    overlays::{
        render_edit_refusal_banner, render_external_conflict_banner, render_find_bar,
        render_floating_ai_popover, render_floating_note_popover, render_font_substitution_popover,
        render_more_menu_overlay, render_place_jump_popover,
    },
    pptx_stage::render_pptx_stage,
    review_drawer::render_review_drawer,
    status_bar::{render_bottom_floating_dock, render_dock_popover_overlay},
    toolbar::render_toolbar,
    xlsx_grid::render_xlsx_stage,
};

fn use_office_bridge() -> (Arc<OfficeBridge>, Signal<Arc<OfficeUiSnapshot>>) {
    vibex_nsh_ui::use_bridge_snapshot()
}

/// Root NSH component mounted inside Desktop `CodeWorkbench` Office tabs,
/// Git Office Semantic Diff tabs, and `Bot Live Stage`.
#[component]
pub fn OfficeWorkbenchRoot() -> impl IntoElement {
    let (bridge, snapshot) = use_office_bridge();
    mount_office_workbench_tree(bridge, snapshot)
}

/// Mounts the exact same reactive Office workbench directly from an explicit
/// [`OfficeBridge`] handle (used by Native Mobile screens inside an existing
/// NSH application tree without requiring a separate `EngineContext`).
pub fn render_office_workbench_with_bridge(bridge: Arc<OfficeBridge>) -> AnyElement {
    let snapshot = signal(bridge.latest_snapshot());
    let mut rx = bridge.subscribe_snapshots();
    spawn(async move {
        while let Some(mut next) = rx.next().await {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            snapshot.set(next);
        }
    });
    mount_office_workbench_tree(bridge, snapshot).into_element()
}

fn mount_office_workbench_tree(
    bridge: Arc<OfficeBridge>,
    snapshot: Signal<Arc<OfficeUiSnapshot>>,
) -> impl IntoElement {
    let place_open = signal(false);
    let more_open = signal(false);
    let font_popover_open = signal(false);
    let dock_popover = signal(OfficeDockPopover::None);
    let ai_popover_open = signal(false);
    let ai_prompt_draft = signal(String::new());
    let note_popover_open = signal(false);
    let note_draft = signal(String::new());

    let inline_edit_open = signal(false);
    let inline_edit_draft = signal(String::new());
    let name_box_editing = signal(false);
    let name_box_draft = signal(String::new());
    let formula_editing = signal(false);
    let formula_draft = signal(String::new());
    let notes_editing = signal(false);
    let notes_draft = signal(String::new());
    let viewport_width = signal(1180.0_f32);

    let place_anchor = element_ref();
    let more_anchor = element_ref();
    let font_anchor = element_ref();

    // Standard desktop keyboard shortcuts.
    {
        let b = Arc::clone(&bridge);
        on_key("mod+s", move |_| b.send(OfficeUiCommand::Save));
    }
    {
        let b = Arc::clone(&bridge);
        on_key("mod+z", move |_| b.send(OfficeUiCommand::Undo));
    }
    {
        let b = Arc::clone(&bridge);
        on_key("shift+mod+z", move |_| b.send(OfficeUiCommand::Redo));
    }
    {
        let b = Arc::clone(&bridge);
        on_key("mod+f", move |_| {
            let currently_open = snapshot.with_untracked(|s| s.find_open);
            b.send(OfficeUiCommand::SetFindOpen(!currently_open));
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("alt+q", move |_| {
            if let Some(anchor) =
                snapshot.with_untracked(|s| s.selection.as_ref().map(|sel| sel.anchor.clone()))
            {
                b.send(OfficeUiCommand::QuoteSelectionToChat { anchor });
            }
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("[", move |_| b.send(OfficeUiCommand::ToggleNavigator));
    }
    {
        let b = Arc::clone(&bridge);
        on_key("]", move |_| b.send(OfficeUiCommand::ToggleReviewDrawer));
    }
    {
        let b = Arc::clone(&bridge);
        on_key("mod+=", move |_| {
            let cur = snapshot.with_untracked(|s| s.zoom_percent);
            b.send(OfficeUiCommand::SetZoomPercent((cur + 25).min(300)));
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("mod+-", move |_| {
            let cur = snapshot.with_untracked(|s| s.zoom_percent);
            b.send(OfficeUiCommand::SetZoomPercent(
                cur.saturating_sub(25).max(50),
            ));
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("mod+0", move |_| b.send(OfficeUiCommand::FitZoomWidth));
    }
    {
        on_key("f2", move |_| {
            let seed = snapshot.with_untracked(|s| {
                let editable_doc = s
                    .document
                    .as_ref()
                    .is_some_and(|d| d.access_mode.allows_in_place_save())
                    && s.effective_interaction_mode() == OfficeInteractionMode::Edit;
                let engine = s.document.as_ref().map(|d| d.engine);
                s.selection.as_ref().and_then(|sel| {
                    (editable_doc && sel.editable)
                        .then(|| (engine, sel.formula_or_raw.clone().unwrap_or_default()))
                })
            });
            if let Some((engine, text_val)) = seed {
                if engine == Some(OfficeEngineFamily::Xlsx) {
                    formula_draft.set(text_val);
                    formula_editing.set(true);
                } else {
                    ai_popover_open.set(false);
                    note_popover_open.set(false);
                    inline_edit_draft.set(text_val);
                    inline_edit_open.set(true);
                }
            }
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("tab", move |_| {
            let in_form = snapshot.with_untracked(|s| {
                s.form_fill_highlight
                    || s.selection
                        .as_ref()
                        .is_some_and(|sel| sel.anchor.starts_with("sdt:"))
            });
            if in_form {
                b.send(OfficeUiCommand::StepFormField { forward: true });
            }
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("shift+tab", move |_| {
            let in_form = snapshot.with_untracked(|s| {
                s.form_fill_highlight
                    || s.selection
                        .as_ref()
                        .is_some_and(|sel| sel.anchor.starts_with("sdt:"))
            });
            if in_form {
                b.send(OfficeUiCommand::StepFormField { forward: false });
            }
        });
    }
    {
        let b = Arc::clone(&bridge);
        on_key("escape", move |_| {
            // Deterministic LIFO dismissal across anchored menus, popovers, inline editors,
            // presentation playback, search, selection, and review island.
            if place_open.get_untracked() {
                place_open.set(false);
            } else if more_open.get_untracked() {
                more_open.set(false);
            } else if font_popover_open.get_untracked() {
                font_popover_open.set(false);
            } else if dock_popover.get_untracked() != OfficeDockPopover::None {
                dock_popover.set(OfficeDockPopover::None);
            } else if ai_popover_open.get_untracked() {
                ai_popover_open.set(false);
            } else if note_popover_open.get_untracked() {
                note_popover_open.set(false);
            } else if inline_edit_open.get_untracked() {
                inline_edit_open.set(false);
            } else if formula_editing.get_untracked() {
                formula_editing.set(false);
            } else if name_box_editing.get_untracked() {
                name_box_editing.set(false);
            } else if notes_editing.get_untracked() {
                notes_editing.set(false);
            } else if snapshot
                .with_untracked(|s| s.pptx_layout == OfficePptxViewLayout::Presentation)
            {
                b.send(OfficeUiCommand::SetPptxLayout(
                    OfficePptxViewLayout::SingleSlide,
                ));
            } else if snapshot.with_untracked(|s| s.find_open) {
                b.send(OfficeUiCommand::SetFindOpen(false));
            } else if snapshot.with_untracked(|s| s.selection.is_some()) {
                b.send(OfficeUiCommand::ClearSelection);
            } else if snapshot.with_untracked(|s| s.review_drawer_open) {
                b.send(OfficeUiCommand::ToggleReviewDrawer);
            }
        });
    }

    view()
        .w_full()
        .h_full()
        .on_layout(move |bounds: &Bounds<Points>| {
            if bounds.size.width.0 > 0.0 {
                viewport_width.set(bounds.size.width.0);
            }
        })
        .child(dynamic(move || {
            let mut snap = (*snapshot.get()).clone();
            if viewport_width.get() < COMPACT_BREAKPOINT_PX {
                snap.compact_mode = true;
            }
            let theme = OfficeTheme::from_snapshot(&snap);
            let base = theme.base;
            let in_presentation = snap.mode == OfficeSurfaceMode::Workbench
                && snap
                    .document
                    .as_ref()
                    .is_some_and(|d| d.engine == OfficeEngineFamily::Pptx)
                && snap.pptx_layout == OfficePptxViewLayout::Presentation;

            let mut root = view().w_full().h_full().flex_col().bg(base.canvas_bg);

            if !in_presentation {
                root = root.child(render_toolbar(
                    &snap,
                    theme,
                    &place_anchor,
                    place_open,
                    &more_anchor,
                    more_open,
                    Arc::clone(&bridge),
                ));

                if snap.external_disk_conflict {
                    root = root.child(render_external_conflict_banner(
                        &snap,
                        theme,
                        Arc::clone(&bridge),
                    ));
                }
                if let Some(refusal) = snap.edit_refusal.as_ref() {
                    root = root.child(render_edit_refusal_banner(
                        &snap,
                        refusal,
                        theme,
                        Arc::clone(&bridge),
                    ));
                }
                if snap.find_open {
                    root = root.child(render_find_bar(&snap, theme, Arc::clone(&bridge)));
                }
            }

            root = root.child(render_body_region(
                &snap,
                dock_popover,
                ai_popover_open,
                ai_prompt_draft,
                note_popover_open,
                note_draft,
                &font_anchor,
                font_popover_open,
                inline_edit_open,
                inline_edit_draft,
                name_box_editing,
                name_box_draft,
                formula_editing,
                formula_draft,
                notes_editing,
                notes_draft,
                theme,
                Arc::clone(&bridge),
            ));

            // Anchored top-level menus & mobile bottom-sheet review drawer.
            if place_open.get()
                && let Some(doc) = snap.document.as_ref()
            {
                root = root.child(render_place_jump_popover(
                    &snap,
                    doc,
                    &place_anchor,
                    place_open,
                    theme,
                    Arc::clone(&bridge),
                ));
            }
            if more_open.get()
                && let Some(doc) = snap.document.as_ref()
            {
                root = root.child(render_more_menu_overlay(
                    &snap,
                    doc,
                    &more_anchor,
                    more_open,
                    theme,
                    Arc::clone(&bridge),
                ));
            }
            if font_popover_open.get()
                && let Some(doc) = snap.document.as_ref()
            {
                root = root.child(render_font_substitution_popover(
                    &snap,
                    doc,
                    &font_anchor,
                    font_popover_open,
                    theme,
                ));
            }
            if snap.compact_mode
                && snap.review_drawer_open
                && let Some(doc) = snap.document.as_ref()
            {
                let b_close = Arc::clone(&bridge);
                root = root.child(bottom_sheet_drawer(
                    snap.locale.tr("Review stream", "审阅流", "審閱流"),
                    None,
                    520.0,
                    render_review_drawer(&snap, doc, note_draft, theme, Arc::clone(&bridge)),
                    None,
                    base,
                    move || b_close.send(OfficeUiCommand::ToggleReviewDrawer),
                ));
            }

            root.into_element()
        }))
}

#[allow(clippy::too_many_arguments)]
fn render_body_region(
    snap: &OfficeUiSnapshot,
    dock_popover: Signal<OfficeDockPopover>,
    ai_popover_open: Signal<bool>,
    ai_prompt_draft: Signal<String>,
    note_popover_open: Signal<bool>,
    note_draft: Signal<String>,
    font_anchor: &ElementRef,
    font_popover_open: Signal<bool>,
    inline_edit_open: Signal<bool>,
    inline_edit_draft: Signal<String>,
    name_box_editing: Signal<bool>,
    name_box_draft: Signal<String>,
    formula_editing: Signal<bool>,
    formula_draft: Signal<String>,
    notes_editing: Signal<bool>,
    notes_draft: Signal<String>,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;

    if snap.mode == OfficeSurfaceMode::GitDiff {
        return view()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .child(render_git_diff_stage(snap, theme, bridge))
            .into_element();
    }

    match &snap.phase {
        OfficeContentPhase::Empty => {
            let b_docx = Arc::clone(&bridge);
            let b_xlsx = Arc::clone(&bridge);
            let b_pptx = bridge;
            let create_actions = view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(secondary_btn(
                    locale.tr("New .docx", "新建 .docx", "新增 .docx"),
                    Some(icons::plus()),
                    false,
                    false,
                    28.0,
                    base,
                    move || {
                        b_docx.send(OfficeUiCommand::CreateBlankDocument(OfficeCreateKind::Docx))
                    },
                ))
                .child(secondary_btn(
                    locale.tr("New .xlsx", "新建 .xlsx", "新增 .xlsx"),
                    Some(icons::plus()),
                    false,
                    false,
                    28.0,
                    base,
                    move || {
                        b_xlsx.send(OfficeUiCommand::CreateBlankDocument(OfficeCreateKind::Xlsx))
                    },
                ))
                .child(secondary_btn(
                    locale.tr("New .pptx", "新建 .pptx", "新增 .pptx"),
                    Some(icons::plus()),
                    false,
                    false,
                    28.0,
                    base,
                    move || {
                        b_pptx.send(OfficeUiCommand::CreateBlankDocument(OfficeCreateKind::Pptx))
                    },
                ))
                .into_element();

            view()
                .flex_1()
                .w_full()
                .p(px(24.0))
                .child(empty_state(
                    icons::file_text(),
                    locale.tr("No Office document open", "未打开办公文档", "未開啟辦公文件"),
                    Some(
                        locale
                            .tr(
                                "Select a .docx, .xlsx, .pptx, template, or .emf/.wmf file, or create a blank document.",
                                "从工作区选择办公文件或直接创建空白文档、工作簿与演示文稿。",
                                "從工作區選取辦公檔案或直接建立空白文件、活頁簿與簡報。",
                            )
                            .to_owned(),
                    ),
                    Some(create_actions),
                    base,
                ))
                .into_element()
        }
        OfficeContentPhase::Loading => view()
            .flex_1()
            .w_full()
            .p(px(24.0))
            .child(empty_state(
                icons::file_text(),
                locale.tr(
                    "Opening Office document",
                    "正在打开办公文档",
                    "正在開啟辦公文件",
                ),
                None,
                None,
                base,
            ))
            .into_element(),
        OfficeContentPhase::Closed => view()
            .flex_1()
            .w_full()
            .p(px(24.0))
            .child(empty_state(
                icons::archive(),
                locale.tr(
                    "Office document closed",
                    "办公文档已关闭并释放内存",
                    "辦公文件已關閉並釋放記憶體",
                ),
                None,
                None,
                base,
            ))
            .into_element(),
        OfficeContentPhase::Error { code, message } => {
            let b_retry = Arc::clone(&bridge);
            let b_sys = bridge;
            let mut actions = view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(primary_btn(
                    locale.tr("Retry", "重试", "重試"),
                    Some(icons::refresh()),
                    false,
                    28.0,
                    base,
                    move || b_retry.send(OfficeUiCommand::RetryLoad),
                ));
            if snap.system_open_available {
                actions = actions.child(secondary_btn(
                    locale.tr("Open in system app", "系统打开", "系統開啟"),
                    Some(icons::external_link()),
                    false,
                    false,
                    28.0,
                    base,
                    move || b_sys.send(OfficeUiCommand::OpenInSystemApp),
                ));
            }
            view()
                .flex_1()
                .w_full()
                .p(px(24.0))
                .child(empty_state(
                    icons::alert_triangle(),
                    locale.tr(
                        "Could not open Office document",
                        "无法打开办公文档",
                        "無法開啟辦公文件",
                    ),
                    Some(format!("{message} ({code})")),
                    Some(actions.into_element()),
                    base,
                ))
                .into_element()
        }
        OfficeContentPhase::Ready => {
            let Some(doc) = snap.document.as_ref() else {
                return view().flex_1().w_full().into_element();
            };

            let is_unsupported = matches!(
                doc.engine,
                OfficeEngineFamily::VsdxReserved | OfficeEngineFamily::LegacyUnsupported
            ) || matches!(doc.summary, OfficeFormatSummary::Unsupported(_));
            let in_presentation = doc.engine == OfficeEngineFamily::Pptx
                && snap.pptx_layout == OfficePptxViewLayout::Presentation;

            let stage_el = match doc.engine {
                OfficeEngineFamily::Docx => render_docx_stage(
                    snap,
                    doc,
                    inline_edit_open,
                    inline_edit_draft,
                    ai_popover_open,
                    note_popover_open,
                    theme,
                    Arc::clone(&bridge),
                ),
                OfficeEngineFamily::Xlsx | OfficeEngineFamily::OdsReadOnly => render_xlsx_stage(
                    snap,
                    doc,
                    name_box_editing,
                    name_box_draft,
                    formula_editing,
                    formula_draft,
                    ai_popover_open,
                    note_popover_open,
                    theme,
                    Arc::clone(&bridge),
                ),
                OfficeEngineFamily::Pptx => render_pptx_stage(
                    snap,
                    doc,
                    inline_edit_open,
                    inline_edit_draft,
                    notes_editing,
                    notes_draft,
                    ai_popover_open,
                    note_popover_open,
                    theme,
                    Arc::clone(&bridge),
                ),
                OfficeEngineFamily::Metafile => {
                    render_metafile_stage(snap, theme, Arc::clone(&bridge))
                }
                OfficeEngineFamily::VsdxReserved | OfficeEngineFamily::LegacyUnsupported => {
                    render_unsupported_stage(snap, doc, theme, Arc::clone(&bridge))
                }
            };

            let mut spatial = view()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .relative()
                .overflow_hidden()
                .bg(theme.stage_well_bg)
                .child(stage_el);

            if !is_unsupported && !in_presentation {
                if snap.navigator_open
                    && !snap.compact_mode
                    && doc.engine != OfficeEngineFamily::Metafile
                {
                    spatial =
                        spatial.child(render_navigator(snap, doc, theme, Arc::clone(&bridge)));
                }

                if snap.review_drawer_open && !snap.compact_mode {
                    spatial = spatial.child(render_review_drawer(
                        snap,
                        doc,
                        note_draft,
                        theme,
                        Arc::clone(&bridge),
                    ));
                }

                let active_dock_pop = dock_popover.get();
                if active_dock_pop != OfficeDockPopover::None {
                    spatial = spatial.child(render_dock_popover_overlay(
                        snap,
                        active_dock_pop,
                        dock_popover,
                        theme,
                        Arc::clone(&bridge),
                    ));
                }
                if ai_popover_open.get() {
                    spatial = spatial.child(render_floating_ai_popover(
                        snap,
                        doc,
                        ai_popover_open,
                        ai_prompt_draft,
                        theme,
                        Arc::clone(&bridge),
                    ));
                }
                if note_popover_open.get() {
                    spatial = spatial.child(render_floating_note_popover(
                        snap,
                        doc,
                        note_popover_open,
                        note_draft,
                        theme,
                        Arc::clone(&bridge),
                    ));
                }

                spatial = spatial.child(render_bottom_floating_dock(
                    snap,
                    doc,
                    theme,
                    dock_popover,
                    ai_popover_open,
                    note_popover_open,
                    font_anchor,
                    font_popover_open,
                    bridge,
                ));
            }

            spatial.into_element()
        }
    }
}

fn render_unsupported_stage(
    snap: &OfficeUiSnapshot,
    doc: &OfficeDocumentSnapshot,
    theme: OfficeTheme,
    bridge: Arc<OfficeBridge>,
) -> AnyElement {
    let locale = snap.locale;
    let base = theme.base;
    let detail = match &doc.summary {
        OfficeFormatSummary::Unsupported(u) if u.reason_code.contains("legacy") => locale.tr(
            "Legacy binary .doc / .xls / .ppt files are not edited in-app. Open in your system office suite or convert to OOXML (.docx / .xlsx / .pptx).",
            "传统二进制 .doc / .xls / .ppt 格式不在内置引擎中解析，可使用系统办公应用打开或另存为 .docx / .xlsx / .pptx。",
            "傳統二進位 .doc / .xls / .ppt 格式不在內建引擎中解析，可使用系統辦公應用開啟或另存為 .docx / .xlsx / .pptx。",
        ),
        _ => locale.tr(
            "Visio (.vsdx) preview is reserved; open in a compatible desktop viewer.",
            "Visio (.vsdx) 预览已预留扩展槽位，当前可使用系统应用打开查看。",
            "Visio (.vsdx) 預覽已預留擴充槽位，目前可使用系統應用開啟檢視。",
        ),
    };
    let action = snap.system_open_available.then(|| {
        primary_btn(
            locale.tr("Open in system app", "系统打开", "系統開啟"),
            Some(icons::external_link()),
            false,
            28.0,
            base,
            move || bridge.send(OfficeUiCommand::OpenInSystemApp),
        )
    });
    view()
        .w_full()
        .h_full()
        .p(px(24.0))
        .bg(base.canvas_bg)
        .child(empty_state(
            icons::file_text(),
            format!(".{}", doc.detected_extension),
            Some(detail.to_owned()),
            action,
            base,
        ))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xlsx_grid::col_index_to_letters;
    use vibex_core::{
        OfficeAccessMode, OfficeDocxSummary, OfficeProposalChangeHunk, OfficeProposalId,
        OfficeProposalStatus, OfficeProposalSummary, OfficeSessionId, OfficeVariantRole,
    };

    #[test]
    fn ptr_eq_arc_compares_by_pointer_identity_in_o1() {
        let a = PtrEqArc::new(vec![1u8; 4096]);
        let a_clone = a.clone();
        let b = PtrEqArc::new(vec![1u8; 4096]);
        assert_eq!(a, a_clone);
        assert_ne!(a, b);
    }

    #[test]
    fn xlsx_column_index_converts_accurately_across_single_and_multi_letter_columns() {
        assert_eq!(col_index_to_letters(0), "A");
        assert_eq!(col_index_to_letters(25), "Z");
        assert_eq!(col_index_to_letters(26), "AA");
        assert_eq!(col_index_to_letters(27), "AB");
        assert_eq!(col_index_to_letters(51), "AZ");
        assert_eq!(col_index_to_letters(52), "BA");
        assert_eq!(col_index_to_letters(701), "ZZ");
        assert_eq!(col_index_to_letters(702), "AAA");
    }

    #[test]
    fn snapshot_tracks_pending_proposals_review_notes_and_human_scope() {
        let doc = OfficeDocumentSnapshot {
            session_id: OfficeSessionId::new(),
            workspace_id: None,
            path: Some("specs/contract.docx".to_owned()),
            detected_extension: "docx".to_owned(),
            engine: OfficeEngineFamily::Docx,
            role: OfficeVariantRole::Document,
            access_mode: OfficeAccessMode::Editable,
            doc_version: "abc-1".to_owned(),
            fs_revision: None,
            dirty: false,
            can_undo: false,
            can_redo: false,
            can_export_pdf: true,
            summary: OfficeFormatSummary::Docx(OfficeDocxSummary {
                body_paragraphs: 12,
                body_tables: 1,
                sections: 1,
                headers: 0,
                footers: 0,
                footnotes: 0,
                endnotes: 0,
                content_controls: 2,
            }),
            proposals: vec![
                OfficeProposalSummary {
                    proposal_id: OfficeProposalId::new(),
                    author: "Analyst (Bot)".to_owned(),
                    note: Some("Tighten liability cap".to_owned()),
                    status: OfficeProposalStatus::Pending,
                    base_version: "abc-1".to_owned(),
                    hunks: vec![OfficeProposalChangeHunk {
                        anchor: "p4".to_owned(),
                        before_excerpt: "Unlimited".to_owned(),
                        after_excerpt: "12 months fees".to_owned(),
                    }],
                    recalculated_cells: 0,
                    verify_report: None,
                },
                OfficeProposalSummary {
                    proposal_id: OfficeProposalId::new(),
                    author: "Analyst (Bot)".to_owned(),
                    note: None,
                    status: OfficeProposalStatus::Accepted,
                    base_version: "abc-0".to_owned(),
                    hunks: vec![OfficeProposalChangeHunk {
                        anchor: "p1".to_owned(),
                        before_excerpt: "Draft".to_owned(),
                        after_excerpt: "Final".to_owned(),
                    }],
                    recalculated_cells: 0,
                    verify_report: None,
                },
            ],
            font_substitutions: Vec::new(),
        };

        let notes = vec![OfficeReviewNote {
            id: 1,
            anchor: "p8".to_owned(),
            target_label: "导师预备清单".to_owned(),
            text: "补充案例时长标注".to_owned(),
            page_or_slide: Some(0),
            sheet_index: None,
        }];

        let snap = OfficeUiSnapshot {
            document: Some(PtrEqArc::new(doc)),
            review_notes: PtrEqArc::from_arc(Arc::from(notes)),
            selection: Some(OfficeActiveSelection {
                anchor: "p8".to_owned(),
                label: "H2: 一、导师预备清单".to_owned(),
                formula_or_raw: None,
                editable: true,
            }),
            ..OfficeUiSnapshot::default()
        };
        assert_eq!(snap.pending_proposal_count(), 1);
        assert_eq!(snap.total_review_item_count(), 2);
        assert!(snap.anchor_has_pending_proposal("p4"));
        assert!(!snap.anchor_has_pending_proposal("p1"));
        assert_eq!(snap.review_note_number_for_anchor("p8"), Some(1));
        assert_eq!(snap.human_selection_scope(), "一、导师预备清单");
    }

    #[test]
    fn read_only_document_downgrades_effective_interaction_mode_to_read() {
        let doc = OfficeDocumentSnapshot {
            session_id: OfficeSessionId::new(),
            workspace_id: None,
            path: Some("macro.xlsm".to_owned()),
            detected_extension: "xlsm".to_owned(),
            engine: OfficeEngineFamily::Xlsx,
            role: OfficeVariantRole::Document,
            access_mode: OfficeAccessMode::ReadOnlyMacroPackage,
            doc_version: "v1".to_owned(),
            fs_revision: None,
            dirty: false,
            can_undo: false,
            can_redo: false,
            can_export_pdf: false,
            summary: OfficeFormatSummary::Xlsx(vibex_core::OfficeXlsxSummary {
                active_sheet_index: 0,
                sheets: Vec::new(),
                defined_name_count: 0,
                unevaluated_formula_count: 0,
            }),
            proposals: Vec::new(),
            font_substitutions: Vec::new(),
        };
        let snap = OfficeUiSnapshot {
            interaction_mode: OfficeInteractionMode::Edit,
            document: Some(PtrEqArc::new(doc)),
            ..OfficeUiSnapshot::default()
        };
        assert_eq!(
            snap.effective_interaction_mode(),
            OfficeInteractionMode::Read
        );
    }

    #[test]
    fn office_theme_resolves_cleanly_in_both_dark_and_light_appearances() {
        let dark = OfficeTheme::from_snapshot(&OfficeUiSnapshot {
            dark_mode: true,
            ..OfficeUiSnapshot::default()
        });
        let light = OfficeTheme::from_snapshot(&OfficeUiSnapshot {
            dark_mode: false,
            ..OfficeUiSnapshot::default()
        });
        assert!(dark.base.dark);
        assert!(!light.base.dark);
        assert_ne!(
            dark.metafile_backdrop_bg(OfficeMetafileBackdrop::Light),
            dark.metafile_backdrop_bg(OfficeMetafileBackdrop::Dark)
        );
    }
}
