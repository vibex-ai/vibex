//! Borderless tonal UI primitives for the NSH desktop Settings surface.
//!
//! Strictly enforces the borderless tonal color-block design system: zero
//! `.border*` calls or 1px hairline rules anywhere. Visual hierarchy is
//! expressed purely through opaque tonal surface steps, spacing rhythm,
//! generous radii, and soft elevation shadows on floating popovers/modals.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nsh_base::{button, input, text_view};
use nsh_core::{
    RevealOptions, ScrollAlignment,
    animation::{Easing, KeyframeTiming, MotionChannel, MotionSpec},
    element::{ImageSrc, overlay, watch_measure},
    geometry::Points,
    prelude::*,
};

use crate::{
    bridge::SettingsLocale,
    icons,
    theme::{SettingsTheme, contrast_fg, mix_hsla, with_alpha},
};

// ---------------------------------------------------------------------------
// Per-page deterministic animation keys & search-target reveal
// ---------------------------------------------------------------------------

const SWITCH_SLIDE_WINDOW: Duration = Duration::from_millis(500);

thread_local! {
    static CONTROL_KEY_SCOPE: Cell<u32> = const { Cell::new(0) };
    static CONTROL_KEY_SEQ: Cell<u32> = const { Cell::new(0) };
    static PENDING_HIGHLIGHT_REVEAL: Cell<bool> = const { Cell::new(false) };
    static LAST_TOGGLED_SWITCH: RefCell<Option<(Arc<str>, bool, Instant)>> = const { RefCell::new(None) };
}

/// Resets deterministic control key generation for a Settings page render
/// and optionally arms one-shot auto-scroll for the highlighted setting row.
pub fn begin_page_render(section_scope: u32, reveal_highlighted: bool) {
    let prev_scope = CONTROL_KEY_SCOPE.with(|s| s.replace(section_scope));
    if prev_scope != section_scope {
        LAST_TOGGLED_SWITCH.with(|slot| *slot.borrow_mut() = None);
        vibex_nsh_ui::clear_pending_segment_slide();
    }
    CONTROL_KEY_SEQ.with(|n| n.set(0));
    PENDING_HIGHLIGHT_REVEAL.with(|r| r.set(reveal_highlighted));
}

fn next_control_key(prefix: &str, suffix: &str) -> Arc<str> {
    let scope = CONTROL_KEY_SCOPE.with(Cell::get);
    let seq = CONTROL_KEY_SEQ.with(|n| {
        let cur = n.get();
        n.set(cur.wrapping_add(1));
        cur
    });
    if suffix.is_empty() {
        Arc::from(format!("settings:s{scope}:{prefix}:{seq}"))
    } else {
        Arc::from(format!("settings:s{scope}:{prefix}:{seq}:{suffix}"))
    }
}

fn stable_control_key(prefix: &str, id: &str) -> Arc<str> {
    let scope = CONTROL_KEY_SCOPE.with(Cell::get);
    Arc::from(format!("settings:s{scope}:{prefix}:id:{id}"))
}

fn record_switch_toggle(key: Arc<str>, prev_checked: bool) {
    LAST_TOGGLED_SWITCH.with(|slot| {
        *slot.borrow_mut() = Some((key, prev_checked, Instant::now()));
    });
}

fn take_switch_slide_delta(key: &str, checked: bool) -> Option<f32> {
    LAST_TOGGLED_SWITCH.with(|slot| {
        let mut guard = slot.borrow_mut();
        let (recorded_key, prev_checked, at) = guard.as_ref()?;
        if at.elapsed() > SWITCH_SLIDE_WINDOW {
            *guard = None;
            return None;
        }
        if recorded_key.as_ref() == key && *prev_checked != checked {
            *guard = None;
            return Some(if checked { -14.0 } else { 14.0 });
        }
        None
    })
}

fn take_pending_reveal() -> bool {
    PENDING_HIGHLIGHT_REVEAL.with(|r| r.replace(false))
}

fn attach_one_shot_reveal(el: View) -> View {
    let row_ref = element_ref();
    let revealed = Cell::new(false);
    let r_cb = row_ref;
    el.element_ref(&row_ref)
        .on_layout(move |_: &Bounds<Points>| {
            if !revealed.replace(true) {
                r_cb.reveal(
                    RevealOptions::default()
                        .vertical(ScrollAlignment::Center)
                        .animated(!reduce_motion()),
                );
            }
        })
}

// ---------------------------------------------------------------------------
// Section Cards & Setting Rows
// ---------------------------------------------------------------------------

