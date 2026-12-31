//! Post-update "What's New" desktop host state, NSH modal overlay mount, and
//! GPUI floating subtle sidebar card.
//!
//! - The centered modal dialog is rendered entirely by Native Shell (`nsh`) via
//!   [`crate::whats_new_nsh::WhatsNewNshRoot`] and [`NshSurfaceHost`].
//! - The subtle patch-release floating sidebar card (and its collapsed sidebar
//!   icon trigger) remain lightweight GPUI overlays inside the sidebar.
//! - Lifecycle, arbitration, and watermark persistence live in
//!   `app::whats_new_wiring`.

use gpui::{
    AnyElement, App, Context, Focusable as _, FontWeight, IntoElement, MouseButton, Window, div,
    prelude::*, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use vibex_nsh_ui::NshThemePalette;
use vibex_settings_ui::SettingsSection;
use vibex_ui::{WhatsNewEntry, WhatsNewPreviewMode, WhatsNewSettingsTarget};

use crate::app::VibexWorkbench;
use crate::locale;
use crate::nsh_host::{NshSurfaceHost, build_nsh_theme_palette, hsla_to_theme_rgba};
use crate::theme;
use crate::whats_new_nsh::{
    WHATS_NEW_DIALOG_MAX_WIDTH, WHATS_NEW_DIALOG_MIN_WIDTH, WhatsNewNshCommand, WhatsNewNshSnapshot,
};

pub const FORCE_WHATS_NEW_ENV: &str = "VIBEX_FORCE_WHATS_NEW";

/// Active What's New modal payload, frozen on open so watermark persistence
/// never clears visible copy mid-dismissal.
#[derive(Debug, Clone)]
pub struct WhatsNewModalSession {
    pub entries: Vec<WhatsNewEntry>,
    pub since_version: Option<String>,
    /// True when opened manually from Settings or via preview/UI driver
    /// (never mutates the persisted read watermark).
    pub preview_or_manual: bool,
}

/// Active floating subtle sidebar card payload for patch releases.
#[derive(Debug, Clone)]
pub struct WhatsNewSubtleSession {
    pub entries: Vec<WhatsNewEntry>,
    pub since_version: Option<String>,
    pub preview: bool,
}

/// Desktop workbench runtime state for post-update What's New surfaces.
pub struct WhatsNewDesktopState {
    pub ui_state_existed_on_disk: bool,
    pub launch_evaluated: bool,
    pub modal: Option<WhatsNewModalSession>,
    pub subtle: Option<WhatsNewSubtleSession>,
    pub nsh_host: Option<NshSurfaceHost<WhatsNewNshSnapshot, WhatsNewNshCommand>>,
}

impl WhatsNewDesktopState {
    pub fn new(ui_state_existed_on_disk: bool) -> Self {
        Self {
            ui_state_existed_on_disk,
            launch_evaluated: false,
            modal: None,
            subtle: None,
            nsh_host: None,
        }
    }

    pub fn is_modal_open(&self) -> bool {
        self.modal.is_some()
    }

    pub fn is_subtle_visible(&self) -> bool {
        self.subtle.is_some() && self.modal.is_none()
    }

    pub fn stop_nsh_host<T>(&mut self, cx: &Context<T>) {
        if let Some(host) = self.nsh_host.take() {
            host.stop(cx);
        }
    }

    pub fn nsh_view_is_focused(&self, window: &Window, cx: &App) -> bool {
        self.nsh_host
            .as_ref()
            .is_some_and(|host| host.view.read(cx).focus_handle(cx).is_focused(window))
    }
}

/// Parses `VIBEX_FORCE_WHATS_NEW` when configured for offline QA/preview.
pub fn configured_preview_mode() -> Option<WhatsNewPreviewMode> {
    let raw = std::env::var(FORCE_WHATS_NEW_ENV).ok()?;
    WhatsNewPreviewMode::parse_env(&raw)
}

/// Maps a shared [`WhatsNewSettingsTarget`] onto Desktop's [`SettingsSection`].
pub const fn map_settings_target(target: WhatsNewSettingsTarget) -> SettingsSection {
    match target {
        WhatsNewSettingsTarget::General => SettingsSection::General,
        WhatsNewSettingsTarget::Appearance => SettingsSection::Appearance,
        WhatsNewSettingsTarget::Layout => SettingsSection::Layout,
        WhatsNewSettingsTarget::Workbench => SettingsSection::Workbench,
        WhatsNewSettingsTarget::Session => SettingsSection::Session,
        WhatsNewSettingsTarget::Speech => SettingsSection::Speech,
        WhatsNewSettingsTarget::Notifications => SettingsSection::General,
        WhatsNewSettingsTarget::About => SettingsSection::About,
    }
}

/// Pure overlay-arbitration guard determining whether automatic launch
/// evaluation may proceed.
pub const fn can_auto_present_whats_new(
    startup_loading: bool,
    runtime_ready: bool,
    safe_mode: bool,
    onboarding_open: bool,
    settings_open: bool,
) -> bool {
    !startup_loading && runtime_ready && !safe_mode && !onboarding_open && !settings_open
}

/// Computes responsive dialog and media-lightbox bounds from the current
/// viewport size (rounded to integer CSS pixels to prevent snapshot churn).
pub fn compute_modal_bounds(viewport: gpui::Size<gpui::Pixels>) -> (u32, u32, u32, u32) {
    let vw = f32::from(viewport.width);
    let vh = f32::from(viewport.height);
    let dialog_w = (vw - 32.0)
        .clamp(WHATS_NEW_DIALOG_MIN_WIDTH, WHATS_NEW_DIALOG_MAX_WIDTH)
        .round() as u32;
    let max_body_h = ((vh * 0.78) - 152.0).clamp(200.0, 520.0).round() as u32;
    let lightbox_w = (vw - 48.0).clamp(340.0, 880.0).round() as u32;
    let lightbox_h = (vh - 48.0).clamp(260.0, 640.0).round() as u32;
    (dialog_w, max_body_h, lightbox_w, lightbox_h)
}

/// Resolves an opaque NSH palette from the authored theme so the floating
/// What's New dialog stays crisp and solid even when wallpaper translucency is
/// active behind the workbench.
pub fn build_whats_new_modal_palette<T>(cx: &Context<T>) -> NshThemePalette {
    let mut p = build_nsh_theme_palette(cx);
    let is_dark = p.dark;
    let mode = if is_dark {
        vibex_ui::GpuiThemeMode::Dark
    } else {
        vibex_ui::GpuiThemeMode::Light
    };
    let def = theme::active_theme(mode);
    let background = theme::semantic_color_for(&def, "background").alpha(1.0);
    let sidebar = theme::semantic_color_for(&def, "sidebar").alpha(1.0);
    let card = theme::semantic_color_for(&def, "card").alpha(1.0);
    let muted = theme::semantic_color_for(&def, "muted").alpha(1.0);
    let popover = theme::semantic_color_for(&def, "popover").alpha(1.0);
    let foreground = theme::semantic_color_for(&def, "foreground");
    let composer_surface = theme::semantic_color_for(&def, "composer-surface").alpha(1.0);
    let module_surface = if is_dark {
        background.blend(card.opacity(0.35))
    } else {
        muted
    };
    let pill_track = background.blend(muted.opacity(0.60));
    let input_bg = if is_dark {
        crate::motion::mix(composer_surface, foreground, 0.055)
    } else {
        composer_surface
    };

    p.canvas_bg = hsla_to_theme_rgba(background);
    p.sidebar_bg = hsla_to_theme_rgba(sidebar);
    p.surface_card = hsla_to_theme_rgba(module_surface);
    p.surface_tile = hsla_to_theme_rgba(card);
    p.surface_elevated = hsla_to_theme_rgba(popover);
    p.pill_track = hsla_to_theme_rgba(pill_track);
    p.input_bg = hsla_to_theme_rgba(input_bg);
    p
}

/// Mounts the full-window transparent NSH What's New dialog overlay when open,
/// tearing down its NSH host automatically once closed.
pub fn render_whats_new_overlay(
    workbench: &mut VibexWorkbench,
    window: &mut Window,
    cx: &mut Context<VibexWorkbench>,
) -> Option<AnyElement> {
    if !workbench.whats_new.is_modal_open() {
        workbench.whats_new.stop_nsh_host(cx);
        return None;
    }

    workbench.ensure_whats_new_nsh_host(window, cx);
    let nsh_view = workbench.whats_new.nsh_host.as_ref()?.view.clone();

    Some(
        div()
            .id("whats-new-nsh-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .child(
                div()
                    .size_full()
                    .child(nsh_view.cached(gpui::StyleRefinement::default().size_full())),
            )
            .into_any_element(),
    )
}

/// Renders the floating subtle patch-release card pinned at the bottom of the
/// left sidebar, hovering above the sidebar surface without shifting layout.
pub fn render_whats_new_floating_sidebar_card(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> Option<AnyElement> {
    if !workbench.whats_new.is_subtle_visible() {
        return None;
    }
    let session = workbench.whats_new.subtle.as_ref()?;
    let version = session
        .entries
        .first()
        .map(|entry| entry.version.as_str())
        .unwrap_or(env!("CARGO_PKG_VERSION"));
    let resolved_locale = locale::current_locale();
    let heading = match resolved_locale {
        locale::ResolvedLocale::ZhCn => format!("已更新到 v{version}"),
        locale::ResolvedLocale::ZhTw => format!("已更新到 v{version}"),
        _ => format!("Updated to v{version}"),
    };
    let subline = locale::text(
        "See what changed",
        "查看这次更新了什么",
        "查看這次更新了什麼",
    );

    Some(
        div()
            .id("whats-new-floating-sidebar-card")
            .absolute()
            .left(px(10.0))
            .right(px(10.0))
            .bottom(px(12.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(cx.theme().info.opacity(0.45))
            .bg(cx.theme().popover)
            .shadow_lg()
            .occlude()
            .child(
                div()
                    .id("whats-new-floating-sidebar-open")
                    .w_full()
                    .px_3()
                    .py_2p5()
                    .pr(px(32.0))
                    .rounded(px(9.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().info.opacity(0.10)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_whats_new_from_subtle(window, cx);
                    }))
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(px(7.0))
                                            .rounded_full()
                                            .bg(cx.theme().info),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(cx.theme().foreground)
                                            .child(heading),
                                    ),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(subline),
                            ),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top(px(5.0))
                    .right(px(5.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        Button::new("whats-new-floating-sidebar-close")
                            .ghost()
                            .xsmall()
                            .compact()
                            .icon(IconName::Close)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dismiss_whats_new_subtle(cx);
                            })),
                    ),
            )
            .into_any_element(),
    )
}

