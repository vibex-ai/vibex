//! Responsive layout classification and wide-screen width bounds.
//!
//! Phones stay compact (single-column three-page pager), while tablets,
//! unfolded foldables, and wide multitasking windows need bounded readable
//! columns, horizontal safe-area clearance (landscape cutouts and iPadOS
//! window controls), and centered modal overlays.

use std::{cell::RefCell, rc::Rc};

use nsh_core::prelude::*;

/// Minimum logical viewport width for a two-pane tablet/foldable layout.
pub const MEDIUM_MIN_WIDTH: f32 = 680.0;

/// Minimum logical viewport width for a three-pane tablet layout.
pub const EXPANDED_MIN_WIDTH: f32 = 1080.0;

/// Minimum logical viewport height required to enter multi-pane layouts.
///
/// Guards against compact-height landscape windows (such as phones in
/// multi-window or landscape) getting squeezed into multi-column chrome.
pub const MULTI_PANE_MIN_HEIGHT: f32 = 500.0;

/// Maximum readable column width for conversation transcripts, composer,
/// and approval/question cards on wide screens.
pub const PROSE_MAX_WIDTH: f32 = 760.0;

/// Maximum readable column width for settings and form-centric surfaces.
pub const FORM_MAX_WIDTH: f32 = 680.0;

/// Maximum column width for data-rich auxiliary pages (Repo Hub, Config
/// Center, Usage Statistics).
pub const WIDE_CONTENT_MAX_WIDTH: f32 = 920.0;

/// Maximum width of a bottom sheet on wide screens before horizontal margins
/// center it over the backdrop.
pub const SHEET_MAX_WIDTH: f32 = 560.0;

/// Minimum horizontal margin beside a wide-screen bottom sheet.
const SHEET_WIDE_MIN_INSET: f32 = 24.0;

/// Maximum width of floating toast notices on wide screens.
pub const TOAST_MAX_WIDTH: f32 = 520.0;

/// Maximum width of a row-attached context menu and its lifted row card.
pub const ATTACHED_MENU_MAX_WIDTH: f32 = 420.0;

/// Persistent left Sessions sidebar width in `Medium` two-pane layouts.
pub const SIDEBAR_WIDTH_MEDIUM: f32 = 280.0;

/// Persistent left Sessions sidebar width in `Expanded` three-pane layouts.
pub const SIDEBAR_WIDTH_EXPANDED: f32 = 296.0;

/// Minimum user-resized width for the `Expanded` left Sessions sidebar.
pub const SIDEBAR_MIN_WIDTH: f32 = 240.0;

/// Maximum user-resized width for the `Expanded` left Sessions sidebar.
pub const SIDEBAR_MAX_WIDTH: f32 = 380.0;

/// Docked right Workbench pane width in `Expanded` three-pane layouts.
pub const WORKBENCH_WIDTH_EXPANDED: f32 = 396.0;

/// Minimum user-resized width for the `Expanded` right Workbench pane.
pub const WORKBENCH_MIN_WIDTH: f32 = 320.0;

/// Maximum user-resized width for the `Expanded` right Workbench pane.
pub const WORKBENCH_MAX_WIDTH: f32 = 560.0;

/// Minimum width guaranteed to the center conversation pane when sidebars are
/// resized in `Expanded` three-pane mode.
pub const CENTER_MIN_WIDTH: f32 = 400.0;

/// Minimum width of the slide-over Workbench drawer in `Medium` layouts.
pub const WORKBENCH_OVERLAY_MIN_WIDTH: f32 = 360.0;

/// Maximum width of the slide-over Workbench drawer in `Medium` layouts.
pub const WORKBENCH_OVERLAY_MAX_WIDTH: f32 = 460.0;

/// Target viewport width fraction for the `Medium` Workbench slide-over drawer.
pub const WORKBENCH_OVERLAY_WIDTH_RATIO: f32 = 0.54;

/// Maximum width of the centered Master-Detail Settings modal on tablets.
pub const SETTINGS_MODAL_MAX_WIDTH: f32 = 860.0;

