//! Navigation, segmented controls, underline tab bars, rail items, and
//! breadcrumb headers.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nsh_base::button;
use nsh_core::{
    element::{ElementRef, ImageSrc},
    geometry::Points,
    prelude::*,
};

use crate::{
    controls::next_control_key,
    icons,
    motion::segmented_thumb_motion_spec,
    theme::{NshTheme, with_alpha},
};

const SEGMENT_SLIDE_WINDOW: Duration = Duration::from_millis(500);

#[derive(Clone)]
struct PendingSegmentSlide {
    key: Arc<str>,
    to_idx: usize,
    delta_x: f32,
    scale_x: f32,
    at: Instant,
}

thread_local! {
    static LAST_SEGMENT_SLIDE: RefCell<Option<PendingSegmentSlide>> = const { RefCell::new(None) };
}

/// Clears any pending segmented-control slide transition (e.g. when switching
/// between top-level pages).
pub fn clear_pending_segment_slide() {
    LAST_SEGMENT_SLIDE.with(|slot| *slot.borrow_mut() = None);
}

fn record_segment_slide(key: Arc<str>, to_idx: usize, delta_x: f32, scale_x: f32) {
    LAST_SEGMENT_SLIDE.with(|slot| {
        *slot.borrow_mut() = Some(PendingSegmentSlide {
            key,
            to_idx,
            delta_x,
            scale_x,
            at: Instant::now(),
        });
    });
}

fn take_segment_slide(key: &str, active_idx: usize) -> Option<(f32, f32)> {
    LAST_SEGMENT_SLIDE.with(|slot| {
        let mut guard = slot.borrow_mut();
        let pending = guard.as_ref()?;
        if pending.at.elapsed() > SEGMENT_SLIDE_WINDOW {
            *guard = None;
            return None;
        }
        if pending.key.as_ref() == key && pending.to_idx == active_idx {
            let delta = (pending.delta_x, pending.scale_x);
            *guard = None;
            return Some(delta);
        }
        None
    })
}

/// Computes a deterministic fingerprint from a sequence of segment labels so
/// controls without an explicit page render scope can still correlate their
/// sliding thumb across `dynamic(...)` rebuilds.
pub fn segment_labels_fingerprint<'a>(labels: impl IntoIterator<Item = &'a str>) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut count: usize = 0;
    for label in labels {
        count += 1;
        for byte in label.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{count}:{hash:016x}")
}

fn compute_segment_slide_delta(old: (f32, f32), new: (f32, f32)) -> Option<(f32, f32)> {
    let (ox, ow) = old;
    let (nx, nw) = new;
    if ow <= 0.5 || nw <= 0.5 {
        return None;
    }
    let delta_x = (ox + ow * 0.5) - (nx + nw * 0.5);
    let scale_x = (ow / nw).clamp(0.25, 4.0);
    if delta_x.abs() <= 0.5 && (scale_x - 1.0).abs() <= 0.005 {
        return None;
    }
    Some((delta_x, scale_x))
}

type SegmentRects = Rc<RefCell<Vec<Option<(f32, f32)>>>>;

/// Tracks per-segment layout frames and builds a spring-animated sliding thumb
/// indicator behind segmented control labels using `nsh-core`'s `View::follow`
/// and `MotionSpec::spring`.
pub struct SegmentedSlideState {
    key: Arc<str>,
    count: usize,
    active_idx: usize,
    active_ref: ElementRef,
    rects: SegmentRects,
    entering: Option<(f32, f32)>,
}

impl SegmentedSlideState {
    pub fn new(key: impl Into<Arc<str>>, count: usize, active_index: usize) -> Self {
        let key: Arc<str> = key.into();
        let active_idx = active_index.min(count.saturating_sub(1));
        let entering = take_segment_slide(&key, active_idx);
        Self {
            key,
            count,
            active_idx,
            active_ref: element_ref(),
            rects: Rc::new(RefCell::new(vec![None; count])),
            entering,
        }
    }

    pub fn active_idx(&self) -> usize {
        self.active_idx
    }

    pub fn active_ref(&self) -> ElementRef {
        self.active_ref
    }

