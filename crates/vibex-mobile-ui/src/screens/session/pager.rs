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

use nsh_core::{TouchEvent, TouchPhase, element::Timing, prelude::*};

use crate::{
    layout::{self, LayoutClass},
    motion, theme,
};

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
    /// `1.0` in [`LayoutClass::Compact`] and `0.0` in multi-pane modes, zeroing
    /// horizontal pager transforms and swipe dim without remounting any pane.
    compact_mask: AnimatedValue,
    /// Which side page a gesture may reveal: a drag that started toward one
    /// never pulls the other out when it crosses back over the middle.
    gate_sessions: AnimatedValue,
    gate_workbench: AnimatedValue,
    /// Reactive layout tier derived from the current window size.
    layout_class: Memo<LayoutClass>,
    /// Previous layout tier observed by the breakpoint sync effect.
    prev_class: Stored<LayoutClass>,
    /// Whether the left Sessions sidebar is expanded in wide layouts.
    sidebar_open: Signal<bool>,
    /// Whether the right Workbench pane is open in wide layouts.
    workbench_open: Signal<bool>,
    /// User-resized left sidebar width in `Expanded` mode (`None` uses default).
    custom_sidebar_width: Signal<Option<f32>>,
    /// User-resized right Workbench width in `Expanded` mode (`None` uses default).
    custom_workbench_width: Signal<Option<f32>>,
    /// The page the workspace rests on, or is settling on (Compact mode).
    page: Signal<ShellPage>,
    /// Whether each side page is laid out in Compact mode: while it is open,
    /// dragged or settling.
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
    on_workbench_back: Stored<Option<Rc<dyn Fn() -> bool>>>,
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

/// Attaches touch and drag locks to a horizontal [`Scroll`] container so
/// sideways scrolling inside code blocks, diffs, tab strips, or terminal key
/// rows never fights the outer workspace [`Pager`] swipe gesture.
pub fn guard_horizontal_scroll(scroller: Scroll) -> Scroll {
    let touch_lock = track_horizontal_scroll();
    let scroll_lock = track_horizontal_scroll();
    scroller
        .on_touch(move |event: &TouchEvent| match event.phase {
            TouchPhase::Start => touch_lock.set_active(true),
            TouchPhase::End | TouchPhase::Cancel => touch_lock.set_active(false),
            TouchPhase::Move => {}
        })
        .on_scroll_drag_start(move |_: &Point<Points>| {
            scroll_lock.set_active(true);
        })
        .on_scroll_drag_end(move |_: &Point<Points>| {
            scroll_lock.set_active(false);
        })
}

impl Pager {
    /// Makes the pager under the current owner and registers it as the one on
    /// screen.
    pub fn new() -> Self {
        let initial_size = untracked(window);
        let width = initial_size.width.0.max(1.0);
        let initial_class = layout::layout_class_for(initial_size.width.0, initial_size.height.0);
        let layout_class = computed(layout::layout_class);
        let pager = Self {
            drag: animated_value(0.0),
            width: animated_value(width),
            compact_mask: animated_value(if initial_class == LayoutClass::Compact {
                1.0
            } else {
                0.0
            }),
            gate_sessions: animated_value(0.0),
            gate_workbench: animated_value(0.0),
            layout_class,
            prev_class: stored(initial_class),
            sidebar_open: signal(true),
            workbench_open: signal(false),
            custom_sidebar_width: signal(layout::preferred_sidebar_width()),
            custom_workbench_width: signal(layout::preferred_workbench_width()),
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
            on_workbench_back: stored(None),
            on_sessions_back: stored(None),
        };
        CURRENT.with(|cell| cell.set(Some(pager)));
        cleanup(|| CURRENT.with(|cell| cell.set(None)));
        // A rotation, split-view resize, or foldable transition keeps each pane
        // mounted while shifting smoothly between Compact pager and wide multi-pane
        // presentation.
        effect(move || {
            let size = window();
            let width = size.width.0.max(1.0);
            let next_class = layout::layout_class_for(size.width.0, size.height.0);
            pager.width.set(width);
            pager
                .compact_mask
                .set(if next_class == LayoutClass::Compact {
                    1.0
                } else {
                    0.0
                });
            let prev = pager.prev_class.replace(next_class);
            if prev != next_class {
                match (prev, next_class) {
                    (LayoutClass::Compact, LayoutClass::Medium | LayoutClass::Expanded) => {
                        let was_workbench = pager.page.get_untracked() == ShellPage::Workbench
                            && pager.workbench_enabled.get_untracked();
                        if was_workbench {
                            pager.workbench_made.set(true);
                            pager.workbench_open.set(true);
                        }
                        pager.run.replace(pager.run.get().wrapping_add(1));
                        pager.drag_page.replace(None);
                        pager.gate_sessions.set(0.0);
                        pager.gate_workbench.set(0.0);
                        pager.sessions_shown.set(false);
                        pager.workbench_shown.set(false);
                        pager.page.set(ShellPage::Home);
                        pager.drag.set(0.0);
                        pager.sync_text_selecting();
                    }
                    (LayoutClass::Medium | LayoutClass::Expanded, LayoutClass::Compact) => {
                        let target = if pager.workbench_open.get_untracked()
                            && pager.workbench_enabled.get_untracked()
                        {
                            ShellPage::Workbench
                        } else {
                            ShellPage::Home
                        };
                        pager.show_initial_compact(target);
                    }
                    _ => {}
                }
            } else if next_class == LayoutClass::Compact {
                let page = pager.page.get_untracked();
                if page != ShellPage::Home {
                    pager.drag.set(pager.rest(page));
                }
            }
        });
        pager
    }

