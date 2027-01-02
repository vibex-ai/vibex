//! Shared NSH Spatial Hex Binary Inspector (`HexBinary`).

use std::sync::Arc;

use futures_util::StreamExt as _;
use nsh_base::button;
use nsh_core::element::input;
use nsh_core::prelude::*;
use vibex_core::{FILE_HEX_DEFAULT_PAGE_BYTES, format_hex_context_anchor};
use vibex_nsh_ui::{
    NshBridge, NshLocale, NshThemePalette, bottom_sheet_drawer, icons,
    theme::with_alpha,
    workbench::{
        COMPACT_BREAKPOINT, FLOATING_BOTTOM_CLEARANCE, FLOATING_EDGE_INSET, PtrEqArc,
        RIGHT_ISLAND_W, SpatialWorkbenchTheme, ai_pod_button, bottom_floating_dock_frame,
        floating_island_frame, floating_pod_shell, pod_icon_btn, pod_text_btn, spatial_top_bar,
        sub_well, zoom_stepper_well,
    },
};

use crate::{
    INSPECT_MAX_ZOOM, INSPECT_MIN_ZOOM, INSPECT_ZOOM_STEP, clamp_inspect_zoom, format_human_bytes,
};

pub const HEX_DEFAULT_SELECTION_LEN: usize = 16;
const BYTES_PER_ROW: usize = 16;

