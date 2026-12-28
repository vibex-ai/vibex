//! Rainbow circular color-picker trigger and freeform HSV + Hex/RGB color
//! picker panel for Vibex Bots.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::{element::PointerEvents, prelude::*};
use vibex_core::BotAvatarColor;

use crate::{
    bridge::BotSpaceLocale,
    controls::icon_btn,
    icons,
    theme::{SpaceTheme, with_alpha},
};

/// Converts HSV (`h` in `0.0..360.0`, `s` and `v` in `0.0..=1.0`) to 8-bit RGB.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match h {
        h if h < 60.0 => (c, x, 0.0),
        h if h < 120.0 => (x, c, 0.0),
        h if h < 180.0 => (0.0, c, x),
        h if h < 240.0 => (0.0, x, c),
        h if h < 300.0 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// Converts 8-bit RGB to HSV (`h` in `0.0..360.0`, `s` and `v` in `0.0..=1.0`).
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;

    let h = if delta <= 1e-6 {
        0.0
    } else if (max - rf).abs() <= 1e-6 {
        60.0 * (((gf - bf) / delta).rem_euclid(6.0))
    } else if (max - gf).abs() <= 1e-6 {
        60.0 * (((bf - rf) / delta) + 2.0)
    } else {
        60.0 * (((rf - gf) / delta) + 4.0)
    };
    let s = if max <= 1e-6 { 0.0 } else { delta / max };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

#[inline]
fn rgb_hsla(r: u8, g: u8, b: u8) -> Hsla {
    let packed = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
    rgb(packed).into()
}

/// Persistent reactive state for the freeform Bot color picker.
///
/// Stored on parent signal bundles (`BotCreateSignals`, `BotInspectorSignals`)
/// so dragging across the SV area or Hue bar survives parent re-renders cleanly.
#[derive(Clone, Copy)]
pub struct ColorPickerSignals {
    pub hue: Signal<f32>,
    pub sat: Signal<f32>,
    pub val: Signal<f32>,
    pub code_text: Signal<String>,
    pub code_error: Signal<bool>,
    pub r_text: Signal<String>,
    pub g_text: Signal<String>,
    pub b_text: Signal<String>,
    sv_size: Stored<(f32, f32)>,
    hue_width: Stored<f32>,
    synced_rgb: Stored<Option<(u8, u8, u8)>>,
}

impl ColorPickerSignals {
    pub fn new() -> Self {
        let (h, s, v) = rgb_to_hsv(0x63, 0x66, 0xF1);
        Self {
            hue: signal(h),
            sat: signal(s),
            val: signal(v),
            code_text: signal("#6366F1".to_string()),
            code_error: signal(false),
            r_text: signal("99".to_string()),
            g_text: signal("102".to_string()),
            b_text: signal("241".to_string()),
            sv_size: stored((296.0, 144.0)),
            hue_width: stored(296.0),
            synced_rgb: stored(None),
        }
    }

    pub fn reset(&self) {
        let (h, s, v) = rgb_to_hsv(0x63, 0x66, 0xF1);
        self.hue.set(h);
        self.sat.set(s);
        self.val.set(v);
        self.code_text.set("#6366F1".to_string());
        self.code_error.set(false);
        self.r_text.set("99".to_string());
        self.g_text.set("102".to_string());
        self.b_text.set("241".to_string());
        self.synced_rgb.with(|slot| *slot = None);
    }

    /// Synchronizes picker fields from the active `BotAvatarColor` whenever it
    /// changes externally (e.g. clicking one of the preset swatches or switching
    /// light/dark theme for `BotAvatarColor::Monochrome`).
    pub fn sync_from_color(&self, color: BotAvatarColor, dark: bool) {
        let rgb_tuple = color.rgb_for_theme(dark);
        let already_synced = self.synced_rgb.with(|slot| *slot == Some(rgb_tuple));
        if already_synced {
            return;
        }
        let (r, g, b) = rgb_tuple;
        let (h, s, v) = rgb_to_hsv(r, g, b);
        self.synced_rgb.with(|slot| *slot = Some(rgb_tuple));
        if s > 0.001 && v > 0.001 {
            self.hue.set(h);
        }
        self.sat.set(s);
        self.val.set(v);
        self.code_text.set(format!("#{r:02X}{g:02X}{b:02X}"));
        self.code_error.set(false);
        self.r_text.set(r.to_string());
        self.g_text.set(g.to_string());
        self.b_text.set(b.to_string());
    }

