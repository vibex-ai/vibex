//! Cross-platform Native Shell (`nsh`) Spatial Archive Workbench (`vibex-archive-ui`).
//!
//! Renders `.zip`, `.jar`, `.apk`, `.whl`, `.vbxpkg`, `.tar`, `.tar.gz`/`.tgz`,
//! `.tar.bz2`, `.tar.zst`, `.gz`, `.bz2`, and `.zst` using Vibex's shared
//! concentric floating-island spatial grammar (`vibex-nsh-ui::workbench`) on
//! both Desktop GPUI and Native Mobile (`compact_mode: true`).
//!
//! # Invariants
//! - `#![forbid(unsafe_code)]`
//! - Zero `gpui` / `desktop-runtime` dependencies.
//! - Zero raw hex/rgb literals (strictly `SpatialWorkbenchTheme` semantic tokens).
//! - Zero trailing ellipses (`…` / `...`) on buttons, triggers, or menus.

#![forbid(unsafe_code)]

mod bridge;

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_base::button;
use nsh_core::element::input;
use nsh_core::prelude::*;
use vibex_core::{ArchiveEntryKind, ArchiveEntryMeta, ArchiveEntryPreviewKind, FileEncoding};
use vibex_nsh_ui::{
    NshLocale, NshTheme, bottom_sheet_drawer, icons,
    theme::with_alpha,
    workbench::{
        COMPACT_BREAKPOINT, FLOATING_BOTTOM_CLEARANCE, FLOATING_EDGE_INSET, SpatialWorkbenchTheme,
        ai_pod_button, bottom_floating_dock_frame, floating_island_frame, floating_pod_shell,
        pod_icon_btn, pod_text_btn, spatial_top_bar, sub_well, zoom_stepper_well,
    },
};

pub use crate::bridge::{
    ARCHIVE_MAX_ZOOM, ARCHIVE_MIN_ZOOM, ARCHIVE_ZOOM_STEP, ArchiveBridge, ArchiveContentPhase,
    ArchiveUiCommand, ArchiveUiSnapshot, PtrEqArc, clamp_archive_zoom, format_human_bytes,
};

const ARCHIVE_TREE_ISLAND_W: f32 = 256.0;
const MAX_VISIBLE_TREE_ROWS: usize = 500;

/// Embedded GPUI / NSH root component reading [`ArchiveBridge`] from `EngineContext`.
#[component]
pub fn ArchiveWorkbenchRoot() -> impl IntoElement {
    let (bridge, snapshot) =
        vibex_nsh_ui::use_bridge_snapshot::<Arc<ArchiveUiSnapshot>, ArchiveUiCommand>();
    mount_archive_workbench_tree(bridge, snapshot)
}

/// Renders the complete spatial archive workbench bound to `bridge`.
pub fn render_archive_workbench_with_bridge(bridge: Arc<ArchiveBridge>) -> AnyElement {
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
    mount_archive_workbench_tree(bridge, snapshot).into_element()
}

