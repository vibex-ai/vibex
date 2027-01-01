//! Shared Concentric Floating-Island Spatial Workbench primitives (`vibex-nsh-ui::workbench`).
//!
//! Extracted from `vibex-office-ui` so every cross-platform Native Shell (`nsh`)
//! file surface in Vibex (Office, Data Tables, Media, Mobile PDF, Rich Docs,
//! Archive/Font/Hex Inspector) shares one exact visual language, alignment
//! spine, zero-copy `PtrEqArc` bridge primitive, and compact-mode breakpoint.
//!
//! # Invariants
//! - `#![forbid(unsafe_code)]`, zero `gpui`, zero runtime dependencies.
//! - All surfaces, rims, sub-wells, and accent pills derive strictly from
//!   [`NshTheme`] across all 36 light and dark themes.
//! - Zero trailing ellipses (`…`) on any command label or tooltip.

use std::ops::Deref;
use std::sync::Arc;

use nsh_base::button;
use nsh_core::prelude::*;

use crate::{
    controls::{icon_btn, tonal_tooltip},
    icons,
    locale::NshLocale,
    theme::{NshTheme, NshThemePalette, mix_hsla, with_alpha},
};

/// Standard 3-zone spatial workbench top bar height.
pub const WORKBENCH_TOOLBAR_H: f32 = 40.0;
/// Secondary bar height (formula bar, filter strip, SQL runner bar).
pub const WORKBENCH_SUBHEADER_H: f32 = 30.0;
/// Compact status strip height when docked.
pub const WORKBENCH_STATUS_BAR_H: f32 = 26.0;
/// Shared alignment inset for floating islands and bottom capsules.
pub const FLOATING_EDGE_INSET: f32 = 12.0;
/// Bottom scroll clearance so content clears the bottom floating capsules.
pub const FLOATING_BOTTOM_CLEARANCE: f32 = 68.0;
/// Standard Left Structural Island width (desktop expanded).
pub const LEFT_ISLAND_W: f32 = 204.0;
/// Standard Right Review / Inspector Island width (desktop expanded).
pub const RIGHT_ISLAND_W: f32 = 292.0;
/// Width below which spatial surfaces automatically enter `compact_mode`.
pub const COMPACT_BREAKPOINT: f32 = 860.0;

/// Pointer-equality `Arc<T>` wrapper so [`crate::NshBridge::push_snapshot_if_changed`]
/// compares multi-megabyte rendered PNGs, viewports, outlines, and archive trees
/// in O(1) without deep byte scanning.
#[derive(Debug)]
pub struct PtrEqArc<T: ?Sized>(pub Arc<T>);

impl<T: ?Sized> PtrEqArc<T> {
    pub fn from_arc(inner: Arc<T>) -> Self {
        Self(inner)
    }
}

impl<T> PtrEqArc<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(value))
    }
}

impl<T: ?Sized> Clone for PtrEqArc<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: ?Sized> PartialEq for PtrEqArc<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T: ?Sized> Eq for PtrEqArc<T> {}

impl<T: ?Sized> Deref for PtrEqArc<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Shared spatial floating-island tokens derived strictly from [`NshTheme`].
#[derive(Clone, Copy)]
pub struct SpatialWorkbenchTheme {
    pub base: NshTheme,
    /// Full-bleed recessed spatial canvas ground behind pages, grids, media, and floating islands.
    pub stage_well_bg: Hsla,
    /// Elevated rounded floating island surface (Left Card, Right Inspector/Review Card, Bottom Pods).
    pub island_bg: Hsla,
    /// Specular hairline rim separating floating islands cleanly from light and dark grounds.
    pub island_rim: Hsla,
    /// Concentric inner sub-well surface inside mode capsules and floating tool pods.
    pub sub_well_bg: Hsla,
    /// Subtle accent fill for AI co-authoring / grounding triggers inside floating pods.
    pub ai_pill_bg: Hsla,
    pub ai_pill_border: Hsla,
    /// Selection border and translucent wash for active elements, rows, or annotations.
    pub selection_border: Hsla,
    pub selection_wash: Hsla,
}