    fn apply_hsv(&self, h: f32, s: f32, v: f32) -> BotAvatarColor {
        let h = h.clamp(0.0, 359.9);
        let s = s.clamp(0.0, 1.0);
        let v = v.clamp(0.0, 1.0);
        let (r, g, b) = hsv_to_rgb(h, s, v);
        self.synced_rgb.with(|slot| *slot = Some((r, g, b)));
        self.hue.set(h);
        self.sat.set(s);
        self.val.set(v);
        self.code_text.set(format!("#{r:02X}{g:02X}{b:02X}"));
        self.code_error.set(false);
        self.r_text.set(r.to_string());
        self.g_text.set(g.to_string());
        self.b_text.set(b.to_string());
        BotAvatarColor::Custom { r, g, b }
    }

    fn apply_code_input(&self, raw: String) -> Option<BotAvatarColor> {
        self.code_text.set(raw.clone());
        if let Some((r, g, b)) = BotAvatarColor::parse_rgb_code(&raw) {
            let (h, s, v) = rgb_to_hsv(r, g, b);
            self.synced_rgb.with(|slot| *slot = Some((r, g, b)));
            if s > 0.001 && v > 0.001 {
                self.hue.set(h);
            }
            self.sat.set(s);
            self.val.set(v);
            self.r_text.set(r.to_string());
            self.g_text.set(g.to_string());
            self.b_text.set(b.to_string());
            self.code_error.set(false);
            Some(BotAvatarColor::Custom { r, g, b })
        } else {
            self.code_error.set(!raw.trim().is_empty());
            None
        }
    }

    fn apply_channel_input(&self, channel: usize, raw: String) -> Option<BotAvatarColor> {
        let sanitized: String = raw.chars().filter(|c| c.is_ascii_digit()).take(3).collect();
        match channel {
            0 => self.r_text.set(sanitized.clone()),
            1 => self.g_text.set(sanitized.clone()),
            _ => self.b_text.set(sanitized.clone()),
        }
        let r = self.r_text.with_untracked(|s| s.parse::<u8>().ok())?;
        let g = self.g_text.with_untracked(|s| s.parse::<u8>().ok())?;
        let b = self.b_text.with_untracked(|s| s.parse::<u8>().ok())?;
        let (h, s, v) = rgb_to_hsv(r, g, b);
        self.synced_rgb.with(|slot| *slot = Some((r, g, b)));
        if s > 0.001 && v > 0.001 {
            self.hue.set(h);
        }
        self.sat.set(s);
        self.val.set(v);
        self.code_text.set(format!("#{r:02X}{g:02X}{b:02X}"));
        self.code_error.set(false);
        Some(BotAvatarColor::Custom { r, g, b })
    }
}

impl Default for ColorPickerSignals {
    fn default() -> Self {
        Self::new()
    }
}

/// Circular rainbow wheel trigger button placed beside the 10 preset color dots.
pub fn rainbow_color_trigger(
    cur_color: BotAvatarColor,
    picker_open: bool,
    theme: SpaceTheme,
    outer_px: f32,
    inner_px: f32,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let active = cur_color.is_custom() || picker_open;
    let custom_rgb = match cur_color {
        BotAvatarColor::Custom { r, g, b } => Some((r, g, b)),
        _ => None,
    };

    button()
        .on_press(on_press)
        .size(px(outer_px))
        .rounded_full()
        .items_center()
        .justify_center()
        .border(px(if active { 1.5 } else { 0.0 }))
        .border_color(if active {
            theme.fg
        } else {
            rgba(0x00000000).into()
        })
        .cursor_pointer()
        .transition_all()
        .duration(140.0)
        .hover(|s| s.scale(1.14))
        .active(|s| s.scale(0.92))
        .child(
            view()
                .size(px(inner_px))
                .rounded_full()
                .overflow_hidden()
                .child(
                    canvas(move || paint_rainbow_wheel(inner_px, custom_rgb)).size(px(inner_px)),
                ),
        )
}

