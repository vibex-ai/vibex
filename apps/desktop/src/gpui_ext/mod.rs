use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, BorderStyle, Context, Element, ElementId,
    Entity, Hsla, InteractiveElement, Interactivity, IntoElement, Overflow, ParentElement, Pixels,
    PointRefinement, RenderOnce, ScrollHandle, SharedString, StatefulInteractiveElement,
    StyleRefinement, Styled, Task, WeakEntity, Window, WindowAppearance, div, px,
};
use gpui_base::Selectable;
use gpui_component::{
    Icon, InteractiveElementExt as _, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    empty::Empty,
    scroll::ScrollbarAxis,
};
use vibex_desktop_runtime::validate_external_open_url;

use crate::platform::open_external_url;

/// Activates a window after the current entity update finishes so synchronous
/// platform activation callbacks cannot re-enter the requesting entity.
pub(crate) fn defer_window_activation<T: 'static>(
    handle: impl Into<AnyWindowHandle>,
    cx: &mut Context<T>,
    activate_application: bool,
    after_activation: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    let handle = handle.into();
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| {
            window.activate_window();
            if activate_application {
                cx.activate(true);
            }
            after_activation(window, cx);
        });
    });
}

/// Removes a window after the current entity update finishes so synchronous
/// platform focus-change callbacks during window teardown cannot re-enter the
/// requesting entity.
pub(crate) fn defer_window_removal(handle: impl Into<AnyWindowHandle>, cx: &mut App) {
    let handle = handle.into();
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    });
}

/// An icon button that carries an accessible name.
///
/// GPUI attaches `aria_label` in the stateful layer, which `Button` does not
/// implement, so a button that shows only an icon is wrapped here. The wrapper
/// forwards the interactivity a trigger needs — including its selected state,
/// which is what tells a Popover the panel it owns is open.
#[derive(IntoElement)]
pub struct AccessibleButton(Button);

impl InteractiveElement for AccessibleButton {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}

impl StatefulInteractiveElement for AccessibleButton {}

impl Selectable for AccessibleButton {
    fn selected(mut self, selected: bool) -> Self {
        self.0 = self.0.selected(selected);
        self
    }

    fn is_selected(&self) -> bool {
        self.0.is_selected()
    }

    fn open(mut self, open: bool) -> Self {
        self.0 = self.0.open(open);
        self
    }

    fn is_open(&self) -> bool {
        self.0.is_open()
    }
}

impl RenderOnce for AccessibleButton {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        self.0
    }
}

pub fn button_with_aria_label(button: Button, label: impl Into<SharedString>) -> AccessibleButton {
    AccessibleButton(button).aria_label(label)
}

/// The trailing inset a scroll region reserves for the overlay scrollbar.
///
/// `overflow_y_scrollbar()` positions the bar against the scroll container's
/// *padding* box, so the container's own trailing padding is the bar's lane.
/// The bar's ink reaches this far in from that edge: gpui-base insets the thumb
/// by 4 px and widens it to 8 px while it is hovered or dragged, so 12 px is
/// the widest it ever gets. A container that insets its content by less than
/// this lets the bar cover its last column, which is what a scroll region must
/// never do.
///
/// Fixed pixels rather than `rem`, deliberately: this is not product spacing,
/// it is the width of a piece of kit geometry that does not scale with the base
/// font. If the design system ever changes the thumb's inset or width, this
/// value has to change with it.
pub const SCROLLBAR_GUTTER: Pixels = px(12.0);

/// Reserves [`SCROLLBAR_GUTTER`] on a scroll region's trailing edge.
///
/// Apply it after any other padding so the gutter wins on the trailing side:
/// `.p_2().scroll_gutter()` keeps 8 px on three sides and widens the right one
/// to the bar's lane. A region whose own padding already reaches the gutter —
/// `.p_3()`, `.p_4()`, `.px_6()` — needs no call; adding one there would double
/// the trailing inset and pull the region off its alignment spine.
pub trait ScrollGutter: Styled + Sized {
    fn scroll_gutter(self) -> Self {
        self.pr(SCROLLBAR_GUTTER)
    }

    /// Reserves the lane on both edges a two-axis bar paints against.
    ///
    /// A `ScrollbarAxis::Both` region draws a vertical bar on its trailing
    /// edge and a horizontal one along its bottom, so reserving only the
    /// trailing lane leaves the horizontal thumb over the last line of
    /// content.
    fn scroll_gutter_both(self) -> Self {
        self.pr(SCROLLBAR_GUTTER).pb(SCROLLBAR_GUTTER)
    }
}

impl<T: Styled> ScrollGutter for T {}

/// Pins an overlay scrollbar to its scroll viewport.
///
/// `ScrollableElement::scrollbar` adds the bar as one more *child* of the
/// element it is called on. When that element is the scroll region itself, the
/// bar ends up inside the node whose content is being moved: GPUI applies the
/// region's scroll offset to every descendant during prepaint, so the bar
/// travels with the rows it is supposed to be tracking. The thumb still resizes
/// correctly, because it reads the handle rather than its own bounds, but the
/// whole bar slides off the top of the viewport as soon as the reader scrolls.
///
/// This helper keeps the scroller as the real scroll area and gives the bar a
/// stationary home: an outer box that copies the scroller's own layout style
/// (`flex_1`, `size_full`, `align_self`, …) so the region still occupies the
/// same slot, and the scroller fills that box. The bar is attached to the outer
/// box, which never scrolls, so it stays put.
///
/// The box is a flex container because the scroller's percentage height then
/// resolves against a definite parent. That matters for content-sized panels:
/// a plain block whose only child is `h_full` collapses to zero, which is how
/// the previous attempts at this fix lost their height.
#[track_caller]
pub fn pinned_scrollbar<E>(
    scroller: E,
    handle: &(impl gpui_base::ScrollbarHandle + Clone),
    axis: ScrollbarAxis,
) -> AnyElement
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    PinnedScrollbarBox::new(scroller, handle, axis).into_any_element()
}

/// The box [`pinned_scrollbar`] wraps a scroller in.
///
/// The scroller stays the real scroll area, which is why every builder call
/// made *after* `.pinned_scrollbar(...)` is forwarded to it rather than to the
/// outer box. A call site keeps chaining as if the call had not happened — the
/// padding, the gap, the hover target and the rows all describe the list — so
/// forwarding is what makes the one-line swap a faithful replacement for the
/// original chain.
///
/// Forwarding the children is not a convenience. Appending them to the outer
/// box instead puts the new rows *beside* the scroll region rather than inside
/// it: the region keeps only the children it had at the call, those rows paint
/// below the clipped viewport, and the tracked handle never grows, so the list
/// stops scrolling exactly when it has the most to show. That is the defect
/// this box exists to prevent.
pub struct PinnedScrollbarBox<E> {
    /// The stationary viewport: the scroller's layout slot plus the bar.
    outer: gpui::Stateful<gpui::Div>,
    scroller: E,
    build_bar: Option<Rc<dyn Fn() -> gpui_base::Scrollbar>>,
    /// The id the bar's own view is keyed by.
    ///
    /// It has to be one per call site. Element state is keyed by global id, so
    /// a unique key per region gives every pinned region in the window its own
    /// overlay entity instead of colliding with sibling regions.
    overlay_key: gpui::ElementId,
}

/// Mounts a standalone pinned [`gpui_base::Scrollbar`] overlay in its own
/// `.cached()` [`ScrollbarOverlay`] view without observing it from the parent.
///
/// Keeping the overlay out of the scrollable content's `.cached()` view keeps
/// `Scrollbar`'s scroll-offset reads out of that content view's retained
/// dependencies, so `gpui-fast`'s `splice_cached` can splice nested animations
/// (shimmer labels, activity indicators, spinners) inside the content view
/// without rebuilding the list or rows.
pub(crate) fn mount_scrollbar_overlay(
    window: &mut Window,
    cx: &mut App,
    overlay_key: gpui::ElementId,
    build_bar: Rc<dyn Fn() -> gpui_base::Scrollbar>,
) -> AnyElement {
    type SharedBarBuilder = Rc<RefCell<Rc<dyn Fn() -> gpui_base::Scrollbar>>>;
    // Deliberately use `with_element_state` rather than `Window::use_keyed_state`:
    // `use_keyed_state` attaches `observe_keyed_state`, which observes the
    // overlay and calls `cx.notify(parent_view)` on every scrollbar fade frame
    // (`Window::request_animation_frame`), busting the parent's cache and
    // demoting scroll layers.
    //
    // Store the mutable builder slot alongside the entity handle so updating it
    // never calls `overlay.read(cx)`, `overlay.update(cx, ...)`, or `cx.notify`
    // during draw — keeping `overlay` completely out of the parent view's
    // recorded entity dependencies and preventing self-retriggering frames.
    let pending = RefCell::new(Some(build_bar));
    let overlay = window.with_global_id(overlay_key, |global_id, window| {
        window.with_element_state::<(Entity<ScrollbarOverlay>, SharedBarBuilder), _>(
            global_id,
            |state, _| match state {
                Some((entity, shared_builder)) => {
                    if let Some(build_bar) = pending.borrow_mut().take() {
                        *shared_builder.borrow_mut() = build_bar;
                    }
                    (entity.clone(), (entity, shared_builder))
                }
                None => {
                    let build_bar = pending.borrow_mut().take().expect("initial bar builder");
                    let shared_builder = Rc::new(RefCell::new(build_bar));
                    let overlay_builder = shared_builder.clone();
                    let entity = cx.new(|_| ScrollbarOverlay {
                        build_bar: overlay_builder,
                    });
                    (entity.clone(), (entity, shared_builder))
                }
            },
        )
    });
    div()
        .absolute()
        .inset_0()
        .child(overlay.cached(StyleRefinement::default().size_full()))
        .into_any_element()
}

