//! Borderless floating overlays: anchored popovers, select dropdowns,
//! multi-select chip bars, centered modals, right side drawers, bottom sheet
//! drawers (with grabber handle), inline confirmation strips, and tooltips.

use std::cell::Cell;
use std::sync::Arc;

use nsh_base::{button, input};
use nsh_core::{
    element::overlay,
    geometry::{Point, Points},
    overlay::{Align, Placement},
    prelude::*,
};

use crate::{
    controls::buttons::{danger_btn, icon_btn, primary_btn, secondary_btn},
    icons,
    locale::NshLocale,
    motion::popover_enter_motion_spec,
    theme::{NshTheme, mix_hsla},
};

/// Borderless elevated tooltip card passed to `.tooltip(...)`.
pub fn tonal_tooltip(message: impl Into<String>, theme: NshTheme) -> View {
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

/// Floating borderless menu panel rendered in the root NSH overlay layer,
/// anchored to `anchor` with automatic viewport collision flipping,
/// outside-press dismissal, and Escape cancellation.
pub fn anchored_menu_overlay(
    anchor: &ElementRef,
    min_width_px: f32,
    theme: NshTheme,
    on_close: impl Fn() + 'static,
    content: AnyElement,
) -> AnyElement {
    let on_close = Arc::new(on_close);
    let close_out = on_close.clone();
    let close_esc = on_close;

    let enter_motion = motion().entering(popover_enter_motion_spec());

    let panel = view()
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
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::End)
        .offset(px(4.0))
        .margin(px(10.0))
        .on_press_outside(move |_: &Point<Points>| close_out())
        .on_cancel(move || close_esc())
        .child(panel)
        .into_element()
}

#[derive(Clone, Debug, PartialEq, Eq)]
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

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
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
    locale: NshLocale,
    theme: NshTheme,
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

/// Multi-select toggle chip list (for capabilities, scopes, or agent filters).
pub fn multi_select_chips(
    options: Vec<(String, String, bool)>,
    disabled: bool,
    theme: NshTheme,
    on_toggle: impl Fn(String) + 'static,
) -> AnyElement {
    let on_toggle = Arc::new(on_toggle);
    let mut wrap = view().flex_row().items_center().flex_wrap().gap(px(6.0));

    for (value, label, selected) in options {
        let cb = on_toggle.clone();
        let bg = if selected {
            theme.capsule_active_bg()
        } else {
            theme.capsule_inactive_bg()
        };
        let hover = if selected {
            theme.capsule_active_hover_bg()
        } else {
            theme.capsule_inactive_hover_bg()
        };
        let border = if selected {
            theme.capsule_active_border()
        } else {
            theme.control_border
        };
        let fg = if selected {
            theme.capsule_active_fg()
        } else {
            theme.fg_muted
        };

        let mut chip = button()
            .disabled(disabled)
            .on_press(move || cb(value.clone()))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .h(px(26.0))
            .px(px(9.0))
            .rounded_full()
            .bg(bg)
            .border_1()
            .border_color(border)
            .opacity(if disabled {
                if selected { 0.65 } else { 0.48 }
            } else {
                1.0
            })
            .transition_colors()
            .duration(110.0)
            .ease_out();
        if !disabled {
            chip = chip.hover(move |s| s.bg(hover));
        }

        if selected {
            chip = chip.child(svg(icons::check()).size(px(12.0)).text_color(fg));
        }
        chip = chip.child(
            text(label)
                .text_size(px(11.5))
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(fg)
                .truncate(),
        );
        wrap = wrap.child(chip);
    }

    wrap.into_element()
}