    /// Reactive layout tier for the workspace shell.
    pub fn layout_class(self) -> LayoutClass {
        self.layout_class.get()
    }

    /// Non-reactive snapshot of the current layout tier.
    pub fn layout_class_untracked(self) -> LayoutClass {
        self.layout_class.get_untracked()
    }

    /// Whether the shell is in single-column phone/compact pager mode (reactive).
    pub fn is_compact(self) -> bool {
        self.layout_class() == LayoutClass::Compact
    }

    /// Non-reactive snapshot of [`Self::is_compact`].
    pub fn is_compact_untracked(self) -> bool {
        self.layout_class_untracked() == LayoutClass::Compact
    }

    /// Whether the shell is in multi-pane tablet/foldable mode (reactive).
    pub fn is_wide(self) -> bool {
        !self.is_compact()
    }

    /// Whether the left Sessions sidebar is expanded in wide modes (reactive).
    pub fn sidebar_open(self) -> bool {
        self.sidebar_open.get()
    }

    /// Whether the center conversation surface is visible on screen (reactive).
    pub fn home_visible(self) -> bool {
        if self.is_compact() {
            self.page() == ShellPage::Home
        } else {
            true
        }
    }

    /// Whether the right Workbench surface is settled/open on screen (reactive).
    pub fn workbench_visible(self) -> bool {
        if self.is_compact() {
            self.page() == ShellPage::Workbench
        } else {
            self.workbench_enabled.get() && self.workbench_open.get()
        }
    }

    /// Whether the right Workbench surface is currently visible or being dragged
    /// into view (reactive). Used to mount and prime Files/Git as soon as a
    /// left-swipe begins instead of showing a blank page until release.
    pub fn workbench_showing(self) -> bool {
        if self.is_compact() {
            self.workbench_enabled.get()
                && (self.workbench_shown.get() || self.page() == ShellPage::Workbench)
        } else {
            self.workbench_enabled.get() && self.workbench_open.get()
        }
    }

    /// Non-reactive snapshot of [`Self::workbench_visible`].
    pub fn workbench_visible_untracked(self) -> bool {
        if self.is_compact_untracked() {
            self.page_untracked() == ShellPage::Workbench
        } else {
            self.workbench_enabled.get_untracked() && self.workbench_open.get_untracked()
        }
    }

    /// Current width of the left Sessions column in wide modes (reactive).
    pub fn sidebar_width(self) -> f32 {
        let class = self.layout_class();
        match class {
            LayoutClass::Compact => 0.0,
            LayoutClass::Medium => layout::SIDEBAR_WIDTH_MEDIUM,
            LayoutClass::Expanded => {
                let win_w = window().width.0;
                let wb_w = if self.workbench_visible() {
                    let desired_wb = self
                        .custom_workbench_width
                        .get()
                        .unwrap_or(layout::WORKBENCH_WIDTH_EXPANDED);
                    desired_wb.clamp(layout::WORKBENCH_MIN_WIDTH, layout::WORKBENCH_MAX_WIDTH)
                } else {
                    0.0
                };
                let desired = self
                    .custom_sidebar_width
                    .get()
                    .unwrap_or(layout::SIDEBAR_WIDTH_EXPANDED);
                layout::clamp_sidebar_width(desired, win_w, wb_w)
            }
        }
    }

    /// Current width of the right Workbench pane (reactive).
    pub fn workbench_width(self) -> f32 {
        let class = self.layout_class();
        let win_w = window().width.0;
        match class {
            LayoutClass::Compact | LayoutClass::Medium => layout::workbench_width_for(class, win_w),
            LayoutClass::Expanded => {
                let side_w = if self.sidebar_open.get() {
                    let desired_side = self
                        .custom_sidebar_width
                        .get()
                        .unwrap_or(layout::SIDEBAR_WIDTH_EXPANDED);
                    desired_side.clamp(layout::SIDEBAR_MIN_WIDTH, layout::SIDEBAR_MAX_WIDTH)
                } else {
                    0.0
                };
                let desired = self
                    .custom_workbench_width
                    .get()
                    .unwrap_or(layout::WORKBENCH_WIDTH_EXPANDED);
                layout::clamp_workbench_width(desired, win_w, side_w)
            }
        }
    }

    /// Updates the user-resized `Expanded` sidebar width (clamped to valid bounds).
    pub fn set_expanded_sidebar_width(self, desired: f32) {
        let win_w = untracked(|| window().width.0);
        let wb_w = if self.workbench_visible_untracked() {
            untracked(|| self.workbench_width())
        } else {
            0.0
        };
        let clamped = layout::clamp_sidebar_width(desired, win_w, wb_w);
        self.custom_sidebar_width.set(Some(clamped));
    }