/// A standalone pinned scrollbar overlay for a handle whose scrollable content
/// sits in a sibling `.cached()` view.
#[track_caller]
pub(crate) fn pinned_scrollbar_overlay(
    id: impl Into<gpui::ElementId>,
    handle: &(impl gpui_base::ScrollbarHandle + Clone),
    axis: ScrollbarAxis,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id = id.into();
    let overlay_key = scrollbar_overlay_key(&id);
    let bar_handle = handle.clone();
    let bar_id = id;
    let build_bar: Rc<dyn Fn() -> gpui_base::Scrollbar> = Rc::new(move || {
        gpui_base::Scrollbar::new(&bar_handle)
            .id(bar_id.clone())
            .axis(axis)
            .viewport_from_layout()
    });
    mount_scrollbar_overlay(window, cx, overlay_key, build_bar)
}

/// The key one pinned region's bar view is stored under.
///
/// Derived from the call site's element id, so two regions under the same parent
/// never share an overlay — and named, so it cannot collide with the region's own
/// element state.
fn scrollbar_overlay_key(site: &gpui::ElementId) -> gpui::ElementId {
    gpui::ElementId::NamedChild(
        std::sync::Arc::new(site.clone()),
        gpui::SharedString::new_static("scrollbar-overlay"),
    )
}

impl<E> PinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    #[track_caller]
    fn new(
        mut scroller: E,
        handle: &(impl gpui_base::ScrollbarHandle + Clone),
        axis: ScrollbarAxis,
    ) -> Self {
        let source = scroller.style().clone();
        let outer_style = StyleRefinement {
            size: source.size,
            min_size: source.min_size,
            max_size: source.max_size,
            flex_grow: source.flex_grow,
            flex_shrink: source.flex_shrink,
            flex_basis: source.flex_basis,
            align_self: source.align_self,
            ..Default::default()
        };

        // Prefer the scroller's own element id when it already has one, so a
        // helper or loop that pins multiple regions from one source line still
        // gives each region its own viewport and overlay entity. Fall back to
        // the caller's code location (propagated via `#[track_caller]` through
        // `PinnedScrollbar::pinned_scrollbar` and `pinned_scrollbar`) when the
        // scroller is unkeyed.
        let id = match scroller.interactivity().element_id.clone() {
            Some(scroller_id) => gpui::ElementId::NamedChild(
                std::sync::Arc::new(scroller_id),
                gpui::SharedString::new_static("pinned-scrollbar"),
            ),
            None => gpui::ElementId::CodeLocation(*std::panic::Location::caller()),
        };
        let overlay_key = scrollbar_overlay_key(&id);
        let outer = div()
            .id(id.clone())
            .relative()
            .flex()
            .min_h_0()
            .min_w_0()
            .refine_style(&outer_style);
        let bar_handle = handle.clone();
        let bar_id = id;
        let build_bar: Rc<dyn Fn() -> gpui_base::Scrollbar> = Rc::new(move || {
            gpui_base::Scrollbar::new(&bar_handle)
                .id(bar_id.clone())
                .axis(axis)
                .viewport_from_layout()
        });
        Self {
            outer,
            scroller: scroller.flex_1().min_h_0().min_w_0(),
            build_bar: Some(build_bar),
            overlay_key,
        }
    }
}

/// Style calls after the pin belong to the list, not to its viewport.
impl<E> Styled for PinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn style(&mut self) -> &mut StyleRefinement {
        self.scroller.style()
    }
}

/// Interactivity after the pin belongs to the list too: a hover or a wheel
/// handler added by a call site is about the rows.
impl<E> InteractiveElement for PinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn interactivity(&mut self) -> &mut Interactivity {
        self.scroller.interactivity()
    }
}

impl<E> StatefulInteractiveElement for PinnedScrollbarBox<E> where
    E: InteractiveElement + Styled + ParentElement + Element + 'static
{
}

impl<E> ParentElement for PinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.scroller.extend(elements);
    }
}

impl<E> IntoElement for PinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    type Element = gpui::ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        gpui::ViewElement::new(self)
    }
}

impl<E> RenderOnce for PinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroller = self.scroller;
        let mut outer = self.outer.child(scroller);
        if let Some(build_bar) = self.build_bar.take() {
            // The bar gets a view of its own: see [`ScrollbarOverlay`]. It is a
            // sibling placed after the scroller, so it paints over the rows,
            // and `inset_0` pins it to the viewport while
            // `viewport_from_layout` makes it measure against the same box.
            outer = outer.child(mount_scrollbar_overlay(
                window,
                cx,
                self.overlay_key,
                build_bar,
            ));
        }
        outer
    }
}

/// The bar's own render boundary.
///
/// `Scrollbar` asks for an animation frame while its fade runs, and
/// `Window::request_animation_frame` attributes the request to
/// `window.current_view()`. Painted as a child of the view that holds the
/// scroller, that view is the one a list's layer belongs to, and the layer is
/// refused for as long as the fade runs — every scrolled frame. A view of its
/// own moves the attribution off the scroller's owner, and storing a reusable
/// builder lets the overlay repaint its own fade frames independently without
/// notifying or waiting on the parent.
struct ScrollbarOverlay {
    build_bar: Rc<RefCell<Rc<dyn Fn() -> gpui_base::Scrollbar>>>,
}

impl gpui::Render for ScrollbarOverlay {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .inset_0()
            .debug_selector(|| "scrollbar-overlay".to_string())
            .child((self.build_bar.borrow())())
    }
}

/// [`pinned_scrollbar`] as a builder method, so a call site swaps one line.
///
/// Replacing `.vertical_scrollbar(&handle)` with `.pinned_scrollbar(&handle,
/// ScrollbarAxis::Vertical)` keeps the rest of the chain — and its indentation —
/// untouched, which is what makes the fix readable in review: the diff shows the
/// bar moving out of the scroller, not a re-indented block.
///
/// The returned [`PinnedScrollbarBox`] forwards `child`/`children` to the
/// scroller, so a chain can keep adding rows after it and they land in the
/// region the bar tracks.
pub trait PinnedScrollbar: InteractiveElement + Styled + ParentElement + Sized {
    /// The same bar [`pinned_scrollbar`] draws, pinned to this element's box.
    #[track_caller]
    fn pinned_scrollbar<H>(self, handle: &H, axis: ScrollbarAxis) -> PinnedScrollbarBox<Self>
    where
        H: gpui_base::ScrollbarHandle + Clone,
        Self: Element + 'static,
    {
        PinnedScrollbarBox::new(self, handle, axis)
    }

    /// Like [`Self::pinned_scrollbar`], but mounts [`gpui_base::Scrollbar`]
    /// lazily on hover or wheel interaction and unmounts it once idle.
    ///
    /// Keeping idle inline scroll regions inside `.cached()` surfaces (such as
    /// timeline detail and diff cards) free of `Scrollbar`'s scroll-offset
    /// reads preserves `gpui-fast`'s `splice_cached` across 30fps animations
    /// regardless of the platform's default scrollbar visibility mode.
    #[track_caller]
    fn lazy_pinned_scrollbar<H>(
        self,
        handle: &H,
        axis: ScrollbarAxis,
    ) -> LazyPinnedScrollbarBox<Self>
    where
        H: gpui_base::ScrollbarHandle + Clone,
        Self: Element + 'static,
    {
        LazyPinnedScrollbarBox::new(self, handle, axis)
    }
}

impl<E> PinnedScrollbar for E where E: InteractiveElement + Styled + ParentElement {}

/// How long a lazily-mounted inline scrollbar stays alive after hover leaves
/// or wheel scrolling stops, leaving room for `gpui_base::Scrollbar`'s own
/// idle delay and fade-out transition before unmounting.
const LAZY_SCROLLBAR_IDLE_DEACTIVATE: Duration = Duration::from_millis(1600);

struct LazyScrollbarOverlay {
    build_bar: Rc<RefCell<Rc<dyn Fn() -> gpui_base::Scrollbar>>>,
    active: bool,
    hovered: bool,
    idle_task: Option<Task<()>>,
}

impl LazyScrollbarOverlay {
    fn activate_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.hovered = hovered;
        if hovered {
            self.idle_task = None;
            if !self.active {
                self.active = true;
                cx.notify();
            }
        } else if self.active {
            self.schedule_idle_deactivate(cx);
        }
    }

    fn activate_scroll(&mut self, cx: &mut Context<Self>) {
        self.idle_task = None;
        if !self.active {
            self.active = true;
            cx.notify();
        }
        if !self.hovered {
            self.schedule_idle_deactivate(cx);
        }
    }

    fn schedule_idle_deactivate(&mut self, cx: &mut Context<Self>) {
        self.idle_task = Some(cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(LAZY_SCROLLBAR_IDLE_DEACTIVATE)
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.idle_task = None;
                if !this.hovered && this.active {
                    this.active = false;
                    cx.notify();
                }
            });
        }));
    }
}

impl gpui::Render for LazyScrollbarOverlay {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if !self.active {
            return gpui::Empty.into_any_element();
        }
        div()
            .absolute()
            .inset_0()
            .debug_selector(|| "scrollbar-overlay".to_string())
            .child((self.build_bar.borrow())())
            .into_any_element()
    }
}