/// Centered borderless modal overlay mounted in the root NSH overlay layer.
#[allow(clippy::too_many_arguments)]
pub fn modal_dialog(
    title: impl Into<String>,
    width_px: f32,
    body: AnyElement,
    footer: Vec<AnyElement>,
    theme: NshTheme,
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
        .bg(theme.footer_bg())
        .flex_row()
        .items_center()
        .justify_end()
        .gap(px(8.0));
    for btn in footer {
        footer_row = footer_row.child(btn);
    }

    let card = view()
        .w_full()
        .max_w(px(width_px.min(960.0)))
        .max_h(Percentage(1.0))
        .rounded(px(14.0))
        .bg(theme.surface_elevated)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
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
        .flex_col()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .on_press(move |_: &PressEvent| close_scrim())
        .child(card)
        .into_element()
}

/// Centered modal dialog with a custom (optionally reactive) title slot and
/// optional full-width footer slot, keeping the outer modal shell mounted
/// across multi-step transitions without flicker.
pub fn modal_dialog_custom(
    title_el: AnyElement,
    width_px: f32,
    body: AnyElement,
    footer_el: Option<AnyElement>,
    theme: NshTheme,
    on_close: impl Fn() + 'static,
) -> AnyElement {
    let on_close = Arc::new(on_close);
    let on_escape = on_close.clone();
    modal_dialog_custom_with_escape(
        title_el,
        width_px,
        body,
        footer_el,
        theme,
        move || on_close(),
        move || on_escape(),
    )
}

/// Variant of [`modal_dialog_custom`] allowing Escape (`on_escape`) to step
/// back through multi-step flows while explicit close controls (`on_close`:
/// backdrop scrim and close icon) dismiss the modal directly.
pub fn modal_dialog_custom_with_escape(
    title_el: AnyElement,
    width_px: f32,
    body: AnyElement,
    footer_el: Option<AnyElement>,
    theme: NshTheme,
    on_close: impl Fn() + 'static,
    on_escape: impl Fn() + 'static,
) -> AnyElement {
    let on_close = Arc::new(on_close);
    let close_scrim = on_close.clone();
    let close_x = on_close;

    let mut card = view()
        .w_full()
        .max_w(px(width_px.min(960.0)))
        .max_h(Percentage(1.0))
        .rounded(px(14.0))
        .bg(theme.surface_elevated)
        .border_1()
        .border_color(theme.card_border)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .on_press(|_: &PressEvent| {})
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(20.0))
                .py(px(14.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(view().flex_1().min_w(px(0.0)).child(title_el))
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
                .pb(px(16.0))
                .flex_col()
                .child(body),
        );

    if let Some(footer) = footer_el {
        card = card.child(footer);
    }

    overlay()
        .inset_0()
        .on_cancel(on_escape)
        .bg(theme.modal_scrim())
        .flex_col()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .on_press(move |_: &PressEvent| close_scrim())
        .child(card)
        .into_element()
}

/// Right-anchored borderless side drawer mounted in the root overlay layer
/// (for inspector panels, edit forms, and detail views).
#[allow(clippy::too_many_arguments)]
pub fn side_drawer(
    title: impl Into<String>,
    subtitle: Option<String>,
    width_px: f32,
    body: AnyElement,
    footer: Option<Vec<AnyElement>>,
    theme: NshTheme,
    on_close: impl Fn() + 'static,
) -> AnyElement {
    let on_close = Arc::new(on_close);
    let close_scrim = on_close.clone();
    let close_esc = on_close.clone();
    let close_x = on_close;

    let mut title_col = view()
        .flex_col()
        .gap(px(2.0))
        .min_w(px(0.0))
        .flex_1()
        .child(
            text(title.into())
                .text_size(px(15.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.fg)
                .truncate(),
        );
    if let Some(sub) = subtitle.filter(|s| !s.is_empty()) {
        title_col = title_col.child(
            text(sub)
                .text_size(px(11.5))
                .text_color(theme.fg_muted)
                .truncate(),
        );
    }

    let mut panel = view()
        .w(px(width_px))
        .max_w(Percentage(1.0))
        .h_full()
        .rounded_l(px(14.0))
        .bg(theme.surface_elevated)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .on_press(|_: &PressEvent| {})
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(20.0))
                .py(px(16.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(title_col)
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
            scroll()
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                .child(view().w_full().px(px(20.0)).pb(px(18.0)).child(body)),
        );

    if let Some(btns) = footer
        && !btns.is_empty()
    {
        let mut footer_row = view()
            .w_full()
            .flex_shrink_0()
            .px(px(20.0))
            .py(px(14.0))
            .bg(theme.footer_bg())
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0));
        for btn in btns {
            footer_row = footer_row.child(btn);
        }
        panel = panel.child(footer_row);
    }

    overlay()
        .inset_0()
        .on_cancel(move || close_esc())
        .bg(theme.modal_scrim())
        .flex_row()
        .items_stretch()
        .justify_end()
        .on_press(move |_: &PressEvent| close_scrim())
        .child(panel)
        .into_element()
}