/// Borderless grouped settings card: optional section header above a solid
/// `surface_card` plate (`rounded(12)`), containing rows separated by calm
/// tonal spacing rather than hairline dividers.
pub fn settings_card(
    title: Option<&str>,
    description: Option<&str>,
    trailing: Option<AnyElement>,
    rows: Vec<AnyElement>,
    theme: SettingsTheme,
) -> View {
    let mut section = view().flex_col().w_full().gap(px(8.0));

    if title.is_some() || trailing.is_some() {
        let mut header = view()
            .flex_row()
            .items_end()
            .justify_between()
            .w_full()
            .gap(px(12.0))
            .px(px(4.0));

        let mut left = view().flex_col().gap(px(2.0)).min_w(px(0.0)).flex_1();
        if let Some(t) = title {
            left = left.child(
                text(t.to_string())
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg),
            );
        }
        if let Some(d) = description {
            left = left.child(
                text(d.to_string())
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(theme.fg_muted),
            );
        }
        header = header.child(left);
        if let Some(tr) = trailing {
            header = header.child(tr);
        }
        section = section.child(header);
    }

    let mut card = view()
        .flex_col()
        .w_full()
        .rounded(px(12.0))
        .bg(theme.surface_card)
        .p(px(6.0))
        .gap(px(2.0));

    for row in rows {
        card = card.child(row);
    }

    section.child(card)
}

/// One setting row inside a [`settings_card`].
///
/// Adapts smoothly between inline (wide) and stacked (narrow `< 588px`) layouts
/// and paints a soft full-row highlight block when targeted by Settings Search.
#[allow(clippy::too_many_arguments)]
pub fn setting_row(
    title: impl Into<String>,
    description: Option<String>,
    control: AnyElement,
    stacked: bool,
    highlighted: bool,
    theme: SettingsTheme,
) -> AnyElement {
    let title_str = title.into();
    let row_bg = if highlighted {
        theme.search_highlight_bg()
    } else {
        rgba(0x00000000).into()
    };

    let mut label_col = view().flex_col().gap(px(2.5)).min_w(px(0.0));
    if !stacked {
        label_col = label_col.flex_1();
    }
    label_col = label_col.child(
        text(title_str)
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg),
    );
    if let Some(desc) = description.filter(|d| !d.is_empty()) {
        label_col = label_col.child(
            text(desc)
                .text_size(px(11.5))
                .line_height(px(16.5))
                .text_color(theme.fg_muted),
        );
    }

    let mut row = view()
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(9.0))
        .bg(row_bg)
        .transition_colors()
        .duration(180.0)
        .ease_out();

    if highlighted && take_pending_reveal() {
        row = attach_one_shot_reveal(row);
    }

    if stacked {
        row = row
            .flex_col()
            .items_stretch()
            .gap(px(10.0))
            .child(label_col)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(control),
            );
    } else {
        row = row
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(label_col)
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(8.0))
                    .child(control),
            );
    }

    row.into_element()
}

/// Full-width sub-block inside a [`settings_card`] (for custom forms, previews,
/// or multi-line notices).
pub fn card_block(child: AnyElement, highlighted: bool, theme: SettingsTheme) -> AnyElement {
    let bg = if highlighted {
        theme.search_highlight_bg()
    } else {
        rgba(0x00000000).into()
    };
    let mut block = view()
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(9.0))
        .bg(bg)
        .transition_colors()
        .duration(180.0)
        .ease_out();
    if highlighted && take_pending_reveal() {
        block = attach_one_shot_reveal(block);
    }
    block.child(child).into_element()
}

/// Soft tonal callout plate (info / warning / danger / success) with zero borders.
pub fn callout_banner(
    icon: ImageSrc,
    message: impl Into<String>,
    accent: Hsla,
    action: Option<AnyElement>,
    theme: SettingsTheme,
) -> AnyElement {
    let mut row = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(10.0))
        .bg(theme.tinted_surface(accent))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(9.0))
                .min_w(px(0.0))
                .flex_1()
                .child(svg(icon).size(px(14.0)).flex_shrink_0().text_color(accent))
                .child(
                    text(message.into())
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(theme.fg),
                ),
        );

    if let Some(act) = action {
        row = row.child(view().flex_shrink_0().child(act));
    }

    row.into_element()
}

/// Compact borderless semantic status pill.
pub fn status_badge(label: impl Into<String>, color: Hsla) -> View {
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .px(px(8.0))
        .py(px(2.5))
        .rounded_full()
        .bg(with_alpha(color, 0.15))
        .child(
            text(label.into())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .tabular_nums()
                .text_color(color),
        )
}