fn mount_archive_workbench_tree(
    bridge: Arc<ArchiveBridge>,
    snapshot_sig: Signal<Arc<ArchiveUiSnapshot>>,
) -> AnyElement {
    let viewport_w = signal(1040.0_f32);

    // Global keyboard shortcuts: `Alt+Q` quotes active entry; `Escape` dismisses notice / compact sheet.
    let kb_bridge = Arc::clone(&bridge);
    on_key("alt+q", move |_| {
        kb_bridge.send(ArchiveUiCommand::QuoteSelection);
    });
    let esc_bridge = Arc::clone(&bridge);
    on_key("escape", move |_| {
        let snap = snapshot_sig.get_untracked();
        if snap.notice.is_some() {
            esc_bridge.send(ArchiveUiCommand::DismissNotice);
        } else if (snap.compact_mode || viewport_w.get_untracked() < COMPACT_BREAKPOINT)
            && snap.sidebar_open
        {
            esc_bridge.send(ArchiveUiCommand::ToggleSidebar);
        }
    });

    let top_bridge = Arc::clone(&bridge);
    let stage_bridge = Arc::clone(&bridge);
    let island_bridge = Arc::clone(&bridge);
    let dock_bridge = Arc::clone(&bridge);

    view()
        .size_full()
        .flex_col()
        .overflow_hidden()
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0;
            if w > 0.0 && (viewport_w.get_untracked() - w).abs() > 2.0 {
                viewport_w.set(w);
            }
        })
        .bg(move || {
            let snap = snapshot_sig.get();
            SpatialWorkbenchTheme::from_palette_or_mode(snap.theme_palette, snap.dark_mode)
                .stage_well_bg
        })
        .child(dynamic(move || {
            let snap = snapshot_sig.get();
            let compact = snap.compact_mode || viewport_w.get() < COMPACT_BREAKPOINT;
            let theme =
                SpatialWorkbenchTheme::from_palette_or_mode(snap.theme_palette, snap.dark_mode);
            render_top_bar(&snap, compact, theme, Arc::clone(&top_bridge))
        }))
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .relative()
                .overflow_hidden()
                .child(dynamic(move || {
                    let snap = snapshot_sig.get();
                    let compact = snap.compact_mode || viewport_w.get() < COMPACT_BREAKPOINT;
                    let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                        snap.theme_palette,
                        snap.dark_mode,
                    );
                    render_stage(&snap, compact, theme, Arc::clone(&stage_bridge))
                }))
                .child(dynamic(move || {
                    let snap = snapshot_sig.get();
                    if !snap.sidebar_open {
                        return view().into_element();
                    }
                    let compact = snap.compact_mode || viewport_w.get() < COMPACT_BREAKPOINT;
                    let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                        snap.theme_palette,
                        snap.dark_mode,
                    );
                    render_entries_island(&snap, compact, theme, Arc::clone(&island_bridge))
                }))
                .child(dynamic(move || {
                    let snap = snapshot_sig.get();
                    if !matches!(snap.phase, ArchiveContentPhase::Ready) {
                        return view().into_element();
                    }
                    let compact = snap.compact_mode || viewport_w.get() < COMPACT_BREAKPOINT;
                    let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                        snap.theme_palette,
                        snap.dark_mode,
                    );
                    render_bottom_dock(&snap, compact, theme, Arc::clone(&dock_bridge))
                })),
        )
        .into_element()
}

fn render_top_bar(
    snap: &ArchiveUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<ArchiveBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;

    let b_sidebar = Arc::clone(&bridge);
    let mut left = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .min_w(px(0.0))
        .child(pod_icon_btn(
            icons::panel_left(),
            snap.sidebar_open,
            false,
            theme,
            move || b_sidebar.send(ArchiveUiCommand::ToggleSidebar),
        ));

    if let Some(doc) = snap.document.as_ref() {
        left = left.child(
            view()
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .bg(theme.sub_well_bg)
                .flex_row()
                .items_center()
                .child(
                    text(doc.format.label())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg_secondary),
                ),
        );
        if !compact {
            let count_text = if doc.truncated_entries {
                format!(
                    "{}+ · {}",
                    doc.entries.len(),
                    format_human_bytes(doc.file_size_bytes)
                )
            } else {
                format!(
                    "{} · {}",
                    doc.total_entries,
                    format_human_bytes(doc.file_size_bytes)
                )
            };
            left = left.child(
                text(count_text)
                    .text_size(px(11.0))
                    .tabular_nums()
                    .text_color(base.fg_muted),
            );
        }
    }

    let center_label = snap
        .selected_entry_path
        .as_deref()
        .unwrap_or(&snap.display_title);
    let center = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_center()
        .child(
            text(center_label.to_string())
                .text_size(px(11.5))
                .font_family(SharedString::from("monospace"))
                .text_color(base.fg_secondary)
                .truncate(),
        );

    let mut right = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .flex_shrink_0();

    if let Some(notice) = snap.notice.as_ref() {
        let b_dismiss = Arc::clone(&bridge);
        right = right.child(
            button()
                .on_press(move || b_dismiss.send(ArchiveUiCommand::DismissNotice))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(with_alpha(base.success, 0.14))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    text(notice.clone())
                        .text_size(px(11.0))
                        .text_color(base.success)
                        .truncate(),
                ),
        );
    }

    let can_extract = snap
        .document
        .as_ref()
        .is_some_and(|d| d.can_extract_to_workspace);
    if can_extract {
        let b_extract = Arc::clone(&bridge);
        let extract_label = if snap.extracting {
            loc.tr("Extracting", "正在解压", "正在解壓")
        } else if compact {
            loc.tr("Extract", "解压", "解壓")
        } else {
            loc.tr("Extract to workspace", "解压到工作区", "解壓到工作區")
        };
        right = right.child(
            button()
                .disabled(snap.extracting)
                .on_press(move || b_extract.send(ArchiveUiCommand::ExtractAll))
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(7.0))
                .bg(base.primary)
                .hover(move |s| s.opacity(0.92))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    svg(icons::archive())
                        .size(px(12.0))
                        .text_color(base.primary_fg),
                )
                .child(
                    text(extract_label)
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.primary_fg),
                ),
        );
    }

    if snap.system_open_available {
        let b_open = Arc::clone(&bridge);
        right = right.child(pod_icon_btn(
            icons::external_link(),
            false,
            false,
            theme,
            move || b_open.send(ArchiveUiCommand::OpenInSystemApp),
        ));
    }

    spatial_top_bar(left, center, right, theme)
}