fn mount_lazy_scrollbar_overlay(
    window: &mut Window,
    cx: &mut App,
    overlay_key: ElementId,
    build_bar: Rc<dyn Fn() -> gpui_base::Scrollbar>,
) -> (WeakEntity<LazyScrollbarOverlay>, AnyElement) {
    type SharedBarBuilder = Rc<RefCell<Rc<dyn Fn() -> gpui_base::Scrollbar>>>;
    let pending = RefCell::new(Some(build_bar));
    let overlay = window.with_global_id(overlay_key, |global_id, window| {
        window.with_element_state::<(Entity<LazyScrollbarOverlay>, SharedBarBuilder), _>(
            global_id,
            |state, _| match state {
                Some((entity, shared_builder)) => {
                    if let Some(build_bar) = pending.borrow_mut().take() {
                        *shared_builder.borrow_mut() = build_bar;
                    }
                    (entity.clone(), (entity, shared_builder))
                }
                None => {
                    let build_bar = pending.borrow_mut().take().expect("initial bar builder");
                    let shared_builder = Rc::new(RefCell::new(build_bar));
                    let overlay_builder = shared_builder.clone();
                    let entity = cx.new(|_| LazyScrollbarOverlay {
                        build_bar: overlay_builder,
                        active: false,
                        hovered: false,
                        idle_task: None,
                    });
                    (entity.clone(), (entity, shared_builder))
                }
            },
        )
    });
    let weak = overlay.downgrade();
    let element = div()
        .absolute()
        .inset_0()
        .child(overlay.cached(StyleRefinement::default().size_full()))
        .into_any_element();
    (weak, element)
}

pub struct LazyPinnedScrollbarBox<E> {
    outer: gpui::Stateful<gpui::Div>,
    scroller: E,
    build_bar: Option<Rc<dyn Fn() -> gpui_base::Scrollbar>>,
    overlay_key: ElementId,
}

impl<E> LazyPinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    #[track_caller]
    fn new(
        mut scroller: E,
        handle: &(impl gpui_base::ScrollbarHandle + Clone),
        axis: ScrollbarAxis,
    ) -> Self {
        let source = scroller.style().clone();
        let outer_style = StyleRefinement {
            size: source.size,
            min_size: source.min_size,
            max_size: source.max_size,
            flex_grow: source.flex_grow,
            flex_shrink: source.flex_shrink,
            flex_basis: source.flex_basis,
            align_self: source.align_self,
            ..Default::default()
        };
        let id = match scroller.interactivity().element_id.clone() {
            Some(scroller_id) => ElementId::NamedChild(
                std::sync::Arc::new(scroller_id),
                SharedString::new_static("lazy-pinned-scrollbar"),
            ),
            None => ElementId::CodeLocation(*std::panic::Location::caller()),
        };
        let overlay_key = scrollbar_overlay_key(&id);
        let outer = div()
            .id(id.clone())
            .relative()
            .flex()
            .min_h_0()
            .min_w_0()
            .refine_style(&outer_style);
        let bar_handle = handle.clone();
        let bar_id = id;
        let build_bar: Rc<dyn Fn() -> gpui_base::Scrollbar> = Rc::new(move || {
            gpui_base::Scrollbar::new(&bar_handle)
                .id(bar_id.clone())
                .axis(axis)
                .viewport_from_layout()
        });
        Self {
            outer,
            scroller: scroller.flex_1().min_h_0().min_w_0(),
            build_bar: Some(build_bar),
            overlay_key,
        }
    }
}

impl<E> Styled for LazyPinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn style(&mut self) -> &mut StyleRefinement {
        self.scroller.style()
    }
}

impl<E> InteractiveElement for LazyPinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn interactivity(&mut self) -> &mut Interactivity {
        self.scroller.interactivity()
    }
}

impl<E> StatefulInteractiveElement for LazyPinnedScrollbarBox<E> where
    E: InteractiveElement + Styled + ParentElement + Element + 'static
{
}

impl<E> ParentElement for LazyPinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.scroller.extend(elements);
    }
}

impl<E> IntoElement for LazyPinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    type Element = gpui::ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        gpui::ViewElement::new(self)
    }
}

impl<E> RenderOnce for LazyPinnedScrollbarBox<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroller = self.scroller;
        let mut outer = self.outer;
        if let Some(build_bar) = self.build_bar.take() {
            let (overlay_weak, overlay_element) =
                mount_lazy_scrollbar_overlay(window, cx, self.overlay_key, build_bar);
            let hover_overlay = overlay_weak.clone();
            let scroll_overlay = overlay_weak;
            outer = outer
                .on_hover(move |hovered, _, cx| {
                    let _ = hover_overlay.update(cx, |o, cx| o.activate_hover(*hovered, cx));
                })
                .on_scroll(move |_, _, cx| {
                    let _ = scroll_overlay.update(cx, |o, cx| o.activate_scroll(cx));
                })
                .child(scroller)
                .child(overlay_element);
        } else {
            outer = outer.child(scroller);
        }
        outer
    }
}

/// Vertical scroll wrapper matching `ScrollableElement::overflow_y_scrollbar()`
/// layout semantics, but mounting its [`gpui_base::Scrollbar`] lazily on hover
/// or wheel interaction so idle inline detail boxes inside `.cached()` views
/// never record scroll-offset dependencies that defeat `gpui-fast`'s
/// `splice_cached`.
#[derive(IntoElement)]
pub struct LazyScrollable<E: InteractiveElement + Styled + ParentElement + Element> {
    id: ElementId,
    element: E,
}

impl<E> Styled for LazyScrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    fn style(&mut self) -> &mut StyleRefinement {
        self.element.style()
    }
}

impl<E> ParentElement for LazyScrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.element.extend(elements);
    }
}

impl<E> InteractiveElement for LazyScrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element,
{
    fn interactivity(&mut self) -> &mut Interactivity {
        self.element.interactivity()
    }
}

impl<E> RenderOnce for LazyScrollable<E>
where
    E: InteractiveElement + Styled + ParentElement + Element + 'static,
{
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle_key = ElementId::NamedChild(
            std::sync::Arc::new(self.id.clone()),
            SharedString::new_static("lazy-scroll-handle"),
        );
        let scroll_handle = window.with_global_id(handle_key, |global_id, window| {
            window.with_element_state::<ScrollHandle, _>(global_id, |state, _| {
                let handle = state.unwrap_or_default();
                (handle.clone(), handle)
            })
        });

        let root_style = {
            let style = self.element.style();
            StyleRefinement {
                size: style.size.clone(),
                min_size: style.min_size.clone(),
                max_size: style.max_size.clone(),
                flex_grow: style.flex_grow,
                flex_shrink: style.flex_shrink,
                flex_basis: style.flex_basis,
                align_self: style.align_self,
                overflow: PointRefinement {
                    x: None,
                    y: Some(Overflow::Hidden),
                },
                ..Default::default()
            }
        };

        let root_id = self.id.clone();
        let area_id = (self.id.clone(), "area");
        let content_id = (self.id.clone(), "content");
        let scrollbar_id: ElementId = (self.id.clone(), "scrollbar").into();
        let overlay_key = scrollbar_overlay_key(&scrollbar_id);

        let mut content = self
            .element
            .id(content_id)
            .flex_none()
            .h_auto()
            .min_h_full();
        content.style().max_size.height = None;

        let bar_handle = scroll_handle.clone();
        let bar_id = scrollbar_id;
        let build_bar: Rc<dyn Fn() -> gpui_base::Scrollbar> = Rc::new(move || {
            gpui_base::Scrollbar::new(&bar_handle)
                .id(bar_id.clone())
                .axis(ScrollbarAxis::Vertical)
                .viewport_from_layout()
        });
        let (overlay_weak, overlay_element) =
            mount_lazy_scrollbar_overlay(window, cx, overlay_key, build_bar);
        let hover_overlay = overlay_weak.clone();
        let scroll_overlay = overlay_weak;

        let scroll_area = div()
            .id(area_id)
            .debug_selector(|| "lazy-scroll-area".to_string())
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(&scroll_handle)
            .lock_scroll_axis()
            .on_scroll(move |_, _, cx| {
                let _ = scroll_overlay.update(cx, |o, cx| o.activate_scroll(cx));
            })
            .child(content);

        div()
            .id(root_id)
            .size_full()
            .refine_style(&root_style)
            .relative()
            .flex()
            .flex_col()
            .on_hover(move |hovered, _, cx| {
                let _ = hover_overlay.update(cx, |o, cx| o.activate_hover(*hovered, cx));
            })
            .child(scroll_area)
            .child(overlay_element)
    }
}

pub trait LazyScrollableExt: InteractiveElement + Styled + ParentElement + Element + Sized {
    /// Makes this element vertically scrollable with a required explicit `id`
    /// (preventing shared `Location::caller()` handles) and a lazily-mounted
    /// overlay scrollbar that preserves `gpui-fast`'s `splice_cached`.
    fn overflow_y_lazy_scrollbar(self, id: impl Into<ElementId>) -> LazyScrollable<Self> {
        LazyScrollable {
            id: id.into(),
            element: self,
        }
    }
}

impl<E> LazyScrollableExt for E where E: InteractiveElement + Styled + ParentElement + Element {}