    /// Returns a layout callback that records segment `idx`'s `(origin_x, width)`
    /// inside its parent container.
    pub fn layout_recorder(&self, idx: usize) -> impl Fn(&Bounds<Points>) + 'static {
        let rects = self.rects.clone();
        move |bounds: &Bounds<Points>| {
            if let Some(slot) = rects.borrow_mut().get_mut(idx) {
                *slot = Some((bounds.origin.x.0, bounds.size.width.0));
            }
        }
    }

    /// Returns a press callback that captures the `(active -> target)` geometry
    /// delta immediately before `on_select` triggers a reactive rebuild.
    pub fn press_recorder(&self, target_idx: usize) -> impl Fn() + 'static {
        let key = self.key.clone();
        let active_idx = self.active_idx;
        let rects = self.rects.clone();
        move || {
            if target_idx == active_idx {
                return;
            }
            let rects = rects.borrow();
            let Some(Some(old)) = rects.get(active_idx) else {
                return;
            };
            let Some(Some(new)) = rects.get(target_idx) else {
                return;
            };
            if let Some((delta_x, scale_x)) = compute_segment_slide_delta(*old, *new) {
                record_segment_slide(key.clone(), target_idx, delta_x, scale_x);
            }
        }
    }

    /// Builds the absolutely positioned sliding thumb behind the segment labels.
    /// Returns `None` when the control has zero segments.
    pub fn indicator(
        &self,
        inset_px: f32,
        height_px: f32,
        radius_px: f32,
        bg: Hsla,
    ) -> Option<View> {
        if self.count == 0 {
            return None;
        }
        let mut thumb = view()
            .absolute()
            .top(px(inset_px))
            .h(px(height_px))
            .rounded(px(radius_px))
            .bg(bg)
            .pointer_events(PointerEvents::None)
            .accessibility_elements_hidden(true)
            .follow(Some(self.active_ref));

        if let Some((delta_x, scale_x)) = self.entering
            && !reduce_motion()
        {
            let slide_motion = motion().entering(segmented_thumb_motion_spec(delta_x, scale_x));
            thumb = thumb.bind_motion(&slide_motion);
        }
        Some(thumb)
    }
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

    pub fn with_icon(label: impl Into<String>, icon: ImageSrc) -> Self {
        Self {
            label: label.into(),
            icon: Some(icon),
        }
    }
}

/// Borderless recessed segmented control with spring-animated sliding active tile.
#[allow(clippy::too_many_arguments)]
pub fn segmented_control(
    items: Vec<SegmentItem>,
    active_index: usize,
    on_card: bool,
    height_px: f32,
    disabled: bool,
    theme: NshTheme,
    on_select: impl Fn(usize) + 'static,
) -> AnyElement {
    let on_select = Arc::new(on_select);
    let inner_h = (height_px - 4.0).max(18.0);
    let count = items.len();
    let fingerprint = segment_labels_fingerprint(items.iter().map(|item| item.label.as_str()));
    let slide =
        SegmentedSlideState::new(next_control_key("seg", &fingerprint), count, active_index);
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

/// Tab descriptor for [`underline_tabs`] (used for Provider, Route Group, and
/// Model Gateway sub-tab strips).
pub struct UnderlineTabItem {
    pub label: String,
    pub icon: Option<ImageSrc>,
    pub badge: Option<String>,
}

impl UnderlineTabItem {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            badge: None,
        }
    }

    pub fn with_badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    pub fn with_icon(mut self, icon: ImageSrc) -> Self {
        self.icon = Some(icon);
        self
    }
}