fn render_entries_island(
    snap: &ArchiveUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<ArchiveBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;
    let title = loc.tr("Archive contents", "压缩包目录", "壓縮檔目錄");

    let Some(doc) = snap.document.as_ref() else {
        return view().into_element();
    };

    let needle = snap.filter_query.trim().to_ascii_lowercase();
    let filtered: Vec<&ArchiveEntryMeta> = doc
        .entries
        .iter()
        .filter(|entry| needle.is_empty() || entry.path.to_ascii_lowercase().contains(&needle))
        .take(MAX_VISIBLE_TREE_ROWS)
        .collect();

    let b_filter = Arc::clone(&bridge);
    let filter_bar = view()
        .w_full()
        .px(px(8.0))
        .py(px(6.0))
        .border_b_1()
        .border_color(base.divider_border)
        .child(
            input()
                .value(snap.filter_query.clone())
                .placeholder(loc.tr("Filter entries", "筛选条目", "篩選條目"))
                .w_full()
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(base.input_bg)
                .border_1()
                .border_color(base.input_border)
                .text_size(px(11.5))
                .text_color(base.fg)
                .on_change(move |val: &str| {
                    b_filter.send(ArchiveUiCommand::SetFilter(val.to_string()));
                }),
        );

    let mut list = view().w_full().p(px(6.0)).flex_col().gap(px(2.0));
    if filtered.is_empty() {
        list = list.child(
            view()
                .w_full()
                .py(px(20.0))
                .items_center()
                .justify_center()
                .child(
                    text(loc.tr("No matching entries", "无匹配条目", "無符合條目"))
                        .text_size(px(11.5))
                        .text_color(base.fg_muted),
                ),
        );
    } else {
        for entry in filtered {
            let is_selected = snap.selected_entry_path.as_deref() == Some(entry.path.as_str());
            let depth = entry.path.matches('/').count().min(6) as f32;
            let entry_path = entry.path.clone();
            let b_sel = Arc::clone(&bridge);
            let icon = match entry.kind {
                ArchiveEntryKind::Directory => icons::folder(),
                ArchiveEntryKind::Symlink => icons::link(),
                ArchiveEntryKind::File => icons::file_text(),
            };
            let size_label = match entry.kind {
                ArchiveEntryKind::Directory => String::new(),
                ArchiveEntryKind::Symlink => loc.tr("Link", "链接", "連結").to_string(),
                ArchiveEntryKind::File => {
                    if entry.is_encrypted {
                        loc.tr("Locked", "已加密", "已加密").to_string()
                    } else if entry.uncompressed_size > 0 {
                        format_human_bytes(entry.uncompressed_size)
                    } else {
                        String::new()
                    }
                }
            };
            list = list.child(
                button()
                    .on_press(move || b_sel.send(ArchiveUiCommand::SelectEntry(entry_path.clone())))
                    .w_full()
                    .min_h(px(26.0))
                    .pl(px(8.0 + depth * 10.0))
                    .pr(px(8.0))
                    .py(px(4.0))
                    .rounded(px(7.0))
                    .bg(if is_selected {
                        theme.selection_wash
                    } else {
                        rgba(0x00000000).into()
                    })
                    .hover(move |s| {
                        if is_selected {
                            s
                        } else {
                            s.bg(base.surface_hover)
                        }
                    })
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .child(svg(icon).size(px(12.5)).flex_shrink_0().text_color(
                                if is_selected {
                                    base.primary
                                } else {
                                    base.fg_muted
                                },
                            ))
                            .child(
                                text(entry.name.clone())
                                    .text_size(px(11.5))
                                    .font_weight(if is_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if is_selected {
                                        base.fg
                                    } else {
                                        base.fg_secondary
                                    })
                                    .truncate(),
                            ),
                    )
                    .child(
                        text(size_label)
                            .text_size(px(10.0))
                            .tabular_nums()
                            .text_color(base.fg_muted),
                    ),
            );
        }
    }

    let body = view().w_full().flex_col().child(filter_bar).child(list);

    let b_close = Arc::clone(&bridge);
    if compact {
        return bottom_sheet_drawer(
            title,
            None,
            380.0,
            scroll().max_h(px(300.0)).child(body).into_element(),
            None,
            base,
            move || b_close.send(ArchiveUiCommand::ToggleSidebar),
        );
    }

    floating_island_frame(true, ARCHIVE_TREE_ISLAND_W, title, body, theme, move || {
        b_close.send(ArchiveUiCommand::ToggleSidebar)
    })
}