/// Left category column width inside the tablet Master-Detail Settings modal.
pub const SETTINGS_SIDEBAR_WIDTH: f32 = 240.0;

/// Viewport size classification driving responsive mobile/tablet presentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutClass {
    /// Phones, iPad Slide Over / 1/3 Split View, and folded cover screens.
    Compact,
    /// iPad portrait, unfolded foldables, and medium split-screen windows.
    Medium,
    /// Large tablets in landscape with room for side-by-side workspace panes.
    Expanded,
}

/// Classifies a logical viewport `(width, height)` in density-independent points.
pub const fn layout_class_for(width: f32, height: f32) -> LayoutClass {
    if width < MEDIUM_MIN_WIDTH || height < MULTI_PANE_MIN_HEIGHT {
        LayoutClass::Compact
    } else if width < EXPANDED_MIN_WIDTH {
        LayoutClass::Medium
    } else {
        LayoutClass::Expanded
    }
}

/// Reactive [`LayoutClass`] derived from the current `nsh` window size.
pub fn layout_class() -> LayoutClass {
    let size = window();
    layout_class_for(size.width.0, size.height.0)
}

/// Whether the current viewport qualifies as a tablet/foldable wide canvas.
pub fn is_wide() -> bool {
    layout_class() != LayoutClass::Compact
}

/// Effective readable content width inside a viewport of `viewport_width`
/// capped at `max_width`.
pub fn content_width_for(viewport_width: f32, max_width: f32) -> f32 {
    viewport_width.max(0.0).min(max_width)
}

/// Horizontal inset applied to each side of a bottom sheet on wide viewports.
///
/// Returns `0.0` on compact viewports so phone bottom sheets remain edge-to-edge.
pub fn sheet_horizontal_inset(viewport_width: f32) -> f32 {
    if viewport_width < MEDIUM_MIN_WIDTH {
        0.0
    } else {
        ((viewport_width - SHEET_MAX_WIDTH) / 2.0).max(SHEET_WIDE_MIN_INSET)
    }
}

/// Width of the left Sessions sidebar for `class`.
pub const fn sidebar_width_for(class: LayoutClass) -> f32 {
    match class {
        LayoutClass::Compact => 0.0,
        LayoutClass::Medium => SIDEBAR_WIDTH_MEDIUM,
        LayoutClass::Expanded => SIDEBAR_WIDTH_EXPANDED,
    }
}

/// Width of the right Workbench pane for `class` and `viewport_width`.
pub fn workbench_width_for(class: LayoutClass, viewport_width: f32) -> f32 {
    match class {
        LayoutClass::Compact => viewport_width.max(1.0),
        LayoutClass::Medium => (viewport_width * WORKBENCH_OVERLAY_WIDTH_RATIO)
            .clamp(WORKBENCH_OVERLAY_MIN_WIDTH, WORKBENCH_OVERLAY_MAX_WIDTH)
            .min(viewport_width.max(1.0)),
        LayoutClass::Expanded => WORKBENCH_WIDTH_EXPANDED,
    }
}

/// Clamps a desired `Expanded` left sidebar width while preserving at least
/// [`CENTER_MIN_WIDTH`] for the center conversation column.
pub fn clamp_sidebar_width(desired: f32, viewport_width: f32, active_workbench_width: f32) -> f32 {
    let available_max = (viewport_width - active_workbench_width - CENTER_MIN_WIDTH)
        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    desired.clamp(SIDEBAR_MIN_WIDTH, available_max)
}

/// Clamps a desired `Expanded` right Workbench width while preserving at least
/// [`CENTER_MIN_WIDTH`] for the center conversation column.
pub fn clamp_workbench_width(desired: f32, viewport_width: f32, active_sidebar_width: f32) -> f32 {
    let available_max = (viewport_width - active_sidebar_width - CENTER_MIN_WIDTH)
        .clamp(WORKBENCH_MIN_WIDTH, WORKBENCH_MAX_WIDTH);
    desired.clamp(WORKBENCH_MIN_WIDTH, available_max)
}

