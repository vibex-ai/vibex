//! Shared NSH Spatial Large Text / Log Stream Workbench (`> 8 MiB`).

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_base::button;
use nsh_core::element::input;
use nsh_core::prelude::*;
use vibex_core::{FileEncoding, FileStreamLine, format_log_context_anchor};
use vibex_nsh_ui::{
    NshBridge, NshLocale, NshThemePalette, icons,
    theme::with_alpha,
    workbench::{
        COMPACT_BREAKPOINT, FLOATING_BOTTOM_CLEARANCE, FLOATING_EDGE_INSET, PtrEqArc,
        SpatialWorkbenchTheme, WORKBENCH_SUBHEADER_H, ai_pod_button, bottom_floating_dock_frame,
        floating_pod_shell, pod_icon_btn, pod_text_btn, spatial_top_bar, sub_well,
        zoom_stepper_well,
    },
};

use crate::{
    INSPECT_MAX_ZOOM, INSPECT_MIN_ZOOM, INSPECT_ZOOM_STEP, clamp_inspect_zoom, format_human_bytes,
};

pub type LogStreamBridge = NshBridge<Arc<LogStreamUiSnapshot>, LogStreamUiCommand>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogStreamContentPhase {
    Loading,
    Ready,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogStreamUiSnapshot {
    pub display_title: String,
    pub file_path: String,
    pub dark_mode: bool,
    pub theme_palette: Option<NshThemePalette>,
    pub locale: NshLocale,
    pub compact_mode: bool,
    pub phase: LogStreamContentPhase,
    pub file_size_bytes: u64,
    pub encoding: FileEncoding,
    pub start_line: u64,
    pub end_line: u64,
    pub estimated_total_lines: Option<u64>,
    pub has_more: bool,
    pub from_tail: bool,
    pub filter_active: bool,
    pub filter_query: String,
    pub lines: PtrEqArc<Vec<FileStreamLine>>,
    pub selected_start_line: Option<u64>,
    pub selected_end_line: Option<u64>,
    pub zoom_percent: u16,
    pub can_open_in_system_app: bool,
    pub notice: Option<String>,
}

impl Default for LogStreamUiSnapshot {
    fn default() -> Self {
        Self::loading("", "", false, None, NshLocale::default(), false, false)
    }
}

impl LogStreamUiSnapshot {
    pub fn loading(
        display_title: impl Into<String>,
        file_path: impl Into<String>,
        dark_mode: bool,
        theme_palette: Option<NshThemePalette>,
        locale: NshLocale,
        compact_mode: bool,
        can_open_in_system_app: bool,
    ) -> Self {
        Self {
            display_title: display_title.into(),
            file_path: file_path.into(),
            dark_mode,
            theme_palette,
            locale,
            compact_mode,
            phase: LogStreamContentPhase::Loading,
            file_size_bytes: 0,
            encoding: FileEncoding::Utf8,
            start_line: 1,
            end_line: 1,
            estimated_total_lines: None,
            has_more: false,
            from_tail: false,
            filter_active: false,
            filter_query: String::new(),
            lines: PtrEqArc::new(Vec::new()),
            selected_start_line: None,
            selected_end_line: None,
            zoom_percent: 100,
            can_open_in_system_app,
            notice: None,
        }
    }

    pub fn active_quote_range(&self) -> (u64, u64) {
        if let Some(s) = self.selected_start_line {
            let e = self.selected_end_line.unwrap_or(s);
            return (s.min(e), s.max(e));
        }
        let s = self.start_line.max(1);
        let e = self.end_line.min(s.saturating_add(49)).max(s);
        (s, e)
    }

    pub fn active_anchor(&self) -> String {
        let (s, e) = self.active_quote_range();
        format_log_context_anchor(&self.file_path, s, e)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogStreamUiCommand {
    JumpHead,
    JumpTail,
    PrevWindow,
    NextWindow,
    JumpToLine(u64),
    ApplyFilter(String),
    ClearFilter,
    SelectLine(u64),
    Refresh,
    SetZoom(u16),
    ResetZoom,
    QuoteSelection,
    OpenInSystemApp,
    DismissNotice,
    Retry,
}

/// Embedded GPUI / NSH root component reading [`LogStreamBridge`] from `EngineContext`.
#[component]
pub fn LogStreamWorkbenchRoot() -> impl IntoElement {
    let (bridge, snapshot) =
        vibex_nsh_ui::use_bridge_snapshot::<Arc<LogStreamUiSnapshot>, LogStreamUiCommand>();
    mount_log_stream_workbench_tree(bridge, snapshot)
}

/// Renders the complete spatial large log stream workbench bound to `bridge`.
pub fn render_log_stream_workbench_with_bridge(bridge: Arc<LogStreamBridge>) -> AnyElement {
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
    mount_log_stream_workbench_tree(bridge, snapshot).into_element()
}

fn mount_log_stream_workbench_tree(
    bridge: Arc<LogStreamBridge>,
    snapshot_sig: Signal<Arc<LogStreamUiSnapshot>>,
) -> AnyElement {
    let viewport_w = signal(1040.0_f32);
    let jump_draft = signal(String::new());
    let filter_draft = signal(snapshot_sig.get_untracked().filter_query.clone());

    let kb_quote = Arc::clone(&bridge);
    on_key("alt+q", move |_| {
        kb_quote.send(LogStreamUiCommand::QuoteSelection);
    });
    let kb_esc = Arc::clone(&bridge);
    on_key("escape", move |_| {
        let snap = snapshot_sig.get_untracked();
        if snap.notice.is_some() {
            kb_esc.send(LogStreamUiCommand::DismissNotice);
        } else if snap.filter_active {
            filter_draft.set(String::new());
            kb_esc.send(LogStreamUiCommand::ClearFilter);
        }
    });

    let top_bridge = Arc::clone(&bridge);
    let sub_bridge = Arc::clone(&bridge);
    let stage_bridge = Arc::clone(&bridge);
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
        .child(dynamic(move || {
            let snap = snapshot_sig.get();
            let compact = snap.compact_mode || viewport_w.get() < COMPACT_BREAKPOINT;
            let theme =
                SpatialWorkbenchTheme::from_palette_or_mode(snap.theme_palette, snap.dark_mode);
            render_filter_bar(
                &snap,
                compact,
                theme,
                jump_draft,
                filter_draft,
                Arc::clone(&sub_bridge),
            )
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
                    if !matches!(snap.phase, LogStreamContentPhase::Ready) {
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
    snap: &LogStreamUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<LogStreamBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;

    let mut left = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .min_w(px(0.0))
        .child(
            view()
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .bg(theme.sub_well_bg)
                .flex_row()
                .items_center()
                .child(
                    text(loc.tr("STREAM", "流式日志", "串流日誌"))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.primary),
                ),
        );

    if snap.file_size_bytes > 0 {
        left = left.child(
            text(format_human_bytes(snap.file_size_bytes))
                .text_size(px(11.0))
                .tabular_nums()
                .text_color(base.fg_muted),
        );
    }

    if !compact {
        left = left.child(
            view()
                .h(px(20.0))
                .px(px(6.0))
                .rounded(px(5.0))
                .bg(theme.sub_well_bg)
                .flex_row()
                .items_center()
                .child(
                    text(encoding_label(snap.encoding, loc))
                        .text_size(px(10.0))
                        .text_color(base.fg_muted),
                ),
        );
    }

    let range_info = if let Some(est) = snap.estimated_total_lines {
        if compact {
            format!("L{}–{}", snap.start_line, snap.end_line)
        } else {
            format!(
                "{} · L{}–{} / ~{}",
                snap.display_title, snap.start_line, snap.end_line, est
            )
        }
    } else if compact {
        format!("L{}–{}", snap.start_line, snap.end_line)
    } else {
        format!(
            "{} · L{}–{}",
            snap.display_title, snap.start_line, snap.end_line
        )
    };

    let center = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_center()
        .child(
            text(range_info)
                .text_size(px(11.5))
                .font_family(SharedString::from("monospace"))
                .tabular_nums()
                .text_color(base.fg_secondary)
                .truncate(),
        );

    let b_head = Arc::clone(&bridge);
    let b_tail = Arc::clone(&bridge);
    let b_refresh = Arc::clone(&bridge);
    let mut right = view()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .flex_shrink_0();

    if let Some(notice) = snap.notice.as_ref() {
        let b_dismiss = Arc::clone(&bridge);
        right = right.child(
            button()
                .on_press(move || b_dismiss.send(LogStreamUiCommand::DismissNotice))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(with_alpha(base.success, 0.14))
                .flex_row()
                .items_center()
                .child(
                    text(notice.clone())
                        .text_size(px(11.0))
                        .text_color(base.success)
                        .truncate(),
                ),
        );
    }

    right = right
        .child(
            sub_well(theme)
                .child(pod_text_btn(
                    loc.tr("Head", "顶部", "頂部"),
                    None,
                    !snap.from_tail && snap.start_line == 1,
                    false,
                    theme,
                    move || b_head.send(LogStreamUiCommand::JumpHead),
                ))
                .child(pod_text_btn(
                    loc.tr("Tail", "尾部", "尾部"),
                    None,
                    snap.from_tail,
                    false,
                    theme,
                    move || b_tail.send(LogStreamUiCommand::JumpTail),
                )),
        )
        .child(pod_icon_btn(
            icons::refresh(),
            false,
            false,
            theme,
            move || b_refresh.send(LogStreamUiCommand::Refresh),
        ));

    if snap.can_open_in_system_app {
        let b_sys = Arc::clone(&bridge);
        right = right.child(pod_icon_btn(
            icons::external_link(),
            false,
            false,
            theme,
            move || b_sys.send(LogStreamUiCommand::OpenInSystemApp),
        ));
    }

    spatial_top_bar(left, center, right, theme)
}

fn render_filter_bar(
    snap: &LogStreamUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    jump_draft: Signal<String>,
    filter_draft: Signal<String>,
    bridge: Arc<LogStreamBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;

    let b_jump_sub = Arc::clone(&bridge);
    let b_jump_btn = Arc::clone(&bridge);
    let b_filter_sub = Arc::clone(&bridge);
    let b_filter_btn = Arc::clone(&bridge);
    let b_clear = Arc::clone(&bridge);

    view()
        .w_full()
        .h(px(WORKBENCH_SUBHEADER_H + 8.0))
        .px(px(12.0))
        .flex_shrink_0()
        .bg(base.canvas_bg)
        .border_b_1()
        .border_color(base.divider_border)
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .bg(theme.sub_well_bg)
                .border_1()
                .border_color(if snap.filter_active {
                    base.primary
                } else {
                    base.divider_border
                })
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    svg(icons::search())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(base.fg_muted),
                )
                .child(
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(22.0))
                        .value(filter_draft.get())
                        .placeholder(loc.tr(
                            "Filter stream lines (case-insensitive)",
                            "过滤日志行（不区分大小写）",
                            "過濾日誌行（不區分大小寫）",
                        ))
                        .text_size(px(11.5))
                        .text_color(base.fg)
                        .on_change(move |val: &str| {
                            filter_draft.set(val.to_string());
                        })
                        .on_submit(move |val: &str| {
                            b_filter_sub.send(LogStreamUiCommand::ApplyFilter(val.to_string()));
                        }),
                )
                .when(snap.filter_active || !filter_draft.get().is_empty(), |v| {
                    v.child(pod_icon_btn(
                        icons::x_mark(),
                        false,
                        false,
                        theme,
                        move || {
                            filter_draft.set(String::new());
                            b_clear.send(LogStreamUiCommand::ClearFilter);
                        },
                    ))
                })
                .child(pod_text_btn(
                    loc.tr("Filter", "过滤", "過濾"),
                    None,
                    snap.filter_active,
                    false,
                    theme,
                    move || {
                        b_filter_btn.send(LogStreamUiCommand::ApplyFilter(
                            filter_draft.get_untracked(),
                        ));
                    },
                )),
        )
        .when(!compact, |v| {
            v.child(
                view()
                    .h(px(26.0))
                    .px(px(6.0))
                    .rounded(px(7.0))
                    .bg(theme.sub_well_bg)
                    .border_1()
                    .border_color(base.divider_border)
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        input()
                            .w(px(86.0))
                            .h(px(22.0))
                            .value(jump_draft.get())
                            .placeholder(loc.tr("Line #", "行号", "行號"))
                            .text_size(px(11.0))
                            .font_family(SharedString::from("monospace"))
                            .text_color(base.fg)
                            .on_change(move |val: &str| {
                                jump_draft.set(val.to_string());
                            })
                            .on_submit(move |val: &str| {
                                if let Ok(line) = val.trim().parse::<u64>() {
                                    b_jump_sub.send(LogStreamUiCommand::JumpToLine(line.max(1)));
                                }
                            }),
                    )
                    .child(pod_text_btn(
                        loc.tr("Go", "跳转", "跳轉"),
                        None,
                        false,
                        false,
                        theme,
                        move || {
                            if let Ok(line) = jump_draft.get_untracked().trim().parse::<u64>() {
                                b_jump_btn.send(LogStreamUiCommand::JumpToLine(line.max(1)));
                            }
                        },
                    )),
            )
        })
        .into_element()
}

fn render_stage(
    snap: &LogStreamUiSnapshot,
    _compact: bool,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<LogStreamBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;

    match &snap.phase {
        LogStreamContentPhase::Loading => view()
            .size_full()
            .flex_col()
            .items_center()
            .justify_center()
            .child(
                text(loc.tr(
                    "Streaming bounded log window",
                    "正在流式读取日志窗口",
                    "正在串流讀取日誌視窗",
                ))
                .text_size(px(13.0))
                .text_color(base.fg_secondary),
            )
            .into_element(),
        LogStreamContentPhase::Error(message) => {
            let b_retry = Arc::clone(&bridge);
            view()
                .size_full()
                .flex_col()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .gap(px(10.0))
                .child(
                    text(message.clone())
                        .text_size(px(12.5))
                        .text_color(base.danger),
                )
                .child(pod_text_btn(
                    loc.tr("Retry", "重试", "重試"),
                    Some(icons::refresh()),
                    false,
                    false,
                    theme,
                    move || b_retry.send(LogStreamUiCommand::Retry),
                ))
                .into_element()
        }
        LogStreamContentPhase::Ready => {
            let lines: &[FileStreamLine] = &snap.lines;
            if lines.is_empty() {
                let msg = if snap.filter_active {
                    loc.tr(
                        "No matching lines in scanned range",
                        "扫描范围内未找到匹配行",
                        "掃描範圍內未找到匹配行",
                    )
                } else {
                    loc.tr("Empty file", "空文件", "空檔案")
                };
                return view()
                    .size_full()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(text(msg).text_size(px(13.0)).text_color(base.fg_muted))
                    .into_element();
            }

            let scale = f32::from(clamp_inspect_zoom(snap.zoom_percent)) / 100.0;
            let mono_sz = (12.0 * scale).clamp(9.5, 18.0);
            let sel_range = snap.selected_start_line.map(|s| {
                (
                    s.min(snap.selected_end_line.unwrap_or(s)),
                    s.max(snap.selected_end_line.unwrap_or(s)),
                )
            });

            let mut card = view()
                .w_full()
                .rounded(px(12.0))
                .bg(theme.island_bg)
                .border_1()
                .border_color(theme.island_rim)
                .overflow_hidden()
                .py(px(6.0))
                .flex_col();

            for line in lines {
                let line_no = line.line_number;
                let is_selected = sel_range.is_some_and(|(s, e)| line_no >= s && line_no <= e);
                let (tint_bg, text_color) = if is_selected {
                    (theme.selection_wash, base.fg)
                } else if is_error_line(&line.text) {
                    (with_alpha(base.danger, 0.08), base.danger)
                } else if is_warn_line(&line.text) {
                    (with_alpha(base.warning, 0.08), base.warning)
                } else {
                    (rgba(0x00000000).into(), base.fg)
                };

                let b_sel = Arc::clone(&bridge);
                let display_line = if line.truncated {
                    format!(
                        "{} {}",
                        line.text,
                        loc.tr(
                            "[line truncated at 8 KiB]",
                            "[行已截断至 8 KiB]",
                            "[行已截斷至 8 KiB]",
                        )
                    )
                } else {
                    line.text.clone()
                };

                card = card.child(
                    button()
                        .on_press(move || b_sel.send(LogStreamUiCommand::SelectLine(line_no)))
                        .w_full()
                        .min_h(px((20.0 * scale).clamp(17.0, 30.0)))
                        .px(px(10.0))
                        .py(px(1.5))
                        .bg(tint_bg)
                        .border_l_1()
                        .border_color(if is_selected {
                            theme.selection_border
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
                        .items_start()
                        .gap(px(12.0))
                        .child(
                            text(line_no.to_string())
                                .w(px(64.0 * scale))
                                .flex_shrink_0()
                                .text_size(px(mono_sz * 0.92))
                                .font_family(SharedString::from("monospace"))
                                .tabular_nums()
                                .text_color(if is_selected {
                                    base.primary
                                } else {
                                    base.fg_muted
                                }),
                        )
                        .child(
                            text(display_line)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(mono_sz))
                                .font_family(SharedString::from("monospace"))
                                .text_color(text_color),
                        ),
                );
            }

            scroll()
                .size_full()
                .child(
                    view()
                        .w_full()
                        .pt(px(FLOATING_EDGE_INSET))
                        .px(px(FLOATING_EDGE_INSET))
                        .pb(px(FLOATING_BOTTOM_CLEARANCE + 12.0))
                        .flex_col()
                        .child(card),
                )
                .into_element()
        }
    }
}

fn render_bottom_dock(
    snap: &LogStreamUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<LogStreamBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;
    let at_head = snap.start_line <= 1 && !snap.from_tail;
    let at_tail = !snap.has_more && (snap.from_tail || !snap.lines.is_empty());

    let b_prev = Arc::clone(&bridge);
    let b_next = Arc::clone(&bridge);
    let left_pod = floating_pod_shell(theme).child(
        sub_well(theme)
            .child(pod_icon_btn(
                icons::chevron_left(),
                false,
                at_head,
                theme,
                move || b_prev.send(LogStreamUiCommand::PrevWindow),
            ))
            .child(
                text(format!("L{}–{}", snap.start_line, snap.end_line))
                    .px(px(6.0))
                    .text_size(px(11.0))
                    .font_family(SharedString::from("monospace"))
                    .tabular_nums()
                    .text_color(base.fg_secondary),
            )
            .child(pod_icon_btn(
                icons::chevron_right(),
                false,
                at_tail,
                theme,
                move || b_next.send(LogStreamUiCommand::NextWindow),
            )),
    );

    let b_quote = Arc::clone(&bridge);
    let (qs, qe) = snap.active_quote_range();
    let quote_label = if compact {
        loc.tr("Quote", "引用", "引用").to_string()
    } else if qs == qe {
        format!("{} L{qs}", loc.tr("Quote", "引用", "引用"))
    } else {
        format!("{} L{qs}–{qe}", loc.tr("Quote", "引用", "引用"))
    };
    let center_pod =
        floating_pod_shell(theme).child(ai_pod_button(quote_label, false, theme, move || {
            b_quote.send(LogStreamUiCommand::QuoteSelection)
        }));

    let zoom = clamp_inspect_zoom(snap.zoom_percent);
    let b_out = Arc::clone(&bridge);
    let b_reset = Arc::clone(&bridge);
    let b_in = Arc::clone(&bridge);
    let right_pod = if compact {
        view().into_element()
    } else {
        floating_pod_shell(theme)
            .child(zoom_stepper_well(
                zoom,
                INSPECT_MIN_ZOOM,
                INSPECT_MAX_ZOOM,
                loc,
                theme,
                move || {
                    b_out.send(LogStreamUiCommand::SetZoom(
                        zoom.saturating_sub(INSPECT_ZOOM_STEP),
                    ))
                },
                move || b_reset.send(LogStreamUiCommand::ResetZoom),
                move || {
                    b_in.send(LogStreamUiCommand::SetZoom(
                        zoom.saturating_add(INSPECT_ZOOM_STEP),
                    ))
                },
            ))
            .into_element()
    };

    bottom_floating_dock_frame(left_pod, center_pod, right_pod)
}

fn is_error_line(text: &str) -> bool {
    text.contains(" ERROR ")
        || text.contains("[ERROR]")
        || text.contains("FATAL")
        || text.contains("PANIC")
        || text.starts_with("ERROR")
}

fn is_warn_line(text: &str) -> bool {
    text.contains(" WARN ") || text.contains("[WARN]") || text.starts_with("WARN")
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
        FileEncoding::Windows1252 => "Win-1252",
        FileEncoding::Latin1 => "Latin-1",
        FileEncoding::Binary => loc.tr("Binary", "二进制", "二進位"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_stream_active_anchor_tracks_selected_or_visible_window() {
        let mut snap = LogStreamUiSnapshot::loading(
            "app.log",
            "logs/app.log",
            false,
            None,
            NshLocale::default(),
            false,
            true,
        );
        snap.start_line = 500;
        snap.end_line = 700;
        assert_eq!(snap.active_anchor(), "@logs/app.log:500-549");

        snap.selected_start_line = Some(512);
        snap.selected_end_line = Some(512);
        assert_eq!(snap.active_anchor(), "@logs/app.log:512");

        snap.selected_end_line = Some(520);
        assert_eq!(snap.active_anchor(), "@logs/app.log:512-520");
    }
}
