//! The appearance settings theme controls.
//!
//! Each appearance gets its own palette slot, because light and dark choices
//! are independent: a user can pair Vibex Dark with a warm light palette, or
//! apply a matching light/dark family in one click.
//!
//! The color-scheme control renders three unified preview cards (`System`,
//! `Light`, `Dark`) showing a miniature Vibex workbench in the active palettes
//! before the user commits. Below it, the theme palette grid groups paired
//! light/dark families alongside standalone light and dark themes using crisp
//! layered UI swatches so every built-in and custom theme stays scannable.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Hsla, IntoElement, MouseButton, Role, SharedString,
    StatefulInteractiveElement as _, Window, div, prelude::*, px, relative,
};
use gpui_component::{
    Icon, IconName, IndexPath, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    searchable_list::SearchableListItem,
    tooltip::Tooltip,
    v_flex,
};
use vibex_desktop_model::{ThemeMode, ThemeSelection};
use vibex_ui::{
    GpuiThemeMode, ThemeDefinition, ThemeOrigin, resolve_selection, theme_origin, themes_for,
};

use crate::theme;

/// Swatch metrics for a dropdown row and for the closed trigger, which show the
/// theme's background, raised surface, and accent in the order they stack.
const SWATCH_WIDTH: f32 = 24.0;
const SWATCH_HEIGHT: f32 = 16.0;
const SWATCH_RADIUS: f32 = 4.0;
const SWATCH_BAND_WIDTH: f32 = 3.0;

/// The theme `mode` currently resolves to.
fn selected_theme(selection: &ThemeSelection, mode: GpuiThemeMode) -> Arc<ThemeDefinition> {
    resolve_selection(selection, mode)
}

/// One palette swatch: the theme's background, raised surface, and accent.
fn swatch(theme_definition: &ThemeDefinition) -> AnyElement {
    let token = |name: &str| theme::semantic_color_for(theme_definition, name);
    let background = token("background");
    let surface = token("card");
    let accent = token("sidebar-primary");
    let border = token("border");

    div()
        .w(px(SWATCH_WIDTH))
        .h(px(SWATCH_HEIGHT))
        .flex_none()
        .rounded(px(SWATCH_RADIUS))
        .overflow_hidden()
        .flex()
        .flex_row()
        .bg(background)
        .border_1()
        .border_color(border)
        .child(div().flex_1().h_full().bg(surface))
        .child(div().w(px(SWATCH_BAND_WIDTH)).h_full().bg(accent))
        .into_any_element()
}

/// One theme in an appearance dropdown: the palette swatch and its name.
///
/// `title()` stays the plain name because that is what assistive technology
/// reads as the committed value; the swatch is presentation only.
#[derive(Clone)]
pub struct ThemeOption {
    definition: Arc<ThemeDefinition>,
    id: String,
}

impl ThemeOption {
    fn new(definition: Arc<ThemeDefinition>) -> Self {
        let id = definition.id.to_string();
        Self { definition, id }
    }
}

impl SearchableListItem for ThemeOption {
    type Value = String;

    fn title(&self) -> SharedString {
        SharedString::from(self.definition.name.clone())
    }

    fn display_title(&self) -> Option<AnyElement> {
        Some(theme_option_row(&self.definition))
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        theme_option_row(&self.definition)
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }
}

/// A dropdown row: the palette swatch, then the theme's name.
fn theme_option_row(definition: &ThemeDefinition) -> AnyElement {
    h_flex()
        .gap_2()
        .child(swatch(definition))
        .child(div().child(definition.name.clone()))
        .into_any_element()
}

/// Every theme authored for `mode`, as dropdown options.
pub fn theme_options(mode: GpuiThemeMode) -> Vec<ThemeOption> {
    themes_for(mode).map(ThemeOption::new).collect()
}

/// The catalog position of the theme `mode` currently resolves to, so the
/// dropdown states the active palette — including the catalog default an unset
/// slot falls back to.
pub fn selected_theme_index(mode: GpuiThemeMode, selection: &ThemeSelection) -> Option<IndexPath> {
    let selected = selected_theme(selection, mode);
    themes_for(mode)
        .position(|definition| definition.id == selected.id)
        .map(|row| IndexPath::default().row(row))
}

/// Card metrics for the appearance mode picker.
///
/// The three cards share the settings page's width, so the preview viewport's
/// height follows from [`mode_card_height`]. The miniature workbench metrics
/// are authored for [`MODE_CARD_REFERENCE_HEIGHT`] and scale proportionally so
/// the preview stays crisp at every dialog width.
const MODE_CARD_ASPECT: f32 = 1.65;
const MODE_CARD_GAP: f32 = 12.0;
const MODE_CARD_REFERENCE_HEIGHT: f32 = 88.0;
const MODE_CARD_MIN_HEIGHT: f32 = 72.0;
const MODE_CARD_RADIUS: f32 = 12.0;
const MODE_CARD_PADDING: f32 = 8.0;
const MODE_PREVIEW_RADIUS: f32 = 7.0;
const MODE_LABEL_GAP: f32 = 8.0;

/// The height one appearance preview viewport takes when the row is
/// `available_width` wide. Cards flex to a third of the row, so the height
/// follows from that width to hold the authored aspect ratio.
pub fn mode_card_height(available_width: f32) -> f32 {
    let card_width = ((available_width - 2.0 * MODE_CARD_GAP) / 3.0).max(1.0);
    (card_width / MODE_CARD_ASPECT).max(MODE_CARD_MIN_HEIGHT)
}

/// Metrics for one miniature Vibex workbench preview face.
#[derive(Clone, Copy)]
struct FaceMetrics {
    padding: f32,
    gap: f32,
    sidebar_width: f32,
    header_height: f32,
    bar_height: f32,
    bar_gap: f32,
    bar_radius: f32,
    panel_padding: f32,
    panel_radius: f32,
    composer_height: f32,
    send_pill_width: f32,
}

impl FaceMetrics {
    fn scaled(self, scale: f32) -> Self {
        Self {
            padding: self.padding * scale,
            gap: self.gap * scale,
            sidebar_width: self.sidebar_width * scale,
            header_height: self.header_height * scale,
            bar_height: (self.bar_height * scale).max(2.0),
            bar_gap: (self.bar_gap * scale).max(2.0),
            bar_radius: (self.bar_radius * scale).max(1.0),
            panel_padding: self.panel_padding * scale,
            panel_radius: (self.panel_radius * scale).max(2.0),
            composer_height: (self.composer_height * scale).max(10.0),
            send_pill_width: (self.send_pill_width * scale).max(10.0),
        }
    }
}

/// Authored miniature Vibex workbench metrics at [`MODE_CARD_REFERENCE_HEIGHT`].
const FULL_FACE: FaceMetrics = FaceMetrics {
    padding: 6.0,
    gap: 5.0,
    sidebar_width: 34.0,
    header_height: 11.0,
    bar_height: 3.0,
    bar_gap: 3.5,
    bar_radius: 1.5,
    panel_padding: 5.0,
    panel_radius: 4.0,
    composer_height: 14.0,
    send_pill_width: 14.0,
};

/// One rounded skeleton line inside a preview face.
fn preview_bar(width: f32, metrics: FaceMetrics, color: Hsla) -> AnyElement {
    div()
        .w(relative(width))
        .h(px(metrics.bar_height))
        .flex_none()
        .rounded(px(metrics.bar_radius))
        .bg(color)
        .into_any_element()
}