pub type HexBridge = NshBridge<Arc<HexUiSnapshot>, HexUiCommand>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HexContentPhase {
    Loading,
    Ready,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HexUiSnapshot {
    pub display_title: String,
    pub file_path: String,
    pub dark_mode: bool,
    pub theme_palette: Option<NshThemePalette>,
    pub locale: NshLocale,
    pub compact_mode: bool,
    pub phase: HexContentPhase,
    pub total_size: u64,
    pub offset: u64,
    pub bytes: PtrEqArc<Vec<u8>>,
    pub eof: bool,
    pub magic_label: String,
    pub page_size: usize,
    pub selected_rel: usize,
    pub selection_len: usize,
    pub inspector_open: bool,
    pub zoom_percent: u16,
    pub can_open_in_system_app: bool,
    pub notice: Option<String>,
}

impl Default for HexUiSnapshot {
    fn default() -> Self {
        Self::loading("", "", false, None, NshLocale::default(), false, false)
    }
}

impl HexUiSnapshot {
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
            phase: HexContentPhase::Loading,
            total_size: 0,
            offset: 0,
            bytes: PtrEqArc::new(Vec::new()),
            eof: false,
            magic_label: String::new(),
            page_size: FILE_HEX_DEFAULT_PAGE_BYTES,
            selected_rel: 0,
            selection_len: HEX_DEFAULT_SELECTION_LEN,
            inspector_open: !compact_mode,
            zoom_percent: 100,
            can_open_in_system_app,
            notice: None,
        }
    }

    pub fn selected_abs_offset(&self) -> u64 {
        let clamped = self.selected_rel.min(self.bytes.len().saturating_sub(1));
        self.offset.saturating_add(clamped as u64)
    }

    pub fn active_anchor(&self) -> String {
        let avail = self.bytes.len().saturating_sub(self.selected_rel);
        let len = self.selection_len.min(avail).max(1);
        format_hex_context_anchor(&self.file_path, self.selected_abs_offset(), len)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HexUiCommand {
    FirstPage,
    PrevPage,
    NextPage,
    LastPage,
    JumpToOffset(String),
    SelectByte(usize),
    StepByte(i32),
    ToggleInspector,
    SetZoom(u16),
    ResetZoom,
    QuoteSelection,
    OpenInSystemApp,
    DismissNotice,
    Retry,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByteInterpretation {
    pub u8_val: String,
    pub i8_val: String,
    pub bits: String,
    pub u16_le: String,
    pub i16_le: String,
    pub u16_be: String,
    pub u32_le: String,
    pub i32_le: String,
    pub u32_be: String,
    pub f32_le: String,
    pub u64_le: String,
    pub f64_le: String,
    pub utf8_preview: String,
}

/// Decodes scalar interpretations starting at `slice[0]` for the Byte Interpreter Island.
pub fn interpret_bytes(slice: &[u8]) -> ByteInterpretation {
    interpret_bytes_for_locale(slice, NshLocale::En)
}

/// Decodes scalar interpretations starting at `slice[0]` with locale-aware labels.
pub fn interpret_bytes_for_locale(slice: &[u8], loc: NshLocale) -> ByteInterpretation {
    let na = "—".to_string();
    let Some(&b0) = slice.first() else {
        return ByteInterpretation {
            u8_val: na.clone(),
            i8_val: na.clone(),
            bits: na.clone(),
            u16_le: na.clone(),
            i16_le: na.clone(),
            u16_be: na.clone(),
            u32_le: na.clone(),
            i32_le: na.clone(),
            u32_be: na.clone(),
            f32_le: na.clone(),
            u64_le: na.clone(),
            f64_le: na.clone(),
            utf8_preview: na,
        };
    };

    let (u16_le, i16_le, u16_be) = if slice.len() >= 2 {
        let a = [slice[0], slice[1]];
        (
            u16::from_le_bytes(a).to_string(),
            i16::from_le_bytes(a).to_string(),
            u16::from_be_bytes(a).to_string(),
        )
    } else {
        (na.clone(), na.clone(), na.clone())
    };

    let (u32_le, i32_le, u32_be, f32_le) = if slice.len() >= 4 {
        let a = [slice[0], slice[1], slice[2], slice[3]];
        let f = f32::from_le_bytes(a);
        (
            u32::from_le_bytes(a).to_string(),
            i32::from_le_bytes(a).to_string(),
            u32::from_be_bytes(a).to_string(),
            if f.is_finite() {
                format!("{f:.6}")
            } else {
                format!("{f}")
            },
        )
    } else {
        (na.clone(), na.clone(), na.clone(), na.clone())
    };

    let (u64_le, f64_le) = if slice.len() >= 8 {
        let a = [
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ];
        let f = f64::from_le_bytes(a);
        (
            u64::from_le_bytes(a).to_string(),
            if f.is_finite() {
                format!("{f:.6}")
            } else {
                format!("{f}")
            },
        )
    } else {
        (na.clone(), na.clone())
    };

    let utf8_preview = match std::str::from_utf8(&slice[..slice.len().min(4)]) {
        Ok(s) => s
            .chars()
            .next()
            .map(|ch| {
                if ch.is_control() {
                    format!("U+{:04X}", ch as u32)
                } else {
                    format!("'{ch}' (U+{:04X})", ch as u32)
                }
            })
            .unwrap_or_else(|| na.clone()),
        Err(err) => {
            let valid = err.valid_up_to();
            if valid > 0 {
                let s = &slice[..valid];
                std::str::from_utf8(s)
                    .ok()
                    .and_then(|v| v.chars().next())
                    .map(|ch| {
                        if ch.is_control() {
                            format!("U+{:04X}", ch as u32)
                        } else {
                            format!("'{ch}' (U+{:04X})", ch as u32)
                        }
                    })
                    .unwrap_or_else(|| format!("0x{b0:02X}"))
            } else {
                format!(
                    "0x{b0:02X} ({})",
                    loc.tr("non-UTF-8", "非 UTF-8", "非 UTF-8")
                )
            }
        }
    };

    ByteInterpretation {
        u8_val: format!("{b0} (0x{b0:02X})"),
        i8_val: (b0 as i8).to_string(),
        bits: format!("{b0:08b}"),
        u16_le,
        i16_le,
        u16_be,
        u32_le,
        i32_le,
        u32_be,
        f32_le,
        u64_le,
        f64_le,
        utf8_preview,
    }
}

/// Parses a user-entered hex (`0x1A0`, `1a0`) or decimal (`416`) byte offset.
pub fn parse_hex_or_dec_offset(raw: &str) -> Option<u64> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|ch| *ch != '_' && *ch != ' ')
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    if let Some(hex) = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
    {
        return u64::from_str_radix(hex, 16).ok();
    }
    if cleaned
        .chars()
        .any(|ch| matches!(ch, 'a'..='f' | 'A'..='F'))
    {
        u64::from_str_radix(&cleaned, 16).ok()
    } else {
        cleaned.parse::<u64>().ok()
    }
}

/// Embedded GPUI / NSH root component reading [`HexBridge`] from `EngineContext`.
#[component]
pub fn HexWorkbenchRoot() -> impl IntoElement {
    let (bridge, snapshot) =
        vibex_nsh_ui::use_bridge_snapshot::<Arc<HexUiSnapshot>, HexUiCommand>();
    mount_hex_workbench_tree(bridge, snapshot)
}