type PaneWidthObserver = Rc<dyn Fn(Option<f32>, Option<f32>)>;

#[derive(Default)]
struct PaneWidthPrefs {
    sidebar: Option<f32>,
    workbench: Option<f32>,
    on_change: Option<PaneWidthObserver>,
}

thread_local! {
    /// Persisted user-resized tablet column widths for the current engine thread.
    static PANE_WIDTH_PREFS: RefCell<PaneWidthPrefs> = RefCell::new(PaneWidthPrefs::default());
}

/// Loads saved tablet column widths from the host app's preference store.
pub fn set_preferred_pane_widths(sidebar: Option<f32>, workbench: Option<f32>) {
    let sidebar = sidebar
        .filter(|w| w.is_finite())
        .map(|w| w.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH));
    let workbench = workbench
        .filter(|w| w.is_finite())
        .map(|w| w.clamp(WORKBENCH_MIN_WIDTH, WORKBENCH_MAX_WIDTH));
    PANE_WIDTH_PREFS.with(|prefs| {
        let mut prefs = prefs.borrow_mut();
        prefs.sidebar = sidebar;
        prefs.workbench = workbench;
    });
}

/// Returns the user-preferred `Expanded` left sidebar width, if set.
pub fn preferred_sidebar_width() -> Option<f32> {
    PANE_WIDTH_PREFS.with(|prefs| prefs.borrow().sidebar)
}

/// Returns the user-preferred `Expanded` right Workbench width, if set.
pub fn preferred_workbench_width() -> Option<f32> {
    PANE_WIDTH_PREFS.with(|prefs| prefs.borrow().workbench)
}

/// Registers a host callback invoked when the user finishes resizing a tablet
/// split column so the widths persist across restarts.
pub fn set_on_pane_widths_change(observer: PaneWidthObserver) {
    PANE_WIDTH_PREFS.with(|prefs| {
        prefs.borrow_mut().on_change = Some(observer);
    });
}

/// Records updated column widths and notifies the persistence observer, if any.
pub fn notify_pane_widths_changed(sidebar: Option<f32>, workbench: Option<f32>) {
    set_preferred_pane_widths(sidebar, workbench);
    let observer = PANE_WIDTH_PREFS.with(|prefs| prefs.borrow().on_change.clone());
    if let Some(observer) = observer {
        observer(preferred_sidebar_width(), preferred_workbench_width());
    }
}

