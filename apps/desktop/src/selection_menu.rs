//! Floating selection action menu for conversation timelines.
//!
//! Appears above (or below, when near the top edge) a settled text selection
//! inside a session transcript and offers quick Copy, Quote, Translate, and
//! Side Chat actions. Enter and exit transitions animate opacity, vertical
//! travel, and subtle horizontal settle while honoring `reduce_motion`.

use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, BoxShadow, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Point, Size, StatefulInteractiveElement as _, Styled as _, Window,
    canvas, div, hsla, point, px,
};
use gpui_base::TextSelection;
use gpui_base::text::{CaretAffinity, TextViewState};
use gpui_component::ActiveTheme as _;
use gpui_component::StyledExt as _;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName};

use crate::locale;
use crate::motion::{self, CubicBezier};

/// Standard ease curve for floating selection menu enter transitions.
const MENU_ENTER_CURVE: CubicBezier = CubicBezier::new(0.2, 0.0, 0.0, 1.0);
/// Fast ease-out curve for floating selection menu exit transitions.
const MENU_EXIT_CURVE: CubicBezier = CubicBezier::new(0.0, 0.0, 0.58, 1.0);
/// Enter transition duration in milliseconds.
const MENU_ENTER_MS: u64 = 150;
/// Exit transition duration in milliseconds.
const MENU_EXIT_MS: u64 = 110;

/// Gap between the floating toolbar and the selected text line.
const MENU_SIDE_OFFSET: f32 = 8.0;
/// Padding from window edges when clamping horizontal placement.
const MENU_COLLISION_PADDING: f32 = 8.0;
/// Top clearance reserved for the window title bar.
const MENU_TOP_CLEARANCE: f32 = 46.0;
/// Vertical travel distance during enter and exit transitions.
const MENU_SLIDE_DISTANCE: f32 = 6.0;
/// Estimated toolbar height (26px buttons + 4px padding * 2 + 1px border * 2).
const MENU_ESTIMATED_HEIGHT: f32 = 36.0;
/// Default per-item width estimate used when exact labels are not provided.
const MENU_ESTIMATED_ITEM_WIDTH: f32 = 68.0;
/// Outer shell padding, border, item gaps, and group divider width allowance.
const MENU_ESTIMATED_CHROME_WIDTH: f32 = 22.0;

/// Which action button the user triggered from the floating selection menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMenuAction {
    Copy,
    Quote,
    Translate,
    SideChat,
}

/// Snapshot of a settled text selection inside a conversation timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionMenuSnapshot {
    /// Owning session id (main session or side-chat session).
    pub session_id: String,
    /// Markdown surface key in `markdown_text_states` (e.g. `markdown:<row_id>`).
    pub surface_key: String,
    /// Selected byte range in the surface's prepared Markdown source, when
    /// selection stays inside a single text surface.
    pub source_range: Option<Range<usize>>,
    /// Plain selected text.
    pub text: String,
    /// Markdown source behind the selection when available.
    pub markdown: Option<String>,
    /// Window-coordinate bounds of the first selected line (for anchoring).
    pub anchor_rect: Bounds<Pixels>,
    /// Whether this selection belongs to a side-chat session (hides the
    /// redundant Side Chat button inside the side chat itself).
    pub in_side_chat: bool,
    /// Whether Helper AI is configured and ready for translation.
    pub helper_ai_enabled: bool,
}

/// Resolved placement of the floating toolbar inside the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectionMenuPlacement {
    pub origin: Point<Pixels>,
    pub above: bool,
    pub estimated_width: f32,
}