/// Renders the complete spatial hex workbench bound to `bridge`.
pub fn render_hex_workbench_with_bridge(bridge: Arc<HexBridge>) -> AnyElement {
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
    mount_hex_workbench_tree(bridge, snapshot).into_element()
}

fn mount_hex_workbench_tree(
    bridge: Arc<HexBridge>,
    snapshot_sig: Signal<Arc<HexUiSnapshot>>,
) -> AnyElement {
    let viewport_w = signal(1040.0_f32);
    let offset_draft = signal(String::new());

    let kb_quote = Arc::clone(&bridge);
    on_key("alt+q", move |_| {
        kb_quote.send(HexUiCommand::QuoteSelection);
    });
    let kb_ins = Arc::clone(&bridge);
    on_key("]", move |_| {
        kb_ins.send(HexUiCommand::ToggleInspector);
    });
    let kb_esc = Arc::clone(&bridge);
    on_key("escape", move |_| {
        let snap = snapshot_sig.get_untracked();
        if snap.notice.is_some() {
            kb_esc.send(HexUiCommand::DismissNotice);
        } else if (snap.compact_mode || viewport_w.get_untracked() < COMPACT_BREAKPOINT)
            && snap.inspector_open
        {
            kb_esc.send(HexUiCommand::ToggleInspector);
        }
    });

    let top_bridge = Arc::clone(&bridge);
    let stage_bridge = Arc::clone(&bridge);
    let ins_bridge = Arc::clone(&bridge);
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
            render_top_bar(&snap, compact, theme, offset_draft, Arc::clone(&top_bridge))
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
                    if !snap.inspector_open || !matches!(snap.phase, HexContentPhase::Ready) {
                        return view().into_element();
                    }
                    let compact = snap.compact_mode || viewport_w.get() < COMPACT_BREAKPOINT;
                    let theme = SpatialWorkbenchTheme::from_palette_or_mode(
                        snap.theme_palette,
                        snap.dark_mode,
                    );
                    render_inspector_island(&snap, compact, theme, Arc::clone(&ins_bridge))
                }))
                .child(dynamic(move || {
                    let snap = snapshot_sig.get();
                    if !matches!(snap.phase, HexContentPhase::Ready) {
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
    snap: &HexUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    offset_draft: Signal<String>,
    bridge: Arc<HexBridge>,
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
                    text("HEX")
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.primary),
                ),
        );

    if !snap.magic_label.is_empty() && !compact {
        left = left.child(
            view()
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .bg(theme.sub_well_bg)
                .flex_row()
                .items_center()
                .child(
                    text(localize_magic_label(loc, &snap.magic_label))
                        .text_size(px(10.5))
                        .text_color(base.fg_secondary)
                        .truncate(),
                ),
        );
    }

    if snap.total_size > 0 {
        left = left.child(
            text(format_human_bytes(snap.total_size))
                .text_size(px(11.0))
                .tabular_nums()
                .text_color(base.fg_muted),
        );
    }

    let range_text = if snap.bytes.is_empty() {
        snap.display_title.clone()
    } else {
        let end_off = snap
            .offset
            .saturating_add(snap.bytes.len().saturating_sub(1) as u64);
        if compact {
            format!("0x{:X}–0x{:X}", snap.offset, end_off)
        } else {
            format!(
                "{} · 0x{:08X}–0x{:08X}",
                snap.display_title, snap.offset, end_off
            )
        }
    };

    let center = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .justify_center()
        .child(
            text(range_text)
                .text_size(px(11.5))
                .font_family(SharedString::from("monospace"))
                .tabular_nums()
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
                .on_press(move || b_dismiss.send(HexUiCommand::DismissNotice))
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

    if !compact {
        let b_jump_submit = Arc::clone(&bridge);
        let b_jump_btn = Arc::clone(&bridge);
        let draft_val = offset_draft.get();
        right = right.child(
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
                        .w(px(92.0))
                        .h(px(22.0))
                        .value(draft_val)
                        .placeholder("0x0000")
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg)
                        .on_change(move |val: &str| {
                            offset_draft.set(val.to_string());
                        })
                        .on_submit(move |val: &str| {
                            b_jump_submit.send(HexUiCommand::JumpToOffset(val.to_string()));
                        }),
                )
                .child(pod_text_btn(
                    loc.tr("Go", "跳转", "跳轉"),
                    None,
                    false,
                    false,
                    theme,
                    move || {
                        b_jump_btn.send(HexUiCommand::JumpToOffset(offset_draft.get_untracked()));
                    },
                )),
        );
    }

    let b_ins = Arc::clone(&bridge);
    right = right.child(pod_icon_btn(
        icons::panel_right(),
        snap.inspector_open,
        false,
        theme,
        move || b_ins.send(HexUiCommand::ToggleInspector),
    ));

    if snap.can_open_in_system_app {
        let b_sys = Arc::clone(&bridge);
        right = right.child(pod_icon_btn(
            icons::external_link(),
            false,
            false,
            theme,
            move || b_sys.send(HexUiCommand::OpenInSystemApp),
        ));
    }

    spatial_top_bar(left, center, right, theme)
}