fn paint_rainbow_wheel(size_px: f32, custom_rgb: Option<(u8, u8, u8)>) -> Painter {
    let cx = size_px * 0.5;
    let cy = size_px * 0.5;
    let radius = size_px * 0.52;
    let mut p = Painter::new();

    const SEGMENTS: usize = 36;
    let step_deg = 360.0 / SEGMENTS as f32;
    for i in 0..SEGMENTS {
        let deg = i as f32 * step_deg;
        // Slight angular overlap prevents hairline anti-aliasing seams between wedges.
        let a0 = (deg - 90.0).to_radians();
        let a1 = (deg - 90.0 + step_deg + 1.8).to_radians();
        let (r, g, b) = hsv_to_rgb(deg, 0.90, 1.0);
        p = p
            .begin_path()
            .move_to(cx, cy)
            .arc(cx, cy, radius, a0, a1)
            .close_path()
            .fill_color(rgb_hsla(r, g, b))
            .fill();
    }

    if let Some((r, g, b)) = custom_rgb {
        let lum = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
        let ring_col: Hsla = if lum > 170.0 {
            rgba(0x0F172ACC).into()
        } else {
            rgba(0xFFFFFFE6).into()
        };
        p = p
            .begin_path()
            .arc(cx, cy, size_px * 0.29, 0.0, std::f32::consts::TAU)
            .close_path()
            .fill_color(ring_col)
            .fill()
            .begin_path()
            .arc(cx, cy, size_px * 0.22, 0.0, std::f32::consts::TAU)
            .close_path()
            .fill_color(rgb_hsla(r, g, b))
            .fill();
    } else {
        p = p
            .begin_path()
            .arc(cx, cy, size_px * 0.14, 0.0, std::f32::consts::TAU)
            .close_path()
            .fill_color(rgba(0xFFFFFFCC))
            .fill();
    }

    p
}