/// Retained motion & visibility controller for the floating selection menu.
///
/// Tracks smooth enter and exit progress from wall-clock timestamps so
/// interrupting a fade reverses cleanly from the sampled value without
/// replaying from 0 on re-renders.
#[derive(Debug, Default)]
pub struct SelectionMenuController {
    active: Option<SelectionMenuSnapshot>,
    /// Last rendered snapshot retained while the exit animation finishes.
    rendered: Option<SelectionMenuSnapshot>,
    /// Selection text dismissed via Escape; suppresses reopening until the
    /// selection text changes.
    dismissed_text: Option<String>,
    /// Whether a left-button drag gesture is currently active.
    dragging: bool,
    /// Motion progress state (0.0 = hidden, 1.0 = visible).
    origin_progress: f32,
    target_progress: f32,
    transition_started: Option<Instant>,
    transition_duration: Duration,
}

impl SelectionMenuController {
    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }

    pub fn has_visual(&self) -> bool {
        self.active.is_some() || self.rendered.is_some()
    }

    pub fn active(&self) -> Option<&SelectionMenuSnapshot> {
        self.active.as_ref()
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn begin_drag(&mut self, reduced_motion: bool) {
        self.dragging = true;
        if self.active.is_some() {
            self.set_active(None, reduced_motion);
        }
    }

    pub fn end_drag(&mut self) {
        self.dragging = false;
    }

    /// Dismisses the menu for the current selection text (e.g. on Escape)
    /// without clearing the underlying selection.
    pub fn dismiss_current(&mut self, reduced_motion: bool) -> bool {
        let Some(active) = self.active.as_ref() else {
            return false;
        };
        self.dismissed_text = Some(active.text.clone());
        self.set_active(None, reduced_motion);
        true
    }

    /// Closes the menu immediately (playing exit animation unless reduced
    /// motion is active) and clears any Escape-dismissed memory.
    pub fn close(&mut self, reduced_motion: bool) {
        self.dismissed_text = None;
        self.set_active(None, reduced_motion);
    }

    /// Updates the menu with a newly settled selection snapshot.
    pub fn set_settled_selection(
        &mut self,
        snapshot: Option<SelectionMenuSnapshot>,
        reduced_motion: bool,
    ) {
        match snapshot {
            Some(snapshot) => {
                if self.dismissed_text.as_deref() == Some(snapshot.text.as_str()) {
                    return;
                }
                self.dismissed_text = None;
                self.set_active(Some(snapshot), reduced_motion);
            }
            None => {
                self.dismissed_text = None;
                self.set_active(None, reduced_motion);
            }
        }
    }

    /// Updates only the anchor rect and dynamic availability flags of an open
    /// menu (for example when the timeline scrolls) without restarting its
    /// entrance animation.
    pub fn refresh_anchor(&mut self, anchor_rect: Bounds<Pixels>, helper_ai_enabled: bool) {
        if let Some(active) = self.active.as_mut() {
            active.anchor_rect = anchor_rect;
            active.helper_ai_enabled = helper_ai_enabled;
            self.rendered = Some(active.clone());
        }
    }

    fn set_active(&mut self, next: Option<SelectionMenuSnapshot>, reduced_motion: bool) {
        let now = Instant::now();
        let current = self.sample_at(now);
        let want_open = next.is_some();
        let next_target = if want_open { 1.0 } else { 0.0 };

        if let Some(snapshot) = next {
            self.rendered = Some(snapshot.clone());
            self.active = Some(snapshot);
        } else {
            self.active = None;
        }

        if reduced_motion {
            self.origin_progress = next_target;
            self.target_progress = next_target;
            self.transition_started = None;
            self.transition_duration = Duration::ZERO;
            if !want_open {
                self.rendered = None;
            }
            return;
        }

        if (self.target_progress - next_target).abs() > f32::EPSILON {
            let base_ms = if want_open {
                MENU_ENTER_MS
            } else {
                MENU_EXIT_MS
            };
            let remaining_fraction = (next_target - current).abs().clamp(0.15, 1.0);
            let scaled_ms = (base_ms as f32 * remaining_fraction * motion::speed_scale())
                .round()
                .max(1.0) as u64;
            self.origin_progress = current;
            self.target_progress = next_target;
            self.transition_started = Some(now);
            self.transition_duration = Duration::from_millis(scaled_ms);
        }
    }

    /// Samples current visibility progress in `0.0..=1.0` at `now`.
    pub fn sample_at(&self, now: Instant) -> f32 {
        let Some(started) = self.transition_started else {
            return self.target_progress;
        };
        if self.transition_duration.is_zero() {
            return self.target_progress;
        }
        let elapsed = now.saturating_duration_since(started);
        if elapsed >= self.transition_duration {
            return self.target_progress;
        }
        let raw = (elapsed.as_secs_f32() / self.transition_duration.as_secs_f32()).clamp(0.0, 1.0);
        let curve = if self.target_progress > self.origin_progress {
            MENU_ENTER_CURVE
        } else {
            MENU_EXIT_CURVE
        };
        let eased = curve.eval(raw);
        self.origin_progress + (self.target_progress - self.origin_progress) * eased
    }

    /// Returns whether an enter or exit transition is still in flight, and
    /// prunes `rendered` once an exit completes.
    pub fn sample_and_advance(&mut self) -> Option<(SelectionMenuSnapshot, f32, bool)> {
        let now = Instant::now();
        let progress = self.sample_at(now);
        let animating = self.transition_started.is_some_and(|started| {
            !self.transition_duration.is_zero()
                && now.saturating_duration_since(started) < self.transition_duration
        });
        if !animating {
            self.origin_progress = self.target_progress;
            self.transition_started = None;
            if self.target_progress <= 0.0 {
                self.rendered = None;
                return None;
            }
        }
        let snapshot = self.rendered.clone()?;
        if progress <= 0.001 && self.active.is_none() {
            if !animating {
                self.rendered = None;
            }
            return None;
        }
        Some((snapshot, progress.clamp(0.0, 1.0), animating))
    }
}