fn render_stage(
    snap: &HexUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<HexBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;
    let right_pad = if !compact && snap.inspector_open {
        RIGHT_ISLAND_W + FLOATING_EDGE_INSET * 2.0
    } else {
        FLOATING_EDGE_INSET
    };

    match &snap.phase {
        HexContentPhase::Loading => view()
            .size_full()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .child(
                text(loc.tr(
                    "Reading binary slice",
                    "正在读取二进制分片",
                    "正在讀取二進位分片",
                ))
                .text_size(px(13.0))
                .text_color(base.fg_secondary),
            )
            .into_element(),
        HexContentPhase::Error(message) => {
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
                    move || b_retry.send(HexUiCommand::Retry),
                ))
                .into_element()
        }
        HexContentPhase::Ready => {
            let bytes: &[u8] = &snap.bytes;
            if bytes.is_empty() {
                return view()
                    .size_full()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        text(loc.tr(
                            "Empty binary file (0 B)",
                            "空二进制文件 (0 B)",
                            "空二進位檔案 (0 B)",
                        ))
                        .text_size(px(13.0))
                        .text_color(base.fg_muted),
                    )
                    .into_element();
            }

            let scale = f32::from(clamp_inspect_zoom(snap.zoom_percent)) / 100.0;
            let mono_sz = (12.0 * scale).clamp(9.5, 18.0);
            let row_h = (22.0 * scale).clamp(18.0, 32.0);
            let selected_rel = snap.selected_rel.min(bytes.len().saturating_sub(1));
            let selected_row = selected_rel / BYTES_PER_ROW;

            let mut table = view()
                .w_full()
                .max_w(px(860.0))
                .rounded(px(12.0))
                .bg(theme.island_bg)
                .border_1()
                .border_color(theme.island_rim)
                .overflow_hidden()
                .flex_col();

            // Column header
            table = table.child(
                view()
                    .w_full()
                    .h(px(28.0))
                    .px(px(12.0))
                    .bg(theme.sub_well_bg)
                    .border_b_1()
                    .border_color(base.divider_border)
                    .flex_row()
                    .items_center()
                    .gap(px(14.0))
                    .child(
                        text(loc.tr("OFFSET", "偏移", "偏移"))
                            .w(px(80.0 * scale))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .font_family(SharedString::from("monospace"))
                            .text_color(base.fg_muted),
                    )
                    .child(
                        text(if compact {
                            "00 01 02 03 04 05 06 07  08 09 0A 0B 0C 0D 0E 0F"
                        } else {
                            "00 01 02 03 04 05 06 07   08 09 0A 0B 0C 0D 0E 0F"
                        })
                        .flex_1()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(SharedString::from("monospace"))
                        .text_color(base.fg_muted),
                    )
                    .when(!compact, |v| {
                        v.child(
                            text("ASCII")
                                .w(px(136.0 * scale))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.fg_muted),
                        )
                    }),
            );

            let total_rows = bytes.len().div_ceil(BYTES_PER_ROW);
            for row_idx in 0..total_rows {
                let row_start = row_idx * BYTES_PER_ROW;
                let row_end = (row_start + BYTES_PER_ROW).min(bytes.len());
                let row_bytes = &bytes[row_start..row_end];
                let row_abs = snap.offset.saturating_add(row_start as u64);
                let is_selected_row = row_idx == selected_row;

                let ascii: String = row_bytes
                    .iter()
                    .map(|&b| {
                        if b.is_ascii_graphic() || b == b' ' {
                            char::from(b)
                        } else {
                            '.'
                        }
                    })
                    .collect();

                if is_selected_row {
                    // Active row renders individual clickable byte chips for exact byte inspection.
                    let mut hex_cells = view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_center()
                        .gap(px(if compact { 1.0 } else { 2.0 }));
                    for (col, &b) in row_bytes.iter().enumerate() {
                        let byte_rel = row_start + col;
                        let is_byte_sel = byte_rel == selected_rel;
                        let b_sel = Arc::clone(&bridge);
                        if col == 8 {
                            hex_cells =
                                hex_cells.child(view().w(px(if compact { 4.0 } else { 6.0 })));
                        }
                        hex_cells = hex_cells.child(
                            button()
                                .on_press(move || b_sel.send(HexUiCommand::SelectByte(byte_rel)))
                                .px(px(if compact { 1.0 } else { 2.0 }))
                                .h(px(row_h - 3.0))
                                .rounded(px(3.5))
                                .bg(if is_byte_sel {
                                    base.primary
                                } else {
                                    rgba(0x00000000).into()
                                })
                                .hover(move |s| {
                                    if is_byte_sel {
                                        s
                                    } else {
                                        s.bg(base.surface_hover)
                                    }
                                })
                                .flex_row()
                                .items_center()
                                .child(
                                    text(format!("{b:02X}"))
                                        .text_size(px(mono_sz))
                                        .font_family(SharedString::from("monospace"))
                                        .tabular_nums()
                                        .font_weight(if is_byte_sel {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if is_byte_sel {
                                            base.primary_fg
                                        } else if b == 0 {
                                            base.fg_muted
                                        } else {
                                            base.fg
                                        }),
                                ),
                        );
                    }

                    table = table.child(
                        view()
                            .w_full()
                            .min_h(px(row_h + 2.0))
                            .px(px(12.0))
                            .bg(theme.selection_wash)
                            .border_l_1()
                            .border_color(theme.selection_border)
                            .flex_row()
                            .items_center()
                            .gap(px(if compact { 10.0 } else { 14.0 }))
                            .child(
                                text(format!("{row_abs:08X}"))
                                    .w(px(80.0 * scale))
                                    .text_size(px(mono_sz))
                                    .font_family(SharedString::from("monospace"))
                                    .tabular_nums()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(base.primary),
                            )
                            .child(hex_cells)
                            .when(!compact, |v| {
                                v.child(
                                    text(ascii)
                                        .w(px(136.0 * scale))
                                        .text_size(px(mono_sz))
                                        .font_family(SharedString::from("monospace"))
                                        .text_color(base.fg),
                                )
                            }),
                    );
                } else {
                    let mut hex_str = String::with_capacity(50);
                    for (col, &b) in row_bytes.iter().enumerate() {
                        if col == 8 {
                            hex_str.push_str("  ");
                        } else if col > 0 {
                            hex_str.push(' ');
                        }
                        use std::fmt::Write as _;
                        let _ = write!(hex_str, "{b:02X}");
                    }
                    let b_row = Arc::clone(&bridge);
                    let row_bg = if row_idx % 2 == 1 {
                        with_alpha(base.fg, 0.02)
                    } else {
                        rgba(0x00000000).into()
                    };

                    table = table.child(
                        button()
                            .on_press(move || b_row.send(HexUiCommand::SelectByte(row_start)))
                            .w_full()
                            .h(px(row_h))
                            .px(px(12.0))
                            .bg(row_bg)
                            .hover(move |s| s.bg(base.surface_hover))
                            .flex_row()
                            .items_center()
                            .gap(px(14.0))
                            .child(
                                text(format!("{row_abs:08X}"))
                                    .w(px(80.0 * scale))
                                    .text_size(px(mono_sz))
                                    .font_family(SharedString::from("monospace"))
                                    .tabular_nums()
                                    .text_color(base.fg_muted),
                            )
                            .child(
                                text(hex_str)
                                    .flex_1()
                                    .text_size(px(mono_sz))
                                    .font_family(SharedString::from("monospace"))
                                    .tabular_nums()
                                    .text_color(base.fg),
                            )
                            .when(!compact, |v| {
                                v.child(
                                    text(ascii)
                                        .w(px(136.0 * scale))
                                        .text_size(px(mono_sz))
                                        .font_family(SharedString::from("monospace"))
                                        .text_color(base.fg_secondary),
                                )
                            }),
                    );
                }
            }

            scroll()
                .size_full()
                .child(
                    view()
                        .w_full()
                        .pt(px(FLOATING_EDGE_INSET))
                        .pl(px(FLOATING_EDGE_INSET))
                        .pr(px(right_pad))
                        .pb(px(FLOATING_BOTTOM_CLEARANCE + 12.0))
                        .flex_col()
                        .items_center()
                        .child(table),
                )
                .into_element()
        }
    }
}