/// Full-width column centered inside its parent and capped at `max_width` on
/// wide viewports.
pub fn centered_column(max_width: f32) -> View {
    view()
        .w_full()
        .max_w(px(max_width))
        .self_center()
        .flex_col()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_phone_and_tablet_viewports() {
        // iPhone portrait and landscape stay Compact.
        assert_eq!(layout_class_for(390.0, 844.0), LayoutClass::Compact);
        assert_eq!(layout_class_for(874.0, 402.0), LayoutClass::Compact);
        // iPad 1/3 Split View / Slide Over stays Compact.
        assert_eq!(layout_class_for(376.0, 834.0), LayoutClass::Compact);
        // Unfolded foldable and iPad portrait enter Medium.
        assert_eq!(layout_class_for(712.0, 840.0), LayoutClass::Medium);
        assert_eq!(layout_class_for(744.0, 1133.0), LayoutClass::Medium);
        assert_eq!(layout_class_for(834.0, 1194.0), LayoutClass::Medium);
        assert_eq!(layout_class_for(1032.0, 1376.0), LayoutClass::Medium);
        // iPad landscape enters Expanded.
        assert_eq!(layout_class_for(1133.0, 744.0), LayoutClass::Expanded);
        assert_eq!(layout_class_for(1194.0, 834.0), LayoutClass::Expanded);
        assert_eq!(layout_class_for(1376.0, 1032.0), LayoutClass::Expanded);
    }

    #[test]
    fn bottom_sheet_stays_edge_to_edge_on_phones_and_centers_on_tablets() {
        assert_eq!(sheet_horizontal_inset(390.0), 0.0);
        assert_eq!(sheet_horizontal_inset(679.0), 0.0);
        assert_eq!(sheet_horizontal_inset(680.0), 60.0);
        assert_eq!(
            sheet_horizontal_inset(1194.0),
            (1194.0 - SHEET_MAX_WIDTH) / 2.0
        );
    }

    #[test]
    fn content_width_caps_wide_viewports_without_shrinking_phones() {
        assert_eq!(content_width_for(390.0, PROSE_MAX_WIDTH), 390.0);
        assert_eq!(content_width_for(1194.0, PROSE_MAX_WIDTH), PROSE_MAX_WIDTH);
    }

    #[test]
    fn pane_width_clamping_preserves_center_minimum_width() {
        // 1194pt Expanded with 396pt workbench -> max sidebar = min(380, 1194 - 396 - 400 = 398) = 380.
        assert_eq!(clamp_sidebar_width(500.0, 1194.0, 396.0), SIDEBAR_MAX_WIDTH);
        assert_eq!(clamp_sidebar_width(120.0, 1194.0, 396.0), SIDEBAR_MIN_WIDTH);
        // Tighter 1080pt Expanded with 396pt workbench -> max sidebar = 1080 - 396 - 400 = 284.
        assert_eq!(clamp_sidebar_width(360.0, 1080.0, 396.0), 284.0);
        // 1194pt Expanded with 296pt sidebar -> max workbench = min(560, 1194 - 296 - 400 = 498) = 498.
        assert_eq!(clamp_workbench_width(560.0, 1194.0, 296.0), 498.0);
        assert_eq!(
            clamp_workbench_width(200.0, 1194.0, 296.0),
            WORKBENCH_MIN_WIDTH
        );
    }

    #[component]
    fn ResponsiveProbe() -> impl IntoElement {
        view().size_full().flex_col().child(
            centered_column(PROSE_MAX_WIDTH)
                .test_id("prose-column")
                .child(text(move || format!("class={:?}", layout_class()))),
        )
    }

    #[test]
    fn centered_column_bounds_width_and_classifies_tablet_viewports() {
        use nsh_engine::{EngineConfig, Root};
        use nsh_testing::Headless;

        let mut wide = EngineConfig::new(Root::of::<ResponsiveProbe>());
        wide.viewport = nsh_core::geometry::Size::new(px(1194.0), px(834.0));
        let mut wide_app = Headless::start(wide).unwrap();
        wide_app.wait_for("class=Expanded").unwrap();
        let wide_bounds = wide_app
            .screen()
            .layout("id:prose-column")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            (wide_bounds.size.width.0 - PROSE_MAX_WIDTH).abs() <= 1.0,
            "expected centered column to cap at {PROSE_MAX_WIDTH}, got {}",
            wide_bounds.size.width.0
        );
        assert!(
            wide_bounds.origin.x.0 > 200.0,
            "expected centered column to sit horizontally centered, got x={}",
            wide_bounds.origin.x.0
        );

        let mut medium = EngineConfig::new(Root::of::<ResponsiveProbe>());
        medium.viewport = nsh_core::geometry::Size::new(px(834.0), px(1194.0));
        let mut medium_app = Headless::start(medium).unwrap();
        medium_app.wait_for("class=Medium").unwrap();

        let mut phone = EngineConfig::new(Root::of::<ResponsiveProbe>());
        phone.viewport = nsh_core::geometry::Size::new(px(390.0), px(844.0));
        let mut phone_app = Headless::start(phone).unwrap();
        phone_app.wait_for("class=Compact").unwrap();
        let phone_bounds = phone_app
            .screen()
            .layout("id:prose-column")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            (phone_bounds.size.width.0 - 390.0).abs() <= 1.0,
            "expected phone column to fill viewport, got {}",
            phone_bounds.size.width.0
        );
    }
}
