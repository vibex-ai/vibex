//! A loading spinner that renders at a bounded frame rate.
//!
//! gpui-component's [`Spinner`](gpui_component::spinner::Spinner) repeats a
//! `with_animation` rotation, and a repeating animation asks the window for a
//! frame on every display refresh for as long as it is mounted. A spinner in
//! the sidebar therefore repainted the whole workbench at the panel rate even
//! when nothing else was moving.
//!
//! This is the same spinner — same icon, size, easing, and color — with
//! [`Animation::with_max_fps`] set so the rotation is sampled a few dozen times
//! a second instead of every refresh. The sweep is far slower than the sample
//! rate, so the throttle is invisible at the sizes the app draws.
//!
//! A spinner in a window nobody is looking at is not animated — but only when
//! the "pause animation when inactive" appearance preference is on: the icon is
//! drawn from the same rest angle, repeating animation and all. An inactive
//! window still gets its frames throttled by the platform, but a parked
//! workbench with a running session would keep asking for them forever; drawing
//! still is what actually stops the clock. Window activation itself repaints the
//! window (gpui refreshes on every active-status change), so the rotation
//! resumes the moment the window comes back. With the preference off — the
//! default — a backgrounded window keeps spinning, because that is what the
//! user chose.

use std::time::Duration;

use gpui::{
    Animation, App, ElementId, Hsla, IntoElement, ParentElement as _, RenderOnce, StyleRefinement,
    Styled as _, Transformation, Window, div, ease_in_out, percentage, prelude::FluentBuilder as _,
};
use gpui_component::{Icon, IconName, Sizable, Size};

use crate::motion;

/// Frames per second a sidebar status spinner is sampled at.
///
/// The loader completes one turn every 0.8s; at 30fps that is a 12° step, well
/// below what the eye can resolve on an icon this small, while the workbench
/// repaints at less than half the frames a 75Hz panel would otherwise demand.
const SPINNER_MAX_FPS: f32 = 30.0;

/// Sample rate for the small status indicators embedded in the sidebar and
/// other always-mounted chrome.
///
/// These are 12px marks the eye reads as "still running", not as motion. At
/// 10fps the loader steps 45° per frame, which reads as a pulse rather than a
/// smooth turn — and it asks the window for a third of the frames. Since such
/// an indicator is mounted for as long as its session runs, that difference is
/// the difference between a mostly idle main thread and a busy one.
pub const STATUS_INDICATOR_MAX_FPS: f32 = 10.0;

/// A cycling loading spinner.
#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    size: Size,
    icon: Icon,
    speed: Duration,
    easing: Box<dyn Fn(f32) -> f32>,
    color: Option<Hsla>,
    max_fps: f32,
}

impl Spinner {
    /// Create a new loading spinner.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            id: ElementId::CodeLocation(*core::panic::Location::caller()),
            size: Size::Medium,
            speed: Duration::from_secs_f64(0.8),
            easing: Box::new(ease_in_out),
            icon: Icon::new(IconName::Loader),
            color: None,
            max_fps: SPINNER_MAX_FPS,
        }
    }

    /// A spinner for always-mounted status chrome — see
    /// [`STATUS_INDICATOR_MAX_FPS`].
    #[track_caller]
    pub fn status_indicator() -> Self {
        Self::new().fps(STATUS_INDICATOR_MAX_FPS)
    }

    /// Key the spinner's isolated animation host explicitly when multiple
    /// spinners share one source call site.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = id.into();
        self
    }

    /// Sample the rotation at `fps` frames per second instead of the default.
    pub fn fps(mut self, fps: f32) -> Self {
        self.max_fps = fps.clamp(1.0, 240.0);
        self
    }

    /// Set specified icon for the spinner.
    ///
    /// Default is [`IconName::Loader`].
    ///
    /// Please ensure the icon used is suitable for a loading spinner.
    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = icon.into();
        self
    }

    /// Set the icon color.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    /// Set the easing function.
    pub fn ease(mut self, easing: impl Fn(f32) -> f32 + 'static) -> Self {
        self.easing = Box::new(easing);
        self
    }
}

impl Default for Spinner {
    fn default() -> Self {
        Self::new()
    }
}

impl Sizable for Spinner {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.size = size.into();
        self
    }
}

impl RenderOnce for Spinner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            size,
            icon,
            speed,
            easing,
            color,
            max_fps,
        } = self;
        let icon = icon
            .with_size(size)
            .when_some(color, |this, color| this.text_color(color));
        if motion::pauses_while_inactive(!window.is_window_active()) {
            return div().child(icon).into_any_element();
        }
        // The rotation rides a `.cached()` view of its own so each 10–30fps
        // tick repaints only this fixed square and lets `gpui-fast`'s
        // `splice_cached` / `splice_layout` leave the enclosing sidebar,
        // timeline, or workbench untouched.
        let cache_style = match size {
            Size::Size(px) => div().size(px),
            Size::XSmall => div().size_3(),
            Size::Small => div().size_3p5(),
            Size::Medium => div().size_4(),
            Size::Large => div().size_6(),
        }
        .flex_none()
        .style()
        .clone();
        let host_id = ElementId::NamedChild(std::sync::Arc::new(id), "spinner-circle".into());
        motion::animated_host_cached(
            window,
            cx,
            host_id.clone(),
            cache_style,
            motion::AnimatedHost::new(
                StyleRefinement::default()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center(),
                None,
                host_id,
                Animation::new(speed)
                    .repeat()
                    .with_easing(easing)
                    .with_max_fps(max_fps),
                move |delta| {
                    icon.clone()
                        .transform(Transformation::rotate(percentage(delta)))
                        .into_any_element()
                },
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui::{
        AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, StyleRefinement,
        Styled as _, TestAppContext, Window, div, px,
    };
    use gpui_component::Sizable as _;

    use super::Spinner;

    /// A spinning indicator runs inside its own cached animation host so each
    /// rotation tick splices in place without rebuilding the `.cached()` view
    /// that mounted it.
    #[gpui::test]
    fn spinner_ticks_splice_without_rebuilding_cached_parent(cx: &mut TestAppContext) {
        struct SpinnerParent {
            renders: Rc<Cell<usize>>,
        }

        impl Render for SpinnerParent {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                self.renders.set(self.renders.get() + 1);
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Spinner::new().small())
            }
        }

        struct Shell {
            parent: Entity<SpinnerParent>,
        }

        impl Render for Shell {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().w(px(120.0)).h(px(40.0)).child(
                    self.parent
                        .clone()
                        .cached(StyleRefinement::default().size_full()),
                )
            }
        }

        cx.update(gpui_component::init);
        let parent_renders = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view(|_, cx| {
            let parent = cx.new(|_| SpinnerParent {
                renders: parent_renders.clone(),
            });
            Shell { parent }
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        assert_eq!(parent_renders.get(), 1);

        for _ in 0..3 {
            cx.background_executor
                .advance_clock(Duration::from_millis(80));
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }

        assert_eq!(
            parent_renders.get(),
            1,
            "spinner rotation frames must splice inside its cached host without rebuilding the parent view"
        );
    }
}