fn render_inspector_island(
    snap: &HexUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<HexBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;
    let bytes: &[u8] = &snap.bytes;
    let sel = snap.selected_rel.min(bytes.len().saturating_sub(1));
    let slice = if sel < bytes.len() {
        &bytes[sel..]
    } else {
        &[]
    };
    let interp = interpret_bytes_for_locale(slice, loc);
    let abs_off = snap.selected_abs_offset();

    let b_prev = Arc::clone(&bridge);
    let b_next = Arc::clone(&bridge);
    let b_quote = Arc::clone(&bridge);

    let rows: [(&str, String); 13] = [
        ("UInt8", interp.u8_val),
        ("Int8", interp.i8_val),
        (loc.tr("Binary", "二进制", "二進位"), interp.bits),
        ("UInt16 (LE)", interp.u16_le),
        ("Int16 (LE)", interp.i16_le),
        ("UInt16 (BE)", interp.u16_be),
        ("UInt32 (LE)", interp.u32_le),
        ("Int32 (LE)", interp.i32_le),
        ("UInt32 (BE)", interp.u32_be),
        ("Float32 (LE)", interp.f32_le),
        ("UInt64 (LE)", interp.u64_le),
        ("Float64 (LE)", interp.f64_le),
        ("UTF-8", interp.utf8_preview),
    ];

    let mut body = view().w_full().p(px(12.0)).flex_col().gap(px(10.0)).child(
        view()
            .w_full()
            .p(px(8.0))
            .rounded(px(9.0))
            .bg(theme.sub_well_bg)
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                view()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        text(loc.tr("Offset", "偏移", "偏移"))
                            .text_size(px(10.0))
                            .text_color(base.fg_muted),
                    )
                    .child(
                        text(format!("0x{abs_off:08X} ({abs_off})"))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .font_family(SharedString::from("monospace"))
                            .tabular_nums()
                            .text_color(base.fg),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(pod_text_btn(
                        "-1B",
                        None,
                        false,
                        sel == 0,
                        theme,
                        move || {
                            b_prev.send(HexUiCommand::StepByte(-1));
                        },
                    ))
                    .child(pod_text_btn(
                        "+1B",
                        None,
                        false,
                        sel + 1 >= bytes.len(),
                        theme,
                        move || {
                            b_next.send(HexUiCommand::StepByte(1));
                        },
                    )),
            ),
    );

    let mut kv_list = view().w_full().flex_col().gap(px(4.0));
    for (label, value) in rows {
        kv_list = kv_list.child(
            view()
                .w_full()
                .min_h(px(24.0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(with_alpha(base.fg, 0.025))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(label)
                        .text_size(px(11.0))
                        .text_color(base.fg_muted)
                        .flex_shrink_0(),
                )
                .child(
                    text(value)
                        .text_size(px(11.0))
                        .font_family(SharedString::from("monospace"))
                        .tabular_nums()
                        .text_color(base.fg)
                        .truncate(),
                ),
        );
    }

    body = body.child(kv_list).child(
        view()
            .w_full()
            .p(px(8.0))
            .rounded(px(9.0))
            .bg(theme.sub_well_bg)
            .flex_col()
            .gap(px(6.0))
            .child(
                text(snap.active_anchor())
                    .text_size(px(10.5))
                    .font_family(SharedString::from("monospace"))
                    .text_color(base.fg_secondary)
                    .truncate(),
            )
            .child(ai_pod_button(
                loc.tr("Quote slice to AI", "引用切片到对话", "引用切片到對話"),
                false,
                theme,
                move || b_quote.send(HexUiCommand::QuoteSelection),
            )),
    );

    let title = loc.tr("Byte Inspector", "字节解析", "位元組解析");
    let b_close = Arc::clone(&bridge);

    if compact {
        let trailing = (!snap.magic_label.is_empty()).then(|| {
            text(localize_magic_label(loc, &snap.magic_label))
                .text_size(px(10.5))
                .text_color(base.fg_muted)
                .truncate()
                .into_element()
        });
        bottom_sheet_drawer(
            title,
            trailing,
            380.0,
            body.into_element(),
            None,
            base,
            move || b_close.send(HexUiCommand::ToggleInspector),
        )
    } else {
        floating_island_frame(false, RIGHT_ISLAND_W, title, body, theme, move || {
            b_close.send(HexUiCommand::ToggleInspector);
        })
    }
}