/// Compact floating icon trigger pinned at the bottom-left edge when a subtle
/// patch notice is pending while the left sidebar is collapsed.
pub fn render_whats_new_collapsed_floating_trigger(
    workbench: &VibexWorkbench,
    cx: &mut Context<VibexWorkbench>,
) -> Option<AnyElement> {
    if !workbench.whats_new.is_subtle_visible() {
        return None;
    }
    let session = workbench.whats_new.subtle.as_ref()?;
    let version = session
        .entries
        .first()
        .map(|entry| entry.version.as_str())
        .unwrap_or(env!("CARGO_PKG_VERSION"));
    let tooltip = match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => format!("已更新到 v{version}"),
        locale::ResolvedLocale::ZhTw => format!("已更新到 v{version}"),
        _ => format!("Updated to v{version}"),
    };

    Some(
        div()
            .id("whats-new-collapsed-floating-trigger")
            .absolute()
            .left(px(12.0))
            .bottom(px(12.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(cx.theme().info.opacity(0.45))
            .bg(cx.theme().popover)
            .shadow_lg()
            .occlude()
            .child(
                Button::new("whats-new-collapsed-open")
                    .ghost()
                    .small()
                    .compact()
                    .size(px(34.0))
                    .px_0()
                    .tooltip(tooltip)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::empty()
                                    .path("icons/vibex/sparkles.svg")
                                    .size(px(16.0))
                                    .text_color(cx.theme().info),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-2.0))
                                    .right(px(-2.0))
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(cx.theme().info),
                            ),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_whats_new_from_subtle(window, cx);
                    })),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_arbitration_blocks_higher_priority_states() {
        assert!(can_auto_present_whats_new(false, true, false, false, false));
        assert!(!can_auto_present_whats_new(true, true, false, false, false));
        assert!(!can_auto_present_whats_new(
            false, false, false, false, false
        ));
        assert!(!can_auto_present_whats_new(false, true, true, false, false));
        assert!(!can_auto_present_whats_new(false, true, false, true, false));
        assert!(!can_auto_present_whats_new(false, true, false, false, true));
    }

    #[test]
    fn settings_target_mapping_is_complete() {
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::General),
            SettingsSection::General
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::Appearance),
            SettingsSection::Appearance
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::Layout),
            SettingsSection::Layout
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::Workbench),
            SettingsSection::Workbench
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::Session),
            SettingsSection::Session
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::Speech),
            SettingsSection::Speech
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::Notifications),
            SettingsSection::General
        );
        assert_eq!(
            map_settings_target(WhatsNewSettingsTarget::About),
            SettingsSection::About
        );
    }

    #[test]
    fn modal_bounds_clamp_cleanly_for_small_and_large_viewports() {
        let (dw, bh, lw, lh) = compute_modal_bounds(gpui::size(px(1280.0), px(820.0)));
        assert_eq!(dw, 580);
        assert!((200..=520).contains(&bh));
        assert_eq!(lw, 880);
        assert_eq!(lh, 640);

        let (sw, sbh, slw, slh) = compute_modal_bounds(gpui::size(px(400.0), px(500.0)));
        assert_eq!(sw, 368);
        assert!((200..=520).contains(&sbh));
        assert_eq!(slw, 352);
        assert_eq!(slh, 452);
    }
}