/// Muted neutral pill (e.g. keybind display, counts, read-only badges).
pub fn muted_pill(label: impl Into<String>, monospace: bool, theme: SettingsTheme) -> View {
    let mut t = text(label.into())
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .tabular_nums()
        .text_color(theme.fg_secondary);
    if monospace {
        t = t.font_family(SharedString::from("monospace"));
    }
    view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(6.0))
        .bg(theme.segmented_track(true))
        .child(t)
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn primary_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    height_px: f32,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let fg = contrast_fg(theme.primary);
    let hover = mix_hsla(theme.primary, fg, 0.10);
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(px(height_px))
        .px(px(12.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(theme.primary)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.97).opacity(0.88));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
    }
    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .truncate(),
    )
    .into_element()
}

#[allow(clippy::too_many_arguments)]
pub fn secondary_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    elevated: bool,
    height_px: f32,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base_bg = if elevated {
        theme.nested_tile_bg()
    } else {
        theme.surface_card
    };
    let hover = mix_hsla(base_bg, theme.fg, if theme.dark { 0.09 } else { 0.06 });
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(base_bg)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.97).opacity(0.88));

    if let Some(ic) = icon {
        btn = btn.child(
            svg(ic)
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(theme.fg_secondary),
        );
    }
    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.fg)
            .truncate(),
    )
    .into_element()
}

#[allow(clippy::too_many_arguments)]
pub fn danger_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    solid: bool,
    disabled: bool,
    height_px: f32,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let (bg, fg, hover) = if solid {
        let fg = contrast_fg(theme.danger);
        (theme.danger, fg, mix_hsla(theme.danger, fg, 0.12))
    } else {
        let base = with_alpha(theme.danger, if theme.dark { 0.16 } else { 0.11 });
        let hov = with_alpha(theme.danger, if theme.dark { 0.24 } else { 0.17 });
        (base, theme.danger, hov)
    };

    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.97).opacity(0.88));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
    }
    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .truncate(),
    )
    .into_element()
}

#[allow(clippy::too_many_arguments)]
pub fn ghost_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    active: bool,
    disabled: bool,
    height_px: f32,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let bg = if active {
        theme.surface_active
    } else {
        rgba(0x00000000).into()
    };
    let hover = theme.surface_hover;
    let fg = if active { theme.fg } else { theme.fg_secondary };

    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .bg(bg)
        .opacity(if disabled { 0.45 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.97).opacity(0.85));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
    }
    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(if active {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            })
            .text_color(fg)
            .truncate(),
    )
    .into_element()
}

/// Borderless elevated tooltip card passed to `.tooltip(...)`.
pub fn tonal_tooltip(message: impl Into<String>, theme: SettingsTheme) -> View {
    view()
        .max_w(px(300.0))
        .px(px(9.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .bg(theme.surface_elevated)
        .shadow_md()
        .child(
            text(message.into())
                .text_size(px(11.0))
                .text_color(theme.fg),
        )
}

/// Low-emphasis destructive button: quiet muted text at rest, soft danger wash
/// and danger text on hover so device lists stay calm.
pub fn quiet_danger_btn(
    label: impl Into<String>,
    icon: Option<ImageSrc>,
    disabled: bool,
    height_px: f32,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover_bg = with_alpha(theme.danger, if theme.dark { 0.16 } else { 0.11 });
    let rest_fg = theme.fg_muted;
    let danger_fg = theme.danger;

    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .h(px(height_px))
        .px(px(8.0))
        .rounded(px(7.0))
        .flex_shrink_0()
        .bg(rgba(0x00000000))
        .text_color(rest_fg)
        .opacity(if disabled { 0.42 } else { 1.0 })
        .transition_all()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).text_color(danger_fg))
        .active(|s| s.scale(0.97).opacity(0.84));

    if let Some(ic) = icon {
        btn = btn.child(svg(ic).size(px(13.0)).flex_shrink_0());
    }

    btn.child(
        text(label.into())
            .text_size(px(12.0))
            .font_weight(FontWeight::NORMAL)
            .truncate(),
    )
    .into_element()
}

/// Compact destructive icon button with optional borderless tooltip.
pub fn quiet_danger_icon_btn(
    icon: ImageSrc,
    size_px: f32,
    icon_px: f32,
    disabled: bool,
    tooltip: Option<&str>,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover_bg = with_alpha(theme.danger, if theme.dark { 0.16 } else { 0.11 });
    let rest_fg = theme.fg_muted;
    let danger_fg = theme.danger;

    let btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .size(px(size_px))
        .rounded(px(7.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .bg(rgba(0x00000000))
        .text_color(rest_fg)
        .opacity(if disabled { 0.42 } else { 1.0 })
        .transition_all()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover_bg).text_color(danger_fg))
        .active(|s| s.scale(0.94).opacity(0.84))
        .child(svg(icon).size(px(icon_px)).flex_shrink_0());

    if let Some(tip) = tooltip {
        btn.tooltip(tonal_tooltip(tip, theme)).into_element()
    } else {
        btn.into_element()
    }
}