fn render_bottom_dock(
    snap: &HexUiSnapshot,
    compact: bool,
    theme: SpatialWorkbenchTheme,
    bridge: Arc<HexBridge>,
) -> AnyElement {
    let base = theme.base;
    let loc = snap.locale;
    let page_size = snap.page_size.max(BYTES_PER_ROW) as u64;
    let current_page = (snap.offset / page_size) + 1;
    let total_pages = snap.total_size.div_ceil(page_size).max(1);
    let at_start = snap.offset == 0;
    let at_end = snap.eof || snap.offset.saturating_add(snap.bytes.len() as u64) >= snap.total_size;

    let b_first = Arc::clone(&bridge);
    let b_prev = Arc::clone(&bridge);
    let b_next = Arc::clone(&bridge);
    let b_last = Arc::clone(&bridge);

    let left_pod = floating_pod_shell(theme).child(
        sub_well(theme)
            .when(!compact, |w| {
                w.child(pod_text_btn(
                    "0x0",
                    None,
                    false,
                    at_start,
                    theme,
                    move || b_first.send(HexUiCommand::FirstPage),
                ))
            })
            .child(pod_icon_btn(
                icons::chevron_left(),
                false,
                at_start,
                theme,
                move || b_prev.send(HexUiCommand::PrevPage),
            ))
            .child(
                text(format!("{current_page} / {total_pages}"))
                    .px(px(6.0))
                    .text_size(px(11.0))
                    .font_family(SharedString::from("monospace"))
                    .tabular_nums()
                    .text_color(base.fg_secondary),
            )
            .child(pod_icon_btn(
                icons::chevron_right(),
                false,
                at_end,
                theme,
                move || b_next.send(HexUiCommand::NextPage),
            ))
            .when(!compact, |w| {
                w.child(pod_text_btn(
                    loc.tr("End", "末尾", "結尾"),
                    None,
                    false,
                    at_end,
                    theme,
                    move || b_last.send(HexUiCommand::LastPage),
                ))
            }),
    );

    let b_quote = Arc::clone(&bridge);
    let center_pod = floating_pod_shell(theme).child(ai_pod_button(
        loc.tr("Quote", "引用", "引用"),
        false,
        theme,
        move || b_quote.send(HexUiCommand::QuoteSelection),
    ));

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
                    b_out.send(HexUiCommand::SetZoom(
                        zoom.saturating_sub(INSPECT_ZOOM_STEP),
                    ))
                },
                move || b_reset.send(HexUiCommand::ResetZoom),
                move || {
                    b_in.send(HexUiCommand::SetZoom(
                        zoom.saturating_add(INSPECT_ZOOM_STEP),
                    ))
                },
            ))
            .into_element()
    };

    bottom_floating_dock_frame(left_pod, center_pod, right_pod)
}