/// Interactive color picker card supporting 2D saturation/brightness picking,
/// full-spectrum hue scrubbing, unified Hex/RGB code input, and R/G/B inputs.
pub fn render_color_picker_panel(
    cur_color: BotAvatarColor,
    sig: ColorPickerSignals,
    locale: BotSpaceLocale,
    theme: SpaceTheme,
    on_pick: impl Fn(BotAvatarColor) + 'static,
    on_close: impl Fn() + 'static,
) -> impl IntoElement {
    sig.sync_from_color(cur_color, theme.dark);

    let on_pick: Arc<dyn Fn(BotAvatarColor) + 'static> = Arc::new(on_pick);

    // 1. 2D Saturation × Brightness area
    let on_pick_sv_down = Arc::clone(&on_pick);
    let on_pick_sv_move = Arc::clone(&on_pick);
    let apply_sv_point = move |x: f32, y: f32, cb_pick: &Arc<dyn Fn(BotAvatarColor) + 'static>| {
        let (w, h) = sig.sv_size.with(|sz| *sz);
        let s = (x / w.max(1.0)).clamp(0.0, 1.0);
        let v = (1.0 - (y / h.max(1.0))).clamp(0.0, 1.0);
        let hue = sig.hue.with_untracked(|v| *v);
        let picked = sig.apply_hsv(hue, s, v);
        cb_pick(picked);
    };

    let sv_area = view()
        .relative()
        .w_full()
        .h(px(144.0))
        .rounded(px(10.0))
        .overflow_hidden()
        .bg(move || {
            let (pr, pg, pb) = hsv_to_rgb(sig.hue.get(), 1.0, 1.0);
            rgb_hsla(pr, pg, pb)
        })
        .cursor_pointer()
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0.max(40.0);
            let h = bounds.size.height.0.max(40.0);
            sig.sv_size.with(|sz| *sz = (w, h));
        })
        .on_press_down(move |ev: &PressEvent| {
            apply_sv_point(ev.position.x.0, ev.position.y.0, &on_pick_sv_down);
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            if ev.pressed_button == Some(MouseButton::Left) {
                apply_sv_point(ev.position.x.0, ev.position.y.0, &on_pick_sv_move);
            }
        })
        .child(
            view()
                .absolute()
                .inset_0()
                .bg_linear_to_r()
                .gradient_from(rgb(0xFFFFFF))
                .gradient_to(rgba(0xFFFFFF00))
                .pointer_events(PointerEvents::None),
        )
        .child(
            view()
                .absolute()
                .inset_0()
                .bg_linear_to_b()
                .gradient_from(rgba(0x00000000))
                .gradient_to(rgb(0x000000))
                .pointer_events(PointerEvents::None),
        )
        .child(
            view()
                .absolute()
                .inset_0()
                .rounded(px(10.0))
                .border_1()
                .border_color(if theme.dark {
                    rgba(0xFFFFFF18)
                } else {
                    rgba(0x0F172A1A)
                })
                .pointer_events(PointerEvents::None),
        )
        .child(
            view()
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None)
                .child(dynamic(move || {
                    let cur_h = sig.hue.get();
                    let cur_s = sig.sat.get();
                    let cur_v = sig.val.get();
                    let (cr, cg, cb) = hsv_to_rgb(cur_h, cur_s, cur_v);
                    let current_hsla = rgb_hsla(cr, cg, cb);
                    let (sv_w, sv_h) = sig.sv_size.with(|sz| *sz);
                    let sv_thumb_x = (cur_s * sv_w - 7.0).clamp(-3.0, (sv_w - 11.0).max(-3.0));
                    let sv_thumb_y =
                        ((1.0 - cur_v) * sv_h - 7.0).clamp(-3.0, (sv_h - 11.0).max(-3.0));
                    view()
                        .absolute()
                        .left(px(sv_thumb_x))
                        .top(px(sv_thumb_y))
                        .size(px(14.0))
                        .rounded_full()
                        .bg(current_hsla)
                        .border_2()
                        .border_color(rgb(0xFFFFFF))
                        .shadow_sm()
                        .pointer_events(PointerEvents::None)
                        .into_element()
                })),
        );

    // 2. Full-spectrum Hue rainbow slider
    let on_pick_hue_down = Arc::clone(&on_pick);
    let on_pick_hue_move = Arc::clone(&on_pick);
    let apply_hue_x = move |x: f32, cb_pick: &Arc<dyn Fn(BotAvatarColor) + 'static>| {
        let w = sig.hue_width.with(|v| *v).max(1.0);
        let h = (x / w).clamp(0.0, 1.0) * 359.9;
        let s = sig.sat.with_untracked(|v| *v);
        let v = sig.val.with_untracked(|v| *v);
        // If picking a hue from pure white/black, gently nudge saturation/value so the hue shows.
        let (eff_s, eff_v) = if s < 0.05 && v > 0.95 {
            (0.72, v)
        } else if v < 0.05 {
            (s.max(0.72), 0.72)
        } else {
            (s, v)
        };
        let picked = sig.apply_hsv(h, eff_s, eff_v);
        cb_pick(picked);
    };

    let hue_bar = view()
        .relative()
        .w_full()
        .h(px(16.0))
        .items_center()
        .justify_center()
        .cursor_pointer()
        .on_layout(move |bounds: &Bounds<Points>| {
            let w = bounds.size.width.0.max(40.0);
            sig.hue_width.with(|slot| *slot = w);
        })
        .on_press_down(move |ev: &PressEvent| {
            apply_hue_x(ev.position.x.0, &on_pick_hue_down);
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            if ev.pressed_button == Some(MouseButton::Left) {
                apply_hue_x(ev.position.x.0, &on_pick_hue_move);
            }
        })
        .child(
            view()
                .w_full()
                .h(px(12.0))
                .rounded_full()
                .overflow_hidden()
                .flex_row()
                .pointer_events(PointerEvents::None)
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .bg_linear_to_r()
                        .gradient_from(rgb(0xFF0000))
                        .gradient_to(rgb(0xFFFF00)),
                )
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .bg_linear_to_r()
                        .gradient_from(rgb(0xFFFF00))
                        .gradient_to(rgb(0x00FF00)),
                )
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .bg_linear_to_r()
                        .gradient_from(rgb(0x00FF00))
                        .gradient_to(rgb(0x00FFFF)),
                )
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .bg_linear_to_r()
                        .gradient_from(rgb(0x00FFFF))
                        .gradient_to(rgb(0x0000FF)),
                )
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .bg_linear_to_r()
                        .gradient_from(rgb(0x0000FF))
                        .gradient_to(rgb(0xFF00FF)),
                )
                .child(
                    view()
                        .flex_1()
                        .h_full()
                        .bg_linear_to_r()
                        .gradient_from(rgb(0xFF00FF))
                        .gradient_to(rgb(0xFF0000)),
                ),
        )
        .child(
            view()
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::None)
                .child(dynamic(move || {
                    let cur_h = sig.hue.get();
                    let (pr, pg, pb) = hsv_to_rgb(cur_h, 1.0, 1.0);
                    let pure_hue_hsla = rgb_hsla(pr, pg, pb);
                    let hue_w = sig.hue_width.with(|w| *w);
                    let hue_thumb_x =
                        ((cur_h / 360.0) * hue_w - 8.0).clamp(0.0, (hue_w - 16.0).max(0.0));
                    view()
                        .absolute()
                        .left(px(hue_thumb_x))
                        .top(px(0.0))
                        .size(px(16.0))
                        .rounded_full()
                        .bg(pure_hue_hsla)
                        .border_2()
                        .border_color(rgb(0xFFFFFF))
                        .shadow_sm()
                        .pointer_events(PointerEvents::None)
                        .into_element()
                })),
        );

    // 3. Unified Hex / RGB code row + preview swatch + close button
    let on_pick_code = Arc::clone(&on_pick);
    let code_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(
            view()
                .size(px(28.0))
                .flex_shrink_0()
                .rounded(px(8.0))
                .bg(move || {
                    let (cr, cg, cb) = hsv_to_rgb(sig.hue.get(), sig.sat.get(), sig.val.get());
                    rgb_hsla(cr, cg, cb)
                }),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(8.0))
                .bg(theme.input_bg)
                .border_1()
                .border_color(move || {
                    if sig.code_error.get() {
                        theme.danger
                    } else {
                        theme.border
                    }
                })
                .justify_center()
                .child(
                    input()
                        .w_full()
                        .value(move || sig.code_text.get())
                        .placeholder(locale.tr(
                            "#FF6B9D or rgb(255, 107, 157)",
                            "#FF6B9D 或 rgb(255, 107, 157)",
                            "#FF6B9D 或 rgb(255, 107, 157)",
                        ))
                        .placeholder_color(with_alpha(theme.fg_muted, 0.72))
                        .caret_color(theme.fg)
                        .font_family(move || {
                            nsh_base::theme()
                                .font_mono
                                .clone()
                                .unwrap_or_else(|| SharedString::from("monospace"))
                        })
                        .text_size(px(12.0))
                        .text_color(theme.fg)
                        .on_change(move |raw: &str| {
                            if let Some(color) = sig.apply_code_input(raw.to_string()) {
                                on_pick_code(color);
                            }
                        }),
                ),
        )
        .child(icon_btn(
            icons::x_mark(),
            26.0,
            12.0,
            theme.fg_muted,
            theme.surface_hover,
            None,
            on_close,
        ));

    // 4. Individual R / G / B numeric channel inputs
    let rgb_field = |label: &'static str, value_sig: Signal<String>, channel: usize| {
        let on_pick_ch = Arc::clone(&on_pick);
        view()
            .flex_1()
            .min_w(px(0.0))
            .h(px(26.0))
            .px(px(7.0))
            .rounded(px(7.0))
            .bg(theme.input_bg)
            .border_1()
            .border_color(theme.border_subtle)
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(
                text(label)
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.fg_muted),
            )
            .child(
                input()
                    .flex_1()
                    .min_w(px(0.0))
                    .value(move || value_sig.get())
                    .caret_color(theme.fg)
                    .font_family(move || {
                        nsh_base::theme()
                            .font_mono
                            .clone()
                            .unwrap_or_else(|| SharedString::from("monospace"))
                    })
                    .text_size(px(12.0))
                    .text_color(theme.fg)
                    .on_change(move |raw: &str| {
                        if let Some(color) = sig.apply_channel_input(channel, raw.to_string()) {
                            on_pick_ch(color);
                        }
                    }),
            )
    };

    let rgb_row = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(rgb_field("R", sig.r_text, 0))
        .child(rgb_field("G", sig.g_text, 1))
        .child(rgb_field("B", sig.b_text, 2));

    view()
        .w_full()
        .max_w(px(320.0))
        .p(px(12.0))
        .rounded(px(14.0))
        .bg(theme.surface_elevated)
        .shadow_md()
        .gap(px(10.0))
        .on_press(|| {})
        .child(sv_area)
        .child(hue_bar)
        .child(code_row)
        .child(rgb_row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_rgb_roundtrip_matches_primaries_and_custom_colors() {
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), (255, 0, 0));
        assert_eq!(hsv_to_rgb(120.0, 1.0, 1.0), (0, 255, 0));
        assert_eq!(hsv_to_rgb(240.0, 1.0, 1.0), (0, 0, 255));
        assert_eq!(hsv_to_rgb(180.0, 0.0, 1.0), (255, 255, 255));
        assert_eq!(hsv_to_rgb(180.0, 1.0, 0.0), (0, 0, 0));

        for (r, g, b) in [
            (255, 107, 157),
            (18, 210, 168),
            (99, 102, 241),
            (245, 158, 11),
            (30, 41, 59),
        ] {
            let (h, s, v) = rgb_to_hsv(r, g, b);
            let (rr, gg, bb) = hsv_to_rgb(h, s, v);
            assert!((r as i16 - rr as i16).abs() <= 1);
            assert!((g as i16 - gg as i16).abs() <= 1);
            assert!((b as i16 - bb as i16).abs() <= 1);
        }
    }
}