pub fn icon_btn(
    icon: ImageSrc,
    size_px: f32,
    icon_px: f32,
    fg: Hsla,
    disabled: bool,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    icon_btn_with_tooltip(icon, size_px, icon_px, fg, disabled, None, theme, on_press)
}

#[allow(clippy::too_many_arguments)]
pub fn icon_btn_with_tooltip(
    icon: ImageSrc,
    size_px: f32,
    icon_px: f32,
    fg: Hsla,
    disabled: bool,
    tooltip: Option<&str>,
    theme: SettingsTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let hover = theme.surface_hover;
    let btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .size(px(size_px))
        .rounded(px(7.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_center()
        .opacity(if disabled { 0.4 } else { 1.0 })
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.2, 0.0, 0.0, 1.0)
        .hover(move |s| s.bg(hover))
        .active(|s| s.scale(0.94).opacity(0.84))
        .child(svg(icon).size(px(icon_px)).flex_shrink_0().text_color(fg));

    if let Some(tip) = tooltip {
        btn.tooltip(tonal_tooltip(tip, theme)).into_element()
    } else {
        btn.into_element()
    }
}

// ---------------------------------------------------------------------------
// Toggle Switch & Segmented Control
// ---------------------------------------------------------------------------

pub fn toggle_switch(
    checked: bool,
    disabled: bool,
    theme: SettingsTheme,
    on_toggle: impl Fn() + 'static,
) -> AnyElement {
    let sw_key = next_control_key("sw", "");
    toggle_switch_with_key(sw_key, checked, disabled, theme, on_toggle)
}

/// Toggle switch keyed by a stable domain identifier (e.g. device id) rather
/// than render position, so reordering or refreshing a dynamic list never
/// attaches a slide animation to the wrong row.
pub fn toggle_switch_keyed(
    domain_key: &str,
    checked: bool,
    disabled: bool,
    theme: SettingsTheme,
    on_toggle: impl Fn() + 'static,
) -> AnyElement {
    let sw_key = stable_control_key("sw", domain_key);
    toggle_switch_with_key(sw_key, checked, disabled, theme, on_toggle)
}

fn toggle_switch_with_key(
    sw_key: Arc<str>,
    checked: bool,
    disabled: bool,
    theme: SettingsTheme,
    on_toggle: impl Fn() + 'static,
) -> AnyElement {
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

pub struct SegmentItem {
    pub label: String,
    pub icon: Option<ImageSrc>,
}

impl SegmentItem {
    pub fn text(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn segmented_control(
    items: Vec<SegmentItem>,
    active_index: usize,
    on_card: bool,
    height_px: f32,
    disabled: bool,
    theme: SettingsTheme,
    on_select: impl Fn(usize) + 'static,
) -> AnyElement {
    let on_select = Arc::new(on_select);
    let inner_h = (height_px - 4.0).max(18.0);
    let count = items.len();
    let fingerprint =
        vibex_nsh_ui::segment_labels_fingerprint(items.iter().map(|item| item.label.as_str()));
    let slide = vibex_nsh_ui::SegmentedSlideState::new(
        next_control_key("seg", &fingerprint),
        count,
        active_index,
    );
    let active_idx = slide.active_idx();
    let active_ref = slide.active_ref();
    let inactive_hover = with_alpha(theme.fg, if theme.dark { 0.055 } else { 0.04 });

    let mut labels_layer = view().flex_row().items_center().h(px(inner_h));

    for (idx, item) in items.into_iter().enumerate() {
        let selected = idx == active_idx;
        let on_select = on_select.clone();
        let record_press = slide.press_recorder(idx);
        let fg = if selected { theme.fg } else { theme.fg_muted };

        let mut seg = button()
            .role(AccessibilityRole::Tab)
            .selected(selected)
            .disabled(disabled)
            .on_layout(slide.layout_recorder(idx))
            .on_press(move || {
                record_press();
                on_select(idx);
            })
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .h(px(inner_h))
            .px(px(10.0))
            .rounded(px(6.0))
            .flex_shrink_0()
            .bg(rgba(0x00000000));

        if selected {
            seg = seg.element_ref(&active_ref);
        } else {
            seg = seg
                .transition_colors()
                .duration(90.0)
                .ease_out()
                .hover(move |s| s.bg(inactive_hover));
        }
        if let Some(ic) = item.icon {
            seg = seg.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
        }
        seg = seg.child(
            text(item.label)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .truncate(),
        );
        labels_layer = labels_layer.child(seg);
    }

    let mut track = view()
        .role(AccessibilityRole::Tablist)
        .relative()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .h(px(height_px))
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(theme.segmented_track(on_card))
        .opacity(if disabled { 0.48 } else { 1.0 });

    if let Some(indicator) = slide.indicator(2.0, inner_h, 6.0, theme.surface_tile) {
        track = track.child(indicator.shadow_sm());
    }

    track.child(labels_layer).into_element()
}

// ---------------------------------------------------------------------------
// Borderless Text Input, Number Stepper & Draggable Slider
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn text_field(
    value: impl IntoReactive<String>,
    placeholder: impl Into<String>,
    monospace: bool,
    masked: bool,
    on_elevated: bool,
    width_px: Option<f32>,
    theme: SettingsTheme,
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

    let mut shell = view()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(theme.field_bg(on_elevated))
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

/// Interactive borderless text input with optional auto-focus, select-all on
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
    theme: SettingsTheme,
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

/// Borderless recessed number stepper (`-`  value  `+`).
#[allow(clippy::too_many_arguments)]
pub fn number_stepper(
    display_value: impl Into<String>,
    can_dec: bool,
    can_inc: bool,
    theme: SettingsTheme,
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
    theme: SettingsTheme,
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

// ---------------------------------------------------------------------------
// Borderless Select Dropdown & Anchored Menu Overlay
// ---------------------------------------------------------------------------

/// Computes `(left, top)` in root-view coordinates for a floating menu panel
/// anchored to `anchor = (x, y, w, h)` within `viewport = (vw, vh)`:
/// - Aligns the menu's right edge with the anchor's right edge, clamped within
///   `[margin, vw - panel_w - margin]`.
/// - Places the menu `offset` px below the anchor and automatically flips above
///   when it would overflow the bottom edge and more vertical room exists above.
pub(crate) fn compute_anchored_menu_position(
    anchor: (f32, f32, f32, f32),
    viewport: (f32, f32),
    panel: (f32, f32),
    offset: f32,
    margin: f32,
) -> (f32, f32) {
    let (ax, ay, aw, ah) = anchor;
    let (vw, vh) = viewport;
    let (pw, ph) = panel;

    let max_x = (vw - pw - margin).max(margin);
    let left = (ax + aw - pw).clamp(margin, max_x);

    let below_top = ay + ah + offset;
    let space_below = vh - margin - below_top;
    let above_top = ay - ph - offset;
    let space_above = ay - offset - margin;

    let raw_top = if ph > 0.0 && below_top + ph > vh - margin && space_above > space_below {
        above_top
    } else {
        below_top
    };
    let max_y = (vh - ph - margin).max(margin);
    let top = raw_top.clamp(margin, max_y);
    (left, top)
}

/// Floating borderless menu panel rendered in the root NSH overlay layer,
/// positioned against `anchor` with automatic viewport edge collision flipping,
/// outside-press dismissal, and Escape cancellation.
///
/// Uses an unanchored full-root `overlay().inset_0()` + `watch_measure`
/// rather than `overlay().anchor(...)`: Settings runs inside a GPUI `Dialog`
/// (deferred priority >= 10), whereas `nsh-platform-gpui` defers `beyond_root`
/// anchored overlays at priority 1 (behind the opaque Settings dialog).
/// `watch_measure` resolves both `anchor` and the panel at the end of every
/// commit round (after refs attach and layout runs), so newly created anchors
/// in the same render pass settle in the very first commit batch instead of
/// racing ahead of mount.
pub fn anchored_menu_overlay(
    anchor: &ElementRef,
    min_width_px: f32,
    theme: SettingsTheme,
    on_close: impl Fn() + 'static,
    content: AnyElement,
) -> AnyElement {
    let on_close = Arc::new(on_close);
    let close_out = on_close.clone();
    let close_esc = on_close;

    let anchor_ref = *anchor;
    let panel_ref = element_ref();
    let anchor_box = signal::<Option<(f32, f32, f32, f32)>>(None);
    let viewport_size = signal((960.0_f32, 640.0_f32));
    let panel_size = signal((min_width_px, 0.0_f32));

    watch_measure(
        move || anchor_ref.node(),
        move |m: &Measurement, root: Size<Points>| {
            let next_anchor = Some((
                m.page.x.0,
                m.page.y.0,
                m.frame.size.width.0,
                m.frame.size.height.0,
            ));
            if anchor_box.get_untracked() != next_anchor {
                anchor_box.set(next_anchor);
            }
            if root.width.0 > 0.0 && root.height.0 > 0.0 {
                let (prev_w, prev_h) = viewport_size.get_untracked();
                if (prev_w - root.width.0).abs() > 0.5 || (prev_h - root.height.0).abs() > 0.5 {
                    viewport_size.set((root.width.0, root.height.0));
                }
            }
        },
    );

    watch_measure(
        move || panel_ref.node(),
        move |m: &Measurement, _root: Size<Points>| {
            let w = m.frame.size.width.0;
            let h = m.frame.size.height.0;
            if w > 0.0 && h > 0.0 {
                let (prev_w, prev_h) = panel_size.get_untracked();
                if (prev_w - w).abs() > 0.5 || (prev_h - h).abs() > 0.5 {
                    panel_size.set((w, h));
                }
            }
        },
    );

    let enter_motion = motion().entering(
        MotionSpec::new(KeyframeTiming::new(150.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)))
            .values(MotionChannel::Opacity, [0.0, 1.0])
            .values(MotionChannel::ScaleX, [0.97, 1.0])
            .values(MotionChannel::ScaleY, [0.97, 1.0])
            .values(MotionChannel::TranslateY, [-4.0, 0.0]),
    );

    let coords = computed(move || {
        let (ax, ay, aw, ah) = anchor_box.get()?;
        let (vw, vh) = viewport_size.get();
        let (pw, ph) = panel_size.get();
        Some(compute_anchored_menu_position(
            (ax, ay, aw, ah),
            (vw, vh),
            (pw.max(min_width_px), ph),
            4.0,
            10.0,
        ))
    });

    let panel = view()
        .element_ref(&panel_ref)
        .absolute()
        .left(move || px(coords.get().map_or(-10_000.0, |(x, _)| x)))
        .top(move || px(coords.get().map_or(-10_000.0, |(_, y)| y)))
        .opacity(move || {
            if coords.get().is_some() && panel_size.get().1 > 0.0 {
                1.0_f32
            } else {
                0.0_f32
            }
        })
        .min_w(px(min_width_px))
        .rounded(px(10.0))
        .bg(theme.surface_elevated)
        .shadow_lg()
        .p(px(6.0))
        .flex_col()
        .gap(px(4.0))
        .bind_motion(&enter_motion)
        .on_press(|_: &PressEvent| {})
        .child(content);

    overlay()
        .inset_0()
        .on_cancel(move || close_esc())
        .on_layout(move |b: &Bounds<Points>| {
            let w = b.size.width.0;
            let h = b.size.height.0;
            if w > 0.0 && h > 0.0 {
                let (prev_w, prev_h) = viewport_size.get_untracked();
                if (prev_w - w).abs() > 0.5 || (prev_h - h).abs() > 0.5 {
                    viewport_size.set((w, h));
                }
            }
        })
        .on_press(move |_: &PressEvent| close_out())
        .child(panel)
        .into_element()
}

#[derive(Clone)]
pub struct DropdownOption {
    pub value: String,
    pub label: String,
    pub detail: Option<String>,
}

impl DropdownOption {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            detail: None,
        }
    }
}

/// Borderless select trigger + floating elevated popover rendered in the root
/// overlay layer, controlled by a shared `open_dropdown` + `dropdown_search`.
#[allow(clippy::too_many_arguments)]
pub fn select_dropdown(
    id: &'static str,
    selected_label: impl Into<String>,
    selected_value: &str,
    options: Vec<DropdownOption>,
    searchable: bool,
    disabled: bool,
    width_px: f32,
    open_dropdown: Signal<Option<String>>,
    dropdown_search: Signal<String>,
    locale: SettingsLocale,
    theme: SettingsTheme,
    on_select: impl Fn(String) + 'static,
) -> AnyElement {
    let trigger_ref = element_ref();
    let trigger_hover = mix_hsla(
        theme.nested_tile_bg(),
        theme.fg,
        if theme.dark { 0.09 } else { 0.05 },
    );
    let selected_label = selected_label.into();

    let trigger = button()
        .element_ref(&trigger_ref)
        .disabled(disabled)
        .on_press(move || {
            if open_dropdown.get_untracked().as_deref() == Some(id) {
                open_dropdown.set(None);
                dropdown_search.set(String::new());
            } else {
                dropdown_search.set(String::new());
                open_dropdown.set(Some(id.to_string()));
            }
        })
        .w(px(width_px))
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(move || {
            if open_dropdown.get().as_deref() == Some(id) {
                theme.surface_active
            } else {
                theme.nested_tile_bg()
            }
        })
        .opacity(if disabled { 0.48 } else { 1.0 })
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .flex_shrink_0()
        .transition_all()
        .duration(120.0)
        .ease_bezier(0.22, 1.0, 0.36, 1.0)
        .hover(move |s| s.bg(trigger_hover))
        .active(|s| s.scale(0.98).opacity(0.90))
        .child(
            text(selected_label)
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.fg)
                .truncate(),
        )
        .child(dynamic(move || {
            svg(if open_dropdown.get().as_deref() == Some(id) {
                icons::chevron_up()
            } else {
                icons::chevron_down()
            })
            .size(px(12.0))
            .flex_shrink_0()
            .text_color(theme.fg_muted)
            .into_element()
        }));

    let on_select = Arc::new(on_select);
    let selected_value = selected_value.to_string();
    let popover_layer = dynamic(move || {
        if open_dropdown.get().as_deref() != Some(id) {
            return view().size(px(0.0)).into_element();
        }
        let on_select = on_select.clone();
        let selected_value = selected_value.clone();
        let options = options.clone();

        let mut body = view().w(px(width_px.max(220.0))).flex_col().gap(px(4.0));

        if searchable {
            let filter_ref = element_ref();
            let f_focus = filter_ref;
            let focused_once = Cell::new(false);
            body = body.child(
                view()
                    .w_full()
                    .h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme.field_bg(true))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        svg(icons::search())
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(theme.fg_muted),
                    )
                    .child(
                        input()
                            .element_ref(&filter_ref)
                            .value(move || dropdown_search.get())
                            .placeholder(locale.tr("Filter", "筛选", "篩選"))
                            .placeholder_color(theme.fg_muted)
                            .caret_color(theme.primary)
                            .text_size(px(12.0))
                            .text_color(theme.fg)
                            .flex_1()
                            .on_layout(move |_: &Bounds<Points>| {
                                if !focused_once.replace(true) {
                                    f_focus.focus();
                                }
                            })
                            .on_change(move |v: &str| dropdown_search.set(v.to_string())),
                    ),
            );
        }

        let options_view = dynamic(move || {
            let query = if searchable {
                dropdown_search.get().trim().to_lowercase()
            } else {
                String::new()
            };

            let mut list = view().flex_col().w_full().gap(px(2.0));
            let mut matched = 0usize;
            for opt in &options {
                if !query.is_empty()
                    && !opt.label.to_lowercase().contains(&query)
                    && !opt.value.to_lowercase().contains(&query)
                {
                    continue;
                }
                matched += 1;
                let active = opt.value == selected_value;
                let val = opt.value.clone();
                let cb = on_select.clone();
                let bg = if active {
                    theme.surface_active
                } else {
                    rgba(0x00000000).into()
                };
                let hov = theme.surface_hover;

                let mut item_btn = button()
                    .on_press(move || {
                        open_dropdown.set(None);
                        dropdown_search.set(String::new());
                        cb(val.clone());
                    })
                    .w_full()
                    .min_h(px(30.0))
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(7.0))
                    .bg(bg)
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .transition_colors()
                    .duration(100.0)
                    .ease_out()
                    .hover(move |s| s.bg(hov))
                    .child(
                        view()
                            .flex_col()
                            .min_w(px(0.0))
                            .flex_1()
                            .child(
                                text(opt.label.clone())
                                    .text_size(px(12.0))
                                    .font_weight(if active {
                                        FontWeight::MEDIUM
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(theme.fg)
                                    .truncate(),
                            )
                            .children(opt.detail.clone().map(|d| {
                                text(d)
                                    .text_size(px(10.5))
                                    .text_color(theme.fg_muted)
                                    .truncate()
                            })),
                    );
                if active {
                    item_btn = item_btn.child(
                        svg(icons::check())
                            .size(px(12.0))
                            .flex_shrink_0()
                            .text_color(theme.primary),
                    );
                }
                list = list.child(item_btn);
            }

            if matched == 0 {
                list = list.child(
                    view().px(px(8.0)).py(px(10.0)).child(
                        text(locale.tr("No matches", "无匹配项", "無符合項目"))
                            .text_size(px(11.5))
                            .text_color(theme.fg_muted),
                    ),
                );
            }

            list.into_element()
        });

        body = body.child(scroll().w_full().max_h(px(240.0)).child(options_view));

        anchored_menu_overlay(
            &trigger_ref,
            width_px.max(220.0),
            theme,
            move || {
                open_dropdown.set(None);
                dropdown_search.set(String::new());
            },
            body.into_element(),
        )
    });

    view()
        .flex_shrink_0()
        .child(trigger)
        .child(popover_layer)
        .into_element()
}

// ---------------------------------------------------------------------------
// Borderless Modal Overlay & Inline Confirm Strip
// ---------------------------------------------------------------------------

/// Centered borderless modal overlay mounted in the root NSH overlay layer.
#[allow(clippy::too_many_arguments)]
pub fn modal_dialog(
    title: impl Into<String>,
    width_px: f32,
    body: AnyElement,
    footer: Vec<AnyElement>,
    theme: SettingsTheme,
    on_close: impl Fn() + 'static,
) -> AnyElement {
    let on_close = Arc::new(on_close);
    let close_scrim = on_close.clone();
    let close_esc = on_close.clone();
    let close_x = on_close;

    let mut footer_row = view()
        .w_full()
        .flex_shrink_0()
        .px(px(20.0))
        .py(px(14.0))
        .bg(theme.surface_card)
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(8.0));
    for btn in footer {
        footer_row = footer_row.child(btn);
    }

    let scrim_motion = motion().entering(
        MotionSpec::new(KeyframeTiming::new(180.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)))
            .values(MotionChannel::Opacity, [0.0, 1.0]),
    );
    let card_motion = motion().entering(
        MotionSpec::new(KeyframeTiming::new(220.0).easing(Easing::Bezier(0.22, 1.0, 0.36, 1.0)))
            .values(MotionChannel::Opacity, [0.0, 1.0])
            .values(MotionChannel::ScaleX, [0.98, 1.0])
            .values(MotionChannel::ScaleY, [0.98, 1.0])
            .values(MotionChannel::TranslateY, [-6.0, 0.0]),
    );

    let card = view()
        .w_full()
        .max_w(px(width_px.min(780.0)))
        .max_h(Percentage(1.0))
        .rounded(px(14.0))
        .bg(theme.surface_elevated)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .bind_motion(&card_motion)
        .on_press(|_: &PressEvent| {})
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(20.0))
                .py(px(15.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    text(title.into())
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    28.0,
                    14.0,
                    theme.fg_muted,
                    false,
                    theme,
                    move || close_x(),
                )),
        )
        .child(
            view()
                .w_full()
                .min_h(px(0.0))
                .px(px(20.0))
                .pb(px(18.0))
                .flex_col()
                .gap(px(12.0))
                .child(body),
        )
        .child(footer_row);

    overlay()
        .inset_0()
        .on_cancel(move || close_esc())
        .bg(theme.modal_scrim())
        .bind_motion(&scrim_motion)
        .flex_col()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .on_press(move |_: &PressEvent| close_scrim())
        .child(card)
        .into_element()
}