fn render_stage(
    snap: &ArchiveUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<ArchiveBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;
    let left_pad = if !compact && snap.sidebar_open {
        ARCHIVE_TREE_ISLAND_W + FLOATING_EDGE_INSET * 2.0
    } else {
        FLOATING_EDGE_INSET * 1.5
    };

    match &snap.phase {
        ArchiveContentPhase::Loading => view()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                text(loc.tr("Inspecting archive", "正在读取压缩包", "正在讀取壓縮檔"))
                    .text_size(px(12.5))
                    .text_color(base.fg_muted),
            )
            .into_element(),
        ArchiveContentPhase::Error { code, message } => {
            let b_retry = Arc::clone(&bridge);
            let b_sys = Arc::clone(&bridge);
            let mut actions = view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(pod_text_btn(
                    loc.tr("Retry", "重试", "重試"),
                    Some(icons::refresh()),
                    false,
                    false,
                    theme,
                    move || b_retry.send(ArchiveUiCommand::Reload),
                ));
            if snap.system_open_available {
                actions = actions.child(pod_text_btn(
                    loc.tr("Open in system app", "用系统应用打开", "以系統應用開啟"),
                    Some(icons::external_link()),
                    false,
                    false,
                    theme,
                    move || b_sys.send(ArchiveUiCommand::OpenInSystemApp),
                ));
            }
            view()
                .size_full()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .child(
                    view()
                        .max_w(px(440.0))
                        .p(px(20.0))
                        .rounded(px(14.0))
                        .bg(theme.island_bg)
                        .border_1()
                        .border_color(theme.island_rim)
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    svg(icons::alert_triangle())
                                        .size(px(16.0))
                                        .text_color(base.warning),
                                )
                                .child(
                                    text(loc.tr(
                                        "Archive unavailable",
                                        "无法读取压缩包",
                                        "無法讀取壓縮檔",
                                    ))
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(base.fg),
                                ),
                        )
                        .child(
                            text(message.clone())
                                .text_size(px(12.0))
                                .text_color(base.fg_secondary),
                        )
                        .child(
                            text(code.clone())
                                .text_size(px(10.5))
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.fg_muted),
                        )
                        .child(actions),
                )
                .into_element()
        }
        ArchiveContentPhase::Ready => {
            let content = if snap.entry_loading {
                view()
                    .w_full()
                    .py(px(64.0))
                    .items_center()
                    .justify_center()
                    .child(
                        text(loc.tr("Reading entry", "正在读取条目", "正在讀取條目"))
                            .text_size(px(12.0))
                            .text_color(base.fg_muted),
                    )
                    .into_element()
            } else if let Some(err) = snap.entry_error.as_ref() {
                info_card(
                    loc.tr(
                        "Entry preview unavailable",
                        "无法预览该条目",
                        "無法預覽該條目",
                    ),
                    err.clone(),
                    base,
                    theme,
                )
            } else if let Some(preview) = snap.entry_preview.as_ref() {
                render_entry_preview_card(snap, preview, theme)
            } else {
                render_archive_overview_card(snap, theme, Arc::clone(&bridge))
            };

            scroll()
                .size_full()
                .child(
                    view()
                        .w_full()
                        .pl(px(left_pad))
                        .pr(px(FLOATING_EDGE_INSET * 1.5))
                        .pt(px(FLOATING_EDGE_INSET))
                        .pb(px(FLOATING_BOTTOM_CLEARANCE + 12.0))
                        .flex_col()
                        .items_center()
                        .child(view().w_full().max_w(px(920.0)).child(content)),
                )
                .into_element()
        }
    }
}