fn localize_magic_label(loc: NshLocale, raw: &str) -> String {
    match raw {
        "ELF 64-bit executable / shared object" => loc
            .tr(
                "ELF 64-bit executable / shared object",
                "ELF 64 位可执行文件 / 共享库",
                "ELF 64 位元可執行檔 / 共享函式庫",
            )
            .to_string(),
        "ELF 32-bit executable / shared object" => loc
            .tr(
                "ELF 32-bit executable / shared object",
                "ELF 32 位可执行文件 / 共享库",
                "ELF 32 位元可執行檔 / 共享函式庫",
            )
            .to_string(),
        "ELF binary" => loc
            .tr("ELF binary", "ELF 二进制文件", "ELF 二進位檔案")
            .to_string(),
        "JVM Class bytecode" => loc
            .tr(
                "JVM Class bytecode",
                "JVM Class 字节码",
                "JVM Class 位元組碼",
            )
            .to_string(),
        "Mach-O binary" => loc
            .tr("Mach-O binary", "Mach-O 二进制文件", "Mach-O 二進位檔案")
            .to_string(),
        "Windows PE / DOS executable" => loc
            .tr(
                "Windows PE / DOS executable",
                "Windows PE / DOS 可执行文件",
                "Windows PE / DOS 可執行檔",
            )
            .to_string(),
        "WebAssembly binary (WASM)" => loc
            .tr(
                "WebAssembly binary (WASM)",
                "WebAssembly 二进制 (WASM)",
                "WebAssembly 二進位 (WASM)",
            )
            .to_string(),
        "SQLite 3 database" => loc
            .tr("SQLite 3 database", "SQLite 3 数据库", "SQLite 3 資料庫")
            .to_string(),
        "PDF document" => loc.tr("PDF document", "PDF 文档", "PDF 文件").to_string(),
        "Apache Parquet columnar file" => loc
            .tr(
                "Apache Parquet columnar file",
                "Apache Parquet 列式文件",
                "Apache Parquet 欄式檔案",
            )
            .to_string(),
        "7z archive" => loc.tr("7z archive", "7z 压缩包", "7z 壓縮檔").to_string(),
        "XZ compressed stream" => loc
            .tr("XZ compressed stream", "XZ 压缩流", "XZ 壓縮串流")
            .to_string(),
        "Zstandard compressed stream" => loc
            .tr(
                "Zstandard compressed stream",
                "Zstandard 压缩流",
                "Zstandard 壓縮串流",
            )
            .to_string(),
        "GZIP compressed stream" => loc
            .tr("GZIP compressed stream", "GZIP 压缩流", "GZIP 壓縮串流")
            .to_string(),
        "ZIP container" => loc.tr("ZIP container", "ZIP 容器", "ZIP 容器").to_string(),
        "PNG image" => loc.tr("PNG image", "PNG 图像", "PNG 影像").to_string(),
        "JPEG image" => loc.tr("JPEG image", "JPEG 图像", "JPEG 影像").to_string(),
        "FLAC lossless audio" => loc
            .tr("FLAC lossless audio", "FLAC 无损音频", "FLAC 無損音訊")
            .to_string(),
        "Ogg container" => loc.tr("Ogg container", "Ogg 容器", "Ogg 容器").to_string(),
        "WAV audio" => loc.tr("WAV audio", "WAV 音频", "WAV 音訊").to_string(),
        "ISO BMFF / MP4 container" => loc
            .tr(
                "ISO BMFF / MP4 container",
                "ISO BMFF / MP4 容器",
                "ISO BMFF / MP4 容器",
            )
            .to_string(),
        "Empty file" => loc.tr("Empty file", "空文件", "空檔案").to_string(),
        "Binary data" => loc
            .tr("Binary data", "二进制数据", "二進位資料")
            .to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_interpreter_decodes_le_be_scalars_and_utf8() {
        let bytes = [0x41, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00];
        let interp = interpret_bytes(&bytes);
        assert_eq!(interp.u8_val, "65 (0x41)");
        assert_eq!(interp.bits, "01000001");
        assert_eq!(interp.u16_le, "65");
        assert_eq!(interp.u16_be, "16640");
        assert_eq!(interp.utf8_preview, "'A' (U+0041)");
    }

    #[test]
    fn parses_hex_and_decimal_offsets() {
        assert_eq!(parse_hex_or_dec_offset("0x1A0"), Some(0x1A0));
        assert_eq!(parse_hex_or_dec_offset("0X_00FF"), Some(255));
        assert_eq!(parse_hex_or_dec_offset("deadbeef"), Some(0xDEAD_BEEF));
        assert_eq!(parse_hex_or_dec_offset("4096"), Some(4096));
        assert_eq!(parse_hex_or_dec_offset("   "), None);
    }

    #[test]
    fn hex_magic_and_non_utf8_labels_localize_across_shipped_languages() {
        let non_utf8 = [0xFFu8];
        assert_eq!(
            interpret_bytes_for_locale(&non_utf8, NshLocale::ZhCn).utf8_preview,
            "0xFF (非 UTF-8)"
        );
        assert_eq!(
            interpret_bytes_for_locale(&non_utf8, NshLocale::Ja).utf8_preview,
            "0xFF (非 UTF-8)"
        );
        assert_eq!(
            interpret_bytes_for_locale(&non_utf8, NshLocale::De).utf8_preview,
            "0xFF (kein UTF-8)"
        );
        assert_eq!(
            localize_magic_label(NshLocale::ZhCn, "WebAssembly binary (WASM)"),
            "WebAssembly 二进制 (WASM)"
        );
        assert_eq!(
            localize_magic_label(NshLocale::Ja, "SQLite 3 database"),
            "SQLite 3 データベース"
        );
        assert_eq!(
            localize_magic_label(NshLocale::Ru, "7z archive"),
            "Архив 7z"
        );
    }
}