/// A miniature Vibex workbench rendered in `definition`'s palette:
/// sidebar rail on the left, header strip + conversation cards + bottom
/// composer with accent send pill on the right.
fn preview_face(definition: &ThemeDefinition, metrics: FaceMetrics) -> AnyElement {
    let token = |name: &str| theme::semantic_color_for(definition, name);
    let background = token("background");
    let sidebar = token("sidebar");
    let sidebar_accent = token("sidebar-accent");
    let card = token("card");
    let border = token("border");
    let primary = token("primary");
    let line = token("muted-foreground");
    let sidebar_line = line.opacity(0.36);
    let content_line = line.opacity(0.46);
    let strong_line = line.opacity(0.68);

    div()
        .size_full()
        .flex()
        .flex_row()
        .bg(background)
        .overflow_hidden()
        .child(
            div()
                .w(px(metrics.sidebar_width))
                .h_full()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(metrics.bar_gap))
                .p(px(metrics.padding))
                .bg(sidebar)
                .border_r_1()
                .border_color(border.opacity(0.75))
                .child(
                    div()
                        .w_full()
                        .h(px(metrics.bar_height * 2.2))
                        .rounded(px(metrics.bar_radius * 1.6))
                        .bg(sidebar_accent),
                )
                .child(preview_bar(0.84, metrics, sidebar_line))
                .child(preview_bar(0.66, metrics, sidebar_line))
                .child(preview_bar(0.78, metrics, sidebar_line)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .h(px(metrics.header_height))
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(metrics.padding))
                        .border_b_1()
                        .border_color(border.opacity(0.65))
                        .child(preview_bar(0.34, metrics, strong_line))
                        .child(
                            div()
                                .w(px(metrics.bar_height * 2.4))
                                .h(px(metrics.bar_height))
                                .rounded(px(metrics.bar_radius))
                                .bg(sidebar_line),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .gap(px(metrics.gap))
                        .p(px(metrics.padding))
                        .overflow_hidden()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(metrics.bar_gap))
                                .child(
                                    div().w_full().flex().flex_row().justify_end().child(
                                        div()
                                            .w(relative(0.46))
                                            .h(px(metrics.bar_height * 2.0))
                                            .rounded(px(metrics.panel_radius))
                                            .bg(sidebar_accent.opacity(0.9)),
                                    ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .gap(px(metrics.bar_gap))
                                        .p(px(metrics.panel_padding))
                                        .rounded(px(metrics.panel_radius))
                                        .border_1()
                                        .border_color(border.opacity(0.8))
                                        .bg(card)
                                        .child(preview_bar(0.76, metrics, strong_line))
                                        .child(preview_bar(0.94, metrics, content_line)),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(metrics.composer_height))
                                .flex_none()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .px(px(metrics.panel_padding))
                                .rounded(px(metrics.panel_radius))
                                .border_1()
                                .border_color(border.opacity(0.85))
                                .bg(card)
                                .child(preview_bar(0.48, metrics, sidebar_line))
                                .child(
                                    div()
                                        .w(px(metrics.send_pill_width))
                                        .h(px(metrics.bar_height * 1.9))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(primary),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

/// One coherent miniature Vibex workbench split down the middle between the
/// light palette (left) and dark palette (right) for the System mode card.
fn split_preview_face(
    light: &ThemeDefinition,
    dark: &ThemeDefinition,
    metrics: FaceMetrics,
) -> AnyElement {
    let light_token = |name: &str| theme::semantic_color_for(light, name);
    let dark_token = |name: &str| theme::semantic_color_for(dark, name);

    let l_bg = light_token("background");
    let l_sidebar = light_token("sidebar");
    let l_sidebar_accent = light_token("sidebar-accent");
    let l_card = light_token("card");
    let l_border = light_token("border");
    let l_line = light_token("muted-foreground");

    let d_bg = dark_token("background");
    let d_card = dark_token("card");
    let d_border = dark_token("border");
    let d_primary = dark_token("primary");
    let d_accent = dark_token("sidebar-accent");
    let d_line = dark_token("muted-foreground");

    div()
        .size_full()
        .flex()
        .flex_row()
        .overflow_hidden()
        .child(
            // Left half: light workbench sidebar + left edge of chat & composer.
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_row()
                .bg(l_bg)
                .border_r_1()
                .border_color(l_border.opacity(0.8))
                .overflow_hidden()
                .child(
                    div()
                        .w(px(metrics.sidebar_width))
                        .h_full()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(metrics.bar_gap))
                        .p(px(metrics.padding))
                        .bg(l_sidebar)
                        .border_r_1()
                        .border_color(l_border.opacity(0.75))
                        .child(
                            div()
                                .w_full()
                                .h(px(metrics.bar_height * 2.2))
                                .rounded(px(metrics.bar_radius * 1.6))
                                .bg(l_sidebar_accent),
                        )
                        .child(preview_bar(0.84, metrics, l_line.opacity(0.36)))
                        .child(preview_bar(0.64, metrics, l_line.opacity(0.36)))
                        .child(preview_bar(0.76, metrics, l_line.opacity(0.36))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(
                            div()
                                .w_full()
                                .h(px(metrics.header_height))
                                .flex_none()
                                .flex()
                                .items_center()
                                .pl(px(metrics.padding))
                                .border_b_1()
                                .border_color(l_border.opacity(0.65))
                                .child(preview_bar(0.72, metrics, l_line.opacity(0.65))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .flex()
                                .flex_col()
                                .justify_between()
                                .gap(px(metrics.gap))
                                .pl(px(metrics.padding))
                                .py(px(metrics.padding))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .gap(px(metrics.bar_gap))
                                        .p(px(metrics.panel_padding))
                                        .rounded_tl(px(metrics.panel_radius))
                                        .rounded_bl(px(metrics.panel_radius))
                                        .border_t_1()
                                        .border_b_1()
                                        .border_l_1()
                                        .border_color(l_border.opacity(0.8))
                                        .bg(l_card)
                                        .child(preview_bar(0.90, metrics, l_line.opacity(0.65)))
                                        .child(preview_bar(0.75, metrics, l_line.opacity(0.45))),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(metrics.composer_height))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .pl(px(metrics.panel_padding))
                                        .rounded_tl(px(metrics.panel_radius))
                                        .rounded_bl(px(metrics.panel_radius))
                                        .border_t_1()
                                        .border_b_1()
                                        .border_l_1()
                                        .border_color(l_border.opacity(0.85))
                                        .bg(l_card)
                                        .child(preview_bar(0.78, metrics, l_line.opacity(0.36))),
                                ),
                        ),
                ),
        )
        .child(
            // Right half: dark workbench continuation with card & accent send pill.
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .bg(d_bg)
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .h(px(metrics.header_height))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_end()
                        .pr(px(metrics.padding))
                        .border_b_1()
                        .border_color(d_border.opacity(0.65))
                        .child(
                            div()
                                .w(px(metrics.bar_height * 2.4))
                                .h(px(metrics.bar_height))
                                .rounded(px(metrics.bar_radius))
                                .bg(d_line.opacity(0.36)),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .gap(px(metrics.gap))
                        .pr(px(metrics.padding))
                        .py(px(metrics.padding))
                        .overflow_hidden()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(metrics.bar_gap))
                                .child(
                                    div().w_full().flex().flex_row().justify_end().child(
                                        div()
                                            .w(relative(0.64))
                                            .h(px(metrics.bar_height * 2.0))
                                            .rounded(px(metrics.panel_radius))
                                            .bg(d_accent.opacity(0.9)),
                                    ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .gap(px(metrics.bar_gap))
                                        .p(px(metrics.panel_padding))
                                        .rounded_tr(px(metrics.panel_radius))
                                        .rounded_br(px(metrics.panel_radius))
                                        .border_t_1()
                                        .border_b_1()
                                        .border_r_1()
                                        .border_color(d_border.opacity(0.8))
                                        .bg(d_card)
                                        .child(preview_bar(0.72, metrics, d_line.opacity(0.65)))
                                        .child(preview_bar(0.90, metrics, d_line.opacity(0.45))),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(metrics.composer_height))
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_end()
                                .pr(px(metrics.panel_padding))
                                .rounded_tr(px(metrics.panel_radius))
                                .rounded_br(px(metrics.panel_radius))
                                .border_t_1()
                                .border_b_1()
                                .border_r_1()
                                .border_color(d_border.opacity(0.85))
                                .bg(d_card)
                                .child(
                                    div()
                                        .w(px(metrics.send_pill_width))
                                        .h(px(metrics.bar_height * 1.9))
                                        .flex_none()
                                        .rounded_full()
                                        .bg(d_primary),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

/// The palettes one mode card paints.
///
/// Light and dark paint their own slot. System paints both, because following
/// the platform means either appearance can be the one on screen.
#[derive(Clone)]
struct ModePalettes {
    primary: Arc<ThemeDefinition>,
    secondary: Option<Arc<ThemeDefinition>>,
}

fn mode_palettes(selection: &ThemeSelection, mode: ThemeMode) -> ModePalettes {
    match mode {
        ThemeMode::Light => ModePalettes {
            primary: resolve_selection(selection, GpuiThemeMode::Light),
            secondary: None,
        },
        ThemeMode::Dark => ModePalettes {
            primary: resolve_selection(selection, GpuiThemeMode::Dark),
            secondary: None,
        },
        ThemeMode::System => ModePalettes {
            primary: resolve_selection(selection, GpuiThemeMode::Light),
            secondary: Some(resolve_selection(selection, GpuiThemeMode::Dark)),
        },
    }
}

/// The preview a mode card paints: one face, or a split workbench when the mode
/// follows the system.
fn mode_preview(selection: &ThemeSelection, mode: ThemeMode, scale: f32) -> AnyElement {
    let palettes = mode_palettes(selection, mode);
    let metrics = FULL_FACE.scaled(scale);
    let Some(secondary) = palettes.secondary.as_deref() else {
        return preview_face(&palettes.primary, metrics);
    };
    split_preview_face(&palettes.primary, secondary, metrics)
}

/// The localized names painted inside the three appearance cards.
#[derive(Clone, Copy)]
pub struct ThemeModeLabels {
    pub system: &'static str,
    pub light: &'static str,
    pub dark: &'static str,
}

/// The modes the picker offers, in reading order.
fn mode_options(labels: ThemeModeLabels) -> [(&'static str, ThemeMode, &'static str); 3] {
    [
        ("theme-mode-system", ThemeMode::System, labels.system),
        ("theme-mode-light", ThemeMode::Light, labels.light),
        ("theme-mode-dark", ThemeMode::Dark, labels.dark),
    ]
}

/// One unified appearance card: framed workbench preview above, mode name and
/// selection indicator inside the card's footer.
fn mode_card(
    id: &'static str,
    label: &'static str,
    preview: AnyElement,
    selected: bool,
    is_dark: bool,
    height: f32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let primary = theme::semantic_color("primary", is_dark);
    let ring = theme::semantic_color("ring", is_dark);
    let foreground = theme::semantic_color("foreground", is_dark);
    let muted_foreground = theme::semantic_color("muted-foreground", is_dark);
    let surface = theme::module_surface(is_dark);
    let hover_surface = surface.blend(theme::hover_wash(is_dark));

    v_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .cursor_pointer()
        .p(px(MODE_CARD_PADDING))
        .gap(px(MODE_LABEL_GAP))
        .rounded(px(MODE_CARD_RADIUS))
        .bg(if selected {
            primary.opacity(if is_dark { 0.12 } else { 0.08 })
        } else {
            surface
        })
        .border_2()
        .border_color(if selected {
            primary
        } else {
            gpui::transparent_black()
        })
        .when(!selected, |this| {
            this.hover(move |style| style.bg(hover_surface))
        })
        .focusable()
        .tab_stop(true)
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_selected(selected)
        .focus_visible(move |style| style.border_color(ring))
        .on_click(on_click)
        .child(
            div()
                .w_full()
                .h(px(height))
                .rounded(px(MODE_PREVIEW_RADIUS))
                .overflow_hidden()
                .child(preview),
        )
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_center()
                .gap_1p5()
                .pb(px(1.0))
                .when(selected, |this| {
                    this.child(
                        Icon::new(IconName::Check)
                            .size(px(12.0))
                            .text_color(primary),
                    )
                })
                .child(
                    div()
                        .text_xs()
                        .when(selected, |this| this.font_semibold().text_color(foreground))
                        .when(!selected, |this| {
                            this.font_medium().text_color(muted_foreground)
                        })
                        .child(label),
                ),
        )
        .into_any_element()
}

/// The appearance control: one preview card per mode, sharing the row's width.
///
/// `available_width` is the settings page's content width; the cards take a
/// third of it each and derive their height from it. `on_select` receives the
/// chosen mode. The cards state the choice in words and an active check mark
/// as well as in color, and the system card splits one workbench across both
/// appearances so "follow the platform" is legible before it is chosen.
pub fn theme_mode_picker(
    selection: &ThemeSelection,
    selected: ThemeMode,
    labels: ThemeModeLabels,
    is_dark: bool,
    available_width: f32,
    on_select: impl Fn(ThemeMode, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let height = mode_card_height(available_width);
    let scale = height / MODE_CARD_REFERENCE_HEIGHT;
    h_flex()
        .id("theme-mode-cards")
        .role(Role::RadioGroup)
        .w_full()
        .items_stretch()
        .gap(px(MODE_CARD_GAP))
        .children(mode_options(labels).into_iter().map(|(id, mode, label)| {
            let on_select = on_select.clone();
            mode_card(
                id,
                label,
                mode_preview(selection, mode, scale),
                mode == selected,
                is_dark,
                height,
                move |_, window, cx| on_select(mode, window, cx),
            )
        }))
        .into_any_element()
}

/// Built-in paired theme families grouped into one dual-swatch card each.
///
/// Any theme not named here (standalone built-in themes or user-installed
/// custom themes) is appended automatically as a standalone card so the grid
/// always exposes the full catalog.
const PAIRED_THEME_FAMILIES: &[(&str, &str, &str, &str)] = &[
    ("vibex", "Vibex", "vibex-light", "vibex-dark"),
    (
        "catppuccin",
        "Catppuccin",
        "catppuccin-latte",
        "catppuccin-mocha",
    ),
    ("gruvbox", "Gruvbox", "gruvbox-light", "gruvbox-dark"),
    (
        "solarized",
        "Solarized",
        "solarized-light",
        "solarized-dark",
    ),
    ("github", "GitHub", "github-light", "github-dark"),
    ("one", "One", "one-light", "one-dark"),
    (
        "tokyo-night",
        "Tokyo Night",
        "tokyo-night-day",
        "tokyo-night",
    ),
    ("nord", "Nord", "nord-light", "nord"),
    ("dracula", "Dracula", "dracula-light", "dracula"),
    ("rose-pine", "Rosé Pine", "rose-pine-dawn", "rose-pine"),
    (
        "everforest",
        "Everforest",
        "everforest-light",
        "everforest-dark",
    ),
    ("ayu", "Ayu", "ayu-light", "ayu-dark"),
    ("kanagawa", "Kanagawa", "kanagawa-lotus", "kanagawa-wave"),
    ("flexoki", "Flexoki", "flexoki-light", "flexoki-dark"),
    (
        "monokai-pro",
        "Monokai Pro",
        "monokai-pro-light",
        "monokai-pro",
    ),
    ("night-owl", "Night Owl", "night-owl-light", "night-owl"),
    (
        "oxocarbon",
        "Oxocarbon",
        "oxocarbon-light",
        "oxocarbon-dark",
    ),
    ("vesper", "Vesper", "vesper-light", "vesper"),
];

/// One card in the visual theme palette grid: either a paired light+dark
/// family or a standalone single-mode theme.
#[derive(Clone, Debug)]
pub struct ThemePaletteCard {
    pub id: String,
    pub name: String,
    pub light: Option<Arc<ThemeDefinition>>,
    pub dark: Option<Arc<ThemeDefinition>>,
}

/// Builds the ordered catalog of theme palette cards covering every theme in
/// `themes_for(Light)` and `themes_for(Dark)` (installed plugins, custom user
/// files, and built-in themes) once.
///
/// User-installed plugin themes and custom theme files are paired into
/// combined Light/Dark cards and placed ahead of built-in themes so installed
/// themes are immediately reachable without expanding the full grid.
pub fn theme_palette_catalog() -> Vec<ThemePaletteCard> {
    let entries: Vec<(Arc<ThemeDefinition>, ThemeOrigin)> = themes_for(GpuiThemeMode::Light)
        .chain(themes_for(GpuiThemeMode::Dark))
        .map(|def| {
            let origin = theme_origin(&def.id).unwrap_or(ThemeOrigin::BuiltIn);
            (def, origin)
        })
        .collect();
    build_theme_palette_catalog(&entries)
}

fn build_theme_palette_catalog(
    entries: &[(Arc<ThemeDefinition>, ThemeOrigin)],
) -> Vec<ThemePaletteCard> {
    let mut light_all: Vec<Arc<ThemeDefinition>> = Vec::new();
    let mut dark_all: Vec<Arc<ThemeDefinition>> = Vec::new();
    for (def, _) in entries {
        match def.mode {
            GpuiThemeMode::Light => light_all.push(Arc::clone(def)),
            GpuiThemeMode::Dark => dark_all.push(Arc::clone(def)),
        }
    }

    let builtin_family_ids: HashSet<&'static str> = PAIRED_THEME_FAMILIES
        .iter()
        .flat_map(|&(_, _, l, d)| [l, d])
        .collect();

    let mut used: HashSet<String> = HashSet::new();
    let mut cards = Vec::new();

    // 1. Installed plugin themes first, grouped per plugin so paired Light &
    //    Dark variants combine into one dual-swatch card just like built-ins.
    type PluginThemeGroup = (String, Vec<Arc<ThemeDefinition>>, Vec<Arc<ThemeDefinition>>);
    let mut plugin_order: Vec<String> = Vec::new();
    let mut plugin_groups: BTreeMap<String, PluginThemeGroup> = BTreeMap::new();
    for (def, origin) in entries {
        if let ThemeOrigin::Plugin {
            plugin_id,
            plugin_slug,
            ..
        } = origin
        {
            if !plugin_groups.contains_key(plugin_id) {
                plugin_order.push(plugin_id.clone());
            }
            let entry = plugin_groups
                .entry(plugin_id.clone())
                .or_insert_with(|| (plugin_slug.clone(), Vec::new(), Vec::new()));
            match def.mode {
                GpuiThemeMode::Light => entry.1.push(Arc::clone(def)),
                GpuiThemeMode::Dark => entry.2.push(Arc::clone(def)),
            }
        }
    }

    for plugin_id in plugin_order {
        let Some((plugin_slug, lights, darks)) = plugin_groups.remove(&plugin_id) else {
            continue;
        };
        let paired_cards = pair_custom_theme_group(&plugin_slug, &lights, &darks, true);
        for card in paired_cards {
            if let Some(def) = &card.light {
                used.insert(def.id.to_string());
            }
            if let Some(def) = &card.dark {
                used.insert(def.id.to_string());
            }
            cards.push(card);
        }
    }

    // 2. Standalone user-file themes next (excluding files that shadow a
    //    built-in slot, which stay in that built-in family's card).
    let mut user_lights = Vec::new();
    let mut user_darks = Vec::new();
    for (def, origin) in entries {
        if matches!(origin, ThemeOrigin::UserFile)
            && !builtin_family_ids.contains(def.id.as_ref())
            && !used.contains(def.id.as_ref())
        {
            match def.mode {
                GpuiThemeMode::Light => user_lights.push(Arc::clone(def)),
                GpuiThemeMode::Dark => user_darks.push(Arc::clone(def)),
            }
        }
    }
    for card in pair_custom_theme_group("", &user_lights, &user_darks, false) {
        if let Some(def) = &card.light {
            used.insert(def.id.to_string());
        }
        if let Some(def) = &card.dark {
            used.insert(def.id.to_string());
        }
        cards.push(card);
    }

    // 3. Built-in paired families in authored order.
    for &(slug, family_name, light_id, dark_id) in PAIRED_THEME_FAMILIES {
        let light = light_all.iter().find(|def| def.id == light_id).cloned();
        let dark = dark_all.iter().find(|def| def.id == dark_id).cloned();
        if light.is_some() || dark.is_some() {
            if let Some(def) = &light {
                used.insert(def.id.to_string());
            }
            if let Some(def) = &dark {
                used.insert(def.id.to_string());
            }
            cards.push(ThemePaletteCard {
                id: slug.to_string(),
                name: family_name.to_string(),
                light,
                dark,
            });
        }
    }

    // 4. Any remaining standalone built-in themes.
    for def in light_all {
        if used.insert(def.id.to_string()) {
            cards.push(ThemePaletteCard {
                id: def.id.to_string(),
                name: def.name.to_string(),
                light: Some(def),
                dark: None,
            });
        }
    }

    for def in dark_all {
        if used.insert(def.id.to_string()) {
            cards.push(ThemePaletteCard {
                id: def.id.to_string(),
                name: def.name.to_string(),
                light: None,
                dark: Some(def),
            });
        }
    }

    cards
}

/// Pairs Light and Dark variants belonging to a single plugin (or loose user
/// theme set) into combined dual-swatch cards.
fn pair_custom_theme_group(
    plugin_slug: &str,
    lights: &[Arc<ThemeDefinition>],
    darks: &[Arc<ThemeDefinition>],
    zip_unmatched_within_plugin: bool,
) -> Vec<ThemePaletteCard> {
    type ThemePairSlot = (Option<Arc<ThemeDefinition>>, Option<Arc<ThemeDefinition>>);
    let mut paired: Vec<ThemePairSlot> = Vec::new();
    let mut dark_used = vec![false; darks.len()];
    let mut unmatched_lights = Vec::new();

    // Pass 1: exact stem match after stripping mode suffix ("Ocean Light" <-> "Ocean Dark").
    for light in lights {
        let light_stem = normalized_theme_stem(&light.name, &light.id);
        if let Some(dark_idx) = darks.iter().enumerate().find_map(|(idx, dark)| {
            (!dark_used[idx] && normalized_theme_stem(&dark.name, &dark.id) == light_stem)
                .then_some(idx)
        }) {
            dark_used[dark_idx] = true;
            paired.push((Some(Arc::clone(light)), Some(Arc::clone(&darks[dark_idx]))));
        } else {
            unmatched_lights.push(Arc::clone(light));
        }
    }

    let mut unmatched_darks: Vec<Arc<ThemeDefinition>> = darks
        .iter()
        .enumerate()
        .filter(|(idx, _)| !dark_used[*idx])
        .map(|(_, dark)| Arc::clone(dark))
        .collect();

    // Pass 2 (within a single plugin): zip remaining Light + Dark palettes so a
    // theme pack like "Christmas Snow Light" + "Christmas Hearth Dark" always
    // renders as one unified Light/Dark card.
    if zip_unmatched_within_plugin {
        let mut light_iter = unmatched_lights.into_iter();
        let mut dark_iter = unmatched_darks.into_iter();
        loop {
            match (light_iter.next(), dark_iter.next()) {
                (Some(l), Some(d)) => paired.push((Some(l), Some(d))),
                (Some(l), None) => paired.push((Some(l), None)),
                (None, Some(d)) => paired.push((None, Some(d))),
                (None, None) => break,
            }
        }
    } else {
        for l in unmatched_lights {
            paired.push((Some(l), None));
        }
        for d in unmatched_darks.drain(..) {
            paired.push((None, Some(d)));
        }
    }

    let single_card_plugin = zip_unmatched_within_plugin && paired.len() == 1;
    paired
        .into_iter()
        .enumerate()
        .map(|(idx, (light, dark))| {
            let (id, name) = match (&light, &dark) {
                (Some(l), Some(d)) => {
                    let card_id = if single_card_plugin && !plugin_slug.is_empty() {
                        format!("plugin-{plugin_slug}")
                    } else if !plugin_slug.is_empty() {
                        format!("plugin-{plugin_slug}-{idx}")
                    } else {
                        format!("custom-{}", l.id)
                    };
                    let card_name = paired_custom_family_name(
                        &l.name,
                        &d.name,
                        if single_card_plugin { plugin_slug } else { "" },
                    );
                    (card_id, card_name)
                }
                (Some(def), None) | (None, Some(def)) => (def.id.to_string(), def.name.to_string()),
                (None, None) => unreachable!(),
            };
            ThemePaletteCard {
                id,
                name,
                light,
                dark,
            }
        })
        .collect()
}

fn strip_mode_suffix_words(name: &str) -> String {
    let mut words: Vec<&str> = name.split_whitespace().collect();
    while let Some(&last) = words.last() {
        let lower = last.to_ascii_lowercase();
        if matches!(lower.as_str(), "light" | "dark" | "day" | "night") && words.len() > 1 {
            words.pop();
        } else {
            break;
        }
    }
    words.join(" ")
}

fn normalized_theme_stem(name: &str, id: &str) -> String {
    let stripped = strip_mode_suffix_words(name).to_ascii_lowercase();
    if !stripped.is_empty() {
        return stripped;
    }
    let tail = id.rsplit_once("--").map_or(id, |(_, t)| t);
    tail.trim_end_matches("-light")
        .trim_end_matches("-dark")
        .to_ascii_lowercase()
}

fn humanize_slug(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = first.to_uppercase().to_string();
                    word.push_str(&chars.as_str().to_ascii_lowercase());
                    word
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn paired_custom_family_name(light_name: &str, dark_name: &str, plugin_slug: &str) -> String {
    let light_stem = strip_mode_suffix_words(light_name);
    let dark_stem = strip_mode_suffix_words(dark_name);
    if !light_stem.is_empty() && light_stem.eq_ignore_ascii_case(&dark_stem) {
        return light_stem;
    }
    if !plugin_slug.is_empty() {
        let humanized = humanize_slug(plugin_slug);
        if !humanized.is_empty() {
            return humanized;
        }
    }
    let common_words: Vec<&str> = light_stem
        .split_whitespace()
        .zip(dark_stem.split_whitespace())
        .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
        .map(|(a, _)| a)
        .collect();
    if !common_words.is_empty() {
        return common_words.join(" ");
    }
    light_name.to_string()
}

/// Localized labels for tooltips, accessibility names, and mode tags in
/// [`theme_palette_grid`].
#[derive(Clone, Copy)]
pub struct ThemePaletteLabels {
    pub light_theme: &'static str,
    pub dark_theme: &'static str,
    pub light_short: &'static str,
    pub dark_short: &'static str,
    pub show_more: &'static str,
    pub show_less: &'static str,
}

/// Crisp miniature UI swatch tile for one theme definition: sidebar rail,
/// canvas background, raised card, accent pill, and bottom-right mode badge.
#[allow(clippy::too_many_arguments)]
fn palette_swatch_tile(
    id: SharedString,
    definition: &ThemeDefinition,
    mode: GpuiThemeMode,
    active: bool,
    tooltip_label: SharedString,
    is_dark_shell: bool,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let token = |name: &str| theme::semantic_color_for(definition, name);
    let sidebar = token("sidebar");
    let sidebar_primary = token("sidebar-primary");
    let background = token("background");
    let card = token("card");
    let border = token("border");
    let primary = token("primary");
    let muted_line = token("muted-foreground");

    let shell_primary = theme::semantic_color("primary", is_dark_shell);
    let shell_ring = theme::semantic_color("ring", is_dark_shell);
    let mode_icon = match mode {
        GpuiThemeMode::Light => IconName::Sun,
        GpuiThemeMode::Dark => IconName::Moon,
    };

    div()
        .id(id)
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(46.0))
        .cursor_pointer()
        .rounded(px(8.0))
        .overflow_hidden()
        .border_1()
        .border_color(if active {
            shell_primary
        } else {
            border.opacity(0.35)
        })
        .when(active, |this| this.border_2().border_color(shell_primary))
        .when(!active, |this| {
            this.hover(move |style| style.border_color(shell_primary.opacity(0.55)))
        })
        .focusable()
        .tab_stop(true)
        .role(Role::Button)
        .aria_label(tooltip_label.clone())
        .aria_selected(active)
        .focus_visible(move |style| style.border_color(shell_ring))
        .tooltip(move |window, cx| Tooltip::new(tooltip_label.clone()).build(window, cx))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            on_select(event, window, cx);
        })
        .child(
            div()
                .size_full()
                .flex()
                .flex_row()
                .bg(background)
                .child(
                    // Miniature sidebar slice.
                    div()
                        .w(relative(0.28))
                        .h_full()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .p(px(4.0))
                        .bg(sidebar)
                        .border_r_1()
                        .border_color(border.opacity(0.7))
                        .child(div().w_full().h(px(3.0)).rounded_full().bg(sidebar_primary))
                        .child(
                            div()
                                .w(relative(0.75))
                                .h(px(2.0))
                                .rounded_full()
                                .bg(muted_line.opacity(0.4)),
                        )
                        .child(
                            div()
                                .w(relative(0.55))
                                .h(px(2.0))
                                .rounded_full()
                                .bg(muted_line.opacity(0.32)),
                        ),
                )
                .child(
                    // Miniature workspace canvas with raised card and accent bar.
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .p(px(5.0))
                        .child(
                            div()
                                .w_full()
                                .h(px(16.0))
                                .rounded(px(3.0))
                                .border_1()
                                .border_color(border.opacity(0.75))
                                .bg(card)
                                .p(px(3.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .w(relative(0.65))
                                        .h(px(2.0))
                                        .rounded_full()
                                        .bg(muted_line.opacity(0.55)),
                                )
                                .child(
                                    div()
                                        .w(relative(0.45))
                                        .h(px(2.0))
                                        .rounded_full()
                                        .bg(muted_line.opacity(0.35)),
                                ),
                        )
                        .child(div().w(px(14.0)).h(px(4.0)).rounded_full().bg(primary)),
                ),
        )
        .child(
            div()
                .absolute()
                .right(px(4.0))
                .bottom(px(4.0))
                .size(px(16.0))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .justify_center()
                .bg(if active {
                    shell_primary
                } else {
                    card.opacity(0.92)
                })
                .child(Icon::new(mode_icon).size(px(9.5)).text_color(if active {
                    theme::semantic_color("primary-foreground", is_dark_shell)
                } else {
                    muted_line.opacity(0.9)
                })),
        )
        .into_any_element()
}

/// Column count for the theme palette grid at `available_width`.
pub fn theme_palette_columns(available_width: f32) -> usize {
    if available_width >= 560.0 {
        3
    } else if available_width >= 340.0 {
        2
    } else {
        1
    }
}

/// Number of theme rows shown before the user expands the full catalog.
pub const THEME_PALETTE_COLLAPSED_ROWS: usize = 2;

/// Number of theme cards rendered for `total` cards across `columns` columns.
pub fn theme_palette_visible_count(total: usize, columns: usize, expanded: bool) -> usize {
    if expanded || columns == 0 {
        total
    } else {
        total.min(columns.saturating_mul(THEME_PALETTE_COLLAPSED_ROWS))
    }
}

/// Visual theme palette grid covering all paired families and standalone
/// themes. Clicking a paired card applies both its light and dark palettes;
/// clicking an individual swatch tile applies only that appearance slot.
#[allow(clippy::too_many_arguments)]
pub fn theme_palette_grid(
    selection: &ThemeSelection,
    labels: ThemePaletteLabels,
    is_dark: bool,
    available_width: f32,
    expanded: bool,
    on_select_variant: impl Fn(GpuiThemeMode, &str, &mut Window, &mut App) + Clone + 'static,
    on_select_pair: impl Fn(&str, &str, &mut Window, &mut App) + Clone + 'static,
    on_toggle_expanded: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let active_light = selected_theme(selection, GpuiThemeMode::Light);
    let active_dark = selected_theme(selection, GpuiThemeMode::Dark);
    let active_light_id = active_light.id.as_ref();
    let active_dark_id = active_dark.id.as_ref();

    let border = theme::semantic_color("border", is_dark);
    let primary = theme::semantic_color("primary", is_dark);
    let ring = theme::semantic_color("ring", is_dark);
    let foreground = theme::semantic_color("foreground", is_dark);
    let muted_foreground = theme::semantic_color("muted-foreground", is_dark);
    let surface = theme::module_surface(is_dark);
    let hover_surface = surface.blend(theme::hover_wash(is_dark));

    let cards = theme_palette_catalog();
    let columns = theme_palette_columns(available_width);
    let collapsed_limit = columns.saturating_mul(THEME_PALETTE_COLLAPSED_ROWS);
    let has_more = cards.len() > collapsed_limit;
    let visible_count = theme_palette_visible_count(cards.len(), columns, expanded);

    let mut rows: Vec<AnyElement> = Vec::new();
    for chunk in cards[..visible_count].chunks(columns) {
        let mut row = h_flex().w_full().items_stretch().gap(px(10.0));
        for card in chunk {
            let light_active = card
                .light
                .as_ref()
                .is_some_and(|def| def.id.as_ref() == active_light_id);
            let dark_active = card
                .dark
                .as_ref()
                .is_some_and(|def| def.id.as_ref() == active_dark_id);
            let any_active = light_active || dark_active;
            let both_active =
                card.light.is_some() && card.dark.is_some() && light_active && dark_active;

            let card_id = SharedString::from(format!("theme-palette-card-{}", card.id));
            let card_name = SharedString::from(card.name.clone());

            let mut swatches = h_flex().w_full().items_center().gap(px(8.0));
            if let Some(light_def) = card.light.as_ref() {
                let on_variant = on_select_variant.clone();
                let light_id = light_def.id.to_string();
                swatches = swatches.child(palette_swatch_tile(
                    SharedString::from(format!("theme-swatch-light-{}", light_def.id)),
                    light_def,
                    GpuiThemeMode::Light,
                    light_active,
                    SharedString::from(format!("{}: {}", labels.light_theme, light_def.name)),
                    is_dark,
                    move |_, window, cx| on_variant(GpuiThemeMode::Light, &light_id, window, cx),
                ));
            }
            if let Some(dark_def) = card.dark.as_ref() {
                let on_variant = on_select_variant.clone();
                let dark_id = dark_def.id.to_string();
                swatches = swatches.child(palette_swatch_tile(
                    SharedString::from(format!("theme-swatch-dark-{}", dark_def.id)),
                    dark_def,
                    GpuiThemeMode::Dark,
                    dark_active,
                    SharedString::from(format!("{}: {}", labels.dark_theme, dark_def.name)),
                    is_dark,
                    move |_, window, cx| on_variant(GpuiThemeMode::Dark, &dark_id, window, cx),
                ));
            }

            let mode_badge: Option<&'static str> = match (&card.light, &card.dark) {
                (Some(_), Some(_)) => None,
                (Some(_), None) => Some(labels.light_short),
                (None, Some(_)) => Some(labels.dark_short),
                (None, None) => None,
            };

            let on_pair = on_select_pair.clone();
            let on_variant = on_select_variant.clone();
            let card_light = card.light.as_ref().map(|def| def.id.to_string());
            let card_dark = card.dark.as_ref().map(|def| def.id.to_string());

            row = row.child(
                v_flex()
                    .id(card_id)
                    .flex_1()
                    .min_w_0()
                    .cursor_pointer()
                    .p(px(10.0))
                    .gap(px(8.0))
                    .rounded(px(12.0))
                    .bg(if any_active {
                        primary.opacity(if is_dark { 0.12 } else { 0.08 })
                    } else {
                        surface
                    })
                    .border_1()
                    .border_color(if any_active {
                        primary.opacity(if both_active || mode_badge.is_some() {
                            0.85
                        } else {
                            0.55
                        })
                    } else {
                        gpui::transparent_black()
                    })
                    .when(!any_active, |this| {
                        this.hover(move |style| style.bg(hover_surface))
                    })
                    .focusable()
                    .tab_stop(true)
                    .role(Role::Button)
                    .aria_label(card_name.clone())
                    .aria_selected(any_active)
                    .focus_visible(move |style| style.border_color(ring))
                    .on_click(move |_, window, cx| match (&card_light, &card_dark) {
                        (Some(light_id), Some(dark_id)) => on_pair(light_id, dark_id, window, cx),
                        (Some(light_id), None) => {
                            on_variant(GpuiThemeMode::Light, light_id, window, cx)
                        }
                        (None, Some(dark_id)) => {
                            on_variant(GpuiThemeMode::Dark, dark_id, window, cx)
                        }
                        (None, None) => {}
                    })
                    .child(swatches)
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .when(any_active, |this| {
                                        this.font_semibold().text_color(foreground)
                                    })
                                    .when(!any_active, |this| {
                                        this.font_medium().text_color(foreground.opacity(0.9))
                                    })
                                    .child(card_name),
                            )
                            .child(
                                h_flex()
                                    .flex_none()
                                    .items_center()
                                    .gap_1()
                                    .when_some(mode_badge, |this, badge| {
                                        this.child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .text_size(px(10.0))
                                                .text_color(muted_foreground)
                                                .bg(border.opacity(if is_dark {
                                                    0.35
                                                } else {
                                                    0.45
                                                }))
                                                .child(badge),
                                        )
                                    })
                                    .when(any_active, |this| {
                                        this.child(
                                            Icon::new(IconName::Check)
                                                .size(px(12.0))
                                                .text_color(primary),
                                        )
                                    }),
                            ),
                    ),
            );
        }
        // Keep trailing incomplete rows aligned to the same column width.
        for _ in chunk.len()..columns {
            row = row.child(div().flex_1().min_w_0());
        }
        rows.push(row.into_any_element());
    }

    v_flex()
        .id("theme-palette-grid")
        .w_full()
        .min_w_0()
        .gap(px(10.0))
        .children(rows)
        .when(has_more, |this| {
            this.child(
                h_flex().w_full().justify_center().pt_1().child(
                    Button::new("theme-palette-toggle")
                        .small()
                        .ghost()
                        .icon(if expanded {
                            IconName::ChevronUp
                        } else {
                            IconName::ChevronDown
                        })
                        .label(if expanded {
                            labels.show_less
                        } else {
                            labels.show_more
                        })
                        .on_click(on_toggle_expanded),
                ),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext};

    /// Renders the appearance controls on their own, so the card trees are laid
    /// out and painted without standing up the whole settings surface.
    struct ModePickerProbe {
        selection: ThemeSelection,
        expanded: bool,
    }

    impl Render for ModePickerProbe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            v_flex()
                .w(px(640.0))
                .gap_4()
                .child(theme_mode_picker(
                    &self.selection,
                    ThemeMode::System,
                    ThemeModeLabels {
                        system: "System",
                        light: "Light",
                        dark: "Dark",
                    },
                    false,
                    640.0,
                    |_, _, _| {},
                ))
                .child(theme_palette_grid(
                    &self.selection,
                    ThemePaletteLabels {
                        light_theme: "Light theme",
                        dark_theme: "Dark theme",
                        light_short: "Light",
                        dark_short: "Dark",
                        show_more: "Show more themes",
                        show_less: "Show fewer themes",
                    },
                    false,
                    640.0,
                    self.expanded,
                    |_, _, _, _| {},
                    |_, _, _, _| {},
                    cx.listener(|this, _, _, cx| {
                        this.expanded = !this.expanded;
                        cx.notify();
                    }),
                ))
        }
    }

    #[gpui::test]
    fn the_mode_picker_paints_every_card(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let (view, cx) = cx.add_window_view(|_, _| ModePickerProbe {
            selection: ThemeSelection::default(),
            expanded: false,
        });
        for expanded in [false, true] {
            view.update(cx, |this, cx| {
                this.expanded = expanded;
                cx.notify();
            });
            for _ in 0..2 {
                cx.update(|window, cx| {
                    let _ = window.draw(cx);
                });
                cx.run_until_parked();
            }
        }
    }

    #[test]
    fn an_unset_selection_reports_the_catalog_default() {
        let selection = ThemeSelection::default();
        assert_eq!(
            selected_theme(&selection, GpuiThemeMode::Light).id,
            "vibex-light"
        );
        assert_eq!(
            selected_theme(&selection, GpuiThemeMode::Dark).id,
            "vibex-dark"
        );
    }

    #[test]
    fn a_dropdown_never_offers_the_other_appearance() {
        for mode in GpuiThemeMode::ALL {
            for option in theme_options(mode) {
                assert_eq!(
                    option.definition.mode, mode,
                    "{} must not appear in the {mode:?} dropdown",
                    option.id
                );
            }
        }
    }

    #[test]
    fn a_dropdown_selects_the_theme_its_slot_resolves_to() {
        let mut selection = ThemeSelection::default();
        selection.select_light("gruvbox-light");
        selection.select_dark("nord");

        for (mode, expected) in [
            (GpuiThemeMode::Light, "gruvbox-light"),
            (GpuiThemeMode::Dark, "nord"),
        ] {
            let index = selected_theme_index(mode, &selection).expect("a selected row");
            let options = theme_options(mode);
            assert_eq!(options[index.row].id, expected);
        }

        // An untouched slot still points at the catalog default.
        let unset = ThemeSelection::default();
        let index = selected_theme_index(GpuiThemeMode::Dark, &unset).expect("a selected row");
        assert_eq!(
            theme_options(GpuiThemeMode::Dark)[index.row].id,
            "vibex-dark"
        );
    }

    #[test]
    fn the_system_card_paints_both_appearances() {
        let mut selection = ThemeSelection::default();
        selection.select_light("gruvbox-light");
        selection.select_dark("nord");

        let system = mode_palettes(&selection, ThemeMode::System);
        assert_eq!(system.primary.id, "gruvbox-light");
        assert_eq!(
            system.secondary.as_deref().map(|theme| theme.id.as_ref()),
            Some("nord")
        );

        for (mode, expected) in [
            (ThemeMode::Light, GpuiThemeMode::Light),
            (ThemeMode::Dark, GpuiThemeMode::Dark),
        ] {
            let palettes = mode_palettes(&selection, mode);
            assert!(palettes.secondary.is_none(), "{mode:?} paints one face");
            assert_eq!(palettes.primary.mode, expected);
        }
    }

    #[test]
    fn the_mode_picker_offers_each_mode_once() {
        let options = mode_options(ThemeModeLabels {
            system: "System",
            light: "Light",
            dark: "Dark",
        });
        assert_eq!(
            options.map(|(_, mode, _)| mode),
            [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark]
        );

        let mut ids: Vec<&str> = options.iter().map(|(id, _, _)| *id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(
            ids.len(),
            options.len(),
            "each card needs its own element id"
        );
    }

    #[test]
    fn a_card_keeps_its_aspect_as_the_row_grows() {
        let narrow = mode_card_height(480.0);
        let wide = mode_card_height(960.0);
        assert!(wide > narrow, "a wider row gives taller cards");
        for width in [320.0, 480.0, 764.0, 1200.0] {
            let card_width = (width - 2.0 * MODE_CARD_GAP) / 3.0;
            let height = mode_card_height(width);
            if height > MODE_CARD_MIN_HEIGHT {
                assert!(
                    (card_width / height - MODE_CARD_ASPECT).abs() < 0.01,
                    "width {width} lost the authored aspect: {card_width} x {height}"
                );
            }
        }
        assert_eq!(mode_card_height(0.0), MODE_CARD_MIN_HEIGHT);
    }

    #[test]
    fn palette_catalog_covers_every_builtin_theme_once() {
        let catalog = theme_palette_catalog();
        let expected: HashSet<String> = themes_for(GpuiThemeMode::Light)
            .chain(themes_for(GpuiThemeMode::Dark))
            .map(|def| def.id.to_string())
            .collect();

        let mut seen = Vec::new();
        for card in &catalog {
            if let Some(light) = &card.light {
                assert_eq!(light.mode, GpuiThemeMode::Light);
                seen.push(light.id.to_string());
            }
            if let Some(dark) = &card.dark {
                assert_eq!(dark.mode, GpuiThemeMode::Dark);
                seen.push(dark.id.to_string());
            }
            assert!(
                card.light.is_some() || card.dark.is_some(),
                "card {} must represent at least one theme",
                card.id
            );
        }

        let unique: HashSet<String> = seen.iter().cloned().collect();
        assert_eq!(
            seen.len(),
            unique.len(),
            "no theme may appear twice in the palette catalog"
        );
        assert_eq!(
            unique, expected,
            "palette catalog must cover every light and dark theme"
        );
        assert_eq!(catalog[0].id, "vibex");
        assert!(catalog[0].light.is_some() && catalog[0].dark.is_some());
        for &(slug, _, light_id, dark_id) in PAIRED_THEME_FAMILIES {
            let card = catalog
                .iter()
                .find(|card| card.id == slug)
                .unwrap_or_else(|| panic!("missing paired family card {slug}"));
            assert_eq!(
                card.light.as_deref().map(|def| def.id.as_ref()),
                Some(light_id)
            );
            assert_eq!(
                card.dark.as_deref().map(|def| def.id.as_ref()),
                Some(dark_id)
            );
        }
    }

    #[test]
    fn palette_columns_adapt_to_page_width() {
        assert_eq!(theme_palette_columns(820.0), 3);
        assert_eq!(theme_palette_columns(560.0), 3);
        assert_eq!(theme_palette_columns(480.0), 2);
        assert_eq!(theme_palette_columns(300.0), 1);
    }

    #[test]
    fn palette_visible_count_collapses_to_two_rows_until_expanded() {
        assert_eq!(theme_palette_visible_count(18, 3, false), 6);
        assert_eq!(theme_palette_visible_count(18, 2, false), 4);
        assert_eq!(theme_palette_visible_count(18, 1, false), 2);
        assert_eq!(theme_palette_visible_count(4, 3, false), 4);
        assert_eq!(theme_palette_visible_count(18, 3, true), 18);
        assert_eq!(theme_palette_visible_count(18, 2, true), 18);
    }

    #[test]
    fn installed_plugin_and_user_themes_pair_light_dark_and_lead_builtins() {
        use std::borrow::Cow;

        let builtin_light = themes_for(GpuiThemeMode::Light)
            .find(|d| d.id == "vibex-light")
            .unwrap();
        let builtin_dark = themes_for(GpuiThemeMode::Dark)
            .find(|d| d.id == "vibex-dark")
            .unwrap();

        let xmas_light = Arc::new(ThemeDefinition {
            id: Cow::Borrowed("christmas-theme--christmas-snow-light"),
            name: Cow::Borrowed("Christmas Snow Light"),
            mode: GpuiThemeMode::Light,
            tokens: Arc::clone(&builtin_light.tokens),
            highlight_json: builtin_light.highlight_json.clone(),
        });
        let xmas_dark = Arc::new(ThemeDefinition {
            id: Cow::Borrowed("christmas-theme--christmas-hearth-dark"),
            name: Cow::Borrowed("Christmas Hearth Dark"),
            mode: GpuiThemeMode::Dark,
            tokens: Arc::clone(&builtin_dark.tokens),
            highlight_json: builtin_dark.highlight_json.clone(),
        });
        let user_light = Arc::new(ThemeDefinition {
            id: Cow::Borrowed("ocean-breeze-light"),
            name: Cow::Borrowed("Ocean Breeze Light"),
            mode: GpuiThemeMode::Light,
            tokens: Arc::clone(&builtin_light.tokens),
            highlight_json: builtin_light.highlight_json.clone(),
        });
        let user_dark = Arc::new(ThemeDefinition {
            id: Cow::Borrowed("ocean-breeze-dark"),
            name: Cow::Borrowed("Ocean Breeze Dark"),
            mode: GpuiThemeMode::Dark,
            tokens: Arc::clone(&builtin_dark.tokens),
            highlight_json: builtin_dark.highlight_json.clone(),
        });

        let entries = vec![
            (Arc::clone(&builtin_light), ThemeOrigin::BuiltIn),
            (Arc::clone(&builtin_dark), ThemeOrigin::BuiltIn),
            (
                Arc::clone(&xmas_light),
                ThemeOrigin::Plugin {
                    plugin_id: "vibex-ai.christmas-theme".to_owned(),
                    plugin_slug: "christmas-theme".to_owned(),
                    version: "0.2.0".to_owned(),
                    theme_slug: "christmas-snow-light".to_owned(),
                },
            ),
            (
                Arc::clone(&xmas_dark),
                ThemeOrigin::Plugin {
                    plugin_id: "vibex-ai.christmas-theme".to_owned(),
                    plugin_slug: "christmas-theme".to_owned(),
                    version: "0.2.0".to_owned(),
                    theme_slug: "christmas-hearth-dark".to_owned(),
                },
            ),
            (Arc::clone(&user_light), ThemeOrigin::UserFile),
            (Arc::clone(&user_dark), ThemeOrigin::UserFile),
        ];

        let catalog = build_theme_palette_catalog(&entries);
        assert_eq!(catalog.len(), 3);

        // Installed plugin theme comes first, paired into one dual-swatch card.
        assert_eq!(catalog[0].name, "Christmas Theme");
        assert_eq!(
            catalog[0].light.as_deref().map(|d| d.id.as_ref()),
            Some(xmas_light.id.as_ref())
        );
        assert_eq!(
            catalog[0].dark.as_deref().map(|d| d.id.as_ref()),
            Some(xmas_dark.id.as_ref())
        );

        // Paired user-file theme comes next, ahead of built-ins.
        assert_eq!(catalog[1].name, "Ocean Breeze");
        assert_eq!(
            catalog[1].light.as_deref().map(|d| d.id.as_ref()),
            Some(user_light.id.as_ref())
        );
        assert_eq!(
            catalog[1].dark.as_deref().map(|d| d.id.as_ref()),
            Some(user_dark.id.as_ref())
        );

        // Built-in families follow afterwards.
        assert_eq!(catalog[2].id, "vibex");
        assert_eq!(
            catalog[2].light.as_deref().map(|d| d.id.as_ref()),
            Some(builtin_light.id.as_ref())
        );
        assert_eq!(
            catalog[2].dark.as_deref().map(|d| d.id.as_ref()),
            Some(builtin_dark.id.as_ref())
        );
    }
}