/// Bottom-anchored borderless sheet drawer with top grabber pill (designed for
/// the Model Gateway inspector drawer and future mobile sheets).
#[allow(clippy::too_many_arguments)]
pub fn bottom_sheet_drawer(
    title: impl Into<String>,
    header_trailing: Option<AnyElement>,
    height_px: f32,
    body: AnyElement,
    footer: Option<Vec<AnyElement>>,
    theme: NshTheme,
    on_close: impl Fn() + 'static,
) -> AnyElement {
    let on_close = Arc::new(on_close);
    let close_scrim = on_close.clone();
    let close_esc = on_close.clone();
    let close_x = on_close;

    let grabber_color = mix_hsla(
        theme.surface_elevated,
        theme.fg_muted,
        if theme.dark { 0.45 } else { 0.35 },
    );

    let mut header_right = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .flex_shrink_0();
    if let Some(tr) = header_trailing {
        header_right = header_right.child(tr);
    }
    header_right = header_right.child(icon_btn(
        icons::x_mark(),
        28.0,
        14.0,
        theme.fg_muted,
        false,
        theme,
        move || close_x(),
    ));

    let mut sheet = view()
        .w_full()
        .h(px(height_px))
        .max_h(Percentage(0.92))
        .rounded_t(px(16.0))
        .bg(theme.surface_elevated)
        .shadow_lg()
        .flex_col()
        .overflow_hidden()
        .on_press(|_: &PressEvent| {})
        .child(
            view()
                .w_full()
                .pt(px(8.0))
                .pb(px(2.0))
                .flex_row()
                .justify_center()
                .child(
                    view()
                        .w(px(36.0))
                        .h(px(4.0))
                        .rounded_full()
                        .bg(grabber_color),
                ),
        )
        .child(
            view()
                .w_full()
                .flex_shrink_0()
                .px(px(20.0))
                .py(px(10.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    text(title.into())
                        .text_size(px(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.fg)
                        .truncate(),
                )
                .child(header_right),
        )
        .child(
            scroll()
                .w_full()
                .flex_1()
                .min_h(px(0.0))
                .child(view().w_full().px(px(20.0)).pb(px(16.0)).child(body)),
        );

    if let Some(btns) = footer
        && !btns.is_empty()
    {
        let mut footer_row = view()
            .w_full()
            .flex_shrink_0()
            .px(px(20.0))
            .py(px(12.0))
            .bg(theme.footer_bg())
            .flex_row()
            .items_center()
            .justify_end()
            .gap(px(8.0));
        for btn in btns {
            footer_row = footer_row.child(btn);
        }
        sheet = sheet.child(footer_row);
    }

    overlay()
        .inset_0()
        .on_cancel(move || close_esc())
        .bg(theme.modal_scrim())
        .flex_col()
        .items_stretch()
        .justify_end()
        .on_press(move |_: &PressEvent| close_scrim())
        .child(sheet)
        .into_element()
}

/// Inline borderless confirmation strip (for destructive delete or high-impact
/// opt-in confirmations without spawning a modal).
#[allow(clippy::too_many_arguments)]
pub fn inline_confirm_strip(
    message: impl Into<String>,
    confirm_label: impl Into<String>,
    cancel_label: impl Into<String>,
    danger: bool,
    theme: NshTheme,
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