impl SpatialWorkbenchTheme {
    pub fn from_theme(base: NshTheme) -> Self {
        let stage_well_bg = if base.dark {
            mix_hsla(base.canvas_bg, base.fg, 0.03)
        } else {
            mix_hsla(base.canvas_bg, base.fg, 0.04)
        };
        let island_bg = if base.dark {
            mix_hsla(base.card_surface, base.fg, 0.025)
        } else {
            base.card_surface
        };
        let island_rim = if base.dark {
            with_alpha(base.fg, 0.15)
        } else {
            with_alpha(base.fg, 0.12)
        };
        let sub_well_bg = if base.dark {
            mix_hsla(base.canvas_bg, base.fg, 0.055)
        } else {
            mix_hsla(base.canvas_bg, base.fg, 0.05)
        };
        let ai_pill_bg = with_alpha(base.primary, if base.dark { 0.20 } else { 0.13 });
        let ai_pill_border = with_alpha(base.primary, if base.dark { 0.42 } else { 0.32 });
        let selection_wash = with_alpha(base.primary, if base.dark { 0.18 } else { 0.12 });

        Self {
            base,
            stage_well_bg,
            island_bg,
            island_rim,
            sub_well_bg,
            ai_pill_bg,
            ai_pill_border,
            selection_border: base.primary,
            selection_wash,
        }
    }

    pub fn from_palette_or_mode(palette: Option<NshThemePalette>, dark_mode: bool) -> Self {
        let base = match palette {
            Some(p) => NshTheme::from_palette(p),
            None => NshTheme::for_mode(dark_mode),
        };
        Self::from_theme(base)
    }
}

/// 40 px 3-zone spatial header bar shared across all file workbenches.
pub fn spatial_top_bar(
    left: impl IntoElement,
    center: impl IntoElement,
    right: impl IntoElement,
    theme: SpatialWorkbenchTheme,
) -> AnyElement {
    let base = theme.base;
    view()
        .w_full()
        .h(px(WORKBENCH_TOOLBAR_H))
        .px(px(12.0))
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .bg(base.canvas_bg)
        .border_b_1()
        .border_color(base.divider_border)
        .child(left)
        .child(center)
        .child(right)
        .into_element()
}

/// Elevated rounded capsule container (`36 px` height, `13 px` outer radius) for
/// bottom floating tool pods, sheet switchers, and zoom controls.
pub fn floating_pod_shell(theme: SpatialWorkbenchTheme) -> nsh_core::element::View {
    view()
        .h(px(36.0))
        .p(px(4.0))
        .rounded(px(13.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .flex_row()
        .items_center()
        .gap(px(5.0))
}

/// Concentric recessed sub-well (`28 px` height, `9 px` radius) sitting inside
/// [`floating_pod_shell`] (`13 - 4 = 9 px` concentric corner radius).
pub fn sub_well(theme: SpatialWorkbenchTheme) -> nsh_core::element::View {
    view()
        .h(px(28.0))
        .p(px(2.0))
        .rounded(px(9.0))
        .bg(theme.sub_well_bg)
        .flex_row()
        .items_center()
        .gap(px(2.0))
}

/// Floating 3-slot bottom dock container (`left` / `center` / `right`) with
/// pointer passthrough (`BoxNone`) so empty dock gaps never block stage scrolling.
pub fn bottom_floating_dock_frame(
    left: impl IntoElement,
    center: impl IntoElement,
    right: impl IntoElement,
) -> AnyElement {
    view()
        .absolute()
        .left(px(FLOATING_EDGE_INSET + 2.0))
        .right(px(FLOATING_EDGE_INSET + 2.0))
        .bottom(px(FLOATING_EDGE_INSET))
        .pointer_events(PointerEvents::BoxNone)
        .flex_row()
        .items_end()
        .justify_between()
        .gap(px(10.0))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .pointer_events(PointerEvents::BoxNone)
                .flex_row()
                .justify_start()
                .child(left),
        )
        .child(center)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .pointer_events(PointerEvents::BoxNone)
                .flex_row()
                .justify_end()
                .child(right),
        )
        .into_element()
}