/// Inline borderless confirmation strip (for Nightly opt-in, Operator token
/// actions, etc.).
#[allow(clippy::too_many_arguments)]
pub fn inline_confirm_strip(
    message: impl Into<String>,
    confirm_label: impl Into<String>,
    cancel_label: impl Into<String>,
    danger: bool,
    theme: SettingsTheme,
    on_confirm: impl Fn() + 'static,
    on_cancel: impl Fn() + 'static,
) -> AnyElement {
    let accent = if danger { theme.danger } else { theme.warning };
    let confirm_btn = if danger {
        danger_btn(confirm_label, None, true, false, 28.0, theme, on_confirm)
    } else {
        primary_btn(confirm_label, None, false, 28.0, theme, on_confirm)
    };
    view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(9.0))
        .bg(theme.tinted_surface(accent))
        .child(
            text(message.into())
                .text_size(px(12.0))
                .line_height(px(17.0))
                .text_color(theme.fg)
                .flex_1(),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .flex_shrink_0()
                .child(secondary_btn(
                    cancel_label,
                    None,
                    false,
                    true,
                    28.0,
                    theme,
                    on_cancel,
                ))
                .child(confirm_btn),
        )
        .into_element()
}

/// Native Markdown renderer via `nsh_base::text_view` with clickable links.
pub fn markdown_view(
    content: String,
    empty_fallback: &'static str,
    theme: SettingsTheme,
    on_open_url: impl Fn(String) + 'static,
) -> AnyElement {
    if content.trim().is_empty() {
        return text(empty_fallback)
            .text_size(px(12.5))
            .text_color(theme.fg_muted)
            .into_element();
    }

    text_view()
        .w_full()
        .markdown(content)
        .selectable(true)
        .text_size(px(12.5))
        .line_height(px(19.5))
        .text_color(theme.fg)
        .on_link_press(move |ev: &nsh_base::text_view::TextViewLinkPressEvent| {
            on_open_url(ev.url.to_string());
        })
        .into_element()
}

/// Human-readable byte formatter (B / KB / MB / GB).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}