    /// Updates the user-resized `Expanded` Workbench width (clamped to valid bounds).
    pub fn set_expanded_workbench_width(self, desired: f32) {
        let win_w = untracked(|| window().width.0);
        let side_w = if self.sidebar_open.get_untracked() {
            untracked(|| self.sidebar_width())
        } else {
            0.0
        };
        let clamped = layout::clamp_workbench_width(desired, win_w, side_w);
        self.custom_workbench_width.set(Some(clamped));
    }

    /// Persists the current customized tablet pane widths to the host store.
    pub fn persist_pane_widths(self) {
        layout::notify_pane_widths_changed(
            self.custom_sidebar_width.get_untracked(),
            self.custom_workbench_width.get_untracked(),
        );
    }

    /// Current available width of the center conversation column (reactive).
    pub fn center_width(self) -> f32 {
        let class = self.layout_class();
        let win_w = window().width.0;
        match class {
            LayoutClass::Compact => win_w,
            LayoutClass::Medium => {
                let side = if self.sidebar_open.get() {
                    self.sidebar_width()
                } else {
                    0.0
                };
                (win_w - side).max(1.0)
            }
            LayoutClass::Expanded => {
                let side = if self.sidebar_open.get() {
                    self.sidebar_width()
                } else {
                    0.0
                };
                let wb = if self.workbench_visible() {
                    self.workbench_width()
                } else {
                    0.0
                };
                (win_w - side - wb).max(1.0)
            }
        }
    }

    /// Left horizontal safe-area inset needed by the center column (reactive).
    /// Zero when the pinned left sidebar already clears the leading screen edge.
    pub fn center_safe_left(self) -> f32 {
        if self.is_wide() && self.sidebar_open.get() {
            0.0
        } else {
            safe_area().left.0
        }
    }

    /// Right horizontal safe-area inset needed by the center column (reactive).
    /// Zero when the docked Expanded Workbench already clears the trailing edge.
    pub fn center_safe_right(self) -> f32 {
        if self.layout_class() == LayoutClass::Expanded && self.workbench_visible() {
            0.0
        } else {
            safe_area().right.0
        }
    }

    /// Horizontal `(left, width)` scope for context menus triggered inside the
    /// left Sessions sidebar, or `None` for full-viewport compact presentation.
    pub fn sessions_scope_bounds(self) -> Option<(f32, f32)> {
        let class = self.layout_class_untracked();
        if class == LayoutClass::Compact {
            return None;
        }
        let safe_left = untracked(|| safe_area().left.0);
        let sidebar_w = untracked(|| self.sidebar_width());
        Some((safe_left, (sidebar_w - safe_left).max(1.0)))
    }

