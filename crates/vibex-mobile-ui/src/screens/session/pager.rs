//! The three pages of the session workspace, and the gesture between them.
//!
//! The conversation is the page in the middle. The sessions page comes in
//! from the left and the workbench from the right, each as wide as the screen:
//! the tree on the left is three levels deep, and a row needs the whole width
//! to show its level and still have room for a title. The conversation slides
//! a little with whichever page is coming and dims as far as that page has
//! come, so the three read as one strip at two depths.
//!
//! A horizontal drag anywhere on the workspace moves the pages natively: the
//! platform writes the finger's travel into one animated value and the pages'
//! transforms are derived from it, so following the finger costs the app
//! nothing per frame. The app only hears where the drag started and where it
//! was let go, and decides which page the release settles on.

use std::{cell::Cell, collections::HashMap, rc::Rc};

use nsh_core::{element::Timing, prelude::*};

use crate::{motion, theme};

/// The page the workspace rests on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShellPage {
    /// The conversation.
    #[default]
    Home,
    /// The sessions tree, on the left.
    Sessions,
    /// Files, changes and the terminal, on the right.
    Workbench,
}

impl ShellPage {
    /// Where the drag value stands, in pages, with this page fully in.
    const fn open_offset(self) -> f32 {
        match self {
            ShellPage::Home => 0.0,
            ShellPage::Sessions => 1.0,
            ShellPage::Workbench => -1.0,
        }
    }
}

/// Tracks an active text selection inside a selectable surface, pausing the
/// workspace pager's horizontal swipe while text is selected so native
/// selection handles can move freely left and right across characters.
#[derive(Clone, Copy)]
pub struct TextSelectionGuard {
    pager: Option<Pager>,
    id: u64,
}

impl TextSelectionGuard {
    /// Reports whether the tracked selectable surface currently holds a
    /// non-empty text selection.
    pub fn set_active(self, active: bool) {
        if let Some(pager) = self.pager {
            pager.set_selection_active(self.id, active);
        }
    }
}

/// The workspace's pages: which one it rests on, and the values that move
/// them.
#[derive(Clone, Copy)]
pub struct Pager {
    /// The finger's travel in points: one screen width with the sessions page
    /// fully in, minus one with the workbench.
    drag: AnimatedValue,
    /// The screen's width, as an animated value the transforms scale by.
    width: AnimatedValue,
    /// Which side page a gesture may reveal: a drag that started toward one
    /// never pulls the other out when it crosses back over the middle.
    gate_sessions: AnimatedValue,
    gate_workbench: AnimatedValue,
    /// The page the workspace rests on, or is settling on.
    page: Signal<ShellPage>,
    /// Whether each side page is laid out: while it is open, dragged or
    /// settling.
    sessions_shown: Signal<bool>,
    workbench_shown: Signal<bool>,
    /// Whether the workbench has been opened at all: its surfaces are made on
    /// the first visit.
    workbench_made: Signal<bool>,
    /// Whether the right-side workbench page is available for the active conversation.
    /// Disabled in Bot chats (which have no project workbench right screen).
    workbench_enabled: Signal<bool>,
    /// Counts settles, so a finished animation only tidies up after itself.
    run: Stored<u64>,
    drag_page: Stored<Option<ShellPage>>,
    /// Active text-selection surfaces mapped to the page where the selection
    /// was started. While the current page has any active selection, horizontal
    /// pager panning is disabled so dragging selection handles left or right
    /// adjusts characters instead of swiping between workspace pages.
    active_selections: Stored<HashMap<u64, ShellPage>>,
    next_selection_id: Stored<u64>,
    text_selecting: Signal<bool>,
    on_pre_back: Stored<Option<Rc<dyn Fn() -> bool>>>,
    on_back: Stored<Option<Rc<dyn Fn() -> bool>>>,
    on_sessions_back: Stored<Option<Rc<dyn Fn() -> bool>>>,
}

thread_local! {
    /// The mounted workspace's pager, for the platform's back key and gesture.
    static CURRENT: Cell<Option<Pager>> = const { Cell::new(None) };
}