pub fn is_dark_system_appearance(cx: &App) -> bool {
    matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// [`Empty`] paints a dashed border as soon as a border width is set. Vibex's
/// empty-state cards have always used a solid hairline, so keep that look while
/// the component owns the rest of the layout.
pub fn solid_empty_border(mut empty: Empty) -> Empty {
    empty.style().border_style = Some(BorderStyle::Solid);
    empty
}

/// The 1px cue a folder tab strip paints along its bottom edge while a tab is
/// dragged over the group.
///
/// The cue is an overlay rather than a border on the strip. A border owns a
/// layout row, and the strip paints its own plate across that row, so the
/// selected tab stops one pixel short of the pane and a hairline of plate
/// separates the two — the tab no longer flows into the surface it opens.
/// Painting the cue over the strip keeps the drop target just as visible
/// without reserving any space.
pub fn tab_strip_drop_cue(color: Hsla) -> AnyElement {
    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(px(1.0))
        .bg(color)
        .into_any_element()
}

/// Documentation pages a surface inside the product links to.
pub const DOCS_SELF_HOSTED_SERVER_URL: &str = "https://vibex-ai.dev/docs/self-hosted-server";
pub const DOCS_REMOTE_MOBILE_URL: &str = "https://vibex-ai.dev/docs/remote-mobile";

/// The help affordance every surface header shares: one glyph, one hit target.
/// The glyph is a child rather than `Button::icon`, so the frame owns the size
/// and the mark keeps the exact 14px the panel's other header controls use.
const DOCS_HELP_ICON: &str = "icons/vibex/circle-question-mark.svg";
const DOCS_HELP_BUTTON_SIZE: f32 = 24.0;
const DOCS_HELP_GLYPH_SIZE: f32 = 14.0;

/// A quiet, icon-only help button that opens one documentation page.
///
/// `label` names the page for both the tooltip and AccessKit, because the icon
/// alone cannot say what pressing the button opens. The page is a compile-time
/// constant, so the external-open boundary can only reject it by programming
/// error; a header has no error lane, and the button stays available to retry.
pub fn docs_help_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    url: &'static str,
) -> Button {
    let label = label.into();
    let id: SharedString = id.into();
    Button::new(id)
        .small()
        .ghost()
        .compact()
        .flex_none()
        .size(px(DOCS_HELP_BUTTON_SIZE))
        .px_0()
        .tooltip(label.clone())
        .accessibility_label(label)
        .child(
            Icon::default()
                .path(DOCS_HELP_ICON)
                .size(px(DOCS_HELP_GLYPH_SIZE)),
        )
        .on_click(move |_, _, _| {
            let _ = validate_external_open_url(url)
                .and_then(|validated| open_external_url(&validated.url));
        })
}

/// [`gpui_base::ScrollbarHandle`] over a [`gpui::ListState`].
///
/// A `list` owns its scroll position rather than exposing a `ScrollHandle`, so
/// `pinned_scrollbar` cannot be handed one. This is the bridge: the bar reads
/// the list's own offsets and writes back through the list's own scrollbar
/// entry points, which is the same contract a `ScrollHandle` keeps.
///
/// The two directions are not symmetric. `ListState` reports where the
/// viewport starts as an item and an offset into it, so the pixel offset is
/// recovered from `scroll_px_offset_for_scrollbar`; writing takes a pixel
/// offset directly through `set_offset_from_scrollbar`. Both are what the
/// list's own bar does internally, so a drag here moves the list exactly as a
/// drag on its built-in bar would.
#[derive(Clone)]
pub struct ListScrollbarHandle {
    state: gpui::ListState,
}

impl ListScrollbarHandle {
    pub fn new(state: gpui::ListState) -> Self {
        Self { state }
    }
}

impl gpui_base::ScrollbarHandle for ListScrollbarHandle {
    fn viewport_bounds(&self) -> gpui::Bounds<gpui::Pixels> {
        self.state.viewport_bounds()
    }

    fn offset(&self) -> gpui::Point<gpui::Pixels> {
        self.state.scroll_px_offset_for_scrollbar()
    }

    fn set_offset(&self, offset: gpui::Point<gpui::Pixels>) {
        self.state.set_offset_from_scrollbar(offset);
    }

    fn content_size(&self) -> gpui::Size<gpui::Pixels> {
        (self.state.max_offset_for_scrollbar() + self.state.viewport_bounds().size.into()).into()
    }

    fn start_drag(&self) {
        self.state.scrollbar_drag_started();
    }

    fn end_drag(&self) {
        self.state.scrollbar_drag_ended();
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AssetSource as _, TestAppContext};

    use super::*;

    #[gpui::test]
    fn deferred_window_activation_releases_its_owner_before_follow_up(cx: &mut TestAppContext) {
        struct ActivationOwner {
            follow_up_count: usize,
        }

        struct EmptyWindowView;

        impl gpui::Render for EmptyWindowView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }

        let owner = cx.update(|cx| cx.new(|_| ActivationOwner { follow_up_count: 0 }));
        let main_handle: AnyWindowHandle = cx.add_window(|_, _| EmptyWindowView).into();
        let target_window = cx.add_window(|_, _| EmptyWindowView);
        let target_handle: AnyWindowHandle = target_window.into();

        cx.update(|cx| {
            let _ = main_handle.update(cx, |_, window, _| window.activate_window());
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.active_window()), Some(main_handle));

        let mut active_during_update = None;
        cx.update(|cx| {
            owner.update(cx, |_, cx| {
                let owner = owner.clone();
                defer_window_activation(target_window, cx, false, move |_, cx| {
                    owner.update(cx, |owner, cx| {
                        owner.follow_up_count += 1;
                        cx.notify();
                    });
                });
                active_during_update = cx.active_window();
            });
        });

