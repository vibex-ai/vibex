//! Borderless input controls: text fields, secret fields, multiline fields,
//! search bar, number stepper, draggable slider, and animated toggle switch.

use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::{
    animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec},
    prelude::*,
};

use crate::{
    controls::{
        buttons::icon_btn, next_control_key, record_switch_toggle, take_switch_slide_delta,
    },
    icons,
    theme::{NshTheme, contrast_fg, mix_hsla},
};

/// Borderless recessed single-line text input.
#[allow(clippy::too_many_arguments)]
pub fn text_field(
    value: impl IntoReactive<String>,
    placeholder: impl Into<String>,
    monospace: bool,
    masked: bool,
    on_elevated: bool,
    width_px: Option<f32>,
    theme: NshTheme,
    on_change: impl Fn(String) + 'static,
) -> AnyElement {
    let mut inp = input()
        .value(value)
        .placeholder(placeholder.into())
        .placeholder_color(theme.fg_muted)
        .caret_color(theme.primary)
        .text_size(px(12.5))
        .text_color(theme.fg)
        .w_full()
        .on_change(move |v: &str| on_change(v.to_string()));
    if monospace {
        inp = inp.font_family(SharedString::from("monospace"));
    }
    if masked {
        inp = inp.masked(true);
    }
    if monospace || masked {
        inp = inp.spell_check(false).auto_correct(false);
    }

    let mut shell = view()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(theme.field_bg(on_elevated))
        .border_1()
        .border_color(theme.input_border)
        .flex_row()
        .items_center()
        .child(inp);

    if let Some(w) = width_px {
        shell = shell.w(px(w)).flex_shrink_0();
    } else {
        shell = shell.w_full();
    }

    shell.into_element()
}

/// Interactive recessed text input with optional auto-focus, select-all on
/// focus, and Enter-to-submit handler.
#[allow(clippy::too_many_arguments)]
pub fn text_field_interactive(
    value: impl IntoReactive<String>,
    placeholder: impl Into<String>,
    monospace: bool,
    masked: bool,
    on_elevated: bool,
    width_px: Option<f32>,
    auto_focus: bool,
    select_text_on_focus: bool,
    theme: NshTheme,
    on_change: impl Fn(String) + 'static,
    on_submit: impl Fn(String) + 'static,
) -> AnyElement {
    let mut inp = input()
        .value(value)
        .placeholder(placeholder.into())
        .placeholder_color(theme.fg_muted)
        .caret_color(theme.primary)
        .text_size(px(12.5))
        .text_color(theme.fg)
        .w_full()
        .on_change(move |v: &str| on_change(v.to_string()))
        .on_submit(move |v: &str| on_submit(v.to_string()));
    if monospace {
        inp = inp.font_family(SharedString::from("monospace"));
    }
    if masked {
        inp = inp.masked(true);
    }
    if monospace || masked {
        inp = inp.spell_check(false).auto_correct(false);
    }
    if auto_focus {
        inp = inp.auto_focus(true);
    }
    if select_text_on_focus {
        inp = inp.select_text_on_focus(true);
    }

    let mut shell = view()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(theme.field_bg(on_elevated))
        .border_1()
        .border_color(theme.input_border)
        .flex_row()
        .items_center()
        .child(inp);

    if let Some(w) = width_px {
        shell = shell.w(px(w)).flex_shrink_0();
    } else {
        shell = shell.w_full();
    }

    shell.into_element()
}