    /// Horizontal `(left, width)` scope for context menus triggered inside the
    /// center conversation pane, or `None` for full-viewport compact presentation.
    pub fn home_scope_bounds(self) -> Option<(f32, f32)> {
        let class = self.layout_class_untracked();
        if class == LayoutClass::Compact {
            return None;
        }
        let (win_w, safe_left, safe_right) = untracked(|| {
            let w = window().width.0;
            let sa = safe_area();
            (w, sa.left.0, sa.right.0)
        });
        let left = if self.sidebar_open.get_untracked() {
            untracked(|| self.sidebar_width())
        } else {
            safe_left
        };
        let right_reserved = if class == LayoutClass::Expanded && self.workbench_visible_untracked()
        {
            untracked(|| self.workbench_width())
        } else {
            safe_right
        };
        Some((left, (win_w - left - right_reserved).max(1.0)))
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

    fn show_initial_compact(self, page: ShellPage) {
        let page = if page == ShellPage::Workbench && !self.workbench_enabled.get_untracked() {
            ShellPage::Home
        } else {
            page
        };
        self.run.replace(self.run.get().wrapping_add(1));
        self.drag_page.replace(None);
        if page == ShellPage::Home {
            self.gate_sessions.set(0.0);
            self.gate_workbench.set(0.0);
            self.sessions_shown.set(false);
            self.workbench_shown.set(false);
        } else {
            self.arm(page);
        }
        self.page.set(page);
        self.sync_text_selecting();
        self.drag.set(self.rest(page));
    }

    pub(super) fn show_initial(self, page: ShellPage) {
        if self.is_compact_untracked() {
            self.show_initial_compact(page);
            return;
        }
        match page {
            ShellPage::Workbench if self.workbench_enabled.get_untracked() => {
                self.workbench_made.set(true);
                self.workbench_open.set(true);
            }
            ShellPage::Sessions => self.sidebar_open.set(true),
            _ => {}
        }
    }

    /// Slides `page` in on phones, or opens the corresponding pane on tablets.
    pub fn open(self, page: ShellPage) {
        if page == ShellPage::Workbench && !self.workbench_enabled.get_untracked() {
            return;
        }
        if self.is_compact_untracked() {
            self.settle(page);
            return;
        }
        match page {
            ShellPage::Sessions => self.sidebar_open.set(true),
            ShellPage::Workbench => {
                self.workbench_made.set(true);
                self.workbench_open.set(true);
            }
            ShellPage::Home => self.focus_conversation(),
        }
    }

    /// Toggles the Sessions page on phones or collapses/expands the left
    /// sidebar on tablets.
    pub fn toggle_sessions(self) {
        if self.is_compact_untracked() {
            if self.page_untracked() == ShellPage::Sessions {
                self.close();
            } else {
                self.open(ShellPage::Sessions);
            }
        } else {
            self.sidebar_open.update(|open| *open = !*open);
        }
    }

    /// Toggles the Workbench page on phones, the right slide-over drawer in
    /// Medium mode, or the docked third column in Expanded mode.
    pub fn toggle_workbench(self) {
        if !self.workbench_enabled.get_untracked() {
            return;
        }
        if self.is_compact_untracked() {
            if self.page_untracked() == ShellPage::Workbench {
                self.close();
            } else {
                self.open(ShellPage::Workbench);
            }
        } else if self.workbench_open.get_untracked() {
            self.workbench_open.set(false);
        } else {
            self.workbench_made.set(true);
            self.workbench_open.set(true);
        }
    }

    /// Closes the Workbench surface in any layout mode.
    pub fn close_workbench(self) {
        if self.is_compact_untracked() {
            if self.page_untracked() == ShellPage::Workbench {
                self.close();
            }
        } else {
            self.workbench_open.set(false);
        }
    }

    /// Brings the center conversation into focus without collapsing pinned
    /// tablet columns.
    ///
    /// - `Compact`: slides back to [`ShellPage::Home`].
    /// - `Medium`: dismisses the right slide-over Workbench drawer while keeping
    ///   the left Sessions sidebar open.
    /// - `Expanded`: leaves both docked side columns undisturbed.
    pub fn focus_conversation(self) {
        match self.layout_class_untracked() {
            LayoutClass::Compact => self.close(),
            LayoutClass::Medium => self.workbench_open.set(false),
            LayoutClass::Expanded => {}
        }
    }

    /// Returns from a full-pane auxiliary page (Repo Hub, Config Center, Usage).
    ///
    /// On phones this re-opens the Sessions page; on tablets the left sidebar
    /// is already visible beside the main pane so closing the auxiliary page
    /// returns directly to the active conversation.
    pub fn return_from_aux_page(self) {
        if self.is_compact_untracked() {
            self.open(ShellPage::Sessions);
        }
    }

    /// Returns to the conversation page in Compact mode (or dismisses the
    /// Medium Workbench overlay on tablets).
    pub fn close(self) {
        if self.is_compact_untracked() {
            self.settle(ShellPage::Home);
        } else if self.layout_class_untracked() == LayoutClass::Medium {
            self.workbench_open.set(false);
        }
    }

    pub(super) fn on_back(self, on_back: impl Fn() -> bool + 'static) {
        self.on_back.replace(Some(Rc::new(on_back)));
    }

    pub(super) fn on_workbench_back(self, on_back: impl Fn() -> bool + 'static) {
        self.on_workbench_back.replace(Some(Rc::new(on_back)));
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
        if self.is_compact_untracked() {
            let page = self.page_untracked();
            let handler = match page {
                ShellPage::Sessions => self.on_sessions_back,
                ShellPage::Workbench => self.on_workbench_back,
                ShellPage::Home => self.on_back,
            };
            if !handler.get().is_some_and(|on_back| on_back()) && page != ShellPage::Home {
                self.close();
            }
            return true;
        }
        // Wide modes: unwind Workbench first, then Home overlays/aux pages,
        // then transient sidebar search/filter/selection states. Never collapse
        // the pinned sidebar on a generic system Back press.
        if self.workbench_visible_untracked() {
            if !self
                .on_workbench_back
                .get()
                .is_some_and(|on_back| on_back())
            {
                self.workbench_open.set(false);
            }
            return true;
        }
        if self.on_back.get().is_some_and(|on_back| on_back()) {
            return true;
        }
        if self.sidebar_open.get_untracked()
            && self.on_sessions_back.get().is_some_and(|on_back| on_back())
        {
            return true;
        }
        false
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
        if target != ShellPage::Home {
            self.arm(target);
        }
        if self.page.get_untracked() != target {
            dismiss_keyboard();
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
        // Do not dismiss the keyboard until the gesture actually commits to
        // changing pages, so an accidental diagonal thumb brush that bounces
        // back to Home never tears down the user's open keyboard.
        self.run.replace(self.run.get().wrapping_add(1));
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
    let mostly_horizontal = toward.abs() >= across.abs();
    let flick = toward.abs() >= theme::DRAWER_SWIPE_VELOCITY
        && toward.abs() > across.abs() * theme::DRAWER_SWIPE_STRAIGHTNESS;
    let flick_toward = flick && toward > 0.0;
    let flick_away = flick && toward < 0.0;
    if was_open {
        if flick_away || (toward < -COMMIT_SPEED && mostly_horizontal) {
            false
        } else if toward > REVERSE_SPEED {
            true
        } else {
            reveal > 1.0 - theme::DRAWER_SNAP_TRAVEL_RATIO
        }
    } else if flick_toward || (toward > COMMIT_SPEED && mostly_horizontal) {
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
    let sessions_x = reveal_sessions
        .sub(1.0)
        .mul(&pager.width)
        .mul(&pager.compact_mask);
    let workbench_x = pager
        .width
        .sub(&reveal_workbench.mul(&pager.width))
        .mul(&pager.compact_mask);
    // The conversation gives way to the page that is coming, a part of the
    // distance that page covers (Compact mode only; zeroed in multi-pane modes).
    let home_x = reveal_sessions
        .sub(&reveal_workbench)
        .mul(&pager.width)
        .mul(theme::PAGE_PARALLAX)
        .mul(&pager.compact_mask);
    let dim = reveal_sessions
        .add(&reveal_workbench)
        .mul(theme::DRAWER_BACKDROP_OPACITY)
        .mul(&pager.compact_mask);

    view()
        .flex_1()
        .relative()
        .overflow_hidden()
        .flex_row()
        .bg(theme::block_page_adaptive())
        .pan_values(Some(&pager.drag), None)
        .pan_enabled(move || pager.is_compact() && !pager.text_selecting())
        .on_pan_start(move |event: &PanEvent| {
            if pager.is_compact_untracked() {
                pager.pan_started(event);
            }
        })
        .on_pan_end(move |event: &PanEvent| {
            if pager.is_compact_untracked() {
                pager.pan_ended(event);
            }
        })
        // 1. Left column: Sessions (full-screen swipe page in Compact;
        //    persistent collapsible sidebar in Medium / Expanded).
        .child(
            view()
                .flex_col()
                .bg(theme::block_page_adaptive())
                .bind_translate_x(&sessions_x)
                .on_press(|| {})
                .style_with(move |style| match pager.layout_class() {
                    LayoutClass::Compact => {
                        let style = style
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left_0()
                            .w_full()
                            .z_index(4);
                        if pager.sessions_shown.get() {
                            style
                        } else {
                            style.hidden()
                        }
                    }
                    LayoutClass::Medium => {
                        let style = style
                            .relative()
                            .h_full()
                            .w(px(pager.sidebar_width()))
                            .flex_shrink_0()
                            .border_r_1()
                            .border_r_color(theme::hairline);
                        if pager.sidebar_open.get() {
                            style
                        } else {
                            style.hidden()
                        }
                    }
                    LayoutClass::Expanded => {
                        let style = style
                            .relative()
                            .h_full()
                            .w(px(pager.sidebar_width()))
                            .flex_shrink_0();
                        if pager.sidebar_open.get() {
                            style
                        } else {
                            style.hidden()
                        }
                    }
                })
                .child(sessions),
        )
        // 1b. Draggable sidebar split divider (Expanded mode only).
        .child(split_divider(
            "split-divider-sidebar",
            move || pager.layout_class() == LayoutClass::Expanded && pager.sidebar_open(),
            move || untracked(|| pager.sidebar_width()),
            move |start, delta| pager.set_expanded_sidebar_width(start + delta),
            move || pager.persist_pane_widths(),
        ))
        // 2. Center column: Conversation and auxiliary pages.
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .h_full()
                .flex_col()
                .accessibility_elements_hidden(move || {
                    pager.is_compact() && pager.page() != ShellPage::Home
                })
                .bind_translate_x(&home_x)
                .child(home),
        )
        // 3. Compact-mode swipe dim backdrop.
        .child(
            view()
                .absolute()
                .inset(px(0.0))
                .z_index(3)
                .bg(nsh_core::color::black())
                .bind_opacity(&dim)
                .pointer_events(PointerEvents::None),
        )
        // 4. Medium-mode right slide-over Workbench scrim (covers only the
        //    exposed canvas left of the drawer so taps outside dismiss it cleanly).
        .child(
            view()
                .test_id("workbench-overlay-backdrop")
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right(move || px(pager.workbench_width()))
                .z_index(11)
                .bg(nsh_core::color::black().opacity(theme::SHEET_BACKDROP_OPACITY * 0.65))
                .on_press(move || pager.close_workbench())
                .style_when(
                    move || {
                        pager.layout_class() != LayoutClass::Medium || !pager.workbench_visible()
                    },
                    |style| style.hidden(),
                ),
        )
        // 4b. Draggable Workbench split divider (Expanded mode only).
        .child(split_divider(
            "split-divider-workbench",
            move || pager.layout_class() == LayoutClass::Expanded && pager.workbench_visible(),
            move || untracked(|| pager.workbench_width()),
            move |start, delta| pager.set_expanded_workbench_width(start - delta),
            move || pager.persist_pane_widths(),
        ))
        // 5. Right column: Workbench (full-screen swipe page in Compact;
        //    slide-over drawer in Medium; docked third column in Expanded).
        .child(
            view()
                .flex_col()
                .bg(theme::block_page_adaptive())
                .bind_translate_x(&workbench_x)
                .on_press(|| {})
                .style_with(move |style| match pager.layout_class() {
                    LayoutClass::Compact => {
                        let style = style
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .left_0()
                            .w_full()
                            .z_index(4);
                        if pager.workbench_shown.get() {
                            style
                        } else {
                            style.hidden()
                        }
                    }
                    LayoutClass::Medium => {
                        let style = style
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right_0()
                            .w(px(pager.workbench_width()))
                            .z_index(12)
                            .border_l_1()
                            .border_l_color(theme::hairline)
                            .shadow_xl();
                        if pager.workbench_visible() {
                            style
                        } else {
                            style.hidden()
                        }
                    }
                    LayoutClass::Expanded => {
                        let style = style
                            .relative()
                            .h_full()
                            .w(px(pager.workbench_width()))
                            .flex_shrink_0();
                        if pager.workbench_visible() {
                            style
                        } else {
                            style.hidden()
                        }
                    }
                })
                .child(when(move || pager.workbench_made.get(), workbench)),
        )
}

/// Interactive 1pt hairline split divider with a generous horizontal hit-slop
/// (`13pt` grab target) for resizing docked columns in `Expanded` tablet mode.
fn split_divider(
    id: &'static str,
    visible: impl Fn() -> bool + Copy + 'static,
    read_width: impl Fn() -> f32 + 'static,
    apply_width: impl Fn(f32, f32) + 'static,
    on_commit: impl Fn() + 'static,
) -> View {
    let hovered = signal(false);
    let dragging = signal(false);
    let start_width = stored(0.0_f32);
    let on_commit = Rc::new(on_commit);
    let end_drag = {
        let on_commit = on_commit.clone();
        move |_: &ResponderEvent| {
            if dragging.get_untracked() {
                dragging.set(false);
                on_commit();
            }
        }
    };
    view()
        .test_id(id)
        .w(px(1.0))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .cursor(Cursor::ColResize)
        .hit_slop(Edges {
            left: px(6.0),
            right: px(6.0),
            ..Edges::default()
        })
        .bg(move || {
            if dragging.get() {
                theme::primary()
            } else if hovered.get() {
                theme::text_muted().opacity(0.45)
            } else {
                theme::hairline()
            }
        })
        .style_when(move || !visible(), |style| style.hidden())
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .claim_touches(TouchClaim::on_start().ask(move |request: &ClaimRequest| {
            if visible() {
                request.claim();
            }
        }))
        .keep_touches(true)
        .on_responder_grant(move |_: &ResponderEvent| {
            start_width.replace(read_width());
            dragging.set(true);
        })
        .on_responder_move(move |event: &ResponderEvent| {
            if dragging.get_untracked() {
                apply_width(start_width.get(), event.gesture.delta.x.0);
            }
        })
        .on_responder_release(end_drag.clone())
        .on_responder_terminate(end_drag)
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

    #[component]
    fn MultiPaneHarness() -> impl IntoElement {
        let pager = Pager::new();
        let home_mounts = signal(0u32);
        let sessions_mounts = signal(0u32);
        let workbench_mounts = signal(0u32);
        let workbench_back_hits = signal(0u32);
        let nested_workbench_depth = signal(1u32);
        pager.on_workbench_back(move || {
            let depth = nested_workbench_depth.get_untracked();
            if depth > 0 {
                nested_workbench_depth.set(depth - 1);
                workbench_back_hits.update(|n| *n += 1);
                true
            } else {
                false
            }
        });
        let home = {
            home_mounts.update(|n| *n += 1);
            view()
                .test_id("pane-home")
                .flex_1()
                .flex_col()
                .child(text("home-body"))
        };
        let sessions = {
            sessions_mounts.update(|n| *n += 1);
            view()
                .test_id("pane-sessions")
                .flex_1()
                .child(text("sessions-body"))
        };
        let workbench = move || {
            workbench_mounts.update(|n| *n += 1);
            view()
                .test_id("pane-workbench")
                .flex_1()
                .child(text("workbench-body"))
                .into_element()
        };
        view()
            .size_full()
            .flex_col()
            .child(
                view()
                    .h(px(36.0))
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(text(move || {
                        format!(
                            "state={:?}:{:?}:side={}:wb={}:mounts={},{},{}:wbback={}",
                            pager.layout_class(),
                            pager.page(),
                            pager.sidebar_open(),
                            pager.workbench_visible(),
                            home_mounts.get(),
                            sessions_mounts.get(),
                            workbench_mounts.get(),
                            workbench_back_hits.get(),
                        )
                    }))
                    .child(
                        nsh_base::button()
                            .test_id("btn-toggle-sidebar")
                            .on_press(move || pager.toggle_sessions())
                            .child(text("toggle-sidebar")),
                    )
                    .child(
                        nsh_base::button()
                            .test_id("btn-toggle-wb")
                            .on_press(move || pager.toggle_workbench())
                            .child(text("toggle-wb")),
                    )
                    .child(
                        nsh_base::button()
                            .test_id("btn-focus-home")
                            .on_press(move || pager.focus_conversation())
                            .child(text("focus-home")),
                    )
                    .child(
                        nsh_base::button()
                            .test_id("btn-back")
                            .on_press(move || {
                                let _ = pager.back();
                            })
                            .child(text("trigger-back")),
                    ),
            )
            .child(super::pager(pager, home, sessions, workbench))
    }

    #[test]
    fn multi_pane_layouts_and_zero_remount_across_viewport_resizes() {
        use nsh_core::geometry::Size;
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::Headless;

        let mut config = EngineConfig::new(Root::of::<MultiPaneHarness>());
        config.viewport = Size::new(px(390.0), px(844.0));
        let mut app = Headless::start(config).unwrap();

        // 1. Starts Compact on phone viewport.
        app.wait_for("state=Compact:Home:side=true:wb=false:mounts=1,1,0:wbback=0")
            .unwrap();
        let compact_home = app.screen().layout("id:pane-home").unwrap().unwrap().bounds;
        assert!((compact_home.size.width.0 - 390.0).abs() <= 1.0);

        // 2. Resize to Medium (iPad portrait 834x1194): 2 panes, zero remounts.
        app.set_viewport(Size::new(px(834.0), px(1194.0))).unwrap();
        app.wait_for("state=Medium:Home:side=true:wb=false:mounts=1,1,0:wbback=0")
            .unwrap();
        let med_side = app
            .screen()
            .layout("id:pane-sessions")
            .unwrap()
            .unwrap()
            .bounds;
        let med_home = app.screen().layout("id:pane-home").unwrap().unwrap().bounds;
        assert!(med_side.origin.x.0.abs() <= 1.0);
        assert!(
            (med_side.size.width.0 - layout::SIDEBAR_WIDTH_MEDIUM).abs() <= 2.0,
            "expected Medium sidebar width {}, got {}",
            layout::SIDEBAR_WIDTH_MEDIUM,
            med_side.size.width.0
        );
        assert!(
            (med_home.origin.x.0 - layout::SIDEBAR_WIDTH_MEDIUM).abs() <= 2.0,
            "expected Medium center x {}, got {}",
            layout::SIDEBAR_WIDTH_MEDIUM,
            med_home.origin.x.0
        );
        assert!(
            (med_home.size.width.0 - (834.0 - layout::SIDEBAR_WIDTH_MEDIUM)).abs() <= 2.0,
            "expected Medium center width {}, got {}",
            834.0 - layout::SIDEBAR_WIDTH_MEDIUM,
            med_home.size.width.0
        );

        // Open Workbench overlay in Medium mode; backdrop press closes it while keeping sidebar.
        app.press("id:btn-toggle-wb").unwrap();
        app.wait_for("state=Medium:Home:side=true:wb=true:mounts=1,1,1:wbback=0")
            .unwrap();
        let med_wb = app
            .screen()
            .layout("id:pane-workbench")
            .unwrap()
            .unwrap()
            .bounds;
        let expected_med_wb = layout::workbench_width_for(LayoutClass::Medium, 834.0);
        assert!(
            (med_wb.size.width.0 - expected_med_wb).abs() <= 2.0,
            "expected Medium overlay width {expected_med_wb}, got {}",
            med_wb.size.width.0
        );
        assert!(
            ((med_wb.origin.x.0 + med_wb.size.width.0) - 834.0).abs() <= 2.0,
            "expected Medium overlay right-aligned to 834, got {}",
            med_wb.origin.x.0 + med_wb.size.width.0
        );
        app.press("id:workbench-overlay-backdrop").unwrap();
        app.wait_for("state=Medium:Home:side=true:wb=false:mounts=1,1,1:wbback=0")
            .unwrap();

        // focus_conversation in Medium dismisses overlay Workbench without collapsing sidebar.
        app.press("id:btn-toggle-wb").unwrap();
        app.wait_for("state=Medium:Home:side=true:wb=true:mounts=1,1,1:wbback=0")
            .unwrap();
        app.press("id:btn-focus-home").unwrap();
        app.wait_for("state=Medium:Home:side=true:wb=false:mounts=1,1,1:wbback=0")
            .unwrap();

        // 3. Resize to Expanded (iPad landscape 1194x834): 3 side-by-side docked panes.
        app.set_viewport(Size::new(px(1194.0), px(834.0))).unwrap();
        app.press("id:btn-toggle-wb").unwrap();
        app.wait_for("state=Expanded:Home:side=true:wb=true:mounts=1,1,1:wbback=0")
            .unwrap();
        let exp_side = app
            .screen()
            .layout("id:pane-sessions")
            .unwrap()
            .unwrap()
            .bounds;
        let exp_home = app.screen().layout("id:pane-home").unwrap().unwrap().bounds;
        let exp_wb = app
            .screen()
            .layout("id:pane-workbench")
            .unwrap()
            .unwrap()
            .bounds;
        let expected_center =
            1194.0 - layout::SIDEBAR_WIDTH_EXPANDED - layout::WORKBENCH_WIDTH_EXPANDED - 2.0;
        assert!((exp_side.size.width.0 - layout::SIDEBAR_WIDTH_EXPANDED).abs() <= 2.0);
        assert!((exp_home.origin.x.0 - (layout::SIDEBAR_WIDTH_EXPANDED + 1.0)).abs() <= 2.0);
        assert!(
            (exp_home.size.width.0 - expected_center).abs() <= 2.0,
            "expected Expanded center width {expected_center}, got {}",
            exp_home.size.width.0
        );
        assert!((exp_wb.size.width.0 - layout::WORKBENCH_WIDTH_EXPANDED).abs() <= 2.0);
        assert!((exp_wb.origin.x.0 - (1194.0 - layout::WORKBENCH_WIDTH_EXPANDED)).abs() <= 2.0);

        // focus_conversation in Expanded keeps all 3 docked columns open.
        app.press("id:btn-focus-home").unwrap();
        app.wait_for("state=Expanded:Home:side=true:wb=true:mounts=1,1,1:wbback=0")
            .unwrap();

        // Back in Expanded unwinds nested workbench view first, then closes workbench,
        // while keeping the pinned sidebar mounted and open.
        app.press("id:btn-back").unwrap();
        app.wait_for("state=Expanded:Home:side=true:wb=true:mounts=1,1,1:wbback=1")
            .unwrap();
        app.press("id:btn-back").unwrap();
        app.wait_for("state=Expanded:Home:side=true:wb=false:mounts=1,1,1:wbback=1")
            .unwrap();

        // Re-open Workbench and collapse back to Compact (390x844): Workbench stays active
        // as ShellPage::Workbench and none of the 3 panes were ever remounted.
        app.press("id:btn-toggle-wb").unwrap();
        app.wait_for("state=Expanded:Home:side=true:wb=true:mounts=1,1,1:wbback=1")
            .unwrap();
        app.set_viewport(Size::new(px(390.0), px(844.0))).unwrap();
        app.wait_for("state=Compact:Workbench:side=true:wb=true:mounts=1,1,1:wbback=1")
            .unwrap();
    }

    #[component]
    fn ResizableSplitHarness() -> impl IntoElement {
        layout::set_preferred_pane_widths(None, None);
        let save_count = signal(0u32);
        let saved_summary = signal(String::new());
        layout::set_on_pane_widths_change(Rc::new(move |s, w| {
            save_count.update(|n| *n += 1);
            saved_summary.set(format!(
                "saved={}:{:?}:{:?}",
                save_count.get_untracked(),
                s.is_some(),
                w.is_some()
            ));
        }));
        let pager = Pager::new();
        view()
            .size_full()
            .flex_col()
            .child(
                view()
                    .h(px(36.0))
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(text(move || {
                        format!(
                            "resize-wb={}:{}",
                            pager.workbench_visible(),
                            saved_summary.get()
                        )
                    }))
                    .child(
                        nsh_base::button()
                            .test_id("btn-open-wb")
                            .on_press(move || pager.toggle_workbench())
                            .child(text("open-wb")),
                    ),
            )
            .child(super::pager(
                pager,
                view().test_id("pane-home").flex_1().child(text("home")),
                view()
                    .test_id("pane-sessions")
                    .flex_1()
                    .child(text("sessions")),
                || {
                    view()
                        .test_id("pane-workbench")
                        .flex_1()
                        .child(text("workbench"))
                        .into_element()
                },
            ))
    }

    #[test]
    fn expanded_split_dividers_resize_panes_and_persist_widths() {
        use nsh_core::geometry::{Point, Size};
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::{DragOptions, Headless};

        let mut config = EngineConfig::new(Root::of::<ResizableSplitHarness>());
        config.viewport = Size::new(px(1194.0), px(834.0));
        let mut app = Headless::start(config).unwrap();
        app.wait_for("resize-wb=false:").unwrap();
        app.press("id:btn-open-wb").unwrap();
        app.wait_for("resize-wb=true:").unwrap();

        // Drag left sidebar divider right by +44pt (296 -> 340).
        app.drag(
            "id:split-divider-sidebar",
            Point::new(px(44.0), px(0.0)),
            DragOptions::default(),
        )
        .unwrap();
        app.wait_for("resize-wb=true:saved=1:true:false").unwrap();

        let resized_side = app
            .screen()
            .layout("id:pane-sessions")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            (resized_side.size.width.0 - (layout::SIDEBAR_WIDTH_EXPANDED + 44.0)).abs() <= 4.0,
            "expected sidebar width ~{}, got {}",
            layout::SIDEBAR_WIDTH_EXPANDED + 44.0,
            resized_side.size.width.0
        );

        // Drag right Workbench divider left by -36pt (396 -> 432).
        app.drag(
            "id:split-divider-workbench",
            Point::new(px(-36.0), px(0.0)),
            DragOptions::default(),
        )
        .unwrap();
        app.wait_for("resize-wb=true:saved=2:true:true").unwrap();

        let resized_wb = app
            .screen()
            .layout("id:pane-workbench")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            (resized_wb.size.width.0 - (layout::WORKBENCH_WIDTH_EXPANDED + 36.0)).abs() <= 4.0,
            "expected workbench width ~{}, got {}",
            layout::WORKBENCH_WIDTH_EXPANDED + 36.0,
            resized_wb.size.width.0
        );
    }

    #[component]
    fn KeyboardShortcutsHarness() -> impl IntoElement {
        let pager = Pager::new();
        on_key_with("mod+b", KeyOptions::default(), move |_| {
            pager.toggle_sessions();
        });
        on_key_with("mod+j", KeyOptions::default(), move |_| {
            pager.toggle_workbench();
        });
        view().size_full().flex_col().child(super::pager(
            pager,
            view().flex_1().child(text(move || {
                format!(
                    "kbd-side={}-wb={}",
                    pager.sidebar_open(),
                    pager.workbench_visible()
                )
            })),
            view().flex_1().child(text("side")),
            || view().flex_1().child(text("wb")).into_element(),
        ))
    }

    #[test]
    fn hardware_keyboard_shortcuts_toggle_sidebar_and_workbench() {
        use nsh_core::geometry::Size;
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::Headless;

        let mut config = EngineConfig::new(Root::of::<KeyboardShortcutsHarness>());
        config.viewport = Size::new(px(1194.0), px(834.0));
        let mut app = Headless::start(config).unwrap();
        app.wait_for("kbd-side=true-wb=false").unwrap();

        app.press_key("mod+b").unwrap();
        app.wait_for("kbd-side=false-wb=false").unwrap();
        app.press_key("mod+j").unwrap();
        app.wait_for("kbd-side=false-wb=true").unwrap();
        app.press_key("mod+b").unwrap();
        app.wait_for("kbd-side=true-wb=true").unwrap();
    }
}