/// Borderless tonal tab strip with a pill-shaped bottom accent indicator bar
/// (zero 1px hairline borders).
pub fn underline_tabs(
    items: Vec<UnderlineTabItem>,
    active_index: usize,
    theme: NshTheme,
    on_select: impl Fn(usize) + 'static,
) -> AnyElement {
    let on_select = Arc::new(on_select);
    let hover_bg = theme.surface_hover;
    let mut strip = view()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap(px(4.0))
        .w_full();

    for (idx, item) in items.into_iter().enumerate() {
        let selected = idx == active_index;
        let cb = on_select.clone();
        let fg = if selected { theme.fg } else { theme.fg_muted };
        let indicator_bg = if selected {
            theme.primary
        } else {
            rgba(0x00000000).into()
        };

        let mut content = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .h(px(30.0));

        if let Some(ic) = item.icon {
            content = content.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
        }
        content = content.child(
            text(item.label)
                .text_size(px(12.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(fg)
                .truncate(),
        );
        if let Some(badge) = item.badge {
            content = content.child(
                view()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(if selected {
                        with_alpha(theme.primary, if theme.dark { 0.22 } else { 0.14 })
                    } else {
                        theme.segmented_track(false)
                    })
                    .child(
                        text(badge)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(if selected {
                                theme.primary
                            } else {
                                theme.fg_muted
                            }),
                    ),
            );
        }

        let tab_btn = button()
            .on_press(move || cb(idx))
            .flex_col()
            .items_center()
            .rounded(px(7.0))
            .flex_shrink_0()
            .transition_colors()
            .duration(110.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .child(content)
            .child(
                view()
                    .w(px(24.0))
                    .h(px(2.5))
                    .rounded_full()
                    .bg(indicator_bg),
            );

        strip = strip.child(tab_btn);
    }

    strip.into_element()
}

/// Engineering-style workbench underline tab bar for switching primary section
/// views (such as `Installed (N)` | `Browse Catalog`).
///
/// Inline-sized so it pairs cleanly with compact search and filter controls on
/// the right edge of a workbench toolbar, with a crisp 2px active bottom
/// indicator bar and optional tabular count badge.
pub fn workbench_underline_tabs(
    items: Vec<UnderlineTabItem>,
    active_index: usize,
    theme: NshTheme,
    on_select: impl Fn(usize) + 'static,
) -> AnyElement {
    let on_select = Arc::new(on_select);
    let hover_bg = with_alpha(theme.fg, if theme.dark { 0.05 } else { 0.04 });
    let mut strip = view().flex_row().items_end().gap(px(4.0)).flex_shrink_0();

    for (idx, item) in items.into_iter().enumerate() {
        let selected = idx == active_index;
        let cb = on_select.clone();
        let fg = if selected { theme.fg } else { theme.fg_muted };
        let indicator_bg = if selected {
            theme.primary
        } else {
            rgba(0x00000000).into()
        };

        let mut label_row = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .h(px(32.0));

        if let Some(ic) = item.icon {
            label_row = label_row.child(svg(ic).size(px(14.0)).flex_shrink_0().text_color(fg));
        }

        label_row = label_row.child(
            text(item.label)
                .text_size(px(13.0))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(fg)
                .truncate(),
        );

        if let Some(badge) = item.badge {
            label_row = label_row.child(
                view()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(if selected {
                        with_alpha(theme.primary, if theme.dark { 0.18 } else { 0.12 })
                    } else {
                        theme.tile_surface
                    })
                    .border_1()
                    .border_color(if selected {
                        with_alpha(theme.primary, 0.28)
                    } else {
                        theme.tile_border
                    })
                    .child(
                        text(badge)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(if selected {
                                theme.primary
                            } else {
                                theme.fg_muted
                            }),
                    ),
            );
        }

        let tab_btn = button()
            .on_press(move || cb(idx))
            .flex_col()
            .items_stretch()
            .rounded_t(px(7.0))
            .flex_shrink_0()
            .transition_colors()
            .duration(110.0)
            .ease_out()
            .hover(move |s| s.bg(hover_bg))
            .child(label_row)
            .child(
                view()
                    .w_full()
                    .px(px(8.0))
                    .child(view().w_full().h(px(2.0)).rounded_full().bg(indicator_bg)),
            );

        strip = strip.child(tab_btn);
    }

    strip.into_element()
}

/// Sidebar / navigation rail row supporting both wide labeled mode and compact
/// collapsed icon-only mode (`compact = true`).
#[allow(clippy::too_many_arguments)]
pub fn nav_rail_item(
    icon: ImageSrc,
    label: impl Into<String>,
    active: bool,
    compact: bool,
    count_badge: Option<String>,
    status_dot: Option<Hsla>,
    theme: NshTheme,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    let bg = if active {
        theme.surface_active
    } else {
        rgba(0x00000000).into()
    };
    let hover = if active {
        theme.surface_active
    } else {
        theme.surface_hover
    };
    let fg = if active { theme.fg } else { theme.fg_secondary };
    let icon_fg = if active {
        theme.primary
    } else {
        theme.fg_muted
    };

    if compact {
        let mut item = button()
            .on_press(on_press)
            .relative()
            .size(px(34.0))
            .rounded(px(8.0))
            .bg(bg)
            .flex_row()
            .items_center()
            .justify_center()
            .transition_colors()
            .duration(110.0)
            .ease_out()
            .hover(move |s| s.bg(hover))
            .child(svg(icon).size(px(16.0)).flex_shrink_0().text_color(icon_fg));

        if let Some(dot) = status_dot {
            item = item.child(
                view()
                    .absolute()
                    .top(px(5.0))
                    .right(px(5.0))
                    .size(px(6.0))
                    .rounded_full()
                    .bg(dot),
            );
        }

        return item.into_element();
    }

    let mut row = button()
        .on_press(on_press)
        .w_full()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(bg)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .transition_colors()
        .duration(110.0)
        .ease_out()
        .hover(move |s| s.bg(hover))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w(px(0.0))
                .flex_1()
                .child(svg(icon).size(px(14.0)).flex_shrink_0().text_color(icon_fg))
                .child(
                    text(label.into())
                        .text_size(px(12.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(fg)
                        .truncate(),
                ),
        );

    if status_dot.is_some() || count_badge.is_some() {
        let mut trailing = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .flex_shrink_0();
        if let Some(dot) = status_dot {
            trailing = trailing.child(view().size(px(6.0)).rounded_full().bg(dot));
        }
        if let Some(count) = count_badge {
            trailing = trailing.child(
                view()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded_full()
                    .bg(theme.segmented_track(false))
                    .child(
                        text(count)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .tabular_nums()
                            .text_color(theme.fg_muted),
                    ),
            );
        }
        row = row.child(trailing);
    }

    row.into_element()
}

/// Top breadcrumb header for nested workbench detail views (e.g.
/// `Providers > DeepSeek > Models`).
pub fn breadcrumb_header(
    segments: Vec<String>,
    trailing: Option<AnyElement>,
    theme: NshTheme,
    on_navigate: impl Fn(usize) + 'static,
) -> AnyElement {
    let on_navigate = Arc::new(on_navigate);
    let hover = theme.surface_hover;
    let total = segments.len();

    let mut trail = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .min_w(px(0.0))
        .flex_1();

    for (idx, seg) in segments.into_iter().enumerate() {
        let is_last = idx + 1 == total;
        if idx > 0 {
            trail = trail.child(
                svg(icons::chevron_right())
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(theme.fg_muted),
            );
        }
        if is_last {
            trail = trail.child(
                text(seg)
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.fg)
                    .truncate(),
            );
        } else {
            let cb = on_navigate.clone();
            trail = trail.child(
                button()
                    .on_press(move || cb(idx))
                    .px(px(6.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .flex_shrink_0()
                    .transition_colors()
                    .duration(100.0)
                    .ease_out()
                    .hover(move |s| s.bg(hover))
                    .child(
                        text(seg)
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.fg_muted)
                            .truncate(),
                    ),
            );
        }
    }

    let mut header = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(trail);

    if let Some(tr) = trailing {
        header = header.child(view().flex_shrink_0().child(tr));
    }

    header.into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::animation::MotionChannel;

    #[test]
    fn segment_slide_delta_handles_equal_and_variable_widths() {
        let (dx, sx) = compute_segment_slide_delta((0.0, 80.0), (80.0, 80.0)).unwrap();
        assert!((dx + 80.0).abs() < 1e-4);
        assert!((sx - 1.0).abs() < 1e-4);

        let (dx, sx) = compute_segment_slide_delta((0.0, 60.0), (60.0, 120.0)).unwrap();
        // Old center = 30, new center = 120 => delta = -90; ratio = 60/120 = 0.5
        assert!((dx + 90.0).abs() < 1e-4);
        assert!((sx - 0.5).abs() < 1e-4);

        assert!(compute_segment_slide_delta((10.0, 60.0), (10.0, 60.0)).is_none());
        assert!(compute_segment_slide_delta((0.0, 0.0), (60.0, 60.0)).is_none());
    }

    #[test]
    fn pending_segment_slide_consumes_only_matching_key_and_target() {
        clear_pending_segment_slide();
        let key: Arc<str> = Arc::from("nsh:s1:seg:0");
        record_segment_slide(key.clone(), 2, -120.0, 0.75);

        assert!(take_segment_slide("nsh:s1:seg:1", 2).is_none());
        assert!(take_segment_slide("nsh:s1:seg:0", 1).is_none());

        let taken = take_segment_slide("nsh:s1:seg:0", 2).expect("matching slide should consume");
        assert!((taken.0 + 120.0).abs() < 1e-4);
        assert!((taken.1 - 0.75).abs() < 1e-4);
        assert!(take_segment_slide("nsh:s1:seg:0", 2).is_none());
    }

    #[test]
    fn segmented_thumb_motion_spec_uses_spring_and_optional_scale_x() {
        let equal = segmented_thumb_motion_spec(-80.0, 1.0);
        assert!(equal.spring.is_some());
        assert!(
            equal
                .tracks
                .iter()
                .any(|(ch, _)| *ch == MotionChannel::TranslateX)
        );
        assert!(
            !equal
                .tracks
                .iter()
                .any(|(ch, _)| *ch == MotionChannel::ScaleX)
        );

        let resized = segmented_thumb_motion_spec(-90.0, 0.5);
        assert!(resized.spring.is_some());
        assert!(
            resized
                .tracks
                .iter()
                .any(|(ch, _)| *ch == MotionChannel::ScaleX)
        );
    }

    #[test]
    fn segment_labels_fingerprint_is_deterministic_and_order_sensitive() {
        let a = segment_labels_fingerprint(["Open", "Closed", "All"]);
        let b = segment_labels_fingerprint(["Open", "Closed", "All"]);
        let c = segment_labels_fingerprint(["Open", "All", "Closed"]);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }
}