        assert_eq!(
            active_during_update,
            Some(main_handle),
            "target window must not activate while the requesting entity is still leased"
        );
        assert_eq!(
            cx.update(|cx| cx.active_window()),
            Some(target_handle),
            "target window must activate once the requesting entity's update finishes"
        );
        assert_eq!(cx.read(|cx| owner.read(cx).follow_up_count), 1);
    }

    #[gpui::test]
    fn deferred_window_removal_waits_until_owner_update_returns(cx: &mut TestAppContext) {
        struct RemovalOwner {
            closed_count: usize,
        }

        struct EmptyWindowView;

        impl gpui::Render for EmptyWindowView {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }

        let owner = cx.update(|cx| cx.new(|_| RemovalOwner { closed_count: 0 }));
        let target_window = cx.add_window(|_, _| EmptyWindowView);
        let target_handle: AnyWindowHandle = target_window.into();

        // A synchronous observer that updates `owner` during window teardown
        // would double-lease panic if `remove_window` ran inline.
        let owner_for_close = owner.clone();
        let _subscription = cx.update(|cx| {
            cx.on_window_closed(move |cx, window_id| {
                if window_id == target_handle.window_id() {
                    owner_for_close.update(cx, |owner, cx| {
                        owner.closed_count += 1;
                        cx.notify();
                    });
                }
            })
        });

        let mut present_during_update = false;
        cx.update(|cx| {
            owner.update(cx, |_, cx| {
                defer_window_removal(target_window, cx);
                present_during_update = cx.windows().contains(&target_handle);
            });
        });

        assert!(
            present_during_update,
            "target window must stay open while the requesting entity is still leased"
        );
        assert!(
            !cx.update(|cx| cx.windows().contains(&target_handle)),
            "target window must be removed once the requesting entity's update finishes"
        );
        assert_eq!(cx.read(|cx| owner.read(cx).closed_count), 1);
    }

    /// Two pinned regions in one window must not share a bar view.
    ///
    /// Keyed state is global to the window, so one shared key meant one overlay
    /// entity: the first region to render owned the bar and every other region's
    /// bar was dropped or painted in the wrong pane (such as the Settings page
    /// scrollbar appearing on the trailing edge of the left navigation column
    /// when `PinnedScrollbar::pinned_scrollbar` lacked `#[track_caller]`).
    #[test]
    fn each_pinned_region_keys_its_own_scrollbar_overlay() {
        let handle = gpui::ScrollHandle::new();

        // Two unkeyed `.pinned_scrollbar(...)` call sites must still receive
        // distinct overlay keys via `#[track_caller]` propagation.
        let first_unkeyed = div().pinned_scrollbar(&handle, ScrollbarAxis::Vertical);
        let second_unkeyed = div().pinned_scrollbar(&handle, ScrollbarAxis::Vertical);
        assert_ne!(first_unkeyed.overlay_key, second_unkeyed.overlay_key);

        // Two keyed regions constructed through a single helper call site must
        // also receive distinct overlay keys from their own element ids.
        fn pin_with_id(
            id: &'static str,
            handle: &gpui::ScrollHandle,
        ) -> PinnedScrollbarBox<gpui::Stateful<gpui::Div>> {
            div()
                .id(id)
                .pinned_scrollbar(handle, ScrollbarAxis::Vertical)
        }
        let first_keyed = pin_with_id("settings-navigation-groups", &handle);
        let second_keyed = pin_with_id("foundation-settings-page-scroll", &handle);
        assert_ne!(first_keyed.overlay_key, second_keyed.overlay_key);
        assert_ne!(
            first_keyed.overlay_key,
            gpui::ElementId::from("settings-navigation-groups")
        );
    }

    /// An icon path that is not in the asset bundle resolves to nothing, with
    /// no error and no placeholder, so a missing registration would leave the
    /// help button invisible rather than broken.
    #[test]
    fn the_docs_help_icon_is_bundled() {
        let assets = crate::assets::VibexAssets;
        assert!(
            assets
                .load(DOCS_HELP_ICON)
                .expect("asset lookup should not fail")
                .is_some(),
            "the docs help button asks for {DOCS_HELP_ICON}, which is not in the asset bundle"
        );
    }

    /// The pages are constants, but they still cross the external-open
    /// boundary on click: a URL the boundary rejects is a button that silently
    /// does nothing.
    #[test]
    fn the_docs_help_urls_pass_the_external_open_boundary() {
        for url in [DOCS_SELF_HOSTED_SERVER_URL, DOCS_REMOTE_MOBILE_URL] {
            assert_eq!(
                validate_external_open_url(url)
                    .expect("a docs page should validate")
                    .url,
                url
            );
        }
    }
    /// Every scroll region has to keep the overlay bar off its own content.
    ///
    /// The bar is positioned against the scroll container's padding box, so a
    /// region whose trailing inset is under [`SCROLLBAR_GUTTER`] lets the bar
    /// cover its last column — a defect that is invisible in code review and
    /// only shows up in a screenshot. This walks every scroll region in the
    /// desktop crate and requires each one to reserve the gutter itself or to
    /// pad its trailing edge by at least that much already.
    ///
    /// Both builders are covered. `overflow_y_scrollbar()` positions the bar
    /// from the region's own padding; `pinned_scrollbar` draws it against the
    /// box that copies the scroller's layout, so the scroller's own trailing
    /// padding is what keeps the rows out from under it. A pinned call whose
    /// chain also carries the tracked handle is a scroller itself and is
    /// checked here; a pin chained onto an outer container is not, because the
    /// rows live in the tracked child and that child has its own check.
    ///
    /// A region whose content carries its own margins is listed in
    /// [`PADDED_BY_THEIR_CONTENT`] with the reason, so the exception is stated
    /// rather than silently skipped.
    #[test]
    fn scroll_regions_reserve_the_scrollbar_gutter() {
        /// Scroll regions whose children inset themselves by at least the
        /// gutter, so the region must not add a second one.
        const PADDED_BY_THEIR_CONTENT: [(&str, &str); 3] = [
            // Every body under this region insets itself by at least the
            // gutter, so the region must not add a second one.
            ("office_surface.rs", "render"),
            // The home body is one column inset by `.px_6()`; the region wraps
            // it directly, so the bar already clears every child.
            ("arena/mod.rs", "home_surface"),
            // Every settings page insets its own trailing edge by
            // `SETTINGS_PAGE_PADDING_X` (28px), well past the 12px gutter.
            ("app.rs", "render_page_scroll_viewport"),
        ];

        /// Builder calls that leave at least [`SCROLLBAR_GUTTER`] on the
        /// trailing edge.
        const CLEARS_THE_BAR: [&str; 12] = [
            ".scroll_gutter()",
            ".scroll_gutter_both()",
            ".p_3()",
            ".p_4()",
            ".p_5()",
            ".p_6()",
            ".p_8()",
            ".px_3()",
            ".px_4()",
            ".px_5()",
            ".px_6()",
            ".pr_3()",
        ];

        let mut offenders = Vec::new();
        for (name, source) in scroll_region_sources() {
            for (line, chain) in scroll_region_chains(source) {
                if PADDED_BY_THEIR_CONTENT
                    .iter()
                    .any(|(file, owner)| *file == name && enclosing_fn(source, line) == *owner)
                {
                    continue;
                }
                let reserved = CLEARS_THE_BAR.iter().any(|call| chain.contains(call))
                    || chain_has_wide_literal_padding(&chain);
                if !reserved {
                    offenders.push(format!("{name}:{} in {}", line, enclosing_fn(source, line)));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "these scroll regions let the overlay scrollbar cover their content; \
             add `.scroll_gutter()` after their padding:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// Source files that contain scroll regions.
    fn scroll_region_sources() -> [(&'static str, &'static str); 12] {
        [
            ("app.rs", crate::app::app_source()),
            ("code_workbench.rs", include_str!("../code_workbench.rs")),
            (
                "directory_picker.rs",
                include_str!("../directory_picker.rs"),
            ),
            (
                "local_history_import.rs",
                include_str!("../local_history_import.rs"),
            ),
            ("management.rs", include_str!("../management.rs")),
            (
                "management/provider_workspace/mod.rs",
                include_str!("../management/provider_workspace/mod.rs"),
            ),
            ("native_content.rs", include_str!("../native_content.rs")),
            ("office_surface.rs", include_str!("../office_surface.rs")),
            ("pdf_surface.rs", include_str!("../pdf_surface.rs")),
            ("usage.rs", include_str!("../usage.rs")),
            (
                "timeline_activity.rs",
                include_str!("../timeline_activity.rs"),
            ),
            ("arena/mod.rs", include_str!("../arena/mod.rs")),
        ]
    }

    /// Every vertical scroll region's builder chain, with its 1-based line.
    ///
    /// A chain is the run of `.method()` continuation lines around the call,
    /// which is where a caller's padding lives. Deliberately not "the whole
    /// statement": a statement can close several lines later and swallow the
    /// next region's padding, which would make this guard pass for the wrong
    /// reason.
    fn scroll_region_chains(source: &str) -> Vec<(usize, String)> {
        let mut chains = scroll_chains_containing(source, "overflow_y_scrollbar()");
        chains.extend(scroll_chains_containing(
            source,
            "overflow_y_lazy_scrollbar(",
        ));
        for needle in ["pinned_scrollbar(", "lazy_pinned_scrollbar("] {
            for (line, chain) in scroll_chains_containing(source, needle) {
                // A pin chained onto an outer container draws its bar against
                // that container, but the rows are in the tracked child: the
                // child's own chain is the one that must keep the lane, and it is
                // checked on its own. Only a pin whose chain is also the scroller
                // is a scroll region in its own right.
                if chain.contains(".track_scroll(") {
                    chains.push((line, chain));
                }
            }
        }
        chains
    }

    /// Every builder chain containing `needle`, with the 1-based line where
    /// `needle` sits.
    fn scroll_chains_containing(source: &str, needle: &str) -> Vec<(usize, String)> {
        let lines: Vec<&str> = source.lines().collect();
        let mut chains = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            // A source-inspection assertion names the call without making one.
            if !line.contains(needle)
                || line.trim_start().starts_with("//")
                || line.contains("contains(")
            {
                continue;
            }
            let mut start = index;
            while start > 0 {
                let previous = lines[start - 1].trim();
                if previous.starts_with('.') || previous.starts_with("//") {
                    start -= 1;
                } else {
                    break;
                }
            }
            let mut end = index;
            while end + 1 < lines.len() {
                let next = lines[end + 1].trim();
                if next.starts_with('.') || next.starts_with("//") {
                    end += 1;
                } else {
                    break;
                }
            }
            chains.push((index + 1, lines[start..=end].join(" ")));
        }
        chains
    }

    /// The name of the function a line sits in, for a legible failure.
    fn enclosing_fn(source: &str, line: usize) -> String {
        let lines: Vec<&str> = source.lines().collect();
        for candidate in lines[..line.min(lines.len())].iter().rev() {
            let trimmed = candidate.trim_start();
            for prefix in ["fn ", "pub fn ", "pub(crate) fn ", "async fn "] {
                if let Some(rest) = trimmed.strip_prefix(prefix) {
                    return rest.split('(').next().unwrap_or(rest).to_string();
                }
            }
        }
        "<top level>".to_string()
    }

    /// Whether a chain pads its trailing edge with a literal of at least the
    /// gutter, e.g. `.pr(px(16.0))`.
    fn chain_has_wide_literal_padding(chain: &str) -> bool {
        for call in [".p(px(", ".px(px(", ".pr(px("] {
            let mut rest = chain;
            while let Some(at) = rest.find(call) {
                rest = &rest[at + call.len()..];
                let digits: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '.')
                    .collect();
                if digits.parse::<f32>().is_ok_and(|value| value >= 12.0) {
                    return true;
                }
            }
        }
        false
    }

    /// The overlay bar must never be attached to the node it scrolls.
    ///
    /// GPUI applies a scroll region's offset to every descendant during
    /// prepaint. A `vertical_scrollbar`/`scrollbar` call on that same builder
    /// chain therefore puts the bar *inside* the moving content: the thumb's
    /// length stays right, because it reads the handle, but the bar itself
    /// travels upward with the rows and leaves the viewport. The symptom is a
    /// scrollbar that sits at the top (or slides out of sight) while the page
    /// below it scrolls.
    ///
    /// This walks every scroll-region source in the desktop crate and fails on
    /// any chain that both scrolls and carries the bar itself. The pinned form
    /// is [`pinned_scrollbar`], and the `overflow_*_scrollbar()` builders are
    /// fine because `Scrollable` makes the bar a sibling of the scrolling area.
    #[test]
    fn scrollbars_are_never_inside_the_node_they_scroll() {
        // Every file that owns a scroll region.
        let sources: [(&str, &str); 11] = [
            ("app.rs", crate::app::app_source()),
            ("code_workbench.rs", include_str!("../code_workbench.rs")),
            (
                "directory_picker.rs",
                include_str!("../directory_picker.rs"),
            ),
            (
                "local_history_import.rs",
                include_str!("../local_history_import.rs"),
            ),
            ("management.rs", include_str!("../management.rs")),
            (
                "management/provider_workspace/mod.rs",
                include_str!("../management/provider_workspace/mod.rs"),
            ),
            ("native_content.rs", include_str!("../native_content.rs")),
            ("office_surface.rs", include_str!("../office_surface.rs")),
            ("pdf_surface.rs", include_str!("../pdf_surface.rs")),
            ("usage.rs", include_str!("../usage.rs")),
            ("arena/mod.rs", include_str!("../arena/mod.rs")),
        ];

        let mut offenders = Vec::new();
        for (name, source) in sources {
            for needle in [
                ".vertical_scrollbar(",
                ".horizontal_scrollbar(",
                ".scrollbar(",
            ] {
                for (line, chain) in scroll_chains_containing(source, needle) {
                    if chain.contains(".track_scroll(")
                        || chain.contains(".overflow_y_scroll()")
                        || chain.contains(".overflow_x_scroll()")
                        || chain.contains(".overflow_scroll()")
                    {
                        offenders.push(format!(
                            "{name}:{line} in {} attaches a scrollbar and scrolls the same node",
                            enclosing_fn(source, line)
                        ));
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "these scroll regions attach the overlay bar to the node it scrolls, \
             so the bar rides up with the content; wrap them in \
             `pinned_scrollbar(...)` instead:\n  {}",
            offenders.join("\n  ")
        );
    }

    mod pinned_scrollbar_probe {
        use gpui::{
            Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
            ScrollHandle, StatefulInteractiveElement as _, Styled as _, TestAppContext, Window,
            div, prelude::*, px,
        };
        use gpui_component::{h_flex, v_flex};

        use super::super::{PinnedScrollbar as _, ScrollGutter as _, pinned_scrollbar};

        /// A content-sized panel whose body scrolls: the shape that used to let
        /// the bar ride up with the rows.
        struct Probe {
            scroll: ScrollHandle,
        }

        impl Render for Probe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let rows = (0..20)
                    .map(|ix| {
                        div().h(px(20.0)).flex_none().when(ix == 19, |row| {
                            row.debug_selector(|| "pinned-last-row".to_string())
                        })
                    })
                    .collect::<Vec<_>>();
                let body = v_flex()
                    .id("pinned-probe-scroll")
                    .w_full()
                    .min_h_0()
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .children(rows);
                v_flex()
                    .w(px(240.0))
                    .max_h(px(160.0))
                    .min_h_0()
                    .overflow_hidden()
                    .p_2()
                    .child(div().h(px(20.0)).flex_none())
                    .child(pinned_scrollbar(
                        body,
                        &self.scroll,
                        gpui_component::scroll::ScrollbarAxis::Vertical,
                    ))
                    .child(
                        div()
                            .debug_selector(|| "pinned-probe-footer".to_string())
                            .h(px(20.0))
                            .flex_none(),
                    )
            }
        }

        /// The bar stays over the viewport while the content moves under it.
        ///
        /// This is the regression the fix exists for: with the bar attached to
        /// the scrolling node, its overlay travelled from y=28 to y=-92 during
        /// the same wheel event that scrolled the rows.
        #[gpui::test]
        fn the_pinned_bar_stays_put_while_the_content_scrolls(cx: &mut TestAppContext) {
            cx.update(gpui_component::init);
            let (_, cx) = cx.add_window_view(|_, _| Probe {
                scroll: ScrollHandle::new(),
            });
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();

            let before = cx
                .debug_bounds("scrollbar-overlay")
                .expect("the region should own a scrollbar");
            let row_before = cx
                .debug_bounds("pinned-last-row")
                .expect("the last row should be laid out")
                .origin
                .y;

            cx.simulate_event(gpui::ScrollEvent {
                position: gpui::point(px(40.0), px(40.0)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-120.0))),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
                ..Default::default()
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });

            let after = cx
                .debug_bounds("scrollbar-overlay")
                .expect("the region should still own a scrollbar");
            let row_after = cx
                .debug_bounds("pinned-last-row")
                .expect("the last row should still be laid out")
                .origin
                .y;

            assert!(
                row_after < row_before,
                "the wheel should move the content: {row_before:?} -> {row_after:?}"
            );
            assert_eq!(
                before.origin, after.origin,
                "the bar must stay on the viewport while the content scrolls"
            );
        }

        /// The shape every call site actually uses: the list keeps chaining
        /// after `.pinned_scrollbar(...)`, so its rows are appended to the
        /// value the builder returns.
        struct ChainedProbe {
            scroll: ScrollHandle,
        }

        impl Render for ChainedProbe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                v_flex()
                    .w(px(240.0))
                    .max_h(px(160.0))
                    .min_h_0()
                    .overflow_hidden()
                    .p_2()
                    .child(
                        v_flex()
                            .id("chained-probe-scroll")
                            .debug_selector(|| "chained-probe-scroll".to_string())
                            .w_full()
                            .min_h_0()
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .pinned_scrollbar(
                                &self.scroll,
                                gpui_component::scroll::ScrollbarAxis::Vertical,
                            )
                            .children((0..20).map(|ix| {
                                div().h(px(20.0)).flex_none().when(ix == 19, |row| {
                                    row.debug_selector(|| "chained-last-row".to_string())
                                })
                            })),
                    )
            }
        }

        /// A row appended after the pin belongs to the scroll area.
        ///
        /// The builder used to return the wrapper, so those rows landed beside
        /// the viewport instead of inside it: they painted below the clipping
        /// box, the tracked handle never grew, and the menu could not scroll.
        #[gpui::test]
        fn rows_appended_after_the_pin_scroll_with_the_list(cx: &mut TestAppContext) {
            cx.update(gpui_component::init);
            let (_, cx) = cx.add_window_view(|_, _| ChainedProbe {
                scroll: ScrollHandle::new(),
            });
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();

            let viewport = cx
                .debug_bounds("chained-probe-scroll")
                .expect("the list should be laid out");
            let row_before = cx
                .debug_bounds("chained-last-row")
                .expect("the appended row should be laid out")
                .origin
                .y;
            assert!(
                cx.debug_bounds("scrollbar-overlay").is_some(),
                "the pinned region should still own its bar"
            );

            cx.simulate_event(gpui::ScrollEvent {
                position: gpui::point(px(40.0), px(40.0)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-120.0))),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
                ..Default::default()
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });

            let row_after = cx
                .debug_bounds("chained-last-row")
                .expect("the appended row should still be laid out")
                .origin
                .y;
            assert!(
                row_after < row_before,
                "the appended rows must be inside the scroll area: \
                 {row_before:?} -> {row_after:?}"
            );
            assert!(
                row_after >= viewport.origin.y,
                "the last row must not sit above the region that clips it"
            );
        }

        /// A pinned list whose rows end in a control at the region's edge.
        struct GutterProbe {
            scroll: ScrollHandle,
        }

        impl Render for GutterProbe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                v_flex()
                    .w(px(260.0))
                    .h(px(120.0))
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .id("gutter-probe-scroll")
                            .debug_selector(|| "gutter-probe-scroll".to_string())
                            .w_full()
                            .min_h_0()
                            .flex_1()
                            .scroll_gutter()
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .pinned_scrollbar(
                                &self.scroll,
                                gpui_component::scroll::ScrollbarAxis::Vertical,
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_h_0()
                                    // The row ends in a control flush with the
                                    // region's trailing edge — the shape of a
                                    // member's remove button.
                                    .child(
                                        h_flex().w_full().justify_end().child(
                                            div()
                                                .debug_selector(|| {
                                                    "gutter-probe-trailing".to_string()
                                                })
                                                .w(px(16.0))
                                                .h(px(16.0)),
                                        ),
                                    )
                                    .children(
                                        (0..20).map(|_| div().h(px(20.0)).flex_none().w_full()),
                                    ),
                            ),
                    )
            }
        }

        /// The pinned bar keeps clear of the trailing control.
        ///
        /// This is the exact defect in the Members card: a pinned list whose
        /// rows end in a remove button had its thumb drawn 16px inside the
        /// card, over the button. The gutter has to move the rows out from
        /// under the bar, so the trailing control's right edge stays to the
        /// left of the bar's ink.
        #[gpui::test]
        fn the_pinned_bar_clears_the_rows_trailing_control(cx: &mut TestAppContext) {
            cx.update(gpui_component::init);
            let (_, cx) = cx.add_window_view(|_, _| GutterProbe {
                scroll: ScrollHandle::new(),
            });
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();

            let region = cx
                .debug_bounds("gutter-probe-scroll")
                .expect("the region should be laid out");
            let trailing = cx
                .debug_bounds("gutter-probe-trailing")
                .expect("the trailing control should be laid out");
            assert!(
                cx.debug_bounds("scrollbar-overlay").is_some(),
                "the region should own its bar"
            );
            // gpui-base insets the thumb 4px and lets it grow to 8px wide, so
            // the bar's ink reaches 12px in from the trailing edge.
            assert!(
                f32::from(region.right() - trailing.right()) >= 12.0,
                "the row must stop before the bar's lane: region={region:?} \
                 trailing={trailing:?}"
            );
        }

        /// Two sibling scroll regions inside one view — the exact shape of the
        /// Settings dialog (a navigation rail beside a scrollable page).
        struct TwoColumnProbe {
            left_scroll: ScrollHandle,
            right_scroll: ScrollHandle,
        }

        impl Render for TwoColumnProbe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                h_flex()
                    .id("two-col-root")
                    .w(px(520.0))
                    .h(px(200.0))
                    .overflow_hidden()
                    .child(
                        v_flex()
                            .w(px(160.0))
                            .h_full()
                            .flex_none()
                            .overflow_hidden()
                            .child(
                                v_flex()
                                    .id("two-col-left")
                                    .debug_selector(|| "two-col-left".to_string())
                                    .w_full()
                                    .flex_1()
                                    .min_h_0()
                                    .track_scroll(&self.left_scroll)
                                    .overflow_y_scroll()
                                    .pinned_scrollbar(
                                        &self.left_scroll,
                                        gpui_component::scroll::ScrollbarAxis::Vertical,
                                    )
                                    .scroll_gutter()
                                    .children((0..3).map(|_| div().h(px(20.0)).flex_none())),
                            ),
                    )
                    .child(
                        v_flex().h_full().flex_1().min_w_0().min_h_0().child(
                            div()
                                .id("two-col-right")
                                .debug_selector(|| "two-col-right".to_string())
                                .w_full()
                                .h_full()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .track_scroll(&self.right_scroll)
                                .overflow_y_scroll()
                                .pinned_scrollbar(
                                    &self.right_scroll,
                                    gpui_component::scroll::ScrollbarAxis::Vertical,
                                )
                                .child(
                                    v_flex()
                                        .w_full()
                                        .children((0..40).map(|_| div().h(px(20.0)).flex_none())),
                                ),
                        ),
                    )
            }
        }

        /// The right pane's scrollbar must stay on the right pane's trailing
        /// edge instead of being stolen by the left navigation column's overlay.
        #[gpui::test]
        fn two_pinned_regions_in_one_view_keep_their_own_scrollbars(cx: &mut TestAppContext) {
            cx.update(gpui_component::init);
            let (probe, cx) = cx.add_window_view(|_, _| TwoColumnProbe {
                left_scroll: ScrollHandle::new(),
                right_scroll: ScrollHandle::new(),
            });
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();

            let left = cx
                .debug_bounds("two-col-left")
                .expect("left column should be laid out");
            let right = cx
                .debug_bounds("two-col-right")
                .expect("right column should be laid out");
            assert!(
                right.right() > left.right(),
                "right column must sit to the right of left column: left={left:?} right={right:?}"
            );

            // Scroll the right column slightly so its overlay scrollbar is active.
            cx.simulate_event(gpui::ScrollEvent {
                position: right.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-20.0))),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
                ..Default::default()
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            let after_wheel = probe.read_with(cx, |probe, _| probe.right_scroll.offset().y);
            assert!(
                after_wheel < px(0.0),
                "wheel should scroll the right column: offset={after_wheel:?}"
            );

            // Clicking the trailing edge of the left column must not drive the
            // right column's scrollbar.
            let left_track = gpui::point(left.right() - px(6.0), left.bottom() - px(16.0));
            cx.simulate_mouse_move(left_track, None, Default::default());
            cx.simulate_mouse_down(left_track, gpui::MouseButton::Left, Default::default());
            cx.simulate_mouse_up(left_track, gpui::MouseButton::Left, Default::default());
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            let after_left_click = probe.read_with(cx, |probe, _| probe.right_scroll.offset().y);
            assert_eq!(
                after_left_click, after_wheel,
                "clicking the left column's trailing edge must not move the right column's scroll"
            );

            // Clicking the trailing edge of the right column must hit the right
            // column's own scrollbar track and jump further down.
            let right_track = gpui::point(right.right() - px(6.0), right.bottom() - px(16.0));
            cx.simulate_mouse_move(right_track, None, Default::default());
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.simulate_mouse_down(right_track, gpui::MouseButton::Left, Default::default());
            cx.simulate_mouse_up(right_track, gpui::MouseButton::Left, Default::default());
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            let after_right_click = probe.read_with(cx, |probe, _| probe.right_scroll.offset().y);
            assert!(
                after_right_click < after_wheel,
                "clicking the right column's trailing edge should scroll the right column: \
                 before={after_wheel:?} after={after_right_click:?}"
            );
        }

        /// Scrolling and scrollbar fade animation frames must repaint only
        /// `ScrollbarOverlay`, never notifying the parent view that mounted
        /// `.pinned_scrollbar(...)` and never rebuilding a `.cached()` list
        /// view inside it.
        #[gpui::test]
        fn pinned_scrollbar_overlay_fade_does_not_rebuild_parent_view(cx: &mut TestAppContext) {
            use std::cell::Cell;
            use std::rc::Rc;
            use std::time::Duration;

            use gpui::{AppContext as _, Entity, StyleRefinement};

            struct CachedScrollList {
                scroll: ScrollHandle,
                renders: Rc<Cell<usize>>,
            }

            impl Render for CachedScrollList {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                    self.renders.set(self.renders.get() + 1);
                    v_flex()
                        .id("fade-probe-list")
                        .debug_selector(|| "fade-probe-list".to_string())
                        .size_full()
                        .track_scroll(&self.scroll)
                        .overflow_y_scroll()
                        .children((0..40).map(|_| div().h(px(20.0)).flex_none()))
                }
            }

            struct FadeParent {
                scroll: ScrollHandle,
                list: Entity<CachedScrollList>,
                renders: Rc<Cell<usize>>,
            }

            impl Render for FadeParent {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                    self.renders.set(self.renders.get() + 1);
                    div()
                        .id("fade-probe-container")
                        .w(px(240.0))
                        .h(px(120.0))
                        .flex()
                        .flex_col()
                        .child(
                            self.list
                                .clone()
                                .cached(StyleRefinement::default().size_full()),
                        )
                        .pinned_scrollbar(
                            &self.scroll,
                            gpui_component::scroll::ScrollbarAxis::Vertical,
                        )
                }
            }

            cx.update(gpui_component::init);
            let parent_renders = Rc::new(Cell::new(0));
            let list_renders = Rc::new(Cell::new(0));
            let parent_notifications = Rc::new(Cell::new(0));
            let (parent, cx) = cx.add_window_view(|_, cx| {
                let scroll = ScrollHandle::new();
                let list = cx.new(|_| CachedScrollList {
                    scroll: scroll.clone(),
                    renders: list_renders.clone(),
                });
                FadeParent {
                    scroll,
                    list,
                    renders: parent_renders.clone(),
                }
            });
            let notif_counter = parent_notifications.clone();
            cx.update(|_, cx| {
                cx.observe(&parent, move |_, _| {
                    notif_counter.set(notif_counter.get() + 1);
                })
                .detach();
            });
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
            assert_eq!(parent_renders.get(), 1);
            assert_eq!(list_renders.get(), 1);

            let list_bounds = cx
                .debug_bounds("fade-probe-list")
                .expect("scroll list should be laid out");
            cx.simulate_event(gpui::ScrollEvent {
                position: list_bounds.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-40.0))),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
                ..Default::default()
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            let after_wheel_list_renders = list_renders.get();
            for _ in 0..4 {
                cx.background_executor
                    .advance_clock(Duration::from_millis(100));
                cx.run_until_parked();
                cx.update(|window, cx| {
                    let _ = window.draw(cx);
                });
            }
            assert_eq!(
                parent_notifications.get(),
                0,
                "scrollbar fade frames must never notify the parent view"
            );
            assert_eq!(
                list_renders.get(),
                after_wheel_list_renders,
                "scrollbar fade frames must not rebuild the cached scroll list view"
            );

            // Once the fade finishes, steady-state draws must not self-retrigger.
            cx.background_executor.advance_clock(Duration::from_secs(3));
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            let settled_parent_renders = parent_renders.get();
            cx.background_executor
                .advance_clock(Duration::from_millis(200));
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            assert_eq!(
                parent_renders.get(),
                settled_parent_renders,
                "settled pinned scrollbar must not retrigger parent renders"
            );
        }

        /// Mounting `pinned_scrollbar_overlay` as a sibling outside a
        /// `.cached()` scrollable content view keeps `Scrollbar`'s offset
        /// reads out of the content view so `gpui-fast`'s `splice_cached` can
        /// splice nested animations in place without rebuilding the list.
        #[gpui::test]
        fn sibling_scrollbar_overlay_allows_cached_content_view_to_splice_nested_animations(
            cx: &mut TestAppContext,
        ) {
            use std::cell::{Cell, RefCell};
            use std::rc::Rc;

            use gpui::{AppContext as _, Entity, StyleRefinement};

            use crate::gpui_ext::pinned_scrollbar_overlay;

            struct TickerView {
                renders: Rc<Cell<usize>>,
                tick: usize,
            }

            impl Render for TickerView {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                    self.renders.set(self.renders.get() + 1);
                    div().size_full().child(format!("tick-{}", self.tick))
                }
            }

            struct ScrollContentView {
                scroll: ScrollHandle,
                ticker: Entity<TickerView>,
                renders: Rc<Cell<usize>>,
            }

            impl Render for ScrollContentView {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                    self.renders.set(self.renders.get() + 1);
                    v_flex()
                        .id("splice-content-list")
                        .size_full()
                        .track_scroll(&self.scroll)
                        .overflow_y_scroll()
                        .child(
                            self.ticker
                                .clone()
                                .cached(StyleRefinement::default().w_full().h(px(24.0))),
                        )
                        .children((0..30).map(|_| div().h(px(20.0)).flex_none()))
                }
            }

            struct ShellView {
                scroll: ScrollHandle,
                content: Entity<ScrollContentView>,
            }

            impl Render for ShellView {
                fn render(
                    &mut self,
                    window: &mut Window,
                    cx: &mut Context<Self>,
                ) -> impl IntoElement {
                    div()
                        .relative()
                        .w(px(240.0))
                        .h(px(120.0))
                        .flex()
                        .flex_col()
                        .child(
                            self.content
                                .clone()
                                .cached(StyleRefinement::default().size_full()),
                        )
                        .child(pinned_scrollbar_overlay(
                            "splice-test-bar",
                            &self.scroll,
                            gpui_component::scroll::ScrollbarAxis::Vertical,
                            window,
                            cx,
                        ))
                }
            }

            cx.update(gpui_component::init);
            let content_renders = Rc::new(Cell::new(0));
            let ticker_renders = Rc::new(Cell::new(0));
            let ticker_slot: Rc<RefCell<Option<Entity<TickerView>>>> = Rc::new(RefCell::new(None));
            let (_, cx) = cx.add_window_view(|_, cx| {
                let scroll = ScrollHandle::new();
                let ticker = cx.new(|_| TickerView {
                    renders: ticker_renders.clone(),
                    tick: 0,
                });
                *ticker_slot.borrow_mut() = Some(ticker.clone());
                let content = cx.new(|_| ScrollContentView {
                    scroll: scroll.clone(),
                    ticker,
                    renders: content_renders.clone(),
                });
                ShellView { scroll, content }
            });
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
            assert_eq!(content_renders.get(), 1);
            assert_eq!(ticker_renders.get(), 1);

            let ticker = ticker_slot.borrow().clone().expect("ticker mounted");
            cx.update(|_, cx| {
                ticker.update(cx, |this, cx| {
                    this.tick += 1;
                    cx.notify();
                });
            });
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();

            assert_eq!(ticker_renders.get(), 2, "nested ticker must repaint");
            assert_eq!(
                content_renders.get(),
                1,
                "cached scroll content view must splice the nested ticker without rebuilding itself"
            );
        }

        #[gpui::test]
        fn lazy_scrollable_mounts_bar_on_scroll_and_unmounts_when_idle(cx: &mut TestAppContext) {
            use super::super::LazyScrollableExt as _;
            use std::time::Duration;

            struct LazyProbe;

            impl Render for LazyProbe {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                    div().pt(px(24.0)).pl(px(24.0)).w(px(260.0)).child(
                        v_flex()
                            .min_w_0()
                            .max_h(px(120.0))
                            .overflow_y_lazy_scrollbar("lazy-probe-box")
                            .scroll_gutter()
                            .children((0..20).map(|ix| {
                                div().h(px(20.0)).flex_none().when(ix == 19, |row| {
                                    row.debug_selector(|| "lazy-last-row".to_string())
                                })
                            })),
                    )
                }
            }

            cx.update(gpui_component::init);
            let (_, cx) = cx.add_window_view(|_, _| LazyProbe);
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();

            // Idle lazy scroll region must NOT mount `gpui_base::Scrollbar`
            // (keeping `note_offset_read` out of enclosing `.cached()` views).
            assert!(
                cx.debug_bounds("scrollbar-overlay").is_none(),
                "idle lazy scroll region must not mount scrollbar-overlay"
            );
            let row_before = cx
                .debug_bounds("lazy-last-row")
                .expect("last row should be laid out")
                .origin
                .y;

            // Wheel scrolling works immediately on the first pixel AND mounts
            // the overlay scrollbar.
            cx.simulate_event(gpui::ScrollEvent {
                position: gpui::point(px(60.0), px(60.0)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-120.0))),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
                ..Default::default()
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });

            let row_after = cx
                .debug_bounds("lazy-last-row")
                .expect("last row should remain laid out")
                .origin
                .y;
            assert!(
                row_after < row_before,
                "wheel must scroll lazy region immediately: {row_before:?} -> {row_after:?}"
            );
            assert!(
                cx.debug_bounds("scrollbar-overlay").is_some(),
                "scrolling must mount scrollbar-overlay"
            );

            // After the idle grace period, the bar unmounts so splice_cached
            // resumes hitting on enclosing `.cached()` views.
            cx.background_executor
                .advance_clock(Duration::from_millis(2000));
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            assert!(
                cx.debug_bounds("scrollbar-overlay").is_none(),
                "scrollbar-overlay must unmount after idle timeout"
            );
        }

        #[gpui::test]
        fn lazy_scrollable_stays_unmounted_while_idle_under_always_scrollbar_mode(
            cx: &mut TestAppContext,
        ) {
            use super::super::LazyScrollableExt as _;
            use std::time::Duration;

            struct LazyAlwaysProbe;

            impl Render for LazyAlwaysProbe {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                    div().pt(px(24.0)).pl(px(24.0)).w(px(260.0)).child(
                        v_flex()
                            .min_w_0()
                            .max_h(px(120.0))
                            .overflow_y_lazy_scrollbar("lazy-always-probe-box")
                            .scroll_gutter()
                            .children((0..20).map(|_| div().h(px(20.0)).flex_none())),
                    )
                }
            }

            cx.update(gpui_component::init);
            cx.update(|cx| {
                gpui_component::Theme::set_scrollbar_mode(
                    gpui_component::scroll::ScrollbarMode::Always,
                    cx,
                );
            });
            let (_, cx) = cx.add_window_view(|_, _| LazyAlwaysProbe);
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();

            assert!(
                cx.debug_bounds("scrollbar-overlay").is_none(),
                "idle lazy scroll region must stay unmounted even under ScrollbarMode::Always"
            );

            cx.simulate_event(gpui::ScrollEvent {
                position: gpui::point(px(60.0), px(60.0)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-120.0))),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
                ..Default::default()
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            assert!(
                cx.debug_bounds("scrollbar-overlay").is_some(),
                "scrolling must mount scrollbar-overlay under ScrollbarMode::Always"
            );

            cx.background_executor
                .advance_clock(Duration::from_millis(2000));
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            assert!(
                cx.debug_bounds("scrollbar-overlay").is_none(),
                "scrollbar-overlay must unmount after idle timeout under ScrollbarMode::Always"
            );
        }

        /// Driving programmatic `ListState::scroll_to` steps from
        /// `window.on_next_frame` (outside the `.cached()` surface's `render()`)
        /// avoids `gpui-fast 0.1.24`'s `try_splice_prepaint` rollback path and
        /// never corrupts nested `.cached()` row paint ranges (`retained.rs:442:26`),
        /// even after real wheel scrolling promotes the list to a scroll layer
        /// while row heights grow and a sibling `.cached()` row animates.
        #[gpui::test]
        fn pinned_scrollbar_overlay_with_on_next_frame_list_scroll_keeps_retained_paint_ranges_valid(
            cx: &mut TestAppContext,
        ) {
            use std::cell::{Cell, RefCell};
            use std::rc::Rc;

            use gpui::{
                AppContext as _, Entity, ListAlignment, ListOffset, ListState, ScrollDelta,
                ScrollEvent, StyleRefinement, TouchPhase, list, point,
            };

            use crate::gpui_ext::pinned_scrollbar_overlay;

            struct RowView;
            impl Render for RowView {
                fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                    div().size_full().bg(gpui::blue()).child("row")
                }
            }

            struct AnimRowView {
                animate: Rc<Cell<bool>>,
            }
            impl Render for AnimRowView {
                fn render(
                    &mut self,
                    window: &mut Window,
                    _: &mut Context<Self>,
                ) -> impl IntoElement {
                    if self.animate.get() {
                        window.request_animation_frame();
                    }
                    div().size_full().bg(gpui::yellow()).child("anim")
                }
            }

            struct ListSurfaceView {
                list_state: ListState,
                row_view: Entity<RowView>,
                anim_view: Entity<AnimRowView>,
                remaining_steps: Rc<Cell<u32>>,
                grown: Rc<Cell<bool>>,
            }

            impl Render for ListSurfaceView {
                fn render(
                    &mut self,
                    window: &mut Window,
                    cx: &mut Context<Self>,
                ) -> impl IntoElement {
                    if self.remaining_steps.get() > 0 {
                        let owner = cx.entity_id();
                        let list_state = self.list_state.clone();
                        let remaining_steps = self.remaining_steps.clone();
                        let grown = self.grown.clone();
                        window.on_next_frame(move |_, cx| {
                            let left = remaining_steps.get();
                            if left > 0 {
                                remaining_steps.set(left - 1);
                                grown.set(true);
                                let top = list_state.logical_scroll_top();
                                list_state.scroll_to(ListOffset {
                                    item_ix: top.item_ix + 1,
                                    offset_in_item: px(0.0),
                                });
                                cx.notify(owner);
                            }
                        });
                    }
                    let row_view = self.row_view.clone();
                    let anim_view = self.anim_view.clone();
                    let extra_h = if self.grown.get() { px(36.0) } else { px(24.0) };
                    div().size_full().bg(gpui::green()).child(
                        list(self.list_state.clone(), move |ix, _, _| {
                            if ix == 2 {
                                row_view
                                    .clone()
                                    .cached(StyleRefinement::default().w_full().h(px(24.0)))
                                    .into_any_element()
                            } else if ix == 3 {
                                anim_view
                                    .clone()
                                    .cached(StyleRefinement::default().w_full().h(px(24.0)))
                                    .into_any_element()
                            } else {
                                div()
                                    .w_full()
                                    .h(if ix == 4 { extra_h } else { px(24.0) })
                                    .child(format!("row-{ix}"))
                                    .into_any_element()
                            }
                        })
                        .size_full(),
                    )
                }
            }

            struct ShellView {
                list_state: ListState,
                surface: Entity<ListSurfaceView>,
            }

            impl Render for ShellView {
                fn render(
                    &mut self,
                    window: &mut Window,
                    cx: &mut Context<Self>,
                ) -> impl IntoElement {
                    div()
                        .relative()
                        .w(px(240.0))
                        .h(px(160.0))
                        .bg(gpui::red())
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .relative()
                                .w(px(240.0))
                                .h(px(120.0))
                                .child(
                                    self.surface
                                        .clone()
                                        .cached(StyleRefinement::default().size_full()),
                                )
                                .child(pinned_scrollbar_overlay(
                                    "safe-on-next-frame-list-bar",
                                    &self.list_state,
                                    gpui_component::scroll::ScrollbarAxis::Vertical,
                                    window,
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .h(px(40.0))
                                .children((0..80).map(|i| div().child(format!("c{i}")))),
                        )
                }
            }

            cx.update(gpui_component::init);
            let remaining_steps = Rc::new(Cell::new(0));
            let grown = Rc::new(Cell::new(false));
            let animate = Rc::new(Cell::new(false));
            let surface_slot: Rc<RefCell<Option<Entity<ListSurfaceView>>>> =
                Rc::new(RefCell::new(None));
            let anim_slot: Rc<RefCell<Option<Entity<AnimRowView>>>> = Rc::new(RefCell::new(None));
            let (shell, cx) = cx.add_window_view(|_, cx| {
                let list_state = ListState::new(30, ListAlignment::Top, px(0.0)).measure_all();
                let row_view = cx.new(|_| RowView);
                let anim_view = cx.new(|_| AnimRowView {
                    animate: animate.clone(),
                });
                *anim_slot.borrow_mut() = Some(anim_view.clone());
                let surface = cx.new(|_| ListSurfaceView {
                    list_state: list_state.clone(),
                    row_view,
                    anim_view,
                    remaining_steps: remaining_steps.clone(),
                    grown: grown.clone(),
                });
                *surface_slot.borrow_mut() = Some(surface.clone());
                ShellView {
                    list_state,
                    surface,
                }
            });
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            // Consecutive wheel events promote `gpui::list` to a scroll layer.
            for _ in 0..3 {
                cx.simulate_event(ScrollEvent {
                    position: point(px(100.0), px(60.0)),
                    delta: ScrollDelta::Pixels(point(px(0.0), px(-8.0))),
                    touch_phase: TouchPhase::Moved,
                    ..Default::default()
                });
            }
            let surface = surface_slot.borrow().clone().unwrap();
            let anim = anim_slot.borrow().clone().unwrap();
            remaining_steps.set(2);
            animate.set(true);
            cx.update(|_, cx| {
                surface.update(cx, |_, cx| cx.notify());
                anim.update(cx, |_, cx| cx.notify());
            });
            for _ in 0..4 {
                cx.update(|window, cx| {
                    window.simulate_next_frame(cx);
                    let _ = window.draw(cx);
                });
            }
            // Rebuild outer `ShellView` so it reuses `ListSurfaceView`
            // (`RetainedSubtrees::finish_frame` at `retained.rs:583`).
            animate.set(false);
            cx.update(|_, cx| shell.update(cx, |_, cx| cx.notify()));
            assert_eq!(remaining_steps.get(), 0);
        }
    }
}