/// The pager of the workspace on screen, if one is mounted.
pub fn current() -> Option<Pager> {
    CURRENT.with(Cell::get)
}

/// Allocates a [`TextSelectionGuard`] bound to the mounted workspace [`Pager`],
/// if any, and automatically clears its lock when the current reactive owner
/// disposes.
pub fn track_text_selection() -> TextSelectionGuard {
    match current() {
        Some(pager) => pager.track_selection(),
        None => TextSelectionGuard { pager: None, id: 0 },
    }
}

/// Allocates a pan-lock guard for nested horizontal scroll strips (such as the
/// sidebar Bot carousel) so horizontal swiping inside the strip pauses outer
/// pager panning and never triggers a page switch.
pub fn track_horizontal_scroll() -> TextSelectionGuard {
    track_text_selection()
}

impl Pager {
    /// Makes the pager under the current owner and registers it as the one on
    /// screen.
    pub fn new() -> Self {
        let width = untracked(|| window().width.0).max(1.0);
        let pager = Self {
            drag: animated_value(0.0),
            width: animated_value(width),
            gate_sessions: animated_value(0.0),
            gate_workbench: animated_value(0.0),
            page: signal(ShellPage::Home),
            sessions_shown: signal(false),
            workbench_shown: signal(false),
            workbench_made: signal(false),
            workbench_enabled: signal(true),
            run: stored(0),
            drag_page: stored(None),
            active_selections: stored(HashMap::new()),
            next_selection_id: stored(1),
            text_selecting: signal(false),
            on_pre_back: stored(None),
            on_back: stored(None),
            on_sessions_back: stored(None),
        };
        CURRENT.with(|cell| cell.set(Some(pager)));
        cleanup(|| CURRENT.with(|cell| cell.set(None)));
        // A rotation or a window change moves a resting side page with the
        // screen it fills.
        effect(move || {
            let width = window().width.0.max(1.0);
            pager.width.set(width);
            let page = pager.page.get_untracked();
            if page != ShellPage::Home {
                pager.drag.set(pager.rest(page));
            }
        });
        pager
    }

    /// The page the workspace rests on (reactive).
    pub fn page(self) -> ShellPage {
        self.page.get()
    }

    /// The same, without subscribing.
    pub fn page_untracked(self) -> ShellPage {
        self.page.get_untracked()
    }

    /// Whether the current page has an active text selection that should pause
    /// horizontal pager panning (reactive).
    pub fn text_selecting(self) -> bool {
        self.text_selecting.get()
    }

    /// Allocates a selection-tracking guard scoped to the current reactive
    /// owner. Disposing the owner clears its active entry so pager panning can
    /// never get stuck disabled when a selected row or preview unmounts.
    pub fn track_selection(self) -> TextSelectionGuard {
        let id = self.next_selection_id.with(|next| {
            let id = *next;
            *next = next.wrapping_add(1);
            id
        });
        cleanup(move || self.set_selection_active(id, false));
        TextSelectionGuard {
            pager: Some(self),
            id,
        }
    }

    fn set_selection_active(self, id: u64, active: bool) {
        let Some(page) = untracked(|| self.page.try_get()) else {
            return;
        };
        let Some(any) = self.active_selections.try_with(|map| {
            if active {
                map.insert(id, page);
            } else {
                map.remove(&id);
            }
            map.values().any(|&owner_page| owner_page == page)
        }) else {
            return;
        };
        if untracked(|| self.text_selecting.try_get()) != Some(any) {
            self.text_selecting.try_set(any);
        }
    }

    fn sync_text_selecting(self) {
        let Some(page) = untracked(|| self.page.try_get()) else {
            return;
        };
        let Some(any) = self
            .active_selections
            .try_with(|map| map.values().any(|&owner_page| owner_page == page))
        else {
            return;
        };
        if untracked(|| self.text_selecting.try_get()) != Some(any) {
            self.text_selecting.try_set(any);
        }
    }

    /// Enables or disables the right-side workbench page (disabled in Bot chats).
    pub fn set_workbench_enabled(self, enabled: bool) {
        if self.workbench_enabled.get_untracked() == enabled {
            return;
        }
        self.workbench_enabled.set(enabled);
        if !enabled {
            self.gate_workbench.set(0.0);
            self.workbench_shown.set(false);
            if self.page_untracked() == ShellPage::Workbench {
                self.settle_with(ShellPage::Home, true);
            }
        }
    }