/// Computes the window-coordinate bounding box of the first visual line inside
/// `source_range`, so multi-line selections anchor neatly over their first line.
pub fn first_line_selection_bounds(
    state: &TextViewState,
    source: &str,
    range: Range<usize>,
) -> Option<Bounds<Pixels>> {
    if range.start >= range.end || range.end > source.len() {
        return None;
    }
    let start = floor_char_boundary(source, range.start);
    let end = floor_char_boundary(source, range.end);
    if start >= end {
        return None;
    }

    let start_box = state.bounds_for_source_offset(start, CaretAffinity::Downstream)?;
    let end_box = state.bounds_for_source_offset(end, CaretAffinity::Upstream);

    let line_end_box = match end_box {
        Some(eb) if (f32::from(eb.origin.y) - f32::from(start_box.origin.y)).abs() <= 4.0 => eb,
        _ => find_first_line_end_box(state, source, start, end, start_box.origin.y)
            .unwrap_or(start_box),
    };

    let left = start_box.origin.x.min(line_end_box.origin.x);
    let top = start_box.origin.y.min(line_end_box.origin.y);
    let right = (start_box.origin.x + start_box.size.width)
        .max(line_end_box.origin.x + line_end_box.size.width);
    let bottom = (start_box.origin.y + start_box.size.height)
        .max(line_end_box.origin.y + line_end_box.size.height);

    let width = (right - left).max(px(12.0));
    let height = (bottom - top).max(px(14.0));
    Some(Bounds {
        origin: point(left, top),
        size: gpui::size(width, height),
    })
}