/// Secret / API-key input with reveal/hide eye toggle and optional copy button.
#[allow(clippy::too_many_arguments)]
pub fn secret_field(
    value: impl IntoReactive<String>,
    placeholder: impl Into<String>,
    revealed: Signal<bool>,
    on_elevated: bool,
    width_px: Option<f32>,
    theme: NshTheme,
    on_change: impl Fn(String) + 'static,
    on_copy: Option<Box<dyn Fn() + 'static>>,
) -> AnyElement {
    // Bind `masked` and the eye icon directly as reactive props instead of
    // wrapping the input and toggle button in nested `dynamic(...)` regions.
    // This preserves focus/caret across reveal toggles and avoids nested
    // region teardown issues if an ancestor re-renders.
    let inp = input()
        .value(value)
        .placeholder(placeholder.into())
        .placeholder_color(theme.fg_muted)
        .caret_color(theme.primary)
        .font_family(SharedString::from("monospace"))
        .text_size(px(12.5))
        .text_color(theme.fg)
        .masked(move || !revealed.get())
        .spell_check(false)
        .auto_correct(false)
        .w_full()
        .on_change(move |v: &str| on_change(v.to_string()));

    let hover = theme.surface_hover;
    let toggle_btn = button()
        .on_press(move || revealed.set(!revealed.get_untracked()))
        .size(px(24.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.94).opacity(0.84))
        .child(
            svg(move || {
                if revealed.get() {
                    icons::eye_off()
                } else {
                    icons::eye()
                }
            })
            .size(px(14.0))
            .flex_shrink_0()
            .text_color(theme.fg_muted),
        );

    let mut shell = view()
        .h(px(32.0))
        .pl(px(10.0))
        .pr(px(4.0))
        .rounded(px(8.0))
        .bg(theme.field_bg(on_elevated))
        .border_1()
        .border_color(theme.input_border)
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(view().flex_1().min_w(px(0.0)).child(inp))
        .child(toggle_btn);

    if let Some(copy_cb) = on_copy {
        shell = shell.child(icon_btn(
            icons::copy(),
            24.0,
            12.0,
            theme.fg_muted,
            false,
            theme,
            copy_cb,
        ));
    }

    if let Some(w) = width_px {
        shell = shell.w(px(w)).flex_shrink_0();
    } else {
        shell = shell.w_full();
    }

    shell.into_element()
}