    pub(super) fn show_initial(self, page: ShellPage) {
        let page = if page == ShellPage::Workbench && !self.workbench_enabled.get_untracked() {
            ShellPage::Home
        } else {
            page
        };
        self.arm(page);
        self.page.set(page);
        self.sync_text_selecting();
        self.drag.set(self.rest(page));
    }

    /// Slides `page` in, or back to the conversation for [`ShellPage::Home`].
    pub fn open(self, page: ShellPage) {
        if page == ShellPage::Workbench && !self.workbench_enabled.get_untracked() {
            return;
        }
        self.settle(page);
    }

    /// Returns to the conversation.
    pub fn close(self) {
        self.settle(ShellPage::Home);
    }

    pub(super) fn on_back(self, on_back: impl Fn() -> bool + 'static) {
        self.on_back.replace(Some(Rc::new(on_back)));
    }

    pub(super) fn on_pre_back(self, on_back: impl Fn() -> bool + 'static) {
        self.on_pre_back.replace(Some(Rc::new(on_back)));
    }

    pub(super) fn on_sessions_back(self, on_back: impl Fn() -> bool + 'static) {
        self.on_sessions_back.replace(Some(Rc::new(on_back)));
    }

    pub(super) fn back(self) -> bool {
        if self.on_pre_back.get().is_some_and(|on_back| on_back()) {
            return true;
        }
        let handler = if self.page_untracked() == ShellPage::Sessions {
            self.on_sessions_back
        } else {
            self.on_back
        };
        if !handler.get().is_some_and(|on_back| on_back())
            && self.page_untracked() != ShellPage::Home
        {
            self.close();
        }
        true
    }

    fn width_now(self) -> f32 {
        untracked(|| window().width.0).max(1.0)
    }

    /// Where the drag value stands with `page` at rest.
    fn rest(self, page: ShellPage) -> f32 {
        page.open_offset() * self.width_now()
    }

    /// Lets one side page answer the drag value, and lays it out.
    fn arm(self, page: ShellPage) {
        match page {
            ShellPage::Sessions => {
                self.gate_sessions.set(1.0);
                self.gate_workbench.set(0.0);
                self.sessions_shown.set(true);
                self.workbench_shown.set(false);
            }
            ShellPage::Workbench => {
                if !self.workbench_enabled.get_untracked() {
                    self.gate_sessions.set(0.0);
                    self.gate_workbench.set(0.0);
                    self.workbench_shown.set(false);
                    return;
                }
                self.gate_sessions.set(0.0);
                self.gate_workbench.set(1.0);
                self.workbench_made.set(true);
                self.workbench_shown.set(true);
                self.sessions_shown.set(false);
            }
            ShellPage::Home => {}
        }
    }

    /// Animates to `target` and tidies up when the page lands.
    fn settle(self, target: ShellPage) {
        self.settle_with(target, motion::reduce_motion());
    }

    /// Moves to `target` (immediately when `immediate` is true, otherwise with
    /// the drawer timing curve) and tidies up the hidden side pages once landed.
    fn settle_with(self, target: ShellPage, immediate: bool) {
        let target = if target == ShellPage::Workbench && !self.workbench_enabled.get_untracked() {
            ShellPage::Home
        } else {
            target
        };
        let run = self.run.get().wrapping_add(1);
        self.run.replace(run);
        self.drag_page.replace(None);
        dismiss_keyboard();
        if target != ShellPage::Home {
            self.arm(target);
        }
        if self.page.get_untracked() != target {
            self.page.set(target);
            self.sync_text_selecting();
        }
        let to = self.rest(target);
        let opening = target != ShellPage::Home;
        let landed = move || {
            if self.run.get() != run {
                return;
            }
            // Only the page the workspace rests on stays laid out.
            if target != ShellPage::Sessions {
                self.sessions_shown.set(false);
            }
            if target != ShellPage::Workbench {
                self.workbench_shown.set(false);
            }
        };
        if immediate {
            self.drag.set(to);
            landed();
            return;
        }
        // Opening decelerates onto the page; closing is quicker, because the
        // reader has already decided.
        let timing = if opening {
            Timing::new(
                theme::DRAWER_OPEN_ANIMATION_MS,
                Easing::Curve(Curve::Poly(5.0), EaseMode::Out),
            )
        } else {
            Timing::new(theme::DRAWER_CLOSE_ANIMATION_MS, Easing::EaseInOut)
        };
        let end = self.drag.timing_with(to, timing);
        spawn(async move {
            if end.await {
                landed();
            }
        });
    }