fn find_first_line_end_box(
    state: &TextViewState,
    source: &str,
    start: usize,
    end: usize,
    line_y: Pixels,
) -> Option<Bounds<Pixels>> {
    let slice = source.get(start..end)?;
    let mut offsets: Vec<usize> = slice.char_indices().map(|(i, _)| start + i).collect();
    offsets.push(end);
    if offsets.len() < 2 {
        return None;
    }

    let mut lo = 0usize;
    let mut hi = offsets.len() - 1;
    let mut best: Option<Bounds<Pixels>> = None;

    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let offset = offsets[mid];
        let affinity = if mid == 0 {
            CaretAffinity::Downstream
        } else {
            CaretAffinity::Upstream
        };
        if let Some(box_at) = state.bounds_for_source_offset(offset, affinity) {
            if (f32::from(box_at.origin.y) - f32::from(line_y)).abs() <= 4.0 {
                best = Some(box_at);
                lo = mid.saturating_add(1);
            } else if mid == 0 {
                break;
            } else {
                hi = mid - 1;
            }
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    best
}

pub fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Resolves the floating toolbar's position clamped within `viewport`.
pub fn resolve_selection_menu_placement(
    anchor_rect: Bounds<Pixels>,
    viewport: Size<Pixels>,
    item_count: usize,
) -> SelectionMenuPlacement {
    let estimated_width =
        MENU_ESTIMATED_CHROME_WIDTH + (item_count.max(1) as f32) * MENU_ESTIMATED_ITEM_WIDTH;
    resolve_selection_menu_placement_for_width(anchor_rect, viewport, estimated_width)
}

fn resolve_selection_menu_placement_for_width(
    anchor_rect: Bounds<Pixels>,
    viewport: Size<Pixels>,
    estimated_width: f32,
) -> SelectionMenuPlacement {
    let viewport_w = f32::from(viewport.width).max(estimated_width + MENU_COLLISION_PADDING * 2.0);
    let viewport_h = f32::from(viewport.height).max(MENU_ESTIMATED_HEIGHT + MENU_COLLISION_PADDING);

    let anchor_center_x = f32::from(anchor_rect.origin.x) + f32::from(anchor_rect.size.width) * 0.5;
    let desired_x = anchor_center_x - estimated_width * 0.5;
    let x = desired_x.clamp(
        MENU_COLLISION_PADDING,
        (viewport_w - estimated_width - MENU_COLLISION_PADDING).max(MENU_COLLISION_PADDING),
    );

    let above_y = f32::from(anchor_rect.origin.y) - MENU_ESTIMATED_HEIGHT - MENU_SIDE_OFFSET;
    let (y, above) = if above_y >= MENU_TOP_CLEARANCE {
        (above_y, true)
    } else {
        let below_y = f32::from(anchor_rect.origin.y + anchor_rect.size.height) + MENU_SIDE_OFFSET;
        (
            below_y.min((viewport_h - MENU_ESTIMATED_HEIGHT - MENU_COLLISION_PADDING).max(0.0)),
            false,
        )
    };

    SelectionMenuPlacement {
        origin: point(px(x), px(y)),
        above,
        estimated_width,
    }
}

/// Estimates rendered toolbar width from the active localized button labels so
/// centering over the first selected line stays accurate in both CJK and Latin
/// locales.
fn estimate_selection_menu_width(labels: &[&str]) -> f32 {
    const ICON_AND_PADDING_PX: f32 = 34.0;
    let items_width: f32 = labels
        .iter()
        .map(|label| {
            let text_width: f32 = label
                .chars()
                .map(|ch| if ch.is_ascii() { 6.6 } else { 12.2 })
                .sum();
            ICON_AND_PADDING_PX + text_width
        })
        .sum();
    let gaps = labels.len().saturating_sub(1) as f32 * 2.0;
    MENU_ESTIMATED_CHROME_WIDTH + items_width + gaps
}

/// Calibrated floating elevation shadow using GPUI's standard-deviation blur
/// scale (halved relative to CSS blur radii so elevation stays crisp rather
/// than hazy).
fn selection_menu_shadow(is_dark: bool, strength: f32) -> Vec<BoxShadow> {
    let alpha = strength.clamp(0.0, 1.0);
    let drop_ink = hsla(0.0, 0.0, 0.0, (if is_dark { 0.42 } else { 0.11 }) * alpha);
    let contact_ink = hsla(0.0, 0.0, 0.0, (if is_dark { 0.28 } else { 0.06 }) * alpha);
    vec![
        BoxShadow::new(px(0.0), px(8.0), drop_ink)
            .blur_radius(px(7.0))
            .spread_radius(px(-2.0)),
        BoxShadow::new(px(0.0), px(2.0), contact_ink)
            .blur_radius(px(2.5))
            .spread_radius(px(-1.0)),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectionMenuButtonTone {
    Ghost,
    Elevated,
}

/// Renders the floating selection action toolbar with enter/exit animation.
///
/// The toolbar registers its painted bounds with `TextSelection::register_touch_ui`
/// so clicking any action button preserves the active text selection through
/// the click dispatch.
pub fn render_selection_floating_menu(
    snapshot: &SelectionMenuSnapshot,
    progress: f32,
    viewport: Size<Pixels>,
    on_action: impl Fn(SelectionMenuAction, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let show_side_chat = !snapshot.in_side_chat;
    let copy_label = locale::text("Copy", "复制", "複製");
    let quote_label = locale::text("Quote", "引用", "引用");
    let translate_label = locale::text("Translate", "翻译", "翻譯");
    let side_chat_label = locale::text("Side Chat", "侧聊", "側聊");

    let mut visible_labels = vec![copy_label, quote_label, translate_label];
    if show_side_chat {
        visible_labels.push(side_chat_label);
    }
    let estimated_width = estimate_selection_menu_width(&visible_labels);
    let placement =
        resolve_selection_menu_placement_for_width(snapshot.anchor_rect, viewport, estimated_width);

    // Subtle vertical lift toward/away from the selected line + gentle
    // horizontal settle while preserving smooth wall-clock enter/exit motion.
    let travel = MENU_SLIDE_DISTANCE * (1.0 - progress);
    let slide_y = if placement.above { travel } else { -travel };
    let item_pad_x = 6.5 + 1.5 * progress;

    let theme = cx.theme();
    let is_dark = theme.is_dark();
    let show_shadow = theme.shadow;
    let surface_bg = theme.popover;
    let surface_fg = theme.popover_foreground;
    let surface_border = theme.border;
    let item_radius = theme.radius;
    let outer_radius = item_radius + px(4.0);
    let muted_fg = theme.muted_foreground;
    let hover_bg = theme.accent;
    let active_bg = theme.button_active;
    let elevated_bg = theme.secondary;
    let elevated_fg = theme.secondary_foreground;
    let elevated_hover_bg = theme.secondary_hover;

    let on_action = std::rc::Rc::new(on_action);
    let interactive = progress >= 0.35;

    let build_toolbar_button = {
        let on_action = on_action.clone();
        move |id: &'static str,
              icon: Icon,
              label: &'static str,
              action: SelectionMenuAction,
              tone: SelectionMenuButtonTone,
              enabled: bool,
              disabled_tooltip: Option<&'static str>| {
            let on_action = on_action.clone();
            let (fg, rest_icon_opacity) = if !enabled {
                (muted_fg.opacity(0.45), 0.72)
            } else {
                match tone {
                    SelectionMenuButtonTone::Ghost => (surface_fg, 0.72),
                    SelectionMenuButtonTone::Elevated => (elevated_fg, 0.88),
                }
            };

            let mut btn = div()
                .id(id)
                .group(id)
                .h(px(26.0))
                .px(px(item_pad_x))
                .rounded(item_radius)
                .flex()
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .text_xs()
                .font_medium()
                .whitespace_nowrap()
                .cursor_default()
                .text_color(fg)
                .when(
                    enabled && matches!(tone, SelectionMenuButtonTone::Elevated),
                    |this| {
                        this.ml(px(2.0))
                            .bg(elevated_bg)
                            .border_1()
                            .border_color(surface_border)
                    },
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                });

            if enabled && interactive {
                let btn_hover_bg = match tone {
                    SelectionMenuButtonTone::Ghost => hover_bg,
                    SelectionMenuButtonTone::Elevated => elevated_hover_bg,
                };
                btn = btn
                    .hover(move |style| style.bg(btn_hover_bg))
                    .active(move |style| style.bg(active_bg))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        on_action(action, window, cx);
                    });
            } else if let Some(tip) = disabled_tooltip {
                btn = btn.tooltip(move |window, cx| Tooltip::new(tip).build(window, cx));
            }

            let icon_holder = div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .opacity(rest_icon_opacity)
                .when(enabled && interactive, |this| {
                    this.group_hover(id, |style| style.opacity(1.0))
                })
                .child(icon.size(px(13.0)).text_color(fg));

            btn.child(icon_holder).child(label)
        }
    };

    let group_divider = || {
        div()
            .w(px(1.0))
            .h(px(14.0))
            .mx(px(2.0))
            .flex_none()
            .bg(surface_border)
    };

    let helper_disabled_tip = locale::text(
        "Enable Helper AI in Settings to translate",
        "请先在设置中开启辅助 AI 后使用翻译",
        "請先在設定中開啟輔助 AI 後使用翻譯",
    );

    let mut toolbar = div()
        .id("conversation-selection-floating-menu")
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .p(px(4.0))
        .gap(px(2.0))
        .rounded(outer_radius)
        .bg(surface_bg)
        .border_1()
        .border_color(surface_border)
        .when(show_shadow, |this| {
            this.shadow(selection_menu_shadow(is_dark, progress * progress))
        })
        .opacity(progress)
        .top(px(slide_y))
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        // Register painted toolbar bounds with TextSelection so pointer presses
        // inside the floating bar never clear the selection prematurely.
        .child(
            canvas(
                move |bounds, _, _| bounds,
                move |bounds, _, window, cx| {
                    TextSelection::register_touch_ui(bounds, window, cx);
                },
            )
            .absolute()
            .inset_0(),
        )
        .child(build_toolbar_button(
            "selection-menu-copy",
            Icon::new(IconName::Copy),
            copy_label,
            SelectionMenuAction::Copy,
            SelectionMenuButtonTone::Ghost,
            true,
            None,
        ))
        .child(build_toolbar_button(
            "selection-menu-quote",
            Icon::default().path("icons/vibex/corner-down-right.svg"),
            quote_label,
            SelectionMenuAction::Quote,
            SelectionMenuButtonTone::Ghost,
            true,
            None,
        ))
        .child(group_divider())
        .child(build_toolbar_button(
            "selection-menu-translate",
            Icon::default().path("icons/vibex/globe.svg"),
            translate_label,
            SelectionMenuAction::Translate,
            SelectionMenuButtonTone::Ghost,
            snapshot.helper_ai_enabled,
            (!snapshot.helper_ai_enabled).then_some(helper_disabled_tip),
        ));

    if show_side_chat {
        toolbar = toolbar.child(build_toolbar_button(
            "selection-menu-side-chat",
            Icon::default().path("icons/vibex/message-square.svg"),
            side_chat_label,
            SelectionMenuAction::SideChat,
            SelectionMenuButtonTone::Elevated,
            true,
            None,
        ));
    }

    div()
        .absolute()
        .left(placement.origin.x)
        .top(placement.origin.y)
        .child(toolbar)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot(text: &str) -> SelectionMenuSnapshot {
        SelectionMenuSnapshot {
            session_id: "session_1".to_string(),
            surface_key: "markdown:row_1".to_string(),
            source_range: Some(0..text.len()),
            text: text.to_string(),
            markdown: Some(text.to_string()),
            anchor_rect: Bounds {
                origin: point(px(300.0), px(200.0)),
                size: gpui::size(px(120.0), px(20.0)),
            },
            in_side_chat: false,
            helper_ai_enabled: true,
        }
    }

    #[test]
    fn placement_prefers_above_and_flips_below_near_title_bar() {
        let viewport = gpui::size(px(1200.0), px(800.0));
        let mid = Bounds {
            origin: point(px(400.0), px(220.0)),
            size: gpui::size(px(100.0), px(20.0)),
        };
        let above = resolve_selection_menu_placement(mid, viewport, 4);
        assert!(above.above);
        assert!(f32::from(above.origin.y) < 220.0);

        let near_top = Bounds {
            origin: point(px(400.0), px(52.0)),
            size: gpui::size(px(100.0), px(20.0)),
        };
        let below = resolve_selection_menu_placement(near_top, viewport, 4);
        assert!(!below.above);
        assert!(f32::from(below.origin.y) >= 72.0);
    }

    #[test]
    fn placement_clamps_within_horizontal_viewport_edges() {
        let viewport = gpui::size(px(800.0), px(600.0));
        let left_edge = Bounds {
            origin: point(px(4.0), px(240.0)),
            size: gpui::size(px(20.0), px(20.0)),
        };
        let placed_left = resolve_selection_menu_placement(left_edge, viewport, 4);
        assert!(f32::from(placed_left.origin.x) >= MENU_COLLISION_PADDING);

        let right_edge = Bounds {
            origin: point(px(780.0), px(240.0)),
            size: gpui::size(px(18.0), px(20.0)),
        };
        let placed_right = resolve_selection_menu_placement(right_edge, viewport, 4);
        assert!(
            f32::from(placed_right.origin.x) + placed_right.estimated_width
                <= 800.0 - MENU_COLLISION_PADDING + 0.5
        );
    }

    #[test]
    fn escape_dismissal_suppresses_reopen_until_selection_text_changes() {
        let mut controller = SelectionMenuController::default();
        controller.set_settled_selection(Some(sample_snapshot("hello world")), true);
        assert!(controller.is_open());

        assert!(controller.dismiss_current(true));
        assert!(!controller.is_open());

        // Same text stays dismissed.
        controller.set_settled_selection(Some(sample_snapshot("hello world")), true);
        assert!(!controller.is_open());

        // Different selection reopens cleanly.
        controller.set_settled_selection(Some(sample_snapshot("another phrase")), true);
        assert!(controller.is_open());
    }

    #[test]
    fn reduced_motion_snaps_enter_and_exit_immediately() {
        let mut controller = SelectionMenuController::default();
        controller.set_settled_selection(Some(sample_snapshot("alpha")), true);
        let (_, progress, animating) = controller.sample_and_advance().expect("open");
        assert_eq!(progress, 1.0);
        assert!(!animating);

        controller.close(true);
        assert!(controller.sample_and_advance().is_none());
    }

    #[test]
    fn estimated_width_adapts_to_localized_labels() {
        let zh = estimate_selection_menu_width(&["复制", "引用", "翻译", "侧聊"]);
        let en = estimate_selection_menu_width(&["Copy", "Quote", "Translate", "Side Chat"]);
        assert!(zh > 200.0 && zh < 300.0, "unexpected zh width: {zh}");
        assert!(
            en > zh,
            "English toolbar estimate should exceed concise CJK"
        );
    }

    #[test]
    fn animated_exit_retains_rendered_snapshot_while_fading_out() {
        let mut controller = SelectionMenuController::default();
        controller.set_settled_selection(Some(sample_snapshot("fade me")), false);
        assert!(controller.is_open());
        // Force enter to settled state before closing.
        controller.origin_progress = 1.0;
        controller.target_progress = 1.0;
        controller.transition_started = None;

        controller.close(false);
        assert!(!controller.is_open());
        let sample = controller.sample_and_advance();
        assert!(
            sample.is_some(),
            "closing menu should keep rendering while exit transition runs"
        );
    }
}