/// Multiline text / JSON / YAML / prompt editor field.
#[allow(clippy::too_many_arguments)]
pub fn multiline_field(
    value: impl IntoReactive<String>,
    placeholder: impl Into<String>,
    monospace: bool,
    min_height_px: f32,
    on_elevated: bool,
    theme: NshTheme,
    on_change: impl Fn(String) + 'static,
) -> AnyElement {
    let mut inp = input()
        .multiline(true)
        .value(value)
        .placeholder(placeholder.into())
        .placeholder_color(theme.fg_muted)
        .caret_color(theme.primary)
        .text_size(px(12.5))
        .line_height(px(18.5))
        .text_color(theme.fg)
        .w_full()
        .min_h(px(min_height_px))
        .on_change(move |v: &str| on_change(v.to_string()));
    if monospace {
        inp = inp
            .font_family(SharedString::from("monospace"))
            .spell_check(false)
            .auto_correct(false);
    }

    view()
        .w_full()
        .min_h(px(min_height_px + 16.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .bg(theme.field_bg(on_elevated))
        .border_1()
        .border_color(theme.input_border)
        .child(inp)
        .into_element()
}

/// Search bar with leading magnifier icon, inline clear button, and 1px hairline.
#[allow(clippy::too_many_arguments)]
pub fn search_bar(
    query: Signal<String>,
    placeholder: impl Into<String>,
    on_elevated: bool,
    height_px: f32,
    theme: NshTheme,
    on_change: impl Fn(String) + 'static,
) -> AnyElement {
    let on_change = Arc::new(on_change);
    let on_input = on_change.clone();
    let on_clear = on_change;

    let clear_slot = dynamic(move || {
        if query.get().is_empty() {
            return view().size(px(0.0)).into_element();
        }
        let cb = on_clear.clone();
        icon_btn(
            icons::x_mark(),
            22.0,
            12.0,
            theme.fg_muted,
            false,
            theme,
            move || {
                query.set(String::new());
                cb(String::new());
            },
        )
    });

    view()
        .w_full()
        .h(px(height_px))
        .pl(px(10.0))
        .pr(px(5.0))
        .rounded(px(8.0))
        .bg(theme.field_bg(on_elevated))
        .border_1()
        .border_color(theme.input_border)
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .child(
            svg(icons::search())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .child(
            input()
                .value(move || query.get())
                .placeholder(placeholder.into())
                .placeholder_color(theme.fg_muted)
                .caret_color(theme.primary)
                .text_size(px(12.5))
                .text_color(theme.fg)
                .flex_1()
                .min_w(px(0.0))
                .on_change(move |v: &str| {
                    let next = v.to_string();
                    query.set(next.clone());
                    on_input(next);
                }),
        )
        .child(clear_slot)
        .into_element()
}

/// Search bar with leading magnifier icon, inline clear button, and Enter
/// submit handler for remote catalog queries.
#[allow(clippy::too_many_arguments)]
pub fn search_bar_submit(
    query: Signal<String>,
    placeholder: impl Into<String>,
    on_elevated: bool,
    height_px: f32,
    theme: NshTheme,
    on_change: impl Fn(String) + 'static,
    on_submit: impl Fn(String) + 'static,
) -> AnyElement {
    let on_change = Arc::new(on_change);
    let on_input = on_change.clone();
    let on_clear = on_change;

    let clear_slot = dynamic(move || {
        if query.get().is_empty() {
            return view().size(px(0.0)).into_element();
        }
        let cb = on_clear.clone();
        icon_btn(
            icons::x_mark(),
            22.0,
            12.0,
            theme.fg_muted,
            false,
            theme,
            move || {
                query.set(String::new());
                cb(String::new());
            },
        )
    });

    view()
        .w_full()
        .h(px(height_px))
        .pl(px(10.0))
        .pr(px(5.0))
        .rounded(px(8.0))
        .bg(theme.field_bg(on_elevated))
        .border_1()
        .border_color(theme.input_border)
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .child(
            svg(icons::search())
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg_muted),
        )
        .child(
            input()
                .value(move || query.get())
                .placeholder(placeholder.into())
                .placeholder_color(theme.fg_muted)
                .caret_color(theme.primary)
                .text_size(px(12.5))
                .text_color(theme.fg)
                .flex_1()
                .min_w(px(0.0))
                .on_change(move |v: &str| {
                    let next = v.to_string();
                    query.set(next.clone());
                    on_input(next);
                })
                .on_submit(move |v: &str| {
                    let next = v.to_string();
                    query.set(next.clone());
                    on_submit(next);
                }),
        )
        .child(clear_slot)
        .into_element()
}

/// Borderless recessed number stepper (`-`  value  `+`).
#[allow(clippy::too_many_arguments)]
pub fn number_stepper(
    display_value: impl Into<String>,
    can_dec: bool,
    can_inc: bool,
    theme: NshTheme,
    on_dec: impl Fn() + 'static,
    on_inc: impl Fn() + 'static,
) -> AnyElement {
    let track_bg = theme.segmented_track(true);
    let hover = theme.surface_hover;
    view()
        .flex_row()
        .items_center()
        .h(px(30.0))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(track_bg)
        .flex_shrink_0()
        .gap(px(2.0))
        .child(
            button()
                .disabled(!can_dec)
                .on_press(on_dec)
                .size(px(26.0))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .justify_center()
                .opacity(if can_dec { 1.0 } else { 0.35 })
                .hover(move |s| s.bg(hover))
                .child(
                    svg(icons::minus())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.fg),
                ),
        )
        .child(
            view()
                .min_w(px(52.0))
                .px(px(6.0))
                .flex_row()
                .items_center()
                .justify_center()
                .child(
                    text(display_value.into())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .tabular_nums()
                        .text_color(theme.fg),
                ),
        )
        .child(
            button()
                .disabled(!can_inc)
                .on_press(on_inc)
                .size(px(26.0))
                .rounded(px(6.0))
                .flex_row()
                .items_center()
                .justify_center()
                .opacity(if can_inc { 1.0 } else { 0.35 })
                .hover(move |s| s.bg(hover))
                .child(
                    svg(icons::plus())
                        .size(px(12.0))
                        .flex_shrink_0()
                        .text_color(theme.fg),
                ),
        )
        .into_element()
}

/// Smooth draggable borderless slider with tonal recessed track, filled
/// primary bar, circular thumb, and tabular readout.
#[allow(clippy::too_many_arguments)]
pub fn slider_control(
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    display_label: impl Into<String>,
    disabled: bool,
    theme: NshTheme,
    on_change: impl Fn(f32) + 'static,
) -> AnyElement {
    let track_w = 160.0_f32;
    let span = (max - min).max(1e-4);
    let frac = ((value - min) / span).clamp(0.0, 1.0);
    let fill_w = (frac * track_w).clamp(0.0, track_w);
    let thumb_left = (fill_w - 7.0).clamp(0.0, track_w - 14.0);

    let on_change = Arc::new(on_change);
    let quantize = move |x: f32| -> f32 {
        let ratio = (x / track_w).clamp(0.0, 1.0);
        let raw = min + ratio * span;
        let stepped = if step > 0.0 {
            ((raw - min) / step).round() * step + min
        } else {
            raw
        };
        stepped.clamp(min, max)
    };

    let on_down = on_change.clone();
    let on_move = on_change;

    let thumb_bg = if theme.dark {
        rgb(0xF8FAFC).into()
    } else {
        theme.surface_tile
    };

    let mut track = view()
        .relative()
        .w(px(track_w))
        .h(px(24.0))
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .opacity(if disabled { 0.45 } else { 1.0 });

    if !disabled {
        track = track
            .cursor_pointer()
            .on_press_down(move |ev: &PressEvent| {
                on_down(quantize(ev.position.x.0));
            })
            .on_mouse_move(move |ev: &MouseEvent| {
                if ev.pressed_button == Some(MouseButton::Left) {
                    on_move(quantize(ev.position.x.0));
                }
            });
    }

    track = track
        .child(
            view()
                .w(px(track_w))
                .h(px(6.0))
                .rounded_full()
                .bg(theme.segmented_track(true))
                .overflow_hidden()
                .pointer_events(PointerEvents::None)
                .child(
                    view()
                        .w(px(fill_w))
                        .h_full()
                        .rounded_full()
                        .bg(theme.primary),
                ),
        )
        .child(
            view()
                .absolute()
                .left(px(thumb_left))
                .top(px(5.0))
                .size(px(14.0))
                .rounded_full()
                .bg(thumb_bg)
                .shadow_sm()
                .pointer_events(PointerEvents::None),
        );

    view()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .flex_shrink_0()
        .child(track)
        .child(
            view().min_w(px(44.0)).flex_row().justify_end().child(
                text(display_label.into())
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .tabular_nums()
                    .text_color(theme.fg_secondary),
            ),
        )
        .into_element()
}

/// Borderless animated toggle switch with deterministic slide transition.
pub fn toggle_switch(
    checked: bool,
    disabled: bool,
    theme: NshTheme,
    on_toggle: impl Fn() + 'static,
) -> AnyElement {
    let sw_key = next_control_key("sw", "");
    let slide_delta_x = take_switch_slide_delta(&sw_key, checked);
    let track_bg = if checked {
        theme.primary
    } else {
        theme.segmented_track(true)
    };
    let track_hover = if checked {
        mix_hsla(theme.primary, contrast_fg(theme.primary), 0.08)
    } else {
        mix_hsla(track_bg, theme.fg, if theme.dark { 0.09 } else { 0.06 })
    };
    let thumb_bg = if checked {
        contrast_fg(theme.primary)
    } else if theme.dark {
        mix_hsla(theme.surface_tile, theme.fg, 0.28)
    } else {
        theme.surface_tile
    };
    let thumb_left = if checked { 14.0 } else { 0.0 };

    let mut thumb = view()
        .absolute()
        .top(px(0.0))
        .left(px(thumb_left))
        .size(px(16.0))
        .rounded_full()
        .bg(thumb_bg)
        .shadow_xs();

    if let Some(delta_x) = slide_delta_x
        && !reduce_motion()
    {
        let thumb_motion = motion().entering(
            MotionSpec::new(
                KeyframeTiming::new(150.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)),
            )
            .values(MotionChannel::TranslateX, [delta_x, 0.0]),
        );
        thumb = thumb.bind_motion(&thumb_motion);
    }

    let press_key = sw_key;
    button()
        .disabled(disabled)
        .on_press(move || {
            record_switch_toggle(press_key.clone(), checked);
            on_toggle();
        })
        .relative()
        .w(px(34.0))
        .h(px(20.0))
        .p(px(2.0))
        .rounded_full()
        .flex_shrink_0()
        .bg(track_bg)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_colors()
        .duration(130.0)
        .ease_out()
        .hover(move |s| s.bg(track_hover))
        .child(
            view()
                .absolute()
                .inset(px(2.0))
                .pointer_events(PointerEvents::None)
                .child(thumb),
        )
        .into_element()
}