/// Floating side card frame (`Left Structural Island` or `Right Review/Inspector Island`).
pub fn floating_island_frame(
    align_left: bool,
    width_px: f32,
    title: impl Into<String>,
    body: impl IntoElement,
    theme: SpatialWorkbenchTheme,
    on_close: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    let frame = view()
        .absolute()
        .top(px(FLOATING_EDGE_INSET))
        .bottom(px(FLOATING_BOTTOM_CLEARANCE - 4.0))
        .w(px(width_px))
        .rounded(px(14.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .overflow_hidden()
        .flex_col();
    let frame = if align_left {
        frame.left(px(FLOATING_EDGE_INSET))
    } else {
        frame.right(px(FLOATING_EDGE_INSET))
    };
    frame
        .child(
            view()
                .w_full()
                .h(px(34.0))
                .pl(px(12.0))
                .pr(px(6.0))
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(base.divider_border)
                .child(
                    text(title.into())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(base.fg_secondary)
                        .truncate(),
                )
                .child(icon_btn(
                    icons::x_mark(),
                    22.0,
                    12.0,
                    base.fg_muted,
                    false,
                    base,
                    on_close,
                )),
        )
        .child(scroll().flex_1().w_full().child(body))
        .into_element()
}

/// Compact `24 × 24 px` icon button inside a [`sub_well`].
pub fn pod_icon_btn(
    icon: nsh_core::element::ImageSrc,
    active: bool,
    disabled: bool,
    theme: SpatialWorkbenchTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    let bg = if active {
        theme.island_bg
    } else {
        rgba(0x00000000).into()
    };
    let fg = if disabled {
        with_alpha(base.fg_muted, 0.42)
    } else if active {
        base.primary
    } else {
        base.fg_secondary
    };
    button()
        .disabled(disabled)
        .on_press(on_press)
        .size(px(24.0))
        .rounded(px(7.0))
        .bg(bg)
        .hover(move |s| {
            if disabled || active {
                s
            } else {
                s.bg(base.surface_hover)
            }
        })
        .flex_row()
        .items_center()
        .justify_center()
        .child(svg(icon).size(px(13.0)).flex_shrink_0().text_color(fg))
        .into_element()
}

/// [`pod_icon_btn`] wrapped with a themed tonal tooltip.
pub fn pod_icon_btn_with_tip(
    icon: nsh_core::element::ImageSrc,
    tip: &'static str,
    active: bool,
    disabled: bool,
    theme: SpatialWorkbenchTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    view()
        .tooltip(tonal_tooltip(tip, theme.base))
        .child(pod_icon_btn(icon, active, disabled, theme, on_press))
        .into_element()
}

/// Compact labeled pill button (`24 px` height) inside a [`sub_well`].
pub fn pod_text_btn(
    label: impl Into<String>,
    icon: Option<nsh_core::element::ImageSrc>,
    active: bool,
    disabled: bool,
    theme: SpatialWorkbenchTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    let bg = if active {
        theme.island_bg
    } else {
        rgba(0x00000000).into()
    };
    let fg = if disabled {
        with_alpha(base.fg_muted, 0.42)
    } else if active {
        base.fg
    } else {
        base.fg_secondary
    };
    let mut btn = button()
        .disabled(disabled)
        .on_press(on_press)
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(7.0))
        .bg(bg)
        .hover(move |s| {
            if disabled || active {
                s
            } else {
                s.bg(base.surface_hover)
            }
        })
        .flex_row()
        .items_center()
        .gap(px(4.5));

    if let Some(ic) = icon {
        btn = btn.child(
            svg(ic)
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(if active { base.primary } else { fg }),
        );
    }

    btn.child(
        text(label.into())
            .text_size(px(11.5))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(fg),
    )
    .into_element()
}

/// Monogram formatting button (`B`, `I`, `U`, `S`) inside a [`sub_well`].
#[allow(clippy::too_many_arguments)]
pub fn pod_monogram_btn(
    glyph: &'static str,
    bold_glyph: bool,
    italic_glyph: bool,
    underline_glyph: bool,
    active: bool,
    disabled: bool,
    theme: SpatialWorkbenchTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    let bg = if active {
        theme.selection_wash
    } else {
        rgba(0x00000000).into()
    };
    let fg = if disabled {
        with_alpha(base.fg_muted, 0.42)
    } else if active {
        base.primary
    } else {
        base.fg_secondary
    };
    let mut label = text(glyph).text_size(px(12.0)).text_color(fg);
    if bold_glyph || active {
        label = label.font_weight(FontWeight::BOLD);
    }
    if italic_glyph {
        label = label.italic();
    }
    if underline_glyph {
        label = label.underline();
    }
    button()
        .disabled(disabled)
        .on_press(on_press)
        .size(px(24.0))
        .rounded(px(7.0))
        .bg(bg)
        .hover(move |s| {
            if disabled || active {
                s
            } else {
                s.bg(base.surface_hover)
            }
        })
        .flex_row()
        .items_center()
        .justify_center()
        .child(label)
        .into_element()
}

/// Trailing tonal-accent AI trigger pill inside a floating bottom pod.
pub fn ai_pod_button(
    label: impl Into<String>,
    active: bool,
    theme: SpatialWorkbenchTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    button()
        .on_press(on_press)
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(9.0))
        .bg(if active {
            base.primary
        } else {
            theme.ai_pill_bg
        })
        .border_1()
        .border_color(if active {
            base.primary
        } else {
            theme.ai_pill_border
        })
        .hover(move |s| {
            if active {
                s
            } else {
                s.bg(theme.selection_wash)
            }
        })
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            svg(icons::sparkles())
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(if active {
                    base.primary_fg
                } else {
                    base.primary
                }),
        )
        .child(
            text(label.into())
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if active {
                    base.primary_fg
                } else {
                    base.primary
                }),
        )
        .into_element()
}