    /// A drag began: decide which side page it may reveal.
    fn pan_started(self, event: &PanEvent) {
        // The finger takes the pages from any animation that was moving them.
        self.run.replace(self.run.get().wrapping_add(1));
        dismiss_keyboard();
        let from = self.page_untracked();
        let delta = if event.translation.x.0 != 0.0 {
            event.translation.x.0
        } else {
            event.velocity_x
        };
        let workbench_enabled = self.workbench_enabled.get_untracked();
        match pan_start_target(from, delta, workbench_enabled) {
            PanStartTarget::Page(page) => {
                self.drag_page.replace(Some(page));
                self.arm(page);
            }
            PanStartTarget::Either => {
                self.drag_page.replace(None);
                self.gate_sessions.set(1.0);
                self.gate_workbench.set(1.0);
                self.sessions_shown.set(true);
                self.workbench_made.set(true);
                self.workbench_shown.set(true);
            }
            PanStartTarget::Blocked => {
                self.drag_page.replace(Some(ShellPage::Home));
                self.gate_sessions.set(0.0);
                self.gate_workbench.set(0.0);
                self.sessions_shown.set(false);
                self.workbench_shown.set(false);
            }
        }
    }

    /// The drag was let go: settle on the page the release asks for.
    fn pan_ended(self, event: &PanEvent) {
        let from = self.page.get_untracked();
        let workbench_enabled = self.workbench_enabled.get_untracked();
        let value = event
            .value_x
            .unwrap_or(self.rest(from) + event.translation.x.0);
        let moved = self.drag_page.replace(None).unwrap_or({
            if value >= 0.0 || !workbench_enabled {
                ShellPage::Sessions
            } else {
                ShellPage::Workbench
            }
        });
        if moved == ShellPage::Home || (moved == ShellPage::Workbench && !workbench_enabled) {
            self.settle_with(
                ShellPage::Home,
                from == ShellPage::Home || motion::reduce_motion(),
            );
            return;
        }
        let direction = moved.open_offset();
        let reveal = (value / self.width_now() * direction).clamp(0.0, 1.0);
        let target = if event.cancelled {
            from
        } else if release_opens(
            reveal,
            event.velocity_x * direction,
            event.velocity_y,
            from == moved,
        ) {
            moved
        } else {
            ShellPage::Home
        };
        if target != from && target != ShellPage::Home {
            motion::tick();
        }
        let already_landed = pan_end_already_landed(target, moved, reveal);
        self.settle_with(target, already_landed || motion::reduce_motion());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanStartTarget {
    Page(ShellPage),
    Either,
    Blocked,
}

fn pan_start_target(from: ShellPage, delta: f32, workbench_enabled: bool) -> PanStartTarget {
    match from {
        ShellPage::Home if delta > 0.0 => PanStartTarget::Page(ShellPage::Sessions),
        ShellPage::Home if delta < 0.0 && workbench_enabled => {
            PanStartTarget::Page(ShellPage::Workbench)
        }
        ShellPage::Home if delta < 0.0 => PanStartTarget::Blocked,
        ShellPage::Home if !workbench_enabled => PanStartTarget::Page(ShellPage::Sessions),
        ShellPage::Home => PanStartTarget::Either,
        page => PanStartTarget::Page(page),
    }
}

/// Whether the released drag is already visually at `target`'s resting pose.
///
/// The page transforms clamp reveal to `0.0..=1.0`, so settling across a dead
/// zone (for example after swiping left from Home when Workbench is disabled
/// and `PanStart` arrived with zero translation and zero velocity, arming
/// `Sessions` while keeping `reveal == 0.0`) moves zero pixels; landing
/// immediately avoids an invisible close animation that keeps an off-screen
/// side page mounted until the timer callback fires.
fn pan_end_already_landed(target: ShellPage, moved: ShellPage, reveal: f32) -> bool {
    match target {
        ShellPage::Home => reveal <= 0.0,
        page => page == moved && reveal >= 1.0,
    }
}

impl Default for Pager {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a release leaves the dragged side page open.
///
/// `reveal` is how much of the page shows, `toward` the release speed toward
/// the page (negative: away from it), `across` the speed along the other
/// axis, and `was_open` whether the drag started with the page fully in.
///
/// A flick decides on its own; a slow release decides by travel, with a
/// forgiving threshold on the side the drag started from so a short pull is
/// enough to commit and a wobble at the end is not enough to undo it.
fn release_opens(reveal: f32, toward: f32, across: f32, was_open: bool) -> bool {
    // A frame of travel at the release, as the platform's velocity reports it.
    const COMMIT_SPEED: f32 = 120.0;
    const REVERSE_SPEED: f32 = 1680.0;
    let flick = toward.abs() >= theme::DRAWER_SWIPE_VELOCITY
        && toward.abs() > across.abs() * theme::DRAWER_SWIPE_STRAIGHTNESS;
    let flick_toward = flick && toward > 0.0;
    let flick_away = flick && toward < 0.0;
    if was_open {
        if flick_away || toward < -COMMIT_SPEED {
            false
        } else if toward > REVERSE_SPEED {
            true
        } else {
            reveal > 1.0 - theme::DRAWER_SNAP_TRAVEL_RATIO
        }
    } else if flick_toward || toward > COMMIT_SPEED {
        true
    } else if flick_away || toward < -REVERSE_SPEED {
        false
    } else {
        reveal >= theme::DRAWER_SNAP_TRAVEL_RATIO
    }
}

/// The workspace: `home` in the middle, `sessions` and `workbench` beside it.
///
/// The side pages are built by the caller and stay mounted once made, so a
/// page keeps its scroll position and its fields between visits; a page that
/// is not on screen takes no layout and no touches.
pub fn pager(
    pager: Pager,
    home: impl IntoElement,
    sessions: impl IntoElement,
    workbench: impl Fn() -> AnyElement + 'static,
) -> impl IntoElement {
    let unit = pager.drag.div(&pager.width);
    let reveal_sessions = unit
        .interpolate(&[0.0, 1.0], &[0.0, 1.0])
        .mul(&pager.gate_sessions);
    let reveal_workbench = unit
        .interpolate(&[-1.0, 0.0], &[1.0, 0.0])
        .mul(&pager.gate_workbench);
    let sessions_x = reveal_sessions.sub(1.0).mul(&pager.width);
    let workbench_x = pager.width.sub(&reveal_workbench.mul(&pager.width));
    // The conversation gives way to the page that is coming, a part of the
    // distance that page covers.
    let home_x = reveal_sessions
        .sub(&reveal_workbench)
        .mul(&pager.width)
        .mul(theme::PAGE_PARALLAX);
    let dim = reveal_sessions
        .add(&reveal_workbench)
        .mul(theme::DRAWER_BACKDROP_OPACITY);

    view()
        .flex_1()
        .relative()
        .overflow_hidden()
        .bg(theme::block_page_adaptive())
        .pan_values(Some(&pager.drag), None)
        .pan_enabled(move || !pager.text_selecting())
        .on_pan_start(move |event: &PanEvent| pager.pan_started(event))
        .on_pan_end(move |event: &PanEvent| pager.pan_ended(event))
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .accessibility_elements_hidden(move || pager.page() != ShellPage::Home)
                .bind_translate_x(&home_x)
                .child(home),
        )
        .child(
            view()
                .absolute()
                .inset(px(0.0))
                .bg(nsh_core::color::black())
                .bind_opacity(&dim)
                .pointer_events(PointerEvents::None),
        )
        .child(
            side_page(move || pager.sessions_shown.get())
                .bg(theme::block_page_adaptive())
                .bind_translate_x(&sessions_x)
                .child(sessions),
        )
        .child(
            side_page(move || pager.workbench_shown.get())
                .bg(theme::block_page_adaptive())
                .bind_translate_x(&workbench_x)
                .child(when(move || pager.workbench_made.get(), workbench)),
        )
}

/// The frame of a side page: as large as the workspace, and out of the layout
/// while it is not shown.
fn side_page(shown: impl Fn() -> bool + 'static) -> View {
    view()
        .absolute()
        .top(px(0.0))
        .bottom(px(0.0))
        .left(px(0.0))
        .w_full()
        .flex_col()
        // The page takes the touches on it: a press on an empty stretch must
        // not reach the conversation underneath.
        .on_press(|| {})
        .style_when(move || !shown(), |style| style.hidden())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_release_settles_by_travel() {
        assert!(!release_opens(0.10, 0.0, 0.0, false));
        assert!(release_opens(0.15, 0.0, 0.0, false));
        assert!(release_opens(0.90, 0.0, 0.0, true));
        assert!(!release_opens(0.85, 0.0, 0.0, true));
    }

    #[test]
    fn a_flick_commits_from_a_short_drag() {
        assert!(release_opens(0.03, 900.0, 0.0, false));
        assert!(!release_opens(0.97, -900.0, 0.0, true));
    }

    #[test]
    fn release_jitter_does_not_undo_a_drag() {
        // Still moving toward the page: it opens, however short the pull.
        assert!(release_opens(0.05, 200.0, 0.0, false));
        // A small backward wobble after a long pull keeps the page.
        assert!(release_opens(0.60, -300.0, 0.0, false));
        // A decisive reversal gives it back.
        assert!(!release_opens(0.60, -2000.0, 0.0, false));
    }

    #[test]
    fn a_diagonal_fling_is_not_a_swipe() {
        // Fast, but mostly along the other axis: travel decides.
        assert!(!release_opens(0.05, 100.0, 900.0, false));
    }

    #[test]
    fn disabled_workbench_blocks_left_swipe_from_home() {
        assert_eq!(
            pan_start_target(ShellPage::Home, -12.0, false),
            PanStartTarget::Blocked
        );
        assert_eq!(
            pan_start_target(ShellPage::Home, 0.0, false),
            PanStartTarget::Page(ShellPage::Sessions)
        );
        assert_eq!(
            pan_start_target(ShellPage::Home, 12.0, false),
            PanStartTarget::Page(ShellPage::Sessions)
        );
        assert_eq!(
            pan_start_target(ShellPage::Home, -12.0, true),
            PanStartTarget::Page(ShellPage::Workbench)
        );
        assert_eq!(
            pan_start_target(ShellPage::Home, 0.0, true),
            PanStartTarget::Either
        );
    }

    #[test]
    fn dead_zone_release_lands_without_animation() {
        // Swiping left from Home with Workbench disabled and zero-delta PanStart
        // arms Sessions, keeps reveal clamped at 0.0, and targets Home: must land
        // immediately so Sessions does not remain mounted during a dead-zone timer.
        assert!(pan_end_already_landed(
            ShellPage::Home,
            ShellPage::Sessions,
            0.0
        ));
        assert!(pan_end_already_landed(
            ShellPage::Home,
            ShellPage::Workbench,
            0.0
        ));
        // A partially revealed side page returning to Home still animates shut.
        assert!(!pan_end_already_landed(
            ShellPage::Home,
            ShellPage::Sessions,
            0.12
        ));
        // An opening or cancelled side-page release animates unless fully revealed.
        assert!(!pan_end_already_landed(
            ShellPage::Sessions,
            ShellPage::Sessions,
            0.0
        ));
        assert!(!pan_end_already_landed(
            ShellPage::Sessions,
            ShellPage::Sessions,
            0.4
        ));
        assert!(pan_end_already_landed(
            ShellPage::Sessions,
            ShellPage::Sessions,
            1.0
        ));
        assert!(pan_end_already_landed(
            ShellPage::Workbench,
            ShellPage::Workbench,
            1.0
        ));
    }
}