fn render_archive_overview_card(
    snap: &ArchiveUiSnapshot,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<ArchiveBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;
    let Some(doc) = snap.document.as_ref() else {
        return view().into_element();
    };

    let mut card = view()
        .w_full()
        .p(px(20.0))
        .rounded(px(14.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .flex_col()
        .gap(px(14.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(
                    svg(icons::archive())
                        .size(px(18.0))
                        .text_color(base.primary),
                )
                .child(
                    view()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            text(doc.title.clone())
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(base.fg),
                        )
                        .child(
                            text(loc.tr(
                                "Select any file in the archive tree to inspect its contents without extracting",
                                "在目录树中选择任意文件即可安全预览内容，无需提前解压",
                                "在目錄樹中選擇任意檔案即可安全預覽內容，無需提前解壓",
                            ))
                            .text_size(px(12.0))
                            .text_color(base.fg_muted),
                        ),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .gap(px(10.0))
                .child(stat_tile(
                    loc.tr("Format", "格式", "格式"),
                    doc.format.label().to_string(),
                    theme,
                ))
                .child(stat_tile(
                    loc.tr("Entries", "条目数", "條目數"),
                    if doc.truncated_entries {
                        format!("{}+", doc.entries.len())
                    } else {
                        doc.total_entries.to_string()
                    },
                    theme,
                ))
                .child(stat_tile(
                    loc.tr("Compressed", "压缩大小", "壓縮大小"),
                    format_human_bytes(doc.file_size_bytes),
                    theme,
                ))
                .child(stat_tile(
                    loc.tr("Uncompressed", "解压估算", "解壓估算"),
                    if doc.total_uncompressed_bytes > 0 {
                        format_human_bytes(doc.total_uncompressed_bytes)
                    } else {
                        "-".to_string()
                    },
                    theme,
                )),
        );

    if !snap.sidebar_open {
        let b_open = Arc::clone(&bridge);
        card = card.child(view().flex_row().child(pod_text_btn(
            loc.tr("Browse entries", "浏览压缩包条目", "瀏覽壓縮檔條目"),
            Some(icons::folder()),
            false,
            false,
            theme,
            move || b_open.send(ArchiveUiCommand::ToggleSidebar),
        )));
    }

    card.into_element()
}

fn render_entry_preview_card(
    snap: &ArchiveUiSnapshot,
    preview: &vibex_core::ArchiveEntryPreview,
    theme: SpatialWorkbenchTheme,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;
    let scale = f32::from(snap.zoom_percent) / 100.0;
    let mono_size =
        (f32::from(snap.appearance.code_font_size_px.max(11)) * scale).clamp(10.0, 22.0);

    let mut meta_pills = view().flex_row().items_center().gap(px(6.0)).child(
        text(format_human_bytes(preview.size_bytes))
            .text_size(px(10.5))
            .tabular_nums()
            .text_color(base.fg_muted),
    );
    if let Some(enc) = preview.encoding {
        meta_pills = meta_pills.child(
            view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .bg(theme.sub_well_bg)
                .child(
                    text(encoding_label(enc, loc))
                        .text_size(px(10.0))
                        .text_color(base.fg_secondary),
                ),
        );
    }
    if let Some(lang) = preview.language.as_ref() {
        meta_pills = meta_pills.child(
            view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .bg(theme.sub_well_bg)
                .child(
                    text(lang.clone())
                        .text_size(px(10.0))
                        .text_color(base.fg_secondary),
                ),
        );
    }

    let header = view()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(base.divider_border)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            text(preview.entry_path.clone())
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .font_family(SharedString::from("monospace"))
                .text_color(base.fg)
                .truncate(),
        )
        .child(meta_pills);

    let body = match preview.kind {
        ArchiveEntryPreviewKind::Text => {
            let content = preview.text_content.clone().unwrap_or_default();
            let mut col = view().w_full().p(px(14.0)).flex_col().gap(px(8.0));
            if preview.truncated {
                col = col.child(
                    view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .bg(with_alpha(base.warning, 0.12))
                        .child(
                            text(loc.tr(
                                "Showing first 256 KB of this entry; extract to workspace to inspect the full file",
                                "仅预览前 256 KB 内容；解压到工作区可查看完整文件",
                                "僅預覽前 256 KB 內容；解壓到工作區可檢視完整檔案",
                            ))
                            .text_size(px(11.0))
                            .text_color(base.warning),
                        ),
                );
            }
            col.child(
                text(content)
                    .selectable(true)
                    .text_size(px(mono_size))
                    .font_family(SharedString::from("monospace"))
                    .text_color(base.fg),
            )
            .into_element()
        }
        ArchiveEntryPreviewKind::Image => {
            if let (Some(mime), Some(b64)) =
                (preview.image_mime.as_ref(), preview.image_base64.as_ref())
            {
                let uri = format!("data:{mime};base64,{b64}");
                let max_h = (480.0 * scale).clamp(240.0, 960.0);
                view()
                    .w_full()
                    .p(px(20.0))
                    .items_center()
                    .justify_center()
                    .child(
                        image(uri)
                            .max_w_full()
                            .max_h(px(max_h))
                            .object_fit(nsh_core::ResizeMode::Contain),
                    )
                    .into_element()
            } else {
                view()
                    .p(px(20.0))
                    .child(
                        text(loc.tr("Image payload empty", "图片内容为空", "圖片內容為空"))
                            .text_size(px(12.0))
                            .text_color(base.fg_muted),
                    )
                    .into_element()
            }
        }
        ArchiveEntryPreviewKind::BinaryHex => {
            let dump = preview
                .hex_preview
                .clone()
                .or_else(|| preview.detail.clone())
                .unwrap_or_default();
            view()
                .w_full()
                .p(px(14.0))
                .flex_col()
                .gap(px(8.0))
                .child(
                    text(preview.detail.clone().unwrap_or_else(|| {
                        loc.tr("Binary hex preview", "二进制 Hex 预览", "二進位 Hex 預覽")
                            .to_string()
                    }))
                    .text_size(px(11.0))
                    .text_color(base.fg_muted),
                )
                .child(
                    text(dump)
                        .selectable(true)
                        .text_size(px((mono_size - 1.0).max(10.0)))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg_secondary),
                )
                .into_element()
        }
        ArchiveEntryPreviewKind::Directory
        | ArchiveEntryPreviewKind::Encrypted
        | ArchiveEntryPreviewKind::TooLarge => view()
            .w_full()
            .p(px(20.0))
            .child(
                text(preview.detail.clone().unwrap_or_else(|| {
                    loc.tr("Preview unavailable", "无法内联预览", "無法內嵌預覽")
                        .to_string()
                }))
                .text_size(px(12.0))
                .text_color(base.fg_secondary),
            )
            .into_element(),
    };

    view()
        .w_full()
        .rounded(px(14.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .overflow_hidden()
        .flex_col()
        .child(header)
        .child(body)
        .into_element()
}

fn render_bottom_dock(
    snap: &ArchiveUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<ArchiveBridge>,
) -> AnyElement {
    let loc = snap.locale;
    let can_extract_selected = snap
        .document
        .as_ref()
        .is_some_and(|d| d.can_extract_to_workspace)
        && snap.selected_entry_path.is_some();

    let left = if compact {
        let b_tree = Arc::clone(&bridge);
        floating_pod_shell(theme)
            .child(sub_well(theme).child(pod_text_btn(
                loc.tr("Entries", "目录", "目錄"),
                Some(icons::folder()),
                snap.sidebar_open,
                false,
                theme,
                move || b_tree.send(ArchiveUiCommand::ToggleSidebar),
            )))
            .into_element()
    } else {
        view().into_element()
    };

    let mut center_pod = floating_pod_shell(theme);
    if can_extract_selected {
        let b_sel = Arc::clone(&bridge);
        center_pod = center_pod.child(sub_well(theme).child(pod_text_btn(
            loc.tr("Extract file", "解压此项", "解壓此項"),
            Some(icons::download()),
            false,
            snap.extracting,
            theme,
            move || b_sel.send(ArchiveUiCommand::ExtractSelected),
        )));
    }
    let b_quote = Arc::clone(&bridge);
    center_pod = center_pod.child(ai_pod_button(
        loc.tr("Quote", "引用", "引用"),
        false,
        theme,
        move || b_quote.send(ArchiveUiCommand::QuoteSelection),
    ));

    let z = snap.zoom_percent;
    let b_out = Arc::clone(&bridge);
    let b_reset = Arc::clone(&bridge);
    let b_in = Arc::clone(&bridge);
    let right = floating_pod_shell(theme)
        .child(zoom_stepper_well(
            z,
            ARCHIVE_MIN_ZOOM,
            ARCHIVE_MAX_ZOOM,
            loc,
            theme,
            move || {
                b_out.send(ArchiveUiCommand::SetZoom(clamp_archive_zoom(
                    z.saturating_sub(ARCHIVE_ZOOM_STEP),
                )))
            },
            move || b_reset.send(ArchiveUiCommand::SetZoom(100)),
            move || {
                b_in.send(ArchiveUiCommand::SetZoom(clamp_archive_zoom(
                    z.saturating_add(ARCHIVE_ZOOM_STEP),
                )))
            },
        ))
        .into_element();

    bottom_floating_dock_frame(left, center_pod, right)
}

fn stat_tile(label: &str, value: String, theme: SpatialWorkbenchTheme) -> AnyElement {
    let base = theme.base;
    view()
        .min_w(px(120.0))
        .flex_1()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(theme.sub_well_bg)
        .flex_col()
        .gap(px(4.0))
        .child(
            text(label.to_string())
                .text_size(px(10.5))
                .text_color(base.fg_muted),
        )
        .child(
            text(value)
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .tabular_nums()
                .text_color(base.fg),
        )
        .into_element()
}

fn info_card(
    title: &str,
    body: String,
    base: NshTheme,
    theme: SpatialWorkbenchTheme,
) -> AnyElement {
    view()
        .w_full()
        .p(px(18.0))
        .rounded(px(14.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .flex_col()
        .gap(px(6.0))
        .child(
            text(title.to_string())
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(base.fg),
        )
        .child(text(body).text_size(px(12.0)).text_color(base.fg_secondary))
        .into_element()
}

fn encoding_label(enc: FileEncoding, loc: NshLocale) -> &'static str {
    match enc {
        FileEncoding::Utf8 => "UTF-8",
        FileEncoding::Utf8Bom => "UTF-8 BOM",
        FileEncoding::Utf16Le => "UTF-16 LE",
        FileEncoding::Utf16Be => "UTF-16 BE",
        FileEncoding::Gb18030 => "GB18030",
        FileEncoding::Big5 => "Big5",
        FileEncoding::ShiftJis => "Shift-JIS",
        FileEncoding::EucKr => "EUC-KR",
        FileEncoding::Windows1252 => "Windows-1252",
        FileEncoding::Latin1 => "Latin-1",
        FileEncoding::Binary => loc.tr("Binary", "二进制", "二進位"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_and_human_bytes_helpers_are_stable() {
        assert_eq!(clamp_archive_zoom(10), ARCHIVE_MIN_ZOOM);
        assert_eq!(clamp_archive_zoom(500), ARCHIVE_MAX_ZOOM);
        assert_eq!(format_human_bytes(512), "512 B");
        assert_eq!(format_human_bytes(2048), "2.0 KB");
        assert_eq!(format_human_bytes(3 * 1024 * 1024), "3.0 MB");
    }
}