/// Reusable floating popover menu shell mounted above a dock pod or toolbar trigger.
pub fn popover_card_shell(width: f32, theme: SpatialWorkbenchTheme) -> nsh_core::element::View {
    view()
        .w(px(width))
        .p(px(6.0))
        .rounded(px(12.0))
        .bg(theme.island_bg)
        .border_1()
        .border_color(theme.island_rim)
        .shadow_lg()
        .flex_col()
        .gap(px(2.0))
}

/// Standard menu row inside [`popover_card_shell`].
pub fn popover_item_btn(
    label: impl Into<String>,
    theme: SpatialWorkbenchTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let base = theme.base;
    button()
        .on_press(on_press)
        .w_full()
        .h(px(28.0))
        .px(px(9.0))
        .rounded(px(7.0))
        .hover(move |s| s.bg(base.surface_hover))
        .flex_row()
        .items_center()
        .child(
            text(label.into())
                .text_size(px(12.0))
                .text_color(base.fg)
                .truncate(),
        )
        .into_element()
}

/// Standardized zoom stepper sub-well (`[ − 100% + ]`) used by Office, PDF,
/// Diagram, Image, and Data Table floating docks.
#[allow(clippy::too_many_arguments)]
pub fn zoom_stepper_well(
    zoom_percent: u16,
    min_zoom: u16,
    max_zoom: u16,
    locale: NshLocale,
    theme: SpatialWorkbenchTheme,
    on_zoom_out: impl Fn() + 'static,
    on_reset: impl Fn() + 'static,
    on_zoom_in: impl Fn() + 'static,
) -> nsh_core::element::View {
    let base = theme.base;
    sub_well(theme)
        .child(pod_icon_btn_with_tip(
            icons::minus(),
            locale.tr(
                "Zoom out (Ctrl/Cmd + Wheel)",
                "缩小 (Ctrl/Cmd + 滚轮)",
                "縮小 (Ctrl/Cmd + 滾輪)",
            ),
            false,
            zoom_percent <= min_zoom,
            theme,
            on_zoom_out,
        ))
        .child(
            view()
                .tooltip(tonal_tooltip(
                    locale.tr(
                        "Reset zoom to 100% (Cmd/Ctrl+0)",
                        "重置为 100% (Cmd/Ctrl+0)",
                        "重設為 100% (Cmd/Ctrl+0)",
                    ),
                    base,
                ))
                .child(
                    button()
                        .on_press(on_reset)
                        .h(px(24.0))
                        .px(px(6.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(base.surface_hover))
                        .flex_row()
                        .items_center()
                        .child(
                            text(format!("{zoom_percent}%"))
                                .text_size(px(11.0))
                                .tabular_nums()
                                .font_family(SharedString::from("monospace"))
                                .text_color(base.fg_secondary),
                        ),
                ),
        )
        .child(pod_icon_btn_with_tip(
            icons::plus(),
            locale.tr(
                "Zoom in (Ctrl/Cmd + Wheel)",
                "放大 (Ctrl/Cmd + 滚轮)",
                "放大 (Ctrl/Cmd + 滾輪)",
            ),
            false,
            zoom_percent >= max_zoom,
            theme,
            on_zoom_in,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ptr_eq_arc_compares_by_pointer_identity_in_o1() {
        let a = PtrEqArc::new(vec![1u8, 2, 3, 4]);
        let a_clone = a.clone();
        let b = PtrEqArc::new(vec![1u8, 2, 3, 4]);
        assert_eq!(a, a_clone);
        assert_ne!(a, b);
        assert_eq!(a.len(), 4);
    }

    #[test]
    fn spatial_workbench_theme_separates_stage_well_and_islands() {
        for dark in [false, true] {
            let theme = SpatialWorkbenchTheme::from_palette_or_mode(None, dark);
            assert!(theme.island_rim.a > 0.08 && theme.island_rim.a <= 0.20);
            assert!(theme.ai_pill_bg.a > 0.08);
            assert!(theme.ai_pill_border.a > theme.ai_pill_bg.a);
            assert_ne!(theme.stage_well_bg, theme.island_bg);
        }
    }
}
