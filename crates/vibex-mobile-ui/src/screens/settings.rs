//! The settings centre: a root index and a page for each topic.
//!
//! The root names each topic and what it is set to; a tap opens that topic's
//! own page. The value-bearing controls stay on the page they belong to, so a
//! reader sees one decision at a time instead of a long column of switches.
//! Back, the header's chevron and the Android back key all walk the same
//! stack, one page at a time, before the centre itself closes.

use std::rc::Rc;

use nsh_base::button;
use nsh_core::{element::ImageSrc, platform::Appearance, prelude::*};

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
use crate::ui::{field, surface};
use crate::{copy, layout, theme, ui::action, update};

/// The page the settings centre is showing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsPage {
    /// The index: one row per topic.
    #[default]
    Root,
    Runtime,
    Appearance,
    Language,
    Conversation,
    Notifications,
    Device,
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    PhoneControl,
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    PhoneAppPolicy,
    About,
}

impl SettingsPage {
    /// The page that pressing Back returns to, or `None` when Back closes the
    /// settings centre.
    pub fn parent(self) -> Option<SettingsPage> {
        match self {
            SettingsPage::Root => None,
            #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
            SettingsPage::PhoneAppPolicy => Some(SettingsPage::PhoneControl),
            _ => Some(SettingsPage::Root),
        }
    }

    /// Back navigation target adjusted for compact vs wide Master-Detail mode.
    ///
    /// In wide mode top-level category pages are presented beside the sidebar,
    /// so Back closes Settings directly rather than stepping to `Root`.
    pub fn back_target(self, wide: bool) -> Option<SettingsPage> {
        if !wide {
            return self.parent();
        }
        match self {
            #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
            SettingsPage::PhoneAppPolicy => Some(SettingsPage::PhoneControl),
            _ => None,
        }
    }

    /// The concrete detail page shown in the right column of the tablet
    /// Master-Detail modal (`Root` defaults to `Runtime`).
    fn tablet_detail_page(self) -> SettingsPage {
        match self {
            SettingsPage::Root => SettingsPage::Runtime,
            other => other,
        }
    }

    /// The left-column category highlighted for this page in tablet mode.
    fn tablet_category(self) -> SettingsPage {
        match self.tablet_detail_page() {
            #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
            SettingsPage::PhoneAppPolicy => SettingsPage::PhoneControl,
            other => other,
        }
    }

    fn title(self) -> &'static str {
        match self {
            SettingsPage::Root => copy::text("Settings", "设置", "設定"),
            SettingsPage::Runtime => copy::text("Runtime", "运行时", "執行環境"),
            SettingsPage::Appearance => copy::text("Appearance", "外观", "外觀"),
            SettingsPage::Language => copy::text("Language", "语言", "語言"),
            SettingsPage::Conversation => copy::text("Conversation", "会话", "工作階段"),
            SettingsPage::Notifications => copy::text("Notifications", "通知", "通知"),
            SettingsPage::Device => copy::text("This device", "本机", "本機"),
            #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
            SettingsPage::PhoneControl => copy::text("Phone control", "手机控制", "手機控制"),
            #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
            SettingsPage::PhoneAppPolicy => {
                copy::text("App access policy", "应用访问策略", "應用存取策略")
            }
            SettingsPage::About => copy::text("About", "关于", "關於"),
        }
    }
}

/// Sets one Android app's access mode (`allowed` / `read_only` / `blocked`).
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
pub type AppAccessModeHandler = Rc<dyn Fn(&str, &str)>;

/// Live readiness and control state of Android virtual-screen phone control.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhoneControlUiState {
    pub api_level: u32,
    pub api_supported: bool,
    pub enabled_by_user: bool,
    pub auto_mute: bool,
    pub privilege_mode: String,
    pub privilege_ready: bool,
    pub shizuku_alive: bool,
    pub shizuku_granted: bool,
    pub root_available: bool,
    pub adb_paired: bool,
    pub adb_pairing_active: bool,
    pub adb_status_message: Option<String>,
    pub usb_debugging_enabled: bool,
    pub local_adb_port_open: bool,
    pub local_adb_authorized: bool,
    pub local_adb_port: u16,
    pub write_secure_settings_granted: bool,
    pub overlay_ready: bool,
    pub accessibility_ready: bool,
    pub accessibility_malfunctioning: bool,
    pub battery_unrestricted: bool,
    pub ready: bool,
    pub control_state: String,
    pub display_active: bool,
    pub active_session_id: Option<String>,
    pub foreground_app: Option<String>,
    pub self_test_active: bool,
    pub blocked_app_count: u32,
    pub read_only_app_count: u32,
    pub app_policies: Vec<PhoneAppPolicyEntry>,
    /// Whether this build can push a live screen stream at all.
    pub stream_capable: bool,
    /// Whether a live stream is open right now.
    pub streaming: bool,
    /// Whether the global floating status capsule is enabled.
    pub capsule_enabled: bool,
    /// Whether the capsule shrinks into an edge half-pill after idle.
    pub capsule_auto_dock: bool,
    /// Whether the capsule hides automatically during immersive fullscreen apps.
    pub capsule_hide_fullscreen: bool,
    /// Whether the Android Quick Settings tile is enabled.
    pub capsule_tile_enabled: bool,
}

/// One app row on the phone-side app access policy page.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhoneAppPolicyEntry {
    pub package_name: String,
    pub label: String,
    pub access_mode: String,
    pub is_default_blocked: bool,
    pub is_overridden: bool,
    pub locked: bool,
    pub reason: Option<String>,
}

/// Callbacks and reactive state for the Android virtual-screen settings page.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[derive(Clone)]
pub struct PhoneControlSettingsHost {
    pub state: Signal<PhoneControlUiState>,
    pub on_set_enabled: Rc<dyn Fn(bool)>,
    pub on_set_auto_mute: Rc<dyn Fn(bool)>,
    pub on_wireless_adb_action: Rc<dyn Fn()>,
    pub on_wireless_adb_repair: Rc<dyn Fn()>,
    pub on_enable_local_adb_tcp: Rc<dyn Fn()>,
    pub on_request_shizuku: Rc<dyn Fn()>,
    pub on_open_overlay_settings: Rc<dyn Fn()>,
    pub on_open_a11y_settings: Rc<dyn Fn()>,
    pub on_open_battery_settings: Rc<dyn Fn()>,
    pub on_open_app_keepalive_settings: Rc<dyn Fn()>,
    pub on_toggle_self_test: Rc<dyn Fn()>,
    pub on_stop_ai: Rc<dyn Fn()>,
    pub on_open_overlay: Rc<dyn Fn()>,
    pub on_refresh: Rc<dyn Fn()>,
    pub on_open_app_policy: Rc<dyn Fn()>,
    pub on_set_app_access_mode: AppAccessModeHandler,
    pub on_reset_app_policies: Rc<dyn Fn()>,
    /// Dispatches a floating-capsule or Quick Settings tile action (`action`, `arg`).
    pub on_capsule_action: AppAccessModeHandler,
}

/// The page's outer gutter.
const PAGE_GUTTER: f32 = 16.0;
/// The gap between two cards.
const CARD_GAP: f32 = 0.0;
/// The corner radius of a card.
const CARD_RADIUS: f32 = 16.0;
/// The height of the title bar.
const HEADER_HEIGHT: f32 = 56.0;
/// The minimum height of a settings row.
const ROW_MIN: f32 = 60.0;
/// The leading icon tile and its glyph.
const TILE: f32 = 30.0;
const TILE_ICON: f32 = 20.0;

/// The next missing Android system permission step to fulfill in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationPermissionStep {
    SystemNotifications,
    PromotedLiveUpdates,
    BackgroundSync,
}

/// System capability and permission snapshot for Android Live Updates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveUpdatesSystemStatus {
    /// Android API level (`0` on platforms without Android Live Updates).
    pub sdk_int: u32,
    /// True on Android 16+ (API 36+) where Promoted Ongoing Live Updates are supported.
    pub supports_promoted: bool,
    /// True when standard notifications are permitted.
    pub notifications_granted: bool,
    /// True when `NotificationManager.canPostPromotedNotifications()` returns true.
    pub promoted_granted: bool,
    /// True when Android battery optimization is unrestricted for Vibex so OEM
    /// tombstoning (e.g. ColorOS Hans) does not freeze background Live Updates sync.
    pub battery_unrestricted: bool,
    /// OEM family tag (`"color_os"`, `"oxygen_os"`, `"realme_ui"`, or `"standard"`).
    pub oem_brand: String,
    /// Human-readable ROM badge when detected (e.g. `"ColorOS 16"`), empty otherwise.
    pub rom_badge: String,
}

impl LiveUpdatesSystemStatus {
    /// Returns `true` once the Android host has reported live OS status.
    pub const fn is_android_reported(&self) -> bool {
        self.sdk_int > 0
    }

    /// Returns `true` on ColorOS, OxygenOS, or realme UI firmware.
    pub fn is_oplus_family(&self) -> bool {
        matches!(
            self.oem_brand.as_str(),
            "color_os" | "oxygen_os" | "realme_ui"
        )
    }

    /// Returns `true` when base OS notifications are blocked/ungranted on Android.
    pub const fn needs_notifications(&self) -> bool {
        self.is_android_reported() && !self.notifications_granted
    }

    /// Returns `true` when Android 16+ promoted Live Updates / Fluid Cloud is ungranted.
    pub const fn needs_promoted(&self) -> bool {
        self.is_android_reported() && self.supports_promoted && !self.promoted_granted
    }

    /// Returns `true` when Android battery optimization still restricts background sync.
    pub const fn needs_battery_unrestricted(&self) -> bool {
        self.is_android_reported() && !self.battery_unrestricted
    }

    /// Number of missing OS permissions relevant to the current device and settings.
    pub const fn missing_permission_count(&self, live_updates_enabled: bool) -> usize {
        let mut count = 0;
        if self.needs_notifications() {
            count += 1;
        }
        if live_updates_enabled && self.needs_promoted() {
            count += 1;
        }
        if live_updates_enabled && self.needs_battery_unrestricted() {
            count += 1;
        }
        count
    }

    /// Highest-priority missing permission step to guide the user through next.
    pub const fn next_missing_action(
        &self,
        live_updates_enabled: bool,
    ) -> Option<NotificationPermissionStep> {
        if self.needs_notifications() {
            Some(NotificationPermissionStep::SystemNotifications)
        } else if live_updates_enabled && self.needs_promoted() {
            Some(NotificationPermissionStep::PromotedLiveUpdates)
        } else if live_updates_enabled && self.needs_battery_unrestricted() {
            Some(NotificationPermissionStep::BackgroundSync)
        } else {
            None
        }
    }

    /// Returns `true` when Android reported status and every required permission is granted.
    pub const fn all_ready(&self, live_updates_enabled: bool) -> bool {
        self.is_android_reported() && self.missing_permission_count(live_updates_enabled) == 0
    }
}

impl Default for LiveUpdatesSystemStatus {
    fn default() -> Self {
        Self {
            sdk_int: 0,
            supports_promoted: false,
            notifications_granted: false,
            promoted_granted: false,
            battery_unrestricted: true,
            oem_brand: String::new(),
            rom_badge: String::new(),
        }
    }
}

/// Callbacks and reactive state for the Live Updates / Fluid Cloud settings section.
#[derive(Clone)]
pub struct LiveUpdatesSettingsHost {
    pub enabled: Signal<bool>,
    pub lock_screen_details: Signal<bool>,
    pub system_status: Signal<LiveUpdatesSystemStatus>,
    /// Remaining seconds for the 10-second test live status & notification preview (`0` when idle).
    pub test_remaining_secs: Signal<u8>,
    pub on_set_enabled: Rc<dyn Fn(bool)>,
    pub on_set_lock_screen_details: Rc<dyn Fn(bool)>,
    pub on_request_notifications: Rc<dyn Fn()>,
    pub on_open_promotion_settings: Rc<dyn Fn()>,
    pub on_open_battery_settings: Rc<dyn Fn()>,
    pub on_open_setup_guide: Rc<dyn Fn()>,
    pub on_send_test: Rc<dyn Fn()>,
}

/// What the settings centre may do, and the state it shows.
#[derive(Clone)]
pub struct SettingsHost {
    pub open: Signal<bool>,
    /// The page currently shown.
    pub page: Signal<SettingsPage>,
    /// The appearance the app is pinned to, or `System`.
    pub appearance: Signal<Appearance>,
    /// The language the app is pinned to, or `System`.
    pub language: Signal<copy::LanguagePreference>,
    /// Whether finished actions play the device's feedback.
    pub haptics: Signal<bool>,
    /// Whether a running turn or the terminal holds the display awake.
    pub keep_screen_on: Signal<bool>,
    /// The text-size step, as a percentage of the ladder.
    pub font_scale: Signal<u32>,
    /// Whether the app skips its own motion.
    pub reduce_motion: Signal<bool>,
    /// The notification master switch and its three categories.
    pub notifications: Signal<bool>,
    pub notify_completed: Signal<bool>,
    pub notify_needs_input: Signal<bool>,
    pub notify_failed: Signal<bool>,
    /// The conversation chrome the reader wants to see.
    pub show_token_usage: Signal<bool>,
    pub show_plan_goal: Signal<bool>,
    pub show_generation_status: Signal<bool>,
    pub show_reasoning: Signal<bool>,
    pub auto_continue: Signal<bool>,
    /// The release channel the phone checks for updates (`Stable` or `Nightly`).
    pub update_channel: Signal<update::UpdateChannel>,
    /// Whether What's New opens automatically after stable updates.
    pub show_whats_new_after_update: Signal<bool>,
    /// The connected runtime's label, when there is one.
    pub runtime: Signal<Option<SharedString>>,
    /// The runtimes this phone saved.
    pub saved: Signal<Vec<crate::screens::pairing::SavedRuntime>>,
    /// Android virtual-screen phone control host (present on Android API >= 30).
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    pub phone_control: Option<PhoneControlSettingsHost>,
    /// Android Live Updates / Fluid Cloud settings host (present on Android).
    pub live_updates: Option<LiveUpdatesSettingsHost>,
    pub on_appearance: Rc<dyn Fn(Appearance)>,
    pub on_language: Rc<dyn Fn(copy::LanguagePreference)>,
    pub on_haptics: Rc<dyn Fn(bool)>,
    pub on_keep_screen_on: Rc<dyn Fn(bool)>,
    pub on_font_scale: Rc<dyn Fn(u32)>,
    pub on_reduce_motion: Rc<dyn Fn(bool)>,
    pub on_notifications: Rc<dyn Fn(bool)>,
    pub on_notify_completed: Rc<dyn Fn(bool)>,
    pub on_notify_needs_input: Rc<dyn Fn(bool)>,
    pub on_notify_failed: Rc<dyn Fn(bool)>,
    pub on_show_token_usage: Rc<dyn Fn(bool)>,
    pub on_show_plan_goal: Rc<dyn Fn(bool)>,
    pub on_show_generation_status: Rc<dyn Fn(bool)>,
    pub on_show_reasoning: Rc<dyn Fn(bool)>,
    pub on_auto_continue: Rc<dyn Fn(bool)>,
    pub on_update_channel: Rc<dyn Fn(update::UpdateChannel)>,
    pub on_show_whats_new_after_update: Rc<dyn Fn(bool)>,
    pub on_open_whats_new: Rc<dyn Fn()>,
    pub on_install_update: Rc<dyn Fn(&str)>,
    pub on_disconnect: Rc<dyn Fn()>,
    pub on_reconnect: Rc<dyn Fn()>,
    pub on_switch_runtime: Rc<dyn Fn()>,
    pub on_clear_runtimes: Rc<dyn Fn()>,
    pub on_close: Rc<dyn Fn()>,
}

/// The settings centre, presented over whatever opened it.
pub fn settings(host: SettingsHost) -> impl IntoElement {
    let open = host.open;
    let page = host.page;
    dynamic(move || {
        if !open.get() {
            return view().into_element();
        }
        if layout::is_wide() {
            tablet_modal_shell(host.clone(), page).into_element()
        } else {
            page_shell(host.clone(), page).into_element()
        }
    })
}

fn tablet_modal_shell(host: SettingsHost, page: Signal<SettingsPage>) -> impl IntoElement {
    let confirm_clear = signal(false);
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    let confirm_reset_policies = signal(false);
    let on_close = host.on_close.clone();
    let on_close_btn = host.on_close.clone();
    let saved = host.saved;

    let mut nav_items: Vec<(ImageSrc, &'static str, SettingsPage)> = vec![
        (
            icon(include_str!("../../assets/icons/monitor.svg")),
            copy::text("Runtime", "运行时", "執行環境"),
            SettingsPage::Runtime,
        ),
        (
            icon(include_str!("../../assets/icons/palette.svg")),
            copy::text("Appearance", "外观", "外觀"),
            SettingsPage::Appearance,
        ),
        (
            icon(include_str!("../../assets/icons/globe.svg")),
            copy::text("Language", "语言", "語言"),
            SettingsPage::Language,
        ),
        (
            icon(include_str!("../../assets/icons/message-square.svg")),
            copy::text("Conversation", "会话", "工作階段"),
            SettingsPage::Conversation,
        ),
        (
            icon(include_str!("../../assets/icons/activity.svg")),
            copy::text("Notifications", "通知", "通知"),
            SettingsPage::Notifications,
        ),
        (
            icon(include_str!("../../assets/icons/settings.svg")),
            copy::text("This device", "本机", "本機"),
            SettingsPage::Device,
        ),
    ];
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    if host.phone_control.is_some() {
        nav_items.push((
            icon(include_str!("../../assets/icons/smartphone.svg")),
            copy::text("Phone control", "手机控制", "手機控制"),
            SettingsPage::PhoneControl,
        ));
    }
    nav_items.push((
        icon(include_str!("../../assets/icons/vibex-mark.svg")),
        copy::text("About Vibex", "关于 Vibex", "關於 Vibex"),
        SettingsPage::About,
    ));

    let sidebar_rows = nav_items.into_iter().map(move |(glyph, label, target)| {
        tablet_nav_row(
            glyph,
            label,
            move || page.get().tablet_category() == target,
            move || page.set(target),
        )
    });

    let modal = view()
        .test_id("settings-tablet-modal")
        .w_full()
        .max_w(px(layout::SETTINGS_MODAL_MAX_WIDTH))
        .h(move || {
            let sa = safe_area();
            px((window().height.0 - sa.top.0 - sa.bottom.0 - 48.0).clamp(420.0, 760.0))
        })
        .rounded(px(theme::RADIUS_SHEET))
        .bg(theme::block_page_adaptive())
        .border_1()
        .border_color(theme::hairline)
        .shadow_xl()
        .overflow_hidden()
        .flex_row()
        .on_press(|| {})
        // Left category column
        .child(
            view()
                .w(px(layout::SETTINGS_SIDEBAR_WIDTH))
                .h_full()
                .flex_shrink_0()
                .flex_col()
                .bg(theme::block_surface)
                .border_r_1()
                .border_r_color(theme::hairline)
                .child(
                    view()
                        .h(px(HEADER_HEIGHT))
                        .flex_shrink_0()
                        .px(px(theme::SPACING_LG))
                        .flex_row()
                        .items_center()
                        .child(
                            text(copy::text("Settings", "设置", "設定"))
                                .text_size(px(theme::font_heading()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        ),
                )
                .child(
                    scroll().flex_1().min_h(px(0.0)).child(
                        view()
                            .w_full()
                            .flex_col()
                            .gap(px(4.0))
                            .px(px(theme::SPACING_SM))
                            .pb(px(theme::SPACING_MD))
                            .children(sidebar_rows),
                    ),
                )
                .child(when(
                    move || !saved.with(|saved| saved.is_empty()),
                    move || {
                        view()
                            .w_full()
                            .flex_shrink_0()
                            .p(px(theme::SPACING_SM))
                            .border_t_1()
                            .border_t_color(theme::hairline)
                            .child(
                                button()
                                    .w_full()
                                    .h(px(40.0))
                                    .px(px(theme::SPACING_MD))
                                    .rounded(px(theme::RADIUS_CONTROL))
                                    .flex_row()
                                    .items_center()
                                    .justify_center()
                                    .active(|style| style.bg(theme::row_pressed_bg()))
                                    .on_press(move || confirm_clear.set(true))
                                    .child(
                                        text(copy::text(
                                            "Clear saved runtimes",
                                            "清除已保存运行时",
                                            "清除已儲存執行環境",
                                        ))
                                        .truncate()
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::accent_red),
                                    ),
                            )
                    },
                )),
        )
        // Right detail column
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex_col()
                .child(
                    view()
                        .h(px(HEADER_HEIGHT))
                        .flex_shrink_0()
                        .px(px(theme::SPACING_LG))
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .border_b_1()
                        .border_b_color(theme::hairline)
                        .child(when(
                            move || page.get().back_target(true).is_some(),
                            move || {
                                button()
                                    .size(px(36.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .items_center()
                                    .justify_center()
                                    .active(|style| style.opacity(0.6))
                                    .accessibility_label(copy::text("Back", "返回", "返回"))
                                    .on_press(move || {
                                        if let Some(parent) = page.get_untracked().back_target(true)
                                        {
                                            page.set(parent);
                                        }
                                    })
                                    .child(
                                        svg(icon(include_str!(
                                            "../../assets/icons/chevron-left.svg"
                                        )))
                                        .size(px(18.0))
                                        .text_color(theme::foreground),
                                    )
                            },
                        ))
                        .child(
                            text(move || page.get().tablet_detail_page().title())
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(theme::font_body()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(
                            button()
                                .size(px(32.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(theme::fill)
                                .items_center()
                                .justify_center()
                                .active(|style| style.opacity(0.6))
                                .accessibility_label(copy::text("Close", "关闭", "關閉"))
                                .on_press(move || on_close_btn())
                                .child(
                                    svg(icon(include_str!("../../assets/icons/x.svg")))
                                        .size(px(14.0))
                                        .text_color(theme::text_secondary),
                                ),
                        ),
                )
                .child(
                    scroll().flex_1().min_h(px(0.0)).child(
                        view()
                            .w_full()
                            .flex_col()
                            .px(px(theme::SPACING_LG))
                            .py(px(theme::SPACING_MD))
                            .child(dynamic({
                                let host = host.clone();
                                move || {
                                    let active = page.get().tablet_detail_page();
                                    body(
                                        host.clone(),
                                        active,
                                        confirm_clear,
                                        #[cfg(all(
                                            feature = "phone-control",
                                            not(target_os = "ios")
                                        ))]
                                        confirm_reset_policies,
                                    )
                                }
                            })),
                    ),
                ),
        );

    let shell = view()
        .absolute()
        .inset(px(0.0))
        .z_index(30)
        .bg(nsh_core::color::black().opacity(theme::SHEET_BACKDROP_OPACITY))
        .items_center()
        .justify_center()
        .pl_safe_area_plus(px(theme::SPACING_XL))
        .pr_safe_area_plus(px(theme::SPACING_XL))
        .pt_safe_area_plus(px(theme::SPACING_LG))
        .pb_safe_area_plus(px(theme::SPACING_LG))
        .on_press(move || on_close())
        .child(modal)
        .child(clear_dialog(host.clone(), confirm_clear));
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    let shell = shell.child(reset_policy_dialog(host, confirm_reset_policies));
    shell
}

fn tablet_nav_row(
    glyph: ImageSrc,
    label: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .w_full()
        .min_h(px(theme::TOUCH_TARGET))
        .px(px(theme::SPACING_MD))
        .rounded(px(theme::RADIUS_CONTROL))
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .bg(move || {
            if selected() {
                theme::tint(theme::primary())
            } else {
                theme::block_surface()
            }
        })
        .cursor(Cursor::Pointer)
        .hover(|style| style.bg(theme::row_pressed_bg()))
        .active(|style| style.bg(theme::row_pressed_bg()))
        .on_press(on_press)
        .child(
            svg(glyph)
                .size(px(theme::ICON_MD))
                .flex_shrink_0()
                .text_color(move || {
                    if selected() {
                        theme::primary()
                    } else {
                        theme::text_secondary()
                    }
                }),
        )
        .child(
            text(label)
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(theme::font_detail()))
                .font_weight(FontWeight::NORMAL)
                .style_when(selected, |style| style.font_weight(FontWeight::SEMIBOLD))
                .text_color(move || {
                    if selected() {
                        theme::foreground()
                    } else {
                        theme::text_secondary()
                    }
                }),
        )
}

fn page_shell(host: SettingsHost, page: Signal<SettingsPage>) -> impl IntoElement {
    let confirm_clear = signal(false);
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    let confirm_reset_policies = signal(false);
    // Keep the full-screen opaque backdrop mounted across in-settings page
    // switches so the underlying session screen never flashes through while a
    // detail page animates in.
    let shell = view()
        .test_id("settings-compact-shell")
        .absolute()
        .inset(px(0.0))
        .z_index(30)
        .bg(theme::block_page_adaptive())
        .overflow_hidden()
        .flex_col()
        .child(header(host.clone(), page))
        .child(view().flex_1().min_h(px(0.0)).flex_col().child(dynamic({
            let host = host.clone();
            move || {
                let active = page.get();
                crate::motion::bind_subpage_enter(view())
                    .flex_1()
                    .min_h(px(0.0))
                    .flex_col()
                    .child(
                        scroll().flex_1().min_h(px(0.0)).child(
                            view()
                                .w_full()
                                .flex_col()
                                .pl_safe_area_plus(px(PAGE_GUTTER))
                                .pr_safe_area_plus(px(PAGE_GUTTER))
                                .pt(px(theme::SPACING_SM))
                                .pb_safe_area_plus(px(theme::SPACING_XL))
                                .child(
                                    layout::centered_column(layout::FORM_MAX_WIDTH)
                                        .gap(px(CARD_GAP))
                                        .child(body(
                                            host.clone(),
                                            active,
                                            confirm_clear,
                                            #[cfg(all(
                                                feature = "phone-control",
                                                not(target_os = "ios")
                                            ))]
                                            confirm_reset_policies,
                                        )),
                                ),
                        ),
                    )
            }
        })))
        .child(clear_dialog(host.clone(), confirm_clear));
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    let shell = shell.child(reset_policy_dialog(host, confirm_reset_policies));
    shell
}

fn body(
    host: SettingsHost,
    page: SettingsPage,
    confirm_clear: Signal<bool>,
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))] confirm_reset_policies: Signal<
        bool,
    >,
) -> AnyElement {
    match page {
        SettingsPage::Root => root_page(host, confirm_clear).into_element(),
        SettingsPage::Runtime => runtime_page(host).into_element(),
        SettingsPage::Appearance => appearance_page(host).into_element(),
        SettingsPage::Language => language_page(host).into_element(),
        SettingsPage::Conversation => conversation_page(host).into_element(),
        SettingsPage::Notifications => notifications_page(host).into_element(),
        SettingsPage::Device => device_page(host).into_element(),
        #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
        SettingsPage::PhoneControl => phone_control_page(host).into_element(),
        #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
        SettingsPage::PhoneAppPolicy => {
            phone_app_policy_page(host, confirm_reset_policies).into_element()
        }
        SettingsPage::About => about_page(host).into_element(),
    }
}

fn header(host: SettingsHost, page: Signal<SettingsPage>) -> impl IntoElement {
    let on_close = host.on_close.clone();
    view().pt_safe_area().px_safe_area().child(
        view()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px(px(8.0))
            .child(
                button()
                    .size(px(40.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(20.0))
                    .active(|style| style.opacity(0.6))
                    .accessibility_label(copy::text("Back", "返回", "返回"))
                    .on_press(move || match page.get_untracked().parent() {
                        None => on_close(),
                        Some(parent) => page.set(parent),
                    })
                    .child(
                        svg(icon(include_str!("../../assets/icons/chevron-left.svg")))
                            .w(px(22.0))
                            .h(px(22.0))
                            .text_color(theme::foreground),
                    ),
            )
            .child(
                view().flex_1().items_center().child(
                    text(move || page.get().title())
                        .truncate()
                        .text_size(px(theme::font_body()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::foreground),
                ),
            )
            .child(view().w(px(40.0)).h(px(40.0))),
    )
}

/// The index: what each topic is set to, and the way into it.
fn root_page(host: SettingsHost, confirm_clear: Signal<bool>) -> impl IntoElement {
    let appearance = host.appearance;
    let language = host.language;
    let notifications = host.notifications;
    let saved = host.saved;
    let live_signals = host
        .live_updates
        .as_ref()
        .map(|live| (live.enabled, live.system_status));
    let app_rows: Vec<AnyElement> = vec![
        index_row(
            icon(include_str!("../../assets/icons/palette.svg")),
            copy::text("Appearance", "外观", "外觀"),
            move || appearance_label(appearance.get()).to_owned(),
            navigate(host.page, SettingsPage::Appearance),
        )
        .into_element(),
        divider_from(60.0).into_element(),
        index_row(
            icon(include_str!("../../assets/icons/globe.svg")),
            copy::text("Language", "语言", "語言"),
            move || language_label(language.get()).to_owned(),
            navigate(host.page, SettingsPage::Language),
        )
        .into_element(),
        divider_from(60.0).into_element(),
        index_row(
            icon(include_str!("../../assets/icons/message-square.svg")),
            copy::text("Conversation", "会话", "工作階段"),
            String::new,
            navigate(host.page, SettingsPage::Conversation),
        )
        .into_element(),
        divider_from(60.0).into_element(),
        index_row_with_tone(
            icon(include_str!("../../assets/icons/activity.svg")),
            copy::text("Notifications", "通知", "通知"),
            move || {
                if !notifications.get() {
                    return copy::text("Off", "关", "關").to_owned();
                }
                if let Some((live_enabled, sys)) = live_signals {
                    let live_on = live_enabled.get();
                    let status = sys.get();
                    if status.needs_notifications() {
                        return copy::text("Blocked", "未授权", "未授權").to_owned();
                    }
                    let missing = status.missing_permission_count(live_on);
                    if missing > 0 {
                        return match copy::language() {
                            copy::Language::SimplifiedChinese => {
                                format!("待开启 ({missing} 项)")
                            }
                            copy::Language::TraditionalChinese => {
                                format!("待開啟 ({missing} 項)")
                            }
                            _ => format!("{missing} to enable"),
                        };
                    }
                }
                copy::text("On", "开", "開").to_owned()
            },
            move || {
                if !notifications.get() {
                    return false;
                }
                live_signals.is_some_and(|(live_enabled, sys)| {
                    let live_on = live_enabled.get();
                    sys.with(|s| s.missing_permission_count(live_on) > 0)
                })
            },
            navigate(host.page, SettingsPage::Notifications),
        )
        .into_element(),
    ];
    let device_row = index_row(
        icon(include_str!("../../assets/icons/settings.svg")),
        copy::text("This device", "本机", "本機"),
        String::new,
        navigate(host.page, SettingsPage::Device),
    );
    #[cfg_attr(
        not(all(feature = "phone-control", not(target_os = "ios"))),
        allow(unused_mut)
    )]
    let mut device_rows: Vec<AnyElement> = vec![device_row.into_element()];
    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    if let Some(phone_control) = host.phone_control.clone() {
        let pc_state = phone_control.state;
        device_rows.push(divider_from(60.0).into_element());
        device_rows.push(
            index_row(
                icon(include_str!("../../assets/icons/monitor.svg")),
                copy::text("Phone control", "手机控制", "手機控制"),
                move || {
                    pc_state.with(|s| {
                        if !s.enabled_by_user {
                            copy::text("Off", "关", "關").to_owned()
                        } else if s.control_state == "ai_active" || s.control_state == "ai_thinking"
                        {
                            copy::text("AI active", "AI 控制中", "AI 控制中").to_owned()
                        } else if s.control_state == "user_takeover" {
                            copy::text("Takeover", "已接管", "已接管").to_owned()
                        } else if s.ready {
                            copy::text("Ready", "就绪", "就緒").to_owned()
                        } else {
                            copy::text("Setup required", "待配置", "待設定").to_owned()
                        }
                    })
                },
                navigate(host.page, SettingsPage::PhoneControl),
            )
            .into_element(),
        );
    }
    let about_row = index_row(
        icon(include_str!("../../assets/icons/vibex-mark.svg")),
        copy::text("About Vibex", "关于 Vibex", "關於 Vibex"),
        || format!("v{}", env!("CARGO_PKG_VERSION")),
        navigate(host.page, SettingsPage::About),
    );
    let danger = when(
        move || !saved.with(|saved| saved.is_empty()),
        move || danger_card(confirm_clear),
    );
    view()
        .w_full()
        .flex_col()
        .gap(px(CARD_GAP))
        .child(runtime_summary(host.clone()))
        .child(section_label(copy::text("App", "应用", "應用")))
        .child(plain_card(app_rows))
        .child(section_label(copy::text("Device", "设备", "裝置")))
        .child(plain_card(device_rows))
        .child(section_label(copy::text("More", "更多", "更多")))
        .child(plain_card(vec![about_row.into_element()]))
        .child(danger)
        .child(
            text(move || {
                copy::text(
                    "Settings apply to this phone only.",
                    "以上设置仅作用于这台手机。",
                    "以上設定僅作用於這台手機。",
                )
            })
            .w_full()
            .px(px(4.0))
            .pt(px(4.0))
            .text_size(px(theme::font_hint()))
            .text_color(subtitle_text),
        )
}

fn runtime_summary(host: SettingsHost) -> impl IntoElement {
    let runtime = host.runtime;
    let saved = host.saved;
    let page = host.page;
    let connected = move || runtime.get().is_some();
    button()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .shadow_xs()
        .mb(px(12.0))
        .bg(theme::block_surface)
        .px(px(theme::SPACING_LG))
        .py(px(14.0))
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .active(|style| style.opacity(0.85))
        .on_press(move || page.set(SettingsPage::Runtime))
        .child(
            view()
                .size(px(36.0))
                .flex_shrink_0()
                .rounded(px(18.0))
                .bg(move || {
                    if connected() {
                        theme::color_token("chart-1").opacity(0.16)
                    } else {
                        theme::block_inset()
                    }
                })
                .items_center()
                .justify_center()
                .child(
                    svg(icon(include_str!("../../assets/icons/monitor.svg")))
                        .w(px(20.0))
                        .h(px(20.0))
                        .text_color(move || {
                            if connected() {
                                theme::color_token("chart-1")
                            } else {
                                theme::text_secondary()
                            }
                        }),
                ),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .child(
                    text(move || {
                        runtime
                            .get()
                            .map(|label| label.to_string())
                            .unwrap_or_else(|| {
                                copy::text(
                                    "No runtime connected",
                                    "未连接运行时",
                                    "尚未連線執行環境",
                                )
                                .to_owned()
                            })
                    })
                    .truncate()
                    .text_size(px(theme::font_detail()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::foreground),
                )
                .child(
                    text(move || {
                        let count = saved.with(|saved| saved.len());
                        let status = if connected() {
                            copy::text("Connected", "已连接", "已連線")
                        } else {
                            copy::text("Not connected", "未连接", "未連線")
                        };
                        if count == 0 {
                            format!(
                                "{status} · {}",
                                copy::text(
                                    "no saved runtimes",
                                    "没有已保存的运行时",
                                    "沒有已儲存的執行環境"
                                )
                            )
                        } else {
                            format!(
                                "{status} · {count} {}",
                                copy::text("saved", "个已保存", "個已儲存")
                            )
                        }
                    })
                    .text_size(px(theme::font_micro()))
                    .text_color(subtitle_text),
                ),
        )
        .child(
            svg(icon(include_str!("../../assets/icons/chevron-right.svg")))
                .w(px(theme::ICON_MD))
                .h(px(theme::ICON_MD))
                .flex_shrink_0()
                .text_color(subtle_icon),
        )
}

fn runtime_page(host: SettingsHost) -> impl IntoElement {
    let connected = move || host.runtime.get().is_some();
    let actions = {
        let on_reconnect = host.on_reconnect.clone();
        let on_switch = host.on_switch_runtime.clone();
        let on_disconnect = host.on_disconnect.clone();
        move || {
            view()
                .w_full()
                .flex_col()
                .child(action_row(
                    icon(include_str!("../../assets/icons/refresh.svg")),
                    copy::text("Reconnect", "重新连接", "重新連線"),
                    copy::text(
                        "Retry this runtime without pairing again",
                        "无需重新配对即可重试",
                        "無需重新配對即可重試",
                    ),
                    false,
                    false,
                    {
                        let on_reconnect = on_reconnect.clone();
                        move || on_reconnect()
                    },
                ))
                .child(divider_from(60.0))
                .child(action_row(
                    icon(include_str!("../../assets/icons/chevron-right.svg")),
                    copy::text("Switch runtime", "切换运行时", "切換執行環境"),
                    copy::text(
                        "Choose, rename or remove a saved runtime",
                        "选择、重命名或移除已保存的运行时",
                        "選擇、重新命名或移除已儲存的執行環境",
                    ),
                    false,
                    true,
                    {
                        let on_switch = on_switch.clone();
                        move || on_switch()
                    },
                ))
                .child(divider_from(60.0))
                .child(action_row(
                    icon(include_str!("../../assets/icons/plug-zap.svg")),
                    copy::text("Disconnect", "断开连接", "中斷連線"),
                    copy::text(
                        "End this connection; nothing is unpaired",
                        "仅结束本次连接，不会解除配对",
                        "僅結束本次連線，不會解除配對",
                    ),
                    true,
                    false,
                    {
                        let on_disconnect = on_disconnect.clone();
                        move || on_disconnect()
                    },
                ))
        }
    };
    view()
        .w_full()
        .flex_col()
        .gap(px(CARD_GAP))
        .child(runtime_summary(host.clone()))
        .child(when(connected, {
            let actions = actions;
            move || {
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(CARD_GAP))
                    .child(section_label(copy::text("Connection", "连接", "連線")))
                    .child(plain_card(vec![actions().into_element()]))
            }
        }))
        .child(when(move || !connected(), {
            let on_close = host.on_close.clone();
            move || {
                let on_close = on_close.clone();
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(CARD_GAP))
                    .child(section_label(copy::text("Pairing", "配对", "配對")))
                    .child(footer_note(copy::text(
                        "Open pairing to scan a code, find a runtime nearby, or paste a pairing link.",
                        "打开配对页扫码、查找附近的运行时，或粘贴配对链接。",
                        "開啟配對頁掃碼、尋找附近的執行環境，或貼上配對連結。",
                    )))
                    .child(
                        action::primary(
                            copy::text("Open pairing", "打开配对", "開啟配對"),
                            icon(include_str!("../../assets/icons/chevron-left.svg")),
                            move || on_close(),
                        )
                        .w_full(),
                    )
            }
        }))
}

fn appearance_page(host: SettingsHost) -> impl IntoElement {
    let appearance = host.appearance;
    let font_scale = host.font_scale;
    let choices = [
        (
            Appearance::System,
            copy::text("System", "跟随系统", "跟隨系統"),
        ),
        (Appearance::Light, copy::text("Light", "浅色", "淺色")),
        (Appearance::Dark, copy::text("Dark", "深色", "深色")),
    ];
    let mut theme_rows: Vec<AnyElement> = Vec::new();
    for (index, (choice, label)) in choices.into_iter().enumerate() {
        if index > 0 {
            theme_rows.push(divider_from(50.0).into_element());
        }
        theme_rows.push(
            radio_row(label, None, appearance, choice, {
                let on_appearance = host.on_appearance.clone();
                move || on_appearance(choice)
            })
            .into_element(),
        );
    }
    view()
        .w_full()
        .flex_col()
        .gap(px(CARD_GAP))
        .child(section_label(copy::text("Theme", "主题", "主題")))
        .child(plain_card(theme_rows))
        .child(section_label(copy::text(
            "Text size",
            "文字大小",
            "文字大小",
        )))
        .child(plain_card(vec![
            row_shell()
                .child(label_block(
                    copy::text("Scale", "缩放比例", "縮放比例"),
                    copy::text(
                        "Scales copy and spacing across the app",
                        "缩放应用内的文字与间距",
                        "縮放應用程式內的文字與間距",
                    ),
                ))
                .child(text_size_stepper(font_scale, host.on_font_scale.clone()))
                .into_element(),
            divider().into_element(),
            view()
                .w_full()
                .px(px(16.0))
                .py(px(12.0))
                .child(
                    view()
                        .w_full()
                        .rounded(px(10.0))
                        .bg(theme::block_inset)
                        .p(px(12.0))
                        .child(
                            text(move || format!("Aa  {}", font_scale_label(font_scale.get())))
                                .text_size(move || {
                                    px(font_scale.get() as f32 / 100.0 * theme::FONT_BODY)
                                })
                                .text_color(theme::text_secondary),
                        ),
                )
                .into_element(),
        ]))
        .child(section_label(copy::text("Motion", "动效", "動效")))
        .child(plain_card(vec![
            toggle_row(
                copy::text("Reduce motion", "减少动效", "減少動效"),
                copy::text(
                    "Skip page and sheet transitions",
                    "跳过页面与弹层的过渡动画",
                    "跳過頁面與彈層的轉場動畫",
                ),
                host.reduce_motion,
                host.on_reduce_motion.clone(),
                None,
            )
            .into_element(),
        ]))
}

fn language_page(host: SettingsHost) -> impl IntoElement {
    use copy::LanguagePreference as Choice;
    let language = host.language;
    let choices = [
        (
            Choice::System,
            copy::text("System", "跟随系统", "跟隨系統"),
            Some(copy::text(
                "Use the phone's language",
                "使用手机的系统语言",
                "使用手機的系統語言",
            )),
        ),
        (Choice::English, "English", None),
        (Choice::SimplifiedChinese, "简体中文", None),
        (Choice::TraditionalChinese, "繁體中文", None),
        (Choice::Japanese, "日本語", None),
        (Choice::Korean, "한국어", None),
        (Choice::German, "Deutsch", None),
        (Choice::French, "Français", None),
        (Choice::Spanish, "Español", None),
        (Choice::BrazilianPortuguese, "Português (BR)", None),
        (Choice::Russian, "Русский", None),
    ];
    let mut rows: Vec<AnyElement> = Vec::new();
    for (index, (choice, label, detail)) in choices.into_iter().enumerate() {
        if index > 0 {
            rows.push(divider_from(50.0).into_element());
        }
        rows.push(
            radio_row(label, detail, language, choice, {
                let on_language = host.on_language.clone();
                move || on_language(choice)
            })
            .into_element(),
        );
    }
    view()
        .w_full()
        .flex_col()
        .gap(px(CARD_GAP))
        .child(section_label(copy::text(
            "Interface language",
            "界面语言",
            "介面語言",
        )))
        .child(plain_card(rows))
        .child(
            text(copy::text(
                "The choice applies at once and is kept for the next launch.",
                "更改会立即生效，并在下次启动时保留。",
                "變更會立即生效，並在下次啟動時保留。",
            ))
            .w_full()
            .px(px(16.0))
            .text_size(px(theme::font_hint()))
            .text_color(subtitle_text),
        )
}

fn conversation_page(host: SettingsHost) -> impl IntoElement {
    let mut rows: Vec<AnyElement> = vec![
        toggle_row(
            copy::text("Token usage", "Token 使用量", "Token 使用量"),
            copy::text(
                "Show the session's token counters above the composer",
                "在输入框上方显示本次会话的 Token 用量",
                "在輸入框上方顯示本次工作階段的 Token 用量",
            ),
            host.show_token_usage,
            host.on_show_token_usage.clone(),
            None,
        )
        .into_element(),
    ];
    rows.push(divider().into_element());
    rows.push(
        toggle_row(
            copy::text("Plan and goal", "计划与目标", "計畫與目標"),
            copy::text(
                "Show the plan and goal bars the runtime publishes",
                "显示运行时提供的计划与目标",
                "顯示執行環境提供的計畫與目標",
            ),
            host.show_plan_goal,
            host.on_show_plan_goal.clone(),
            None,
        )
        .into_element(),
    );
    rows.push(divider().into_element());
    rows.push(
        toggle_row(
            copy::text("Generation status", "生成状态", "生成狀態"),
            copy::text(
                "Show a live line while the Agent works",
                "Agent 工作时显示实时状态行",
                "Agent 工作時顯示即時狀態列",
            ),
            host.show_generation_status,
            host.on_show_generation_status.clone(),
            None,
        )
        .into_element(),
    );
    rows.push(divider().into_element());
    rows.push(
        toggle_row(
            copy::text("Reasoning", "思考过程", "思考過程"),
            copy::text(
                "Show the Agent's reasoning rows",
                "显示 Agent 的推理内容",
                "顯示 Agent 的推理內容",
            ),
            host.show_reasoning,
            host.on_show_reasoning.clone(),
            None,
        )
        .into_element(),
    );
    rows.push(divider().into_element());
    rows.push(
        toggle_row(
            copy::text(
                "Continue paused turns",
                "自动继续暂停的回合",
                "自動繼續暫停的回合",
            ),
            copy::text(
                "Resume a turn that paused instead of waiting for a tap",
                "回合暂停后自动继续，无需手动点击",
                "回合暫停後自動繼續，無需手動點擊",
            ),
            host.auto_continue,
            host.on_auto_continue.clone(),
            None,
        )
        .into_element(),
    );
    #[cfg_attr(
        not(all(feature = "phone-control", not(target_os = "ios"))),
        allow(unused_mut)
    )]
    let mut page = view()
        .w_full()
        .flex_col()
        .gap(px(CARD_GAP))
        .child(section_label(copy::text("Timeline", "时间线", "時間線")))
        .child(plain_card(rows))
        .child(footer_note(copy::text(
            "These choices change what the transcript draws on this phone.",
            "这些选项只影响这台手机上时间线的显示内容。",
            "這些選項只影響這台手機上時間線的顯示內容。",
        )));

    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    if let Some(pc) = host.phone_control {
        let state = pc.state;
        let capsule_enabled_sig = signal(state.with_untracked(|s| s.capsule_enabled));
        let capsule_auto_dock_sig = signal(state.with_untracked(|s| s.capsule_auto_dock));
        let capsule_hide_fs_sig = signal(state.with_untracked(|s| s.capsule_hide_fullscreen));
        let capsule_tile_sig = signal(state.with_untracked(|s| s.capsule_tile_enabled));
        effect(move || {
            let snap = state.get();
            if capsule_enabled_sig.get_untracked() != snap.capsule_enabled {
                capsule_enabled_sig.set(snap.capsule_enabled);
            }
            if capsule_auto_dock_sig.get_untracked() != snap.capsule_auto_dock {
                capsule_auto_dock_sig.set(snap.capsule_auto_dock);
            }
            if capsule_hide_fs_sig.get_untracked() != snap.capsule_hide_fullscreen {
                capsule_hide_fs_sig.set(snap.capsule_hide_fullscreen);
            }
            if capsule_tile_sig.get_untracked() != snap.capsule_tile_enabled {
                capsule_tile_sig.set(snap.capsule_tile_enabled);
            }
        });

        let capsule_action = pc.on_capsule_action.clone();
        let capsule_rows: Vec<AnyElement> = vec![
            toggle_row(
                copy::text("Floating status capsule", "全局悬浮状态胶囊", "全域懸浮狀態膠囊"),
                copy::text(
                    "Shows Agent status over other apps; tap for the fan menu or long-press to open the session",
                    "跨应用展示 Agent 运行状态，点按展开扇形菜单，长按直接打开对应会话",
                    "跨應用顯示 Agent 執行狀態，點按展開扇形選單，長按直接開啟對應工作階段",
                ),
                capsule_enabled_sig,
                {
                    let act = capsule_action.clone();
                    Rc::new(move |enabled| {
                        act("set_capsule_enabled", if enabled { "true" } else { "false" });
                    })
                },
                None,
            )
            .into_element(),
            divider().into_element(),
            toggle_row(
                copy::text("Auto-dock to edge", "闲置贴边收缩", "閒置貼邊收縮"),
                copy::text(
                    "Shrinks into a low-profile edge handle after 3 seconds of inactivity",
                    "闲置 3 秒后自动贴边缩成半透明把手，减少遮挡",
                    "閒置 3 秒後自動貼邊縮成半透明把手，減少遮擋",
                ),
                capsule_auto_dock_sig,
                {
                    let act = capsule_action.clone();
                    Rc::new(move |enabled| {
                        act("set_capsule_auto_dock", if enabled { "true" } else { "false" });
                    })
                },
                None,
            )
            .into_element(),
            divider().into_element(),
            toggle_row(
                copy::text("Hide in fullscreen", "全屏自动隐藏", "全螢幕自動隱藏"),
                copy::text(
                    "Hides the capsule while watching video or playing fullscreen games",
                    "看视频或全屏游戏时自动隐藏胶囊，退出后恢复",
                    "看影片或全螢幕遊戲時自動隱藏膠囊，退出後恢復",
                ),
                capsule_hide_fs_sig,
                {
                    let act = capsule_action.clone();
                    Rc::new(move |enabled| {
                        act(
                            "set_capsule_hide_fullscreen",
                            if enabled { "true" } else { "false" },
                        );
                    })
                },
                None,
            )
            .into_element(),
            divider().into_element(),
            toggle_row(
                copy::text("Quick Settings tile", "快捷设置磁贴", "快速設定方塊"),
                copy::text(
                    "Adds a Vibex status tile in the system control center to toggle the capsule",
                    "在系统下拉控制中心启用 Vibex 状态磁贴，一键显示或隐藏胶囊",
                    "在系統下拉控制中心啟用 Vibex 狀態方塊，一鍵顯示或隱藏膠囊",
                ),
                capsule_tile_sig,
                {
                    let act = capsule_action.clone();
                    Rc::new(move |enabled| {
                        act(
                            "set_capsule_quick_tile",
                            if enabled { "true" } else { "false" },
                        );
                    })
                },
                None,
            )
            .into_element(),
            divider().into_element(),
            action_row(
                icon(include_str!("../../assets/icons/scan-line.svg")),
                copy::text("Ask this screen", "问这一屏", "問這一屏"),
                copy::text(
                    "Capture the current screen and attach it straight to the composer draft",
                    "截取当前屏幕并直接附加到会话草稿中",
                    "擷取目前螢幕並直接附加到工作階段草稿中",
                ),
                false,
                true,
                {
                    let act = capsule_action.clone();
                    move || act("trigger_ask_screen", "full")
                },
            )
            .into_element(),
            divider().into_element(),
            action_row(
                icon(include_str!("../../assets/icons/pencil.svg")),
                copy::text("Crop & annotate screen", "框选截图标注", "框選截圖標註"),
                copy::text(
                    "Capture, crop, highlight, mosaic, or label a region before attaching",
                    "截屏后进行框选裁剪、画框、箭头、马赛克或文字标注再发送",
                    "截圖後進行框選裁剪、畫框、箭頭、馬賽克或文字標註再傳送",
                ),
                false,
                true,
                {
                    let act = capsule_action;
                    move || act("trigger_ask_screen", "annotate")
                },
            )
            .into_element(),
        ];

        page = page
            .child(section_label(copy::text(
                "Floating capsule",
                "全局悬浮胶囊",
                "全域懸浮膠囊",
            )))
            .child(plain_card(capsule_rows));
    }

    page
}

fn notifications_page(host: SettingsHost) -> impl IntoElement {
    let master = host.notifications;
    let mut rows: Vec<AnyElement> = vec![
        toggle_row(
            copy::text("Enable notifications", "启用通知", "啟用通知"),
            copy::text(
                "Allow Vibex to alert you outside the app",
                "允许 Vibex 在应用外提醒你",
                "允許 Vibex 在應用程式外提醒你",
            ),
            master,
            host.on_notifications.clone(),
            None,
        )
        .into_element(),
    ];
    rows.push(divider().into_element());
    rows.push(
        toggle_row(
            copy::text("Agent completed", "Agent 已完成", "Agent 已完成"),
            copy::text(
                "A turn finished while you were away",
                "你离开时回合已完成",
                "你離開時回合已完成",
            ),
            host.notify_completed,
            host.on_notify_completed.clone(),
            Some(master),
        )
        .into_element(),
    );
    rows.push(divider().into_element());
    rows.push(
        toggle_row(
            copy::text("Needs input", "需要输入", "需要輸入"),
            copy::text(
                "An approval or an answer is waiting",
                "有审批或回答在等待",
                "有核准或回答在等待",
            ),
            host.notify_needs_input,
            host.on_notify_needs_input.clone(),
            Some(master),
        )
        .into_element(),
    );
    rows.push(divider().into_element());
    rows.push(
        toggle_row(
            copy::text("Failed", "执行失败", "執行失敗"),
            copy::text(
                "A turn stopped with an error",
                "回合因错误停止",
                "回合因錯誤停止",
            ),
            host.notify_failed,
            host.on_notify_failed.clone(),
            Some(master),
        )
        .into_element(),
    );
    let mut container = view().w_full().flex_col().gap(px(CARD_GAP));

    if let Some(live) = host.live_updates.clone() {
        let sys = live.system_status;
        let live_enabled = live.enabled;
        let on_req_notif = live.on_request_notifications.clone();
        let on_open_promo = live.on_open_promotion_settings.clone();
        let on_open_battery = live.on_open_battery_settings.clone();
        let on_open_guide = live.on_open_setup_guide.clone();

        container = container.child(dynamic(move || {
            if !master.get() {
                return view().into_element();
            }
            let status = sys.get();
            let live_on = live_enabled.get();
            let missing = status.missing_permission_count(live_on);
            let Some(next_step) = status.next_missing_action(live_on) else {
                return view().into_element();
            };

            let headline = match copy::language() {
                copy::Language::SimplifiedChinese => format!("还差 {missing} 项系统权限未开启"),
                copy::Language::TraditionalChinese => format!("還差 {missing} 項系統權限未開啟"),
                _ if missing == 1 => "1 system permission needed".to_owned(),
                _ => format!("{missing} system permissions needed"),
            };

            let cta_label = match next_step {
                NotificationPermissionStep::SystemNotifications => {
                    copy::text("Allow notifications", "开启系统通知", "開啟系統通知")
                }
                NotificationPermissionStep::PromotedLiveUpdates => {
                    if status.is_oplus_family() {
                        copy::text("Enable Fluid Cloud", "去开启流体云", "去開啟流體雲")
                    } else {
                        copy::text("Enable live updates", "去开启实时更新", "去開啟即時更新")
                    }
                }
                NotificationPermissionStep::BackgroundSync => {
                    copy::text("Allow background sync", "开启后台同步", "開啟背景同步")
                }
            };

            let mut pills: Vec<AnyElement> = vec![
                permission_status_pill(
                    copy::text("Notifications", "系统通知", "系統通知"),
                    status.notifications_granted,
                )
                .into_element(),
            ];
            if status.supports_promoted && live_on {
                let promo_label = if status.is_oplus_family() {
                    copy::text("Fluid Cloud", "流体云", "流體雲")
                } else {
                    copy::text("Live updates", "实时更新", "即時更新")
                };
                pills.push(permission_status_pill(promo_label, status.promoted_granted).into_element());
            }
            if live_on {
                pills.push(
                    permission_status_pill(
                        copy::text("Background sync", "后台同步", "背景同步"),
                        status.battery_unrestricted,
                    )
                    .into_element(),
                );
            }

            let on_req = on_req_notif.clone();
            let on_promo = on_open_promo.clone();
            let on_bat = on_open_battery.clone();
            let on_guide = on_open_guide.clone();

            view()
                .test_id("notifications-readiness-card")
                .w_full()
                .mb(px(12.0))
                .rounded(px(CARD_RADIUS))
                .bg(theme::block_surface)
                .border_1()
                .border_color(move || theme::accent_yellow().opacity(0.4))
                .p(px(theme::SPACING_MD))
                .flex_col()
                .gap(px(theme::SPACING_SM))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_start()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            svg(icon(include_str!("../../assets/icons/triangle-alert.svg")))
                                .size(px(18.0))
                                .mt(px(2.0))
                                .flex_shrink_0()
                                .text_color(theme::accent_yellow),
                        )
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    text(headline)
                                        .text_size(px(theme::font_detail()))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::foreground),
                                )
                                .child(
                                    text(copy::text(
                                        "In-app live status and lock screen details are on by default. Grant the system permissions below so alerts and capsules appear.",
                                        "应用内实时状态卡片与锁屏详情已默认开启，补齐系统权限后即可正常收到提醒与顶部胶囊。",
                                        "應用內即時狀態卡片與鎖定畫面詳情已預設開啟，補齊系統權限後即可正常收到提醒與頂部膠囊。",
                                    ))
                                    .text_size(px(theme::font_hint()))
                                    .text_color(subtitle_text),
                                ),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(pills),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_center()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            action::solid(cta_label, move || match next_step {
                                NotificationPermissionStep::SystemNotifications => on_req(),
                                NotificationPermissionStep::PromotedLiveUpdates => on_promo(),
                                NotificationPermissionStep::BackgroundSync => on_bat(),
                            })
                            .test_id("notifications-readiness-next-btn")
                            .h(px(36.0))
                            .px(px(theme::SPACING_MD)),
                        )
                        .child(
                            action::link(
                                copy::text("Setup guide", "查看引导", "查看引導"),
                                move || on_guide(),
                            )
                            .test_id("notifications-readiness-guide-btn"),
                        ),
                )
                .into_element()
        }));
    }

    container = container
        .child(section_label(copy::text("Alerts", "提醒", "提醒")))
        .child(plain_card(rows))
        .child(footer_note(copy::text(
            "Category switches stay off while notifications are disabled.",
            "关闭通知后，分类开关会保持不可操作。",
            "關閉通知後，分類開關會保持不可操作。",
        )));

    if let Some(live) = host.live_updates.clone() {
        let sys = live.system_status;
        let live_enabled = live.enabled;
        let lock_details_allowed = signal(master.get_untracked() && live_enabled.get_untracked());
        effect(move || {
            lock_details_allowed.set(master.get() && live_enabled.get());
        });

        let section_title = move || {
            sys.with(|s| {
                let base = if s.supports_promoted {
                    match s.oem_brand.as_str() {
                        "color_os" | "realme_ui" => copy::text(
                            "Fluid Cloud & lock screen",
                            "流体云与锁屏实时状态",
                            "流體雲與鎖定畫面即時狀態",
                        ),
                        "oxygen_os" => copy::text(
                            "Live Alerts & lock screen",
                            "流体云与锁屏实时状态",
                            "流體雲與鎖定畫面即時狀態",
                        ),
                        _ => copy::text(
                            "Live updates & lock screen",
                            "实时更新与锁屏状态",
                            "即時更新與鎖定畫面狀態",
                        ),
                    }
                } else {
                    copy::text(
                        "Live lock screen status",
                        "锁屏实时状态卡片",
                        "鎖定畫面即時狀態卡片",
                    )
                };
                if s.rom_badge.is_empty() {
                    base.to_owned()
                } else {
                    format!("{base} · {}", s.rom_badge)
                }
            })
        };

        let mut live_rows: Vec<AnyElement> = vec![
            toggle_row(
                copy::text("Live status card", "实时状态卡片", "即時狀態卡片"),
                copy::text(
                    "Show active sessions, live timer, and approvals in the status pill and lock screen",
                    "在灵动岛 / 流体云胶囊与锁屏展示运行中会话、实时计时与快捷审批",
                    "在狀態膠囊與鎖定畫面顯示執行中工作階段、即時計時與快速核准",
                ),
                live.enabled,
                live.on_set_enabled.clone(),
                Some(master),
            )
            .into_element(),
            divider().into_element(),
            toggle_row(
                copy::text(
                    "Show details on lock screen",
                    "锁屏显示详细内容",
                    "鎖定畫面顯示詳細內容",
                ),
                copy::text(
                    "When off, hides session titles and quick approval buttons while locked",
                    "关闭后，锁屏仅显示计数并隐藏会话标题与快捷审批按钮",
                    "關閉後，鎖定畫面僅顯示計數並隱藏工作階段標題與核准按鈕",
                ),
                live.lock_screen_details,
                live.on_set_lock_screen_details.clone(),
                Some(lock_details_allowed),
            )
            .into_element(),
        ];

        let on_req_notif = live.on_request_notifications.clone();
        let on_open_perm = live.on_open_promotion_settings.clone();
        live_rows.push(divider().into_element());
        live_rows.push(
            button()
                .w_full()
                .min_h(px(ROW_MIN))
                .px(px(16.0))
                .py(px(9.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .active(|style| style.opacity(0.8))
                .on_press(move || {
                    if sys.with_untracked(|s| s.needs_notifications()) {
                        on_req_notif();
                    } else {
                        on_open_perm();
                    }
                })
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            text(move || {
                                sys.with(|s| {
                                    if s.supports_promoted {
                                        match s.oem_brand.as_str() {
                                            "color_os" | "realme_ui" => copy::text(
                                                "Fluid Cloud permission",
                                                "系统流体云权限",
                                                "系統流體雲權限",
                                            ),
                                            "oxygen_os" => copy::text(
                                                "Live Alerts permission",
                                                "系统流体云权限",
                                                "系統流體雲權限",
                                            ),
                                            _ => copy::text(
                                                "System live updates permission",
                                                "系统实时更新权限",
                                                "系統即時更新權限",
                                            ),
                                        }
                                    } else {
                                        copy::text(
                                            "System notification settings",
                                            "系统通知设置",
                                            "系統通知設定",
                                        )
                                    }
                                })
                            })
                            .text_size(px(theme::font_body()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                        )
                        .child(
                            text(move || {
                                sys.with(|s| {
                                    if !s.notifications_granted {
                                        copy::text(
                                            "Allow notifications in system settings first",
                                            "请先在系统设置中开启通知权限",
                                            "請先在系統設定中開啟通知權限",
                                        )
                                    } else if s.supports_promoted && !s.promoted_granted {
                                        copy::text(
                                            "Tap to allow status bar capsule and lock screen promotion",
                                            "点击开启实时更新 / 流体云授权以在顶部胶囊展示",
                                            "點擊開啟即時更新授權以在頂部膠囊顯示",
                                        )
                                    } else if s.supports_promoted {
                                        copy::text(
                                            "Promoted ongoing live updates enabled",
                                            "已开启系统实时更新 / 流体云展示",
                                            "已開啟系統即時更新展示",
                                        )
                                    } else {
                                        copy::text(
                                            "Shows ongoing live timer card in shade and lock screen",
                                            "在通知栏与锁屏展示实时计时卡片（Android 16+ 支持顶部胶囊）",
                                            "在通知列與鎖定畫面顯示即時卡片（Android 16+ 支援頂部膠囊）",
                                        )
                                    }
                                })
                            })
                            .text_size(px(theme::font_micro()))
                            .text_color(subtitle_text),
                        ),
                )
                .child(
                    text(move || {
                        sys.with(|s| {
                            if !s.notifications_granted
                                || (s.supports_promoted && !s.promoted_granted)
                            {
                                copy::text("Enable", "去开启", "去開啟").to_owned()
                            } else if s.supports_promoted {
                                copy::text("Enabled", "已开启", "已開啟").to_owned()
                            } else {
                                copy::text("Manage", "管理", "管理").to_owned()
                            }
                        })
                    })
                    .flex_shrink_0()
                    .text_size(px(theme::font_caption()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        sys.with(|s| {
                            if !s.notifications_granted
                                || (s.supports_promoted && !s.promoted_granted)
                            {
                                theme::primary()
                            } else {
                                subtle_text()
                            }
                        })
                    }),
                )
                .child(
                    svg(icon(include_str!("../../assets/icons/chevron-right.svg")))
                        .w(px(theme::ICON_SM))
                        .h(px(theme::ICON_SM))
                        .flex_shrink_0()
                        .text_color(subtle_icon),
                )
                .into_element(),
        );

        let on_open_battery = live.on_open_battery_settings.clone();
        live_rows.push(divider().into_element());
        live_rows.push(
            button()
                .w_full()
                .min_h(px(ROW_MIN))
                .px(px(16.0))
                .py(px(9.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .active(|style| style.opacity(0.8))
                .on_press(move || on_open_battery())
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            text(copy::text(
                                "Background real-time sync",
                                "后台实时同步",
                                "背景即時同步",
                            ))
                            .text_size(px(theme::font_body()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                        )
                        .child(
                            text(move || {
                                sys.with(|s| {
                                    let is_oplus = matches!(
                                        s.oem_brand.as_str(),
                                        "color_os" | "oxygen_os" | "realme_ui"
                                    );
                                    if !s.battery_unrestricted {
                                        if is_oplus {
                                            copy::text(
                                                "Allow unrestricted battery so the system does not freeze Fluid Cloud sync",
                                                "防止系统后台冻结导致灵动岛与流体云数据滞后，建议设为无限制",
                                                "防止系統背景凍結導致即時膠囊資料延遲，建議設為無限制",
                                            )
                                        } else {
                                            copy::text(
                                                "Allow unrestricted battery usage so live updates stay synced in background",
                                                "关闭电池优化限制，避免后台断连导致实时卡片数据不同步",
                                                "關閉電池最佳化限制，避免背景斷線導致即時卡片資料不同步",
                                            )
                                        }
                                    } else if is_oplus {
                                        copy::text(
                                            "Battery unrestricted · tap to check full background activity",
                                            "已忽略电池优化 · 可点此检查「允许完全后台行为」",
                                            "已忽略電池最佳化 · 可點此檢查「允許完全背景行為」",
                                        )
                                    } else {
                                        copy::text(
                                            "Unrestricted background sync enabled",
                                            "已允许后台无限制实时同步",
                                            "已允許背景無限制即時同步",
                                        )
                                    }
                                })
                            })
                            .text_size(px(theme::font_micro()))
                            .text_color(subtitle_text),
                        ),
                )
                .child(
                    text(move || {
                        sys.with(|s| {
                            if !s.battery_unrestricted {
                                copy::text("Enable", "去开启", "去開啟").to_owned()
                            } else {
                                copy::text("Enabled", "已开启", "已開啟").to_owned()
                            }
                        })
                    })
                    .flex_shrink_0()
                    .text_size(px(theme::font_caption()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        sys.with(|s| {
                            if !s.battery_unrestricted {
                                theme::primary()
                            } else {
                                subtle_text()
                            }
                        })
                    }),
                )
                .child(
                    svg(icon(include_str!("../../assets/icons/chevron-right.svg")))
                        .w(px(theme::ICON_SM))
                        .h(px(theme::ICON_SM))
                        .flex_shrink_0()
                        .text_color(subtle_icon),
                )
                .into_element(),
        );

        let on_send_test = live.on_send_test.clone();
        let test_secs = live.test_remaining_secs;
        let troubleshoot_open = signal(false);
        live_rows.push(divider().into_element());
        live_rows.push(
            button()
                .test_id("notifications-send-test-row")
                .w_full()
                .min_h(px(ROW_MIN))
                .px(px(16.0))
                .py(px(9.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .active(|style| style.opacity(0.8))
                .on_press(move || on_send_test())
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            text(copy::text(
                                "Test live status & notification",
                                "测试实时状态与通知",
                                "測試即時狀態與通知",
                            ))
                            .text_size(px(theme::font_body()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::foreground),
                        )
                        .child(
                            text(move || {
                                let remaining = test_secs.get();
                                if remaining > 0 {
                                    match copy::language() {
                                        copy::Language::SimplifiedChinese => format!(
                                            "测试胶囊与提醒展示中（剩余 {remaining} 秒），切回桌面或下拉通知栏即可查看"
                                        ),
                                        copy::Language::TraditionalChinese => format!(
                                            "測試膠囊與提醒顯示中（剩餘 {remaining} 秒），切回桌面或下拉通知列即可查看"
                                        ),
                                        _ => format!(
                                            "Test card active ({remaining}s left) — switch to Home or pull down the shade to inspect"
                                        ),
                                    }
                                } else {
                                    copy::text(
                                        "Send a 10s simulated live capsule and test alert to verify system permissions",
                                        "发送 10 秒模拟运行胶囊与测试提醒，立即验证权限是否生效",
                                        "傳送 10 秒模擬執行膠囊與測試提醒，立即驗證權限是否生效",
                                    )
                                    .to_owned()
                                }
                            })
                            .text_size(px(theme::font_micro()))
                            .text_color(subtitle_text),
                        ),
                )
                .child(
                    text(move || {
                        let remaining = test_secs.get();
                        if remaining > 0 {
                            format!("{remaining}s")
                        } else {
                            copy::text("Test", "发送测试", "傳送測試").to_owned()
                        }
                    })
                    .flex_shrink_0()
                    .text_size(px(theme::font_caption()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(move || {
                        if test_secs.get() > 0 {
                            theme::accent_success()
                        } else {
                            theme::primary()
                        }
                    }),
                )
                .into_element(),
        );

        container = container
            .child(
                text(section_title)
                    .w_full()
                    .pt(px(16.0))
                    .pb(px(8.0))
                    .text_size(px(theme::font_caption()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(subtle_text),
            )
            .child(plain_card(live_rows))
            .child(
                view()
                    .w_full()
                    .pt(px(6.0))
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        button()
                            .test_id("notifications-troubleshoot-toggle")
                            .w_full()
                            .min_h(px(32.0))
                            .px(px(4.0))
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .active(|style| style.opacity(0.65))
                            .on_press(move || troubleshoot_open.update(|open| *open = !*open))
                            .child(
                                svg(icon(include_str!(
                                    "../../assets/icons/circle-question-mark.svg"
                                )))
                                .size(px(14.0))
                                .text_color(subtle_icon),
                            )
                            .child(
                                text(copy::text(
                                    "Not seeing the live capsule or notifications?",
                                    "没看到流体云胶囊或收不到通知？查看排查步骤",
                                    "沒看到即時膠囊或收不到通知？查看排查步驟",
                                ))
                                .text_size(px(theme::font_hint()))
                                .text_color(subtitle_text),
                            ),
                    )
                    .child(when(
                        move || troubleshoot_open.get(),
                        move || {
                            view()
                                .test_id("notifications-troubleshoot-tips")
                                .w_full()
                                .rounded(px(theme::RADIUS_CONTROL))
                                .bg(theme::block_surface)
                                .p(px(theme::SPACING_MD))
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    text(move || {
                                        sys.with(|s| {
                                            if s.supports_promoted && s.is_oplus_family() {
                                                copy::text(
                                                    "1. Check System Settings -> Notifications & status bar -> Fluid Cloud -> Vibex is enabled.",
                                                    "1. 检查「系统设置 → 通知与状态栏 → 流体云」中已开启 Vibex。",
                                                    "1. 檢查「系統設定 → 通知與狀態列 → 流體雲」中已開啟 Vibex。",
                                                )
                                            } else if s.supports_promoted {
                                                copy::text(
                                                    "1. Check System Settings -> App notifications -> Live updates allows Vibex.",
                                                    "1. 检查「系统设置 → 应用通知 → 实时更新」中已允许 Vibex 置顶显示。",
                                                    "1. 檢查「系統設定 → 應用通知 → 即時更新」中已允許 Vibex 置頂顯示。",
                                                )
                                            } else {
                                                copy::text(
                                                    "1. Pull down the notification shade or check the lock screen (top status pill requires Android 16+).",
                                                    "1. 下拉通知栏或锁屏查看实时状态卡片（顶部胶囊需要 Android 16+ 系统支持）。",
                                                    "1. 下拉通知列或鎖定螢幕查看即時狀態卡片（頂部膠囊需要 Android 16+ 系統支援）。",
                                                )
                                            }
                                        })
                                    })
                                    .text_size(px(theme::font_hint()))
                                    .text_color(subtitle_text),
                                )
                                .child(
                                    text(move || {
                                        sys.with(|s| {
                                            if s.is_oplus_family() {
                                                copy::text(
                                                    "2. In App Battery usage, enable Allow background activity so sleep does not freeze sync.",
                                                    "2. 在系统应用耗电管理中开启「允许完全后台行为」，避免息屏后后台连接被冻结。",
                                                    "2. 在系統應用耗電管理中開啟「允許完全背景行為」，避免息屏後背景連線被凍結。",
                                                )
                                            } else {
                                                copy::text(
                                                    "2. Verify Do Not Disturb and lock screen notification privacy settings are not hiding alerts.",
                                                    "2. 检查系统勿扰模式与锁屏通知显示设置，避免提醒被系统折叠隐藏。",
                                                    "2. 檢查系統勿擾模式與鎖定畫面通知顯示設定，避免提醒被系統折疊隱藏。",
                                                )
                                            }
                                        })
                                    })
                                    .text_size(px(theme::font_hint()))
                                    .text_color(subtitle_text),
                                )
                        },
                    )),
            )
            .child(footer_note(copy::text(
                "While sessions run in the background, Vibex merges its connection service into the live status card so only one card is shown.",
                "后台运行时会将保活连接与实时状态合并为单张卡片，避免重复通知。",
                "背景執行時會將保活連線與即時狀態合併為單張卡片，避免重複通知。",
            )));
    }

    container
}

fn device_page(host: SettingsHost) -> impl IntoElement {
    let mut rows: Vec<AnyElement> = vec![
        toggle_row(
            copy::text("Haptic feedback", "触感反馈", "觸感回饋"),
            copy::text(
                "Vibrate for gestures and finished actions",
                "手势与操作完成时振动",
                "手勢與操作完成時震動",
            ),
            host.haptics,
            host.on_haptics.clone(),
            None,
        )
        .into_element(),
    ];
    rows.push(divider().into_element());
    rows.push(
        toggle_row(
            copy::text("Keep the screen on", "保持屏幕常亮", "保持螢幕常亮"),
            copy::text(
                "While a turn runs or the terminal is open",
                "当回合运行中或终端打开时",
                "當回合執行中或終端開啟時",
            ),
            host.keep_screen_on,
            host.on_keep_screen_on.clone(),
            None,
        )
        .into_element(),
    );
    view()
        .w_full()
        .flex_col()
        .gap(px(CARD_GAP))
        .child(section_label(copy::text("Feedback", "反馈", "回饋")))
        .child(plain_card(rows))
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChecklistTone {
    Ready,
    ActionNeeded,
    Error,
    Active,
    Optional,
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PolicyFilter {
    All,
    Blocked,
    ReadOnly,
    Allowed,
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct AppPolicyRowIdentity {
    package_name: String,
    label: String,
    locked: bool,
    is_default_blocked: bool,
}

/// Readable amber ink for light and dark surfaces (bright amber on dark, deeper
/// amber on light so small labels maintain clear contrast).
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn status_warn_ink() -> Hsla {
    if nsh_core::element::dark() {
        theme::accent_yellow()
    } else {
        theme::accent_yellow().darken(0.18)
    }
}

/// Converts raw Wireless ADB status / exception strings into concise,
/// localized user-facing copy and indicates whether the message is an error.
#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn friendly_adb_status_message(raw: &str) -> (String, bool) {
    let trimmed = raw.trim();
    let lower = trimmed.to_lowercase();
    if lower.contains("authorization was cancelled") {
        return (
            copy::text(
                "USB debugging authorization was cancelled or timed out. Tap again and choose \"Always allow\".",
                "USB 调试授权已取消或超时，请重试并勾选「始终允许」",
                "USB 除錯授權已取消或逾時，請重試並勾選「一律允許」",
            )
            .to_owned(),
            true,
        );
    }
    if lower.contains("failed to connect to local adb port") {
        return (
            copy::text(
                "Failed to connect to local ADB port :5555. Check USB debugging and retry.",
                "无法连接本机 ADB 5555 端口，请确认已开启「USB 调试」后重试",
                "無法連線本機 ADB 5555 連接埠，請確認已開啟「USB 除錯」後重試",
            )
            .to_owned(),
            true,
        );
    }
    if lower.contains("econnrefused")
        || lower.contains("connection refused")
        || lower.contains("failed to connect")
        || lower.contains("unreachable")
    {
        return (
            copy::text(
                "Cannot reach Wireless debugging. Enable it in Developer Options, then tap Start.",
                "无法连接无线调试端口，请确认已开启无线调试后点击「启动」",
                "無法連線無線除錯連接埠，請確認已開啟無線除錯後點擊「啟動」",
            )
            .to_owned(),
            true,
        );
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return (
            copy::text(
                "Connection timed out. Check Wireless debugging and try again.",
                "连接超时，请确认无线调试已开启后重试",
                "連線逾時，請確認無線除錯已開啟後重試",
            )
            .to_owned(),
            true,
        );
    }
    if lower.contains("wireless debugging is off") {
        return (
            copy::text(
                "Wireless debugging is off. Enable it in Developer Options, then tap Start.",
                "无线调试未开启，请在开发者选项中开启后点击「启动」",
                "無線除錯未開啟，請在開發人員選項中開啟後點擊「啟動」",
            )
            .to_owned(),
            true,
        );
    }
    if lower.contains("pairing expired") || lower.contains("revoked") {
        return (
            copy::text(
                "Pairing expired or revoked. Tap Pair to enter a new 6-digit code.",
                "配对已失效或被撤销，请点击「去配对」重新输码",
                "配對已失效或被撤銷，請點擊「去配對」重新輸碼",
            )
            .to_owned(),
            true,
        );
    }
    if lower.contains("allow notifications") {
        return (
            copy::text(
                "Allow notifications to enter the 6-digit pairing code, then tap Pair again.",
                "请先允许通知权限以输入 6 位配对码，再点击「去配对」",
                "請先允許通知權限以輸入 6 位配對碼，再點擊「去配對」",
            )
            .to_owned(),
            true,
        );
    }
    if lower.contains("connecting to built-in") {
        return (
            copy::text(
                "Starting built-in virtual-screen service...",
                "正在启动内置虚拟副屏服务...",
                "正在啟動內建虛擬副屏服務...",
            )
            .to_owned(),
            false,
        );
    }
    if lower.contains("open wireless debugging") || lower.contains("waiting for pairing dialog") {
        return (
            copy::text(
                "Open Wireless debugging and tap \"Pair device with pairing code\"",
                "请在「无线调试」中点击「使用配对码配对设备」",
                "請在「無線除錯」中點擊「使用配對碼配對裝置」",
            )
            .to_owned(),
            false,
        );
    }
    if lower.contains("pairing port") {
        return (
            copy::text(
                "Pairing port found — enter the 6-digit code in the notification",
                "已发现配对端口，请在通知栏输入 6 位配对码",
                "已發現配對連接埠，請在通知列輸入 6 位配對碼",
            )
            .to_owned(),
            false,
        );
    }
    if lower.contains("always allow") || lower.contains("usb debugging dialog") {
        return (
            copy::text(
                "Check \"Always allow\" and tap Allow on the USB debugging dialog",
                "请在系统弹出的「允许 USB 调试」弹窗中勾选始终允许并点击允许",
                "請在系統彈出的「允許 USB 除錯」對話框中勾選一律允許並點擊允許",
            )
            .to_owned(),
            false,
        );
    }
    if lower.contains("enabling local adb port") || lower.contains("checking local adb port") {
        return (
            copy::text(
                "Enabling local ADB port :5555...",
                "正在开启本机 ADB 5555 端口...",
                "正在開啟本機 ADB 5555 連接埠...",
            )
            .to_owned(),
            false,
        );
    }
    if lower.contains("connecting to local adb port") {
        return (
            copy::text(
                "Connecting to local ADB port :5555...",
                "正在连接本机 ADB 5555 端口...",
                "正在連線本機 ADB 5555 連接埠...",
            )
            .to_owned(),
            false,
        );
    }
    if lower.contains("is not open") && lower.contains("adb tcpip") {
        return (
            copy::text(
                "Port :5555 is closed. Connect Wi-Fi and tap Enable, or run `adb tcpip 5555` from a computer over USB.",
                "本机 5555 端口未开启：请连 Wi-Fi 后点击「开启」，或插电脑执行 adb tcpip 5555",
                "本機 5555 連接埠未開啟：請連 Wi-Fi 後點擊「開啟」，或插電腦執行 adb tcpip 5555",
            )
            .to_owned(),
            true,
        );
    }
    if lower.contains("failed to start built-in service") {
        return (
            copy::text(
                "Could not start built-in service. Check Wireless debugging and retry.",
                "内置服务启动失败，请检查无线调试状态后重试",
                "內建服務啟動失敗，請檢查無線除錯狀態後重試",
            )
            .to_owned(),
            true,
        );
    }
    let is_error = lower.contains("failed")
        || lower.contains("error")
        || trimmed.contains("失败")
        || trimmed.contains("未发现");
    (trimmed.to_owned(), is_error)
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn is_local_adb_status_message(raw: &str) -> bool {
    let lower = raw.to_lowercase();
    lower.contains("local adb")
        || lower.contains("adb tcpip")
        || lower.contains("always allow")
        || lower.contains("usb debugging dialog")
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn filter_and_sort_app_policies(
    entries: &[PhoneAppPolicyEntry],
    filter: PolicyFilter,
    query: &str,
    pinned: &[String],
) -> Vec<AppPolicyRowIdentity> {
    let needle = query.trim().to_lowercase();
    let mut rows: Vec<AppPolicyRowIdentity> = entries
        .iter()
        .filter(|entry| {
            let matches_query = needle.is_empty()
                || entry.label.to_lowercase().contains(&needle)
                || entry.package_name.to_lowercase().contains(&needle);
            if !matches_query {
                return false;
            }
            match filter {
                PolicyFilter::All => true,
                PolicyFilter::Blocked => {
                    entry.access_mode == "blocked" || pinned.contains(&entry.package_name)
                }
                PolicyFilter::ReadOnly => {
                    entry.access_mode == "read_only" || pinned.contains(&entry.package_name)
                }
                PolicyFilter::Allowed => {
                    entry.access_mode == "allowed" || pinned.contains(&entry.package_name)
                }
            }
        })
        .map(|entry| AppPolicyRowIdentity {
            package_name: entry.package_name.clone(),
            label: entry.label.clone(),
            locked: entry.locked,
            is_default_blocked: entry.is_default_blocked,
        })
        .collect();
    rows.sort_by(|a, b| {
        a.label
            .to_lowercase()
            .cmp(&b.label.to_lowercase())
            .then_with(|| {
                a.package_name
                    .to_lowercase()
                    .cmp(&b.package_name.to_lowercase())
            })
    });
    rows
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn app_policy_summary_text(blocked: u32, read_only: u32) -> String {
    match (blocked, read_only) {
        (0, 0) => String::new(),
        (b, 0) => format!("{b} {}", copy::text("blocked", "个禁止", "個禁止")),
        (0, r) => format!("{r} {}", copy::text("read-only", "个只读", "個唯讀")),
        (b, r) => format!(
            "{b} {} · {r} {}",
            copy::text("blocked", "禁止", "禁止"),
            copy::text("read-only", "只读", "唯讀"),
        ),
    }
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn phone_control_page(host: SettingsHost) -> impl IntoElement {
    let Some(pc) = host.phone_control else {
        return view()
            .w_full()
            .flex_col()
            .child(footer_note(copy::text(
                "Virtual-screen phone control requires Android 11 (API 30) or newer.",
                "虚拟副屏手机控制需要 Android 11（API 30）及以上系统。",
                "虛擬副屏手機控制需要 Android 11（API 30）及以上系統。",
            )))
            .into_element();
    };
    let state = pc.state;
    let enabled_sig = signal(state.with_untracked(|s| s.enabled_by_user));
    let auto_mute_sig = signal(state.with_untracked(|s| s.auto_mute));
    effect(move || {
        let snap = state.get();
        if enabled_sig.get_untracked() != snap.enabled_by_user {
            enabled_sig.set(snap.enabled_by_user);
        }
        if auto_mute_sig.get_untracked() != snap.auto_mute {
            auto_mute_sig.set(snap.auto_mute);
        }
    });

    let master_card = plain_card(vec![
        toggle_row(
            copy::text(
                "Allow PC Agent to control this phone",
                "允许 PC Agent 控制此手机",
                "允許 PC Agent 控制此手機",
            ),
            copy::text(
                "Runs apps inside an isolated virtual display; never touches your main screen",
                "在独立虚拟副屏中运行应用，不会抢占你的主屏幕",
                "在獨立虛擬副屏中執行應用，不會搶佔你的主螢幕",
            ),
            enabled_sig,
            pc.on_set_enabled.clone(),
            None,
        )
        .into_element(),
    ]);

    let readiness_header = view()
        .w_full()
        .py(px(8.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    text(copy::text("Readiness", "环境就绪检查", "環境就緒檢查"))
                        .text_size(px(theme::font_caption()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(subtle_text),
                )
                .child(
                    view()
                        .h(px(20.0))
                        .px(px(7.0))
                        .rounded_full()
                        .items_center()
                        .justify_center()
                        .bg(move || {
                            if state.with(|s| s.privilege_ready && s.overlay_ready) {
                                theme::tint(theme::accent_success())
                            } else {
                                theme::tint(theme::accent_yellow())
                            }
                        })
                        .child(
                            text(move || {
                                if state.with(|s| s.privilege_ready && s.overlay_ready) {
                                    copy::text("Ready", "已就绪", "已就緒")
                                } else {
                                    copy::text("Action needed", "待配置", "待設定")
                                }
                            })
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || {
                                if state.with(|s| s.privilege_ready && s.overlay_ready) {
                                    theme::accent_success()
                                } else {
                                    status_warn_ink()
                                }
                            }),
                        ),
                ),
        )
        .child(
            button()
                .h(px(28.0))
                .px(px(10.0))
                .rounded_full()
                .bg(theme::fill)
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .active(|style| style.opacity(0.7))
                .accessibility_label(copy::text("Refresh status", "刷新检测状态", "重新整理狀態"))
                .on_press({
                    let refresh = pc.on_refresh.clone();
                    move || refresh()
                })
                .child(
                    svg(icon(include_str!("../../assets/icons/refresh.svg")))
                        .w(px(13.0))
                        .h(px(13.0))
                        .text_color(theme::text_secondary),
                )
                .child(
                    text(copy::text("Refresh", "刷新", "重新整理"))
                        .text_size(px(theme::font_hint()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_secondary),
                ),
        );

    let privilege_options_open = signal(false);
    let privilege_mode_ready = computed(move || {
        state.with(|s| {
            if s.privilege_ready {
                Some(s.privilege_mode.clone())
            } else {
                None
            }
        })
    });

    let privilege_block = dynamic({
        let on_wireless_adb = pc.on_wireless_adb_action.clone();
        let on_repair = pc.on_wireless_adb_repair.clone();
        let on_shizuku = pc.on_request_shizuku.clone();
        move || {
            if let Some(mode) = privilege_mode_ready.get() {
                let (title, detail) = match mode.as_str() {
                    "root" => (
                        copy::text("Root", "Root 权限", "Root 權限"),
                        copy::text(
                            "Virtual-screen service is active",
                            "虚拟副屏服务运行中",
                            "虛擬副屏服務執行中",
                        ),
                    ),
                    "shizuku" => (
                        copy::text("Shizuku", "Shizuku", "Shizuku"),
                        copy::text(
                            "Authorized · virtual-screen service active",
                            "已授权 · 虚拟副屏服务运行中",
                            "已授權 · 虛擬副屏服務執行中",
                        ),
                    ),
                    _ => (
                        copy::text("Wireless debugging", "无线调试", "無線除錯"),
                        copy::text(
                            "Built-in virtual-screen service active",
                            "内置虚拟副屏服务运行中",
                            "內建虛擬副屏服務執行中",
                        ),
                    ),
                };

                let is_expanded =
                    move || privilege_options_open.get() || state.with(|s| s.adb_pairing_active);
                let is_wireless_active = mode == "wireless_adb";
                let is_shizuku_active = mode == "shizuku";
                let on_wireless_for_panel = on_wireless_adb.clone();
                let on_repair_for_panel = on_repair.clone();
                let on_shizuku_for_panel = on_shizuku.clone();

                return view()
                    .w_full()
                    .flex_col()
                    .child(phone_checklist_row(
                        title,
                        move || detail.to_owned(),
                        || ChecklistTone::Ready,
                        || "",
                        on_wireless_adb.clone(),
                    ))
                    .child(
                        button()
                            .w_full()
                            .min_h(px(36.0))
                            .pl(px(36.0))
                            .pr(px(16.0))
                            .pb(px(10.0))
                            .pt(px(2.0))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .active(|style| style.opacity(0.65))
                            .on_press(move || {
                                privilege_options_open.set(!privilege_options_open.get_untracked());
                            })
                            .child(
                                text(copy::text(
                                    "Switch mode or re-pair",
                                    "切换激活方式 / 重新配对",
                                    "切換啟用方式 / 重新配對",
                                ))
                                .text_size(px(theme::font_hint()))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(subtle_text),
                            )
                            .child(
                                svg(move || {
                                    if is_expanded() {
                                        icon(include_str!("../../assets/icons/chevron-up.svg"))
                                    } else {
                                        icon(include_str!("../../assets/icons/chevron-down.svg"))
                                    }
                                })
                                .w(px(15.0))
                                .h(px(15.0))
                                .flex_shrink_0()
                                .text_color(subtle_icon),
                            ),
                    )
                    .child(when(is_expanded, {
                        move || {
                            let on_wireless = on_wireless_for_panel.clone();
                            let on_repair = on_repair_for_panel.clone();
                            let on_shizuku = on_shizuku_for_panel.clone();
                            let on_wireless_action = {
                                let on_wireless = on_wireless.clone();
                                let on_repair = on_repair.clone();
                                move || {
                                    if state.with_untracked(|s| s.adb_pairing_active) {
                                        on_wireless();
                                    } else if is_wireless_active {
                                        on_repair();
                                    } else {
                                        on_wireless();
                                    }
                                }
                            };

                            let wireless_row = view()
                                .w_full()
                                .px(px(12.0))
                                .py(px(10.0))
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            text(move || {
                                                if is_wireless_active
                                                    && !state.with(|s| s.adb_pairing_active)
                                                {
                                                    copy::text(
                                                        "Re-pair Wireless debugging",
                                                        "重新配对无线调试",
                                                        "重新配對無線除錯",
                                                    )
                                                } else {
                                                    copy::text(
                                                        "Wireless debugging",
                                                        "无线调试",
                                                        "無線除錯",
                                                    )
                                                }
                                            })
                                            .truncate()
                                            .text_size(px(theme::font_caption()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::foreground),
                                        )
                                        .child(
                                            text(move || {
                                                state.with(|s| {
                                                    if let Some(msg) =
                                                        s.adb_status_message.as_deref()
                                                        && !msg.trim().is_empty()
                                                    {
                                                        friendly_adb_status_message(msg).0
                                                    } else if s.adb_pairing_active {
                                                        copy::text(
                                                            "Tap \"Pair device with pairing code\" in Wireless debugging and enter the 6-digit code in the notification",
                                                            "请在「无线调试」中点击「使用配对码配对设备」，并在通知栏输入 6 位配对码",
                                                            "請在「無線除錯」中點擊「使用配對碼配對裝置」，並在通知列輸入 6 位配對碼",
                                                        )
                                                        .to_owned()
                                                    } else if is_wireless_active {
                                                        copy::text(
                                                            "Re-enter a 6-digit pairing code if authorization was revoked",
                                                            "若在开发者选项中撤销了授权，可重新输码配对",
                                                            "若在開發人員選項中撤銷了授權，可重新輸碼配對",
                                                        )
                                                        .to_owned()
                                                    } else if s.adb_paired {
                                                        copy::text(
                                                            "Paired — switch back to built-in Wireless debugging",
                                                            "已配对，可切换回内置无线调试",
                                                            "已配對，可切換回內建無線除錯",
                                                        )
                                                        .to_owned()
                                                    } else {
                                                        copy::text(
                                                            "Pair once via Android Wireless debugging",
                                                            "免装 Shizuku，通过系统无线调试配对",
                                                            "免裝 Shizuku，透過系統無線除錯配對",
                                                        )
                                                        .to_owned()
                                                    }
                                                })
                                            })
                                            .text_size(px(theme::font_hint()))
                                            .line_height(theme::line_height_for(theme::font_hint()))
                                            .text_color(move || {
                                                state.with(|s| {
                                                    if let Some(msg) =
                                                        s.adb_status_message.as_deref()
                                                        && !msg.trim().is_empty()
                                                    {
                                                        if friendly_adb_status_message(msg).1 {
                                                            theme::accent_red()
                                                        } else {
                                                            theme::accent_blue()
                                                        }
                                                    } else if s.adb_pairing_active {
                                                        theme::accent_blue()
                                                    } else {
                                                        subtitle_text()
                                                    }
                                                })
                                            }),
                                        ),
                                )
                                .child(
                                    view()
                                        .flex_shrink_0()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(when(
                                            move || {
                                                !is_wireless_active
                                                    && state.with(|s| {
                                                        s.adb_paired && !s.adb_pairing_active
                                                    })
                                            },
                                            {
                                                let on_repair = on_repair.clone();
                                                move || {
                                                    let on_repair = on_repair.clone();
                                                    button()
                                                        .h(px(28.0))
                                                        .px(px(10.0))
                                                        .rounded(px(8.0))
                                                        .bg(theme::raised)
                                                        .shadow_xs()
                                                        .items_center()
                                                        .justify_center()
                                                        .active(|style| style.opacity(0.75))
                                                        .on_press(move || on_repair())
                                                        .child(
                                                            text(copy::text(
                                                                "Re-pair",
                                                                "重配对",
                                                                "重配對",
                                                            ))
                                                            .text_size(px(theme::font_hint()))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(theme::text_secondary),
                                                        )
                                                }
                                            },
                                        ))
                                        .child(
                                            button()
                                                .h(px(28.0))
                                                .px(px(10.0))
                                                .rounded(px(8.0))
                                                .bg(theme::raised)
                                                .shadow_xs()
                                                .items_center()
                                                .justify_center()
                                                .active(|style| style.opacity(0.75))
                                                .on_press(on_wireless_action)
                                                .child(
                                                    text(move || {
                                                        state.with(|s| {
                                                            if s.adb_pairing_active {
                                                                copy::text("Cancel", "取消", "取消")
                                                            } else if is_wireless_active {
                                                                copy::text(
                                                                    "Re-pair",
                                                                    "重新配对",
                                                                    "重新配對",
                                                                )
                                                            } else if s.adb_paired {
                                                                copy::text("Switch", "切换", "切換")
                                                            } else {
                                                                copy::text(
                                                                    "Pair",
                                                                    "去配对",
                                                                    "去配對",
                                                                )
                                                            }
                                                        })
                                                    })
                                                    .text_size(px(theme::font_hint()))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme::foreground),
                                                ),
                                        ),
                                );

                            let shizuku_row = view()
                                .w_full()
                                .px(px(12.0))
                                .py(px(10.0))
                                .flex_row()
                                .items_center()
                                .gap(px(10.0))
                                .child(
                                    view()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            text("Shizuku")
                                                .truncate()
                                                .text_size(px(theme::font_caption()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::foreground),
                                        )
                                        .child(
                                            text(move || {
                                                if is_shizuku_active {
                                                    copy::text(
                                                        "Currently active via Shizuku",
                                                        "当前已通过 Shizuku 运行",
                                                        "目前已透過 Shizuku 執行",
                                                    )
                                                } else {
                                                    state.with(|s| {
                                                        if s.shizuku_granted {
                                                            copy::text(
                                                                "Authorized — tap to switch to Shizuku",
                                                                "已授权，点击切换到 Shizuku",
                                                                "已授權，點擊切換到 Shizuku",
                                                            )
                                                        } else if s.shizuku_alive {
                                                            copy::text(
                                                                "Shizuku detected — tap to authorize and switch",
                                                                "检测到 Shizuku，点击授权并切换",
                                                                "偵測到 Shizuku，點擊授權並切換",
                                                            )
                                                        } else {
                                                            copy::text(
                                                                "Open Shizuku to authorize as an alternative",
                                                                "已装 Shizuku 可点此打开并授权",
                                                                "已裝 Shizuku 可點此開啟並授權",
                                                            )
                                                        }
                                                    })
                                                }
                                            })
                                            .text_size(px(theme::font_hint()))
                                            .line_height(theme::line_height_for(theme::font_hint()))
                                            .text_color(subtitle_text),
                                        ),
                                )
                                .child(if is_shizuku_active {
                                    text(copy::text("Active", "当前", "目前"))
                                        .flex_shrink_0()
                                        .text_size(px(theme::font_hint()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::accent_success)
                                        .into_element()
                                } else {
                                    button()
                                        .flex_shrink_0()
                                        .h(px(28.0))
                                        .px(px(10.0))
                                        .rounded(px(8.0))
                                        .bg(theme::raised)
                                        .shadow_xs()
                                        .items_center()
                                        .justify_center()
                                        .active(|style| style.opacity(0.75))
                                        .on_press(move || on_shizuku())
                                        .child(
                                            text(move || {
                                                if state.with(|s| s.shizuku_granted) {
                                                    copy::text("Switch", "切换", "切換")
                                                } else {
                                                    copy::text("Authorize", "去授权", "去授權")
                                                }
                                            })
                                            .text_size(px(theme::font_hint()))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::foreground),
                                        )
                                        .into_element()
                                });

                            view()
                                .w_full()
                                .px(px(14.0))
                                .pb(px(12.0))
                                .child(
                                    view()
                                        .w_full()
                                        .rounded(px(12.0))
                                        .bg(theme::fill)
                                        .overflow_hidden()
                                        .flex_col()
                                        .child(wireless_row)
                                        .child(divider_from(12.0))
                                        .child(shizuku_row),
                                )
                        }
                    }))
                    .into_element();
            }

            let repair_inline = when(
                move || state.with(|s| s.adb_paired && !s.adb_pairing_active && !s.privilege_ready),
                {
                    let on_repair = on_repair.clone();
                    move || {
                        let on_repair = on_repair.clone();
                        view()
                            .w_full()
                            .pl(px(36.0))
                            .pr(px(16.0))
                            .pb(px(10.0))
                            .flex_row()
                            .items_center()
                            .child(
                                button()
                                    .h(px(28.0))
                                    .px(px(10.0))
                                    .rounded(px(8.0))
                                    .bg(theme::fill)
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .active(|style| style.opacity(0.7))
                                    .on_press(move || on_repair())
                                    .child(
                                        svg(icon(include_str!("../../assets/icons/refresh.svg")))
                                            .w(px(12.0))
                                            .h(px(12.0))
                                            .text_color(theme::text_secondary),
                                    )
                                    .child(
                                        text(copy::text(
                                            "Revoked? Re-pair Wireless debugging",
                                            "授权失效？重新配对无线调试",
                                            "授權失效？重新配對無線除錯",
                                        ))
                                        .text_size(px(theme::font_hint()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::text_secondary),
                                    ),
                            )
                    }
                },
            );

            view()
                .w_full()
                .flex_col()
                .child(phone_checklist_row(
                    copy::text("Wireless debugging", "无线调试", "無線除錯"),
                    move || {
                        state.with(|s| {
                            if let Some(msg) = s.adb_status_message.as_deref()
                                && !msg.trim().is_empty()
                            {
                                friendly_adb_status_message(msg).0
                            } else if s.adb_pairing_active {
                                copy::text(
                                    "Tap \"Pair device with pairing code\" in Wireless debugging, then enter the 6-digit code in the notification",
                                    "请在「无线调试」中点击「使用配对码配对设备」，并在通知栏输入 6 位配对码",
                                    "請在「無線除錯」中點擊「使用配對碼配對裝置」，並在通知列輸入 6 位配對碼",
                                )
                                .to_owned()
                            } else if s.adb_paired {
                                copy::text(
                                    "Paired — enable Wireless debugging and tap Start",
                                    "已配对，开启无线调试后点击「启动」即可",
                                    "已配對，開啟無線除錯後點擊「啟動」即可",
                                )
                                .to_owned()
                            } else {
                                copy::text(
                                    "Built-in mode, no Shizuku required — pair once via Android Wireless debugging",
                                    "内置模式，免装 Shizuku，通过系统无线调试一次配对即可",
                                    "內建模式，免裝 Shizuku，透過系統無線除錯一次配對即可",
                                )
                                .to_owned()
                            }
                        })
                    },
                    move || {
                        state.with(|s| {
                            if s.adb_pairing_active {
                                ChecklistTone::Active
                            } else if let Some(msg) = s.adb_status_message.as_deref()
                                && !msg.trim().is_empty()
                            {
                                if friendly_adb_status_message(msg).1 {
                                    ChecklistTone::Error
                                } else {
                                    ChecklistTone::Active
                                }
                            } else {
                                ChecklistTone::ActionNeeded
                            }
                        })
                    },
                    move || {
                        state.with(|s| {
                            if s.adb_pairing_active {
                                copy::text("Cancel", "取消", "取消")
                            } else if s.adb_paired {
                                copy::text("Start", "启动", "啟動")
                            } else {
                                copy::text("Pair", "去配对", "去配對")
                            }
                        })
                    },
                    on_wireless_adb.clone(),
                ))
                .child(repair_inline)
                .child(divider())
                .child(phone_checklist_row(
                    copy::text("Shizuku / Root", "Shizuku / Root", "Shizuku / Root"),
                    move || {
                        state.with(|s| {
                            if s.shizuku_alive {
                                copy::text(
                                    "Shizuku detected — tap to authorize",
                                    "检测到 Shizuku，点击直接授权",
                                    "偵測到 Shizuku，點擊直接授權",
                                )
                                .to_owned()
                            } else {
                                copy::text(
                                    "Optional alternative if you already use Shizuku or Root",
                                    "可选替代方案 · 已装 Shizuku 或已 Root 可直接授权",
                                    "可選替代方案 · 已裝 Shizuku 或已 Root 可直接授權",
                                )
                                .to_owned()
                            }
                        })
                    },
                    move || {
                        state.with(|s| {
                            if s.shizuku_alive {
                                ChecklistTone::Active
                            } else {
                                ChecklistTone::Optional
                            }
                        })
                    },
                    || copy::text("Authorize", "去授权", "去授權"),
                    on_shizuku.clone(),
                ))
                .into_element()
        }
    });

    let checklist_rows: Vec<AnyElement> = vec![
        privilege_block.into_element(),
        divider().into_element(),
        phone_checklist_row(
            copy::text("No-Wi-Fi keepalive", "无 Wi-Fi 离网保活", "無 Wi-Fi 離網保活"),
            move || {
                state.with(|s| {
                    if s.privilege_mode == "root" {
                        return copy::text(
                            "Root stays available on cellular and across reboots",
                            "Root 模式无需 Wi-Fi，断网和重启后均可自动恢复",
                            "Root 模式無需 Wi-Fi，斷網與重新開機後皆可自動恢復",
                        )
                        .to_owned();
                    }
                    if let Some(msg) = s.adb_status_message.as_deref()
                        && !msg.trim().is_empty()
                        && is_local_adb_status_message(msg)
                    {
                        return friendly_adb_status_message(msg).0;
                    }
                    let port = if s.local_adb_port > 0 {
                        s.local_adb_port
                    } else {
                        5555
                    };
                    if s.local_adb_port_open && s.local_adb_authorized {
                        format!(
                            "{} :{port} {}",
                            copy::text("Local ADB", "本机 ADB", "本機 ADB"),
                            copy::text(
                                "ready · works on cellular until reboot",
                                "已就绪 · 断 Wi-Fi 纯流量可用（重启手机后需重开）",
                                "已就緒 · 斷 Wi-Fi 純流量可用（重開機後需重開）",
                            ),
                        )
                    } else if s.local_adb_port_open {
                        format!(
                            "{} :{port} {}",
                            copy::text("Local ADB", "本机 ADB", "本機 ADB"),
                            copy::text(
                                "detected — tap Authorize and check Always allow",
                                "已开启，点击「去授权」并在弹窗中勾选始终允许",
                                "已開啟，點擊「去授權」並在對話框中勾選一律允許",
                            ),
                        )
                    } else if !s.usb_debugging_enabled {
                        copy::text(
                            "Optional · keep USB debugging on, then tap Enable on Wi-Fi (or run `adb tcpip 5555` via USB) for cellular control",
                            "可选 · 建议先开启「USB 调试」，连 Wi-Fi 点「开启」（或插电脑执行 adb tcpip 5555）以支持纯流量自愈",
                            "可選 · 建議先開啟「USB 除錯」，連 Wi-Fi 點「開啟」（或插電腦執行 adb tcpip 5555）以支援純流量自癒",
                        )
                        .to_owned()
                    } else if s.write_secure_settings_granted {
                        copy::text(
                            "Wi-Fi auto-recovery ready · tap Enable (or run `adb tcpip 5555` via USB) for cellular-only control",
                            "已支持重连 Wi-Fi 自动恢复 · 点「开启」（或插电脑执行 adb tcpip 5555）可支持纯流量控制",
                            "已支援重連 Wi-Fi 自動恢復 · 點「開啟」（或插電腦執行 adb tcpip 5555）可支援純流量控制",
                        )
                        .to_owned()
                    } else {
                        copy::text(
                            "Optional · tap Enable on Wi-Fi (or run `adb tcpip 5555` via USB) to stay active on cellular",
                            "可选 · 连 Wi-Fi 点「开启」（或插电脑执行 adb tcpip 5555），断 Wi-Fi 纯流量也能自愈",
                            "可選 · 連 Wi-Fi 點「開啟」（或插電腦執行 adb tcpip 5555），斷 Wi-Fi 純流量也能自癒",
                        )
                        .to_owned()
                    }
                })
            },
            move || {
                state.with(|s| {
                    if s.privilege_mode == "root"
                        || (s.local_adb_port_open && s.local_adb_authorized)
                    {
                        ChecklistTone::Ready
                    } else if let Some(msg) = s.adb_status_message.as_deref()
                        && !msg.trim().is_empty()
                        && is_local_adb_status_message(msg)
                    {
                        if friendly_adb_status_message(msg).1 {
                            ChecklistTone::Error
                        } else {
                            ChecklistTone::Active
                        }
                    } else if s.local_adb_port_open {
                        ChecklistTone::Active
                    } else {
                        ChecklistTone::Optional
                    }
                })
            },
            move || {
                state.with(|s| {
                    if s.privilege_mode == "root" {
                        ""
                    } else if s.local_adb_port_open && s.local_adb_authorized {
                        if s.privilege_ready {
                            ""
                        } else {
                            copy::text("Start", "启动", "啟動")
                        }
                    } else if s.local_adb_port_open {
                        copy::text("Authorize", "去授权", "去授權")
                    } else {
                        copy::text("Enable", "开启", "開啟")
                    }
                })
            },
            pc.on_enable_local_adb_tcp.clone(),
        )
        .into_element(),
        divider().into_element(),
        phone_checklist_row(
            copy::text("Floating preview", "悬浮副屏预览", "懸浮副屏預覽"),
            move || {
                state.with(|s| {
                    if s.overlay_ready {
                        copy::text(
                            "Overlay permission granted",
                            "悬浮窗权限已开启",
                            "懸浮窗權限已開啟",
                        )
                        .to_owned()
                    } else {
                        copy::text(
                            "Required to watch AI actions and take over anytime",
                            "必需权限 · 用于实时查看 AI 操作并随时接管",
                            "必需權限 · 用於即時檢視 AI 操作並隨時接管",
                        )
                        .to_owned()
                    }
                })
            },
            move || {
                state.with(|s| {
                    if s.overlay_ready {
                        ChecklistTone::Ready
                    } else {
                        ChecklistTone::ActionNeeded
                    }
                })
            },
            || copy::text("Enable", "去开启", "去開啟"),
            pc.on_open_overlay_settings.clone(),
        )
        .into_element(),
        divider().into_element(),
        phone_checklist_row(
            copy::text("Accessibility", "无障碍服务", "無障礙服務"),
            move || {
                state.with(|s| {
                    if s.accessibility_ready {
                        copy::text(
                            "Read-only · virtual display only",
                            "已开启 · 只读模式，仅读取虚拟副屏",
                            "已開啟 · 唯讀模式，僅讀取虛擬副屏",
                        )
                        .to_owned()
                    } else if s.accessibility_malfunctioning {
                        if s.write_secure_settings_granted {
                            copy::text(
                                "Service interrupted by system · tap to repair",
                                "服务被系统中断 · 点击自动修复，或前往系统设置关闭后重开",
                                "服務被系統中斷 · 點擊自動修復，或前往系統設定關閉後重開",
                            )
                            .to_owned()
                        } else {
                            copy::text(
                                "Service interrupted by system · toggle off and on in Settings",
                                "服务被系统中断 · 请在系统无障碍设置中关闭后再重新开启",
                                "服務被系統中斷 · 請在系統無障礙設定中關閉後再重新開啟",
                            )
                            .to_owned()
                        }
                    } else {
                        copy::text(
                            "Optional · improves UI targeting and Unicode text input",
                            "可选 · 提升控件定位精度与中文输入体验",
                            "可選 · 提升控制項定位精度與中文輸入體驗",
                        )
                        .to_owned()
                    }
                })
            },
            move || {
                state.with(|s| {
                    if s.accessibility_ready {
                        ChecklistTone::Ready
                    } else if s.accessibility_malfunctioning {
                        ChecklistTone::ActionNeeded
                    } else {
                        ChecklistTone::Optional
                    }
                })
            },
            move || {
                state.with(|s| {
                    if s.accessibility_malfunctioning {
                        copy::text("Repair", "去修复", "去修復")
                    } else {
                        copy::text("Enable", "去开启", "去開啟")
                    }
                })
            },
            pc.on_open_a11y_settings.clone(),
        )
        .into_element(),
        divider().into_element(),
        phone_checklist_row(
            copy::text("Background keep-alive", "后台保活", "背景保活"),
            move || {
                state.with(|s| {
                    if s.battery_unrestricted {
                        copy::text(
                            "Battery usage unrestricted",
                            "电池已设为无限制",
                            "電池已設為無限制",
                        )
                        .to_owned()
                    } else {
                        copy::text(
                            "Optional · keeps screen-off tasks from disconnecting",
                            "可选 · 设为电池无限制，防止锁屏后断连",
                            "可選 · 設為電池無限制，防止鎖屏後斷線",
                        )
                        .to_owned()
                    }
                })
            },
            move || {
                state.with(|s| {
                    if s.battery_unrestricted {
                        ChecklistTone::Ready
                    } else {
                        ChecklistTone::Optional
                    }
                })
            },
            || copy::text("Allow", "去设置", "去設定"),
            pc.on_open_battery_settings.clone(),
        )
        .into_element(),
    ];

    let behavior_rows: Vec<AnyElement> =
        vec![
        toggle_row(
            copy::text(
                "Auto-mute virtual display",
                "副屏应用自动静音",
                "副屏應用自動靜音",
            ),
            copy::text(
                "Mutes apps launched by AI and restores audio when finished",
                "AI 启动应用时自动静音，结束后自动恢复音量",
                "AI 啟動應用時自動靜音，結束後自動恢復音量",
            ),
            auto_mute_sig,
            pc.on_set_auto_mute.clone(),
            None,
        )
        .into_element(),
        divider().into_element(),
        button()
            .w_full()
            .min_h(px(ROW_MIN))
            .px(px(16.0))
            .py(px(10.0))
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .active(|style| style.opacity(0.8))
            .on_press({
                let toggle = pc.on_toggle_self_test.clone();
                move || toggle()
            })
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        text(copy::text("Test virtual screen", "测试虚拟副屏", "測試虛擬副屏"))
                            .text_size(px(theme::font_body()))
                            .text_color(theme::foreground),
                    )
                    .child(
                        text(copy::text(
                            "Opens Android Settings in a local floating display to verify setup",
                            "在本地悬浮副屏中打开系统设置以验证环境",
                            "在本地懸浮副屏中開啟系統設定以驗證環境",
                        ))
                        .text_size(px(theme::font_micro()))
                        .text_color(subtitle_text),
                    ),
            )
            .child(
                view()
                    .flex_shrink_0()
                    .h(px(30.0))
                    .px(px(12.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .bg(move || {
                        if state.with(|s| s.self_test_active) {
                            theme::tint(theme::accent_red())
                        } else {
                            theme::fill()
                        }
                    })
                    .child(
                        text(move || {
                            if state.with(|s| s.self_test_active) {
                                copy::text("Stop", "停止测试", "停止測試")
                            } else {
                                copy::text("Test", "开始测试", "開始測試")
                            }
                        })
                        .text_size(px(theme::font_micro()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if state.with(|s| s.self_test_active) {
                                theme::accent_red()
                            } else {
                                theme::foreground()
                            }
                        }),
                    ),
            )
            .into_element(),
    ];

    let app_policy_entry = button()
        .w_full()
        .min_h(px(ROW_MIN))
        .px(px(16.0))
        .py(px(10.0))
        .flex_row()
        .items_center()
        .gap(px(14.0))
        .active(|style| style.opacity(0.8))
        .on_press({
            let open_policy = pc.on_open_app_policy.clone();
            move || open_policy()
        })
        .child(icon_tile(
            icon(include_str!("../../assets/icons/shield-alert.svg")),
            false,
        ))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(3.0))
                .child(
                    text(copy::text(
                        "App access policy",
                        "应用访问策略",
                        "應用存取策略",
                    ))
                    .text_size(px(theme::font_body()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::foreground),
                )
                .child(
                    text(copy::text(
                        "Choose which apps AI may open, observe, or never touch",
                        "设置 AI 可打开、只读观察或禁止访问的应用",
                        "設定 AI 可開啟、唯讀觀察或禁止存取的應用",
                    ))
                    .text_size(px(theme::font_micro()))
                    .text_color(subtitle_text),
                ),
        )
        .child(
            text(move || {
                state.with(|s| app_policy_summary_text(s.blocked_app_count, s.read_only_app_count))
            })
            .flex_shrink_0()
            .text_size(px(theme::font_micro()))
            .text_color(subtle_text),
        )
        .child(
            svg(icon(include_str!("../../assets/icons/chevron-right.svg")))
                .w(px(theme::ICON_SM))
                .h(px(theme::ICON_SM))
                .flex_shrink_0()
                .text_color(subtle_icon),
        );

    let app_keepalive_entry = button()
        .w_full()
        .min_h(px(ROW_MIN))
        .px(px(16.0))
        .py(px(10.0))
        .flex_row()
        .items_center()
        .gap(px(14.0))
        .active(|style| style.opacity(0.8))
        .on_press({
            let open_keepalive = pc.on_open_app_keepalive_settings.clone();
            move || open_keepalive()
        })
        .child(icon_tile(
            icon(include_str!("../../assets/icons/zap.svg")),
            false,
        ))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(3.0))
                .child(
                    text(copy::text(
                        "App background activity",
                        "应用保活",
                        "應用保活",
                    ))
                    .text_size(px(theme::font_body()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::foreground),
                )
                .child(
                    text(copy::text(
                        "Allow full background activity in system battery settings (manual check)",
                        "前往系统耗电管理开启「允许完全后台行为」（需手动确认）",
                        "前往系統耗電管理開啟「允許完全背景行為」（需手動確認）",
                    ))
                    .text_size(px(theme::font_micro()))
                    .text_color(subtitle_text),
                ),
        )
        .child(
            text(copy::text("Settings", "去设置", "去設定"))
                .flex_shrink_0()
                .text_size(px(theme::font_micro()))
                .text_color(subtle_text),
        )
        .child(
            svg(icon(include_str!("../../assets/icons/chevron-right.svg")))
                .w(px(theme::ICON_SM))
                .h(px(theme::ICON_SM))
                .flex_shrink_0()
                .text_color(subtle_icon),
        );

    let active_controls = when(
        move || {
            state.with(|s| s.display_active && (s.control_state != "idle" || s.self_test_active))
        },
        {
            let open_overlay = pc.on_open_overlay.clone();
            let stop_ai = pc.on_stop_ai.clone();
            move || {
                view()
                    .w_full()
                    .flex_col()
                    .gap(px(CARD_GAP))
                    .child(section_label(copy::text(
                        "Active session",
                        "当前会话",
                        "目前工作階段",
                    )))
                    .child(plain_card(vec![
                        action_row(
                            icon(include_str!("../../assets/icons/monitor.svg")),
                            copy::text("Show floating preview", "显示副屏悬浮窗", "顯示副屏懸浮窗"),
                            copy::text(
                                "Bring back the live virtual-screen preview window",
                                "重新唤起实时虚拟副屏预览浮窗",
                                "重新喚起即時虛擬副屏預覽浮窗",
                            ),
                            false,
                            true,
                            {
                                let open_overlay = open_overlay.clone();
                                move || open_overlay()
                            },
                        )
                        .into_element(),
                        divider().into_element(),
                        action_row(
                            icon(include_str!("../../assets/icons/square.svg")),
                            copy::text("Emergency stop AI", "紧急停止 AI 控制", "緊急停止 AI 控制"),
                            copy::text(
                                "Immediately cancels in-flight touches and locks AI out",
                                "立即中断正在执行的触控并锁定 AI 控制权",
                                "立即中斷正在執行的觸控並鎖定 AI 控制權",
                            ),
                            true,
                            false,
                            {
                                let stop_ai = stop_ai.clone();
                                move || stop_ai()
                            },
                        )
                        .into_element(),
                    ]))
                    .into_element()
            }
        },
    );

    view()
        .w_full()
        .flex_col()
        .gap(px(CARD_GAP))
        .child(section_label(copy::text("Control switch", "控制开关", "控制開關")))
        .child(master_card)
        .child(readiness_header)
        .child(plain_card(checklist_rows))
        .child(section_label(copy::text(
            "System keep-alive",
            "系统保活",
            "系統保活",
        )))
        .child(plain_card(vec![app_keepalive_entry.into_element()]))
        .child(section_label(copy::text("Virtual display", "副屏行为", "副屏行為")))
        .child(plain_card(behavior_rows))
        .child(section_label(copy::text("Safety", "安全策略", "安全策略")))
        .child(plain_card(vec![app_policy_entry.into_element()]))
        .child(active_controls)
        .child(footer_note(copy::text(
            "Both this switch and the Desktop paired-device toggle must be enabled before an Agent can control this phone.",
            "手机端与电脑端配对设备开关均需开启后，PC Agent 才可控制此手机。",
            "手機端與電腦端配對裝置開關均需開啟後，PC Agent 才可控制此手機。",
        )))
        .into_element()
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn phone_app_policy_page(
    host: SettingsHost,
    confirm_reset_policies: Signal<bool>,
) -> impl IntoElement {
    let Some(pc) = host.phone_control else {
        return view()
            .w_full()
            .flex_col()
            .child(footer_note(copy::text(
                "App access policy requires Android 11 (API 30) or newer.",
                "应用访问策略需要 Android 11（API 30）及以上系统。",
                "應用存取策略需要 Android 11（API 30）及以上系統。",
            )))
            .into_element();
    };
    let state = pc.state;
    let on_set = pc.on_set_app_access_mode.clone();
    let on_reload = pc.on_open_app_policy.clone();

    let search_query = signal(String::new());
    let active_filter = signal(PolicyFilter::All);
    // Packages whose mode was edited under a non-All filter remain pinned in
    // place until the user switches filter tabs or edits the search query, so
    // rows never jump or vanish under the user's finger.
    let pinned_packages = signal(Vec::<String>::new());

    let visible_rows = computed(move || {
        let filter = active_filter.get();
        let query = search_query.get();
        let pinned = pinned_packages.get();
        state.with(|s| filter_and_sort_app_policies(&s.app_policies, filter, &query, &pinned))
    });

    let has_any_apps = computed(move || state.with(|s| !s.app_policies.is_empty()));
    let has_overrides =
        computed(move || state.with(|s| s.app_policies.iter().any(|entry| entry.is_overridden)));

    let search_bar = surface::field_pill()
        .w_full()
        .mb(px(10.0))
        .child(surface::field_glyph(icon(include_str!(
            "../../assets/icons/search.svg"
        ))))
        .child(
            field::text_field_bare_with(
                search_query,
                copy::text(
                    "Search app name or package",
                    "搜索应用名或包名",
                    "搜尋應用名稱或套件名稱",
                ),
                move |_| {
                    if !pinned_packages.with_untracked(Vec::is_empty) {
                        pinned_packages.set(Vec::new());
                    }
                },
            )
            .flex_1()
            .min_w(px(0.0))
            .h_full(),
        )
        .child(when(
            move || !search_query.with(String::is_empty),
            move || {
                surface::field_clear(
                    copy::text("Clear search", "清除搜索", "清除搜尋"),
                    move || {
                        search_query.set(String::new());
                        pinned_packages.set(Vec::new());
                        dismiss_keyboard();
                    },
                )
            },
        ));

    let filter_bar = surface::segment_track()
        .w_full()
        .mb(px(8.0))
        .child(policy_filter_segment(
            PolicyFilter::All,
            active_filter,
            pinned_packages,
            move || {
                let total = state.with(|s| s.app_policies.len());
                if total == 0 {
                    copy::text("All", "全部", "全部").to_owned()
                } else {
                    format!("{} {total}", copy::text("All", "全部", "全部"))
                }
            },
        ))
        .child(policy_filter_segment(
            PolicyFilter::Blocked,
            active_filter,
            pinned_packages,
            move || {
                let count = state.with(|s| {
                    s.app_policies
                        .iter()
                        .filter(|e| e.access_mode == "blocked")
                        .count()
                });
                format!("{} {count}", copy::text("Block", "禁止", "禁止"))
            },
        ))
        .child(policy_filter_segment(
            PolicyFilter::ReadOnly,
            active_filter,
            pinned_packages,
            move || {
                let count = state.with(|s| {
                    s.app_policies
                        .iter()
                        .filter(|e| e.access_mode == "read_only")
                        .count()
                });
                format!("{} {count}", copy::text("Read", "只读", "唯讀"))
            },
        ))
        .child(policy_filter_segment(
            PolicyFilter::Allowed,
            active_filter,
            pinned_packages,
            move || {
                let count = state.with(|s| {
                    s.app_policies
                        .iter()
                        .filter(|e| e.access_mode == "allowed")
                        .count()
                });
                format!("{} {count}", copy::text("Allow", "允许", "允許"))
            },
        ));

    let section_header = view()
        .w_full()
        .py(px(8.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            text(copy::text("App policy", "应用策略", "應用策略"))
                .text_size(px(theme::font_caption()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(subtle_text),
        )
        .child(when(
            move || has_overrides.get(),
            move || {
                button()
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(theme::fill)
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .active(|style| style.opacity(0.7))
                    .on_press(move || confirm_reset_policies.set(true))
                    .child(
                        svg(icon(include_str!("../../assets/icons/rotate-ccw.svg")))
                            .w(px(12.0))
                            .h(px(12.0))
                            .text_color(theme::text_secondary),
                    )
                    .child(
                        text(copy::text("Restore defaults", "恢复默认", "恢復預設"))
                            .text_size(px(theme::font_hint()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_secondary),
                    )
            },
        ));

    let list = dynamic(move || {
        let identities = visible_rows.get();
        if identities.is_empty() {
            if !has_any_apps.get() {
                let on_reload = on_reload.clone();
                return plain_card(vec![
                    view()
                        .w_full()
                        .py(px(28.0))
                        .px(px(20.0))
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            text(copy::text(
                                "No apps loaded yet",
                                "尚未获取应用列表",
                                "尚未取得應用清單",
                            ))
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_secondary),
                        )
                        .child(
                            button()
                                .h(px(34.0))
                                .px(px(16.0))
                                .rounded_full()
                                .bg(theme::action_primary)
                                .items_center()
                                .justify_center()
                                .active(|style| style.opacity(0.75))
                                .on_press(move || on_reload())
                                .child(
                                    text(copy::text("Refresh", "刷新列表", "重新整理"))
                                        .text_size(px(theme::font_caption()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::action_primary_label),
                                ),
                        )
                        .into_element(),
                ])
                .into_element();
            }
            return plain_card(vec![
                view()
                    .w_full()
                    .py(px(28.0))
                    .px(px(20.0))
                    .items_center()
                    .justify_center()
                    .child(
                        text(copy::text(
                            "No matching apps",
                            "没有符合条件的应用",
                            "沒有符合條件的應用",
                        ))
                        .text_size(px(theme::font_detail()))
                        .text_color(subtitle_text),
                    )
                    .into_element(),
            ])
            .into_element();
        }
        let mut rows: Vec<AnyElement> = Vec::with_capacity(identities.len() * 2);
        for (index, item) in identities.into_iter().enumerate() {
            if index > 0 {
                rows.push(divider().into_element());
            }
            rows.push(
                policy_app_row(item, state, active_filter, pinned_packages, on_set.clone())
                    .into_element(),
            );
        }
        plain_card(rows).into_element()
    });

    view()
        .w_full()
        .flex_col()
        .gap(px(CARD_GAP))
        .child(search_bar)
        .child(filter_bar)
        .child(section_header)
        .child(list)
        .child(footer_note(copy::text(
            "Select Allow, Read, or Block directly on any app. Financial, password-manager, authenticator, and installer apps default to Block.",
            "可直接点击「允许 / 只读 / 禁止」切换策略；金融、密码管理、验证器与安装器类应用默认禁止。",
            "可直接點擊「允許 / 唯讀 / 禁止」切換策略；金融、密碼管理、驗證器與安裝器類應用預設禁止。",
        )))
        .into_element()
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn policy_filter_segment(
    choice: PolicyFilter,
    active: Signal<PolicyFilter>,
    pinned: Signal<Vec<String>>,
    label: impl Fn() -> String + 'static,
) -> impl IntoElement {
    let selected = move || active.get() == choice;
    button()
        .on_press(move || {
            if active.get_untracked() != choice {
                pinned.set(Vec::new());
                active.set(choice);
            }
        })
        .flex_auto()
        .min_w(px(0.0))
        .h_full()
        .px(px(6.0))
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(px(theme::RADIUS_CHIP - 3.0))
        .style_when(selected, |style| style.bg(theme::raised()).shadow_xs())
        .active(|style| style.opacity(0.7))
        .child(
            text(label)
                .truncate()
                .text_size(px(theme::font_micro()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if selected() {
                        theme::foreground()
                    } else {
                        theme::text_muted()
                    }
                }),
        )
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn policy_app_row(
    item: AppPolicyRowIdentity,
    state: Signal<PhoneControlUiState>,
    active_filter: Signal<PolicyFilter>,
    pinned: Signal<Vec<String>>,
    on_set: AppAccessModeHandler,
) -> impl IntoElement {
    let subtitle = if item.locked {
        copy::text(
            "Vibex cannot run in virtual display",
            "Vibex 自身不可在副屏运行",
            "Vibex 自身不可在副屏執行",
        )
        .to_owned()
    } else if item.is_default_blocked {
        format!(
            "{} · {}",
            copy::text("Protected by default", "默认保护", "預設保護"),
            item.package_name
        )
    } else {
        item.package_name.clone()
    };

    let trailing: AnyElement = if item.locked {
        view()
            .flex_shrink_0()
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(8.0))
            .bg(theme::block_inset)
            .items_center()
            .justify_center()
            .child(
                text(copy::text("Locked", "已锁定", "已鎖定"))
                    .text_size(px(theme::font_hint()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(subtitle_text),
            )
            .into_element()
    } else {
        view()
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(10.0))
            .bg(theme::fill)
            .child(policy_mode_segment(
                item.package_name.clone(),
                "allowed",
                copy::text("Allow", "允许", "允許"),
                theme::accent_success,
                state,
                active_filter,
                pinned,
                on_set.clone(),
            ))
            .child(policy_mode_segment(
                item.package_name.clone(),
                "read_only",
                copy::text("Read", "只读", "唯讀"),
                status_warn_ink,
                state,
                active_filter,
                pinned,
                on_set.clone(),
            ))
            .child(policy_mode_segment(
                item.package_name.clone(),
                "blocked",
                copy::text("Block", "禁止", "禁止"),
                theme::accent_red,
                state,
                active_filter,
                pinned,
                on_set,
            ))
            .into_element()
    };

    view()
        .w_full()
        .min_h(px(ROW_MIN))
        .px(px(16.0))
        .py(px(10.0))
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .opacity(if item.locked { 0.6_f32 } else { 1.0_f32 })
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(2.0))
                .child(
                    text(item.label)
                        .truncate()
                        .text_size(px(theme::font_detail()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(
                    text(subtitle)
                        .truncate()
                        .text_size(px(theme::font_hint()))
                        .text_color(subtitle_text),
                ),
        )
        .child(trailing)
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
#[allow(clippy::too_many_arguments)]
fn policy_mode_segment(
    package_name: String,
    target_mode: &'static str,
    label: &'static str,
    active_ink: fn() -> Hsla,
    state: Signal<PhoneControlUiState>,
    active_filter: Signal<PolicyFilter>,
    pinned: Signal<Vec<String>>,
    on_set: AppAccessModeHandler,
) -> impl IntoElement {
    let pkg_for_sel = package_name.clone();
    let selected = computed(move || {
        state.with(|s| {
            s.app_policies
                .iter()
                .find(|entry| entry.package_name == pkg_for_sel)
                .is_some_and(|entry| entry.access_mode == target_mode)
        })
    });
    button()
        .h(px(30.0))
        .px(px(9.0))
        .rounded(px(8.0))
        .items_center()
        .justify_center()
        .style_when(
            move || selected.get(),
            |style| style.bg(theme::raised()).shadow_xs(),
        )
        .active(|style| style.opacity(0.7))
        .on_press(move || {
            if selected.get_untracked() {
                return;
            }
            if active_filter.get_untracked() != PolicyFilter::All {
                let mut next = pinned.get_untracked();
                if !next.contains(&package_name) {
                    next.push(package_name.clone());
                    pinned.set(next);
                }
            }
            on_set(&package_name, target_mode);
        })
        .child(
            text(label)
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if selected.get() {
                        active_ink()
                    } else {
                        theme::text_muted()
                    }
                }),
        )
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn phone_checklist_row(
    title: &'static str,
    detail: impl Fn() -> String + 'static,
    tone: impl Fn() -> ChecklistTone + Copy + 'static,
    action_label: impl Fn() -> &'static str + Copy + 'static,
    on_press: Rc<dyn Fn()>,
) -> impl IntoElement {
    let ready = move || tone() == ChecklistTone::Ready;
    view()
        .w_full()
        .min_h(px(ROW_MIN))
        .px(px(16.0))
        .py(px(11.0))
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .child(
            view()
                .size(px(8.0))
                .flex_shrink_0()
                .rounded_full()
                .bg(move || match tone() {
                    ChecklistTone::Ready => theme::accent_success(),
                    ChecklistTone::ActionNeeded => theme::accent_yellow(),
                    ChecklistTone::Error => theme::accent_red(),
                    ChecklistTone::Active => theme::accent_blue(),
                    ChecklistTone::Optional => theme::text_muted().opacity(0.45),
                }),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(3.0))
                .child(
                    text(title)
                        .truncate()
                        .text_size(px(theme::font_body()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground),
                )
                .child(
                    text(detail)
                        .text_size(px(theme::font_micro()))
                        .line_height(theme::line_height_for(theme::font_micro()))
                        .text_color(move || match tone() {
                            ChecklistTone::Error => theme::accent_red(),
                            ChecklistTone::Active => theme::accent_blue(),
                            _ => subtitle_text(),
                        }),
                ),
        )
        .child(when(ready, || {
            view()
                .flex_shrink_0()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    svg(icon(include_str!("../../assets/icons/check.svg")))
                        .w(px(14.0))
                        .h(px(14.0))
                        .text_color(theme::accent_success),
                )
                .child(
                    text(copy::text("Ready", "已就绪", "已就緒"))
                        .text_size(px(theme::font_micro()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::accent_success),
                )
        }))
        .child(when(move || !ready(), {
            let on_press = on_press.clone();
            move || {
                let on_press = on_press.clone();
                button()
                    .flex_shrink_0()
                    .h(px(32.0))
                    .px(px(12.0))
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .bg(move || match tone() {
                        ChecklistTone::ActionNeeded | ChecklistTone::Error => {
                            theme::action_primary()
                        }
                        ChecklistTone::Active => theme::fill_strong(),
                        ChecklistTone::Optional | ChecklistTone::Ready => theme::fill(),
                    })
                    .active(|style| style.opacity(0.75))
                    .on_press(move || on_press())
                    .child(
                        text(action_label)
                            .text_size(px(theme::font_micro()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || match tone() {
                                ChecklistTone::ActionNeeded | ChecklistTone::Error => {
                                    theme::action_primary_label()
                                }
                                ChecklistTone::Active
                                | ChecklistTone::Optional
                                | ChecklistTone::Ready => theme::foreground(),
                            }),
                    )
            }
        }))
}

#[cfg(all(feature = "phone-control", not(target_os = "ios")))]
fn reset_policy_dialog(host: SettingsHost, open: Signal<bool>) -> impl IntoElement {
    let on_reset = host.phone_control.map(|pc| pc.on_reset_app_policies);
    confirm_dialog(
        open,
        "settings-reset-policy-dialog-backdrop",
        "settings-reset-policy-dialog",
        || {
            copy::text(
                "Restore default app policies?",
                "恢复默认应用策略？",
                "恢復預設應用策略？",
            )
        },
        || {
            copy::text(
                "Custom rules will be cleared. Financial, password-manager, authenticator, and installer apps return to Block.",
                "所有自定义规则将被清除，金融、密码管理、验证器与安装器类应用恢复为默认禁止。",
                "所有自訂規則將被清除，金融、密碼管理、驗證器與安裝器類應用恢復為預設禁止。",
            )
        },
        || copy::text("Restore", "恢复默认", "恢復預設"),
        Rc::new(move || {
            if let Some(reset) = on_reset.as_ref() {
                reset();
            }
        }),
    )
}

fn about_page(host: SettingsHost) -> impl IntoElement {
    let on_install = host.on_install_update.clone();
    let update_channel = host.update_channel;
    let on_update_channel = host.on_update_channel.clone();
    let show_whats_new_after_update = host.show_whats_new_after_update;
    let on_show_whats_new_after_update = host.on_show_whats_new_after_update.clone();
    let on_open_whats_new = host.on_open_whats_new.clone();
    let nightly_enabled = signal(update_channel.get_untracked() == update::UpdateChannel::Nightly);
    let confirm_nightly = signal(false);
    effect(move || {
        nightly_enabled.set(update_channel.get() == update::UpdateChannel::Nightly);
    });
    let on_toggle_nightly: Rc<dyn Fn(bool)> = {
        let on_update_channel = on_update_channel.clone();
        Rc::new(move |want_nightly| {
            if want_nightly {
                confirm_nightly.set(true);
            } else {
                confirm_nightly.set(false);
                on_update_channel(update::UpdateChannel::Stable);
            }
        })
    };
    view()
        .w_full()
        .flex_col()
        .gap(px(CARD_GAP))
        .child(
            view()
                .w_full()
                .rounded(px(CARD_RADIUS))
                .shadow_xs()
                .mb(px(12.0))
                .bg(theme::block_surface)
                .px(px(16.0))
                .py(px(14.0))
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .child(
                    view()
                        .size(px(36.0))
                        .flex_shrink_0()
                        .rounded(px(18.0))
                        .bg(theme::block_inset)
                        .items_center()
                        .justify_center()
                        .child(
                            svg(icon(include_str!("../../assets/icons/vibex-mark.svg")))
                                .w(px(20.0))
                                .h(px(20.0))
                                .text_color(theme::foreground),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            text("Vibex")
                                .text_size(px(theme::font_detail()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(
                            text(move || {
                                format!(
                                    "v{} · {}",
                                    env!("CARGO_PKG_VERSION"),
                                    copy::text(
                                        "Local-first AI coding workbench",
                                        "本地优先的 AI 编程工作台",
                                        "本地優先的 AI 編程工作台",
                                    )
                                )
                            })
                            .text_size(px(theme::font_micro()))
                            .text_color(subtitle_text),
                        ),
                ),
        )
        .child(section_label(copy::text("App", "应用", "應用")))
        .child(plain_card(vec![
            value_row(copy::text("Platform", "平台", "平台"), || {
                if cfg!(target_os = "android") {
                    "Android".to_owned()
                } else if cfg!(target_os = "ios") {
                    "iOS".to_owned()
                } else {
                    std::env::consts::OS.to_owned()
                }
            })
            .into_element(),
            divider().into_element(),
            value_row(copy::text("License", "许可", "授權"), || {
                "AGPL-3.0-or-later".to_owned()
            })
            .into_element(),
        ]))
        .child(section_label(copy::text("Updates", "更新", "更新")))
        .child(plain_card(vec![
            toggle_row(
                copy::text("Nightly builds", "Nightly 每日构建", "Nightly 每日建置"),
                copy::text(
                    "Receive daily builds from main (03:00 CST) instead of Stable releases.",
                    "接收每日 03:00（UTC+8）从 main 自动构建的尝鲜版。",
                    "接收每日 03:00（UTC+8）從 main 自動建置的嘗鮮版。",
                ),
                nightly_enabled,
                on_toggle_nightly,
                None,
            )
            .into_element(),
            when(move || confirm_nightly.get(), {
                let on_update_channel = on_update_channel.clone();
                move || {
                    let on_confirm = on_update_channel.clone();
                    view()
                        .w_full()
                        .px(px(theme::SPACING_LG))
                        .pb(px(theme::SPACING_MD))
                        .flex_col()
                        .gap(px(theme::SPACING_SM))
                        .child(
                            text(copy::text(
                                "Nightly builds may contain unfinished changes. Switching back to Stable takes effect on the next Stable release.",
                                "Nightly 可能包含未完全稳定的改动；切回 Stable 后将在下一版正式版发布时平滑恢复。",
                                "Nightly 可能包含尚未穩定的改動；切回 Stable 後將在下一版正式版發佈時平滑恢復。",
                            ))
                            .text_size(px(theme::font_micro()))
                            .text_color(theme::text_secondary),
                        )
                        .child(
                            view()
                                .w_full()
                                .flex_row()
                                .justify_end()
                                .gap(px(theme::SPACING_SM))
                                .child(
                                    button()
                                        .on_press(move || confirm_nightly.set(false))
                                        .px(px(12.0))
                                        .py(px(6.0))
                                        .rounded(px(8.0))
                                        .bg(theme::block_inset)
                                        .child(
                                            text(copy::text("Cancel", "取消", "取消"))
                                                .text_size(px(theme::font_micro()))
                                                .text_color(theme::foreground),
                                        ),
                                )
                                .child(
                                    button()
                                        .on_press(move || {
                                            confirm_nightly.set(false);
                                            on_confirm(update::UpdateChannel::Nightly);
                                        })
                                        .px(px(12.0))
                                        .py(px(6.0))
                                        .rounded(px(8.0))
                                        .bg(theme::accent_success)
                                        .child(
                                            text(copy::text(
                                                "Enable Nightly",
                                                "确认启用",
                                                "確認啟用",
                                            ))
                                            .text_size(px(theme::font_micro()))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::background),
                                        ),
                                ),
                        )
                }
            })
            .into_element(),
            divider().into_element(),
            nav_row(
                copy::text("Check for updates", "检查更新", "檢查更新"),
                icon(include_str!("../../assets/icons/refresh.svg")),
                update::refresh,
            )
            .into_element(),
            when(
                move || !matches!(update::status().get(), update::Availability::Unknown),
                move || {
                    text(update::message)
                        .w_full()
                        .px(px(theme::SPACING_LG))
                        .pb(px(theme::SPACING_MD))
                        .text_size(px(theme::font_micro()))
                        .text_color(theme::text_secondary)
                },
            )
            .into_element(),
            when(update::available, {
                let on_install = on_install.clone();
                move || {
                    let on_install = on_install.clone();
                    view()
                        .w_full()
                        .px(px(theme::SPACING_LG))
                        .pb(px(theme::SPACING_MD))
                        .child(
                            action::primary(
                                copy::text("Install update", "安装更新", "安裝更新"),
                                icon(include_str!("../../assets/icons/arrow-up.svg")),
                                move || {
                                    if let Some(url) = update::download() {
                                        on_install(&url);
                                    } else {
                                        update::install();
                                    }
                                },
                            )
                            .w_full(),
                        )
                }
            })
            .into_element(),
            divider().into_element(),
            toggle_row(
                copy::text(
                    "What's new after updates",
                    "更新后显示新功能提示",
                    "更新後顯示新功能提示",
                ),
                copy::text(
                    "Show a concise highlight summary on first launch after stable updates.",
                    "在稳定版更新后首次打开时展示精简新功能亮点与提示。",
                    "在穩定版更新後首次開啟時顯示精簡新功能亮點與提示。",
                ),
                show_whats_new_after_update,
                on_show_whats_new_after_update,
                None,
            )
            .into_element(),
            divider().into_element(),
            nav_row(
                copy::text("Release notes", "更新亮点与发布说明", "更新亮點與發佈說明"),
                icon(include_str!("../../assets/icons/history.svg")),
                move || on_open_whats_new(),
            )
            .into_element(),
        ]))
        .child(section_label(copy::text("Source", "来源", "來源")))
        .child(plain_card(vec![
            nav_row(
                copy::text("Source code", "源代码", "原始碼"),
                icon(include_str!("../../assets/icons/file-text.svg")),
                || open_url("https://github.com/vibex-ai/vibex"),
            )
            .into_element(),
        ]))
}

fn danger_card(confirm_clear: Signal<bool>) -> impl IntoElement {
    view()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .shadow_xs()
        .mb(px(12.0))
        .bg(theme::block_surface)
        .overflow_hidden()
        .child(
            button()
                .w_full()
                .min_h(px(ROW_MIN))
                .px(px(16.0))
                .py(px(9.0))
                .flex_row()
                .items_center()
                .gap(px(14.0))
                .active(|style| style.opacity(0.75))
                .on_press(move || confirm_clear.set(true))
                .child(icon_tile(
                    icon(include_str!("../../assets/icons/trash-2.svg")),
                    true,
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_col()
                        .child(
                            text(copy::text(
                                "Remove saved runtimes",
                                "移除已保存的运行时",
                                "移除已儲存的執行環境",
                            ))
                            .text_size(px(theme::font_detail()))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::accent_red),
                        )
                        .child(
                            text(copy::text(
                                "Every credential leaves this phone",
                                "所有凭据都会从这台手机上删除",
                                "所有憑證都會從這台手機上刪除",
                            ))
                            .text_size(px(theme::font_micro()))
                            .text_color(subtitle_text),
                        ),
                ),
        )
}

/// The confirmation for the one destructive action on the page.
fn clear_dialog(host: SettingsHost, open: Signal<bool>) -> impl IntoElement {
    confirm_dialog(
        open,
        "settings-clear-dialog-backdrop",
        "settings-clear-dialog",
        || {
            copy::text(
                "Remove all saved runtimes?",
                "移除所有已保存的运行时？",
                "移除所有已儲存的執行環境？",
            )
        },
        || {
            copy::text(
                "Every credential leaves this phone; pair again to reconnect.",
                "所有凭据都会从这台手机上删除，需要重新配对才能连接。",
                "所有憑證都會從這台手機上刪除，需要重新配對才能連線。",
            )
        },
        || copy::text("Remove", "移除", "移除"),
        host.on_clear_runtimes,
    )
}

/// Centered destructive confirmation overlay mounted directly as a region child
/// of the settings shell so `.absolute().inset(0)` covers the full shell rather
/// than collapsing to a zero-height wrapper view at the bottom of the column.
fn confirm_dialog(
    open: Signal<bool>,
    backdrop_test_id: &'static str,
    card_test_id: &'static str,
    title: fn() -> &'static str,
    message: fn() -> &'static str,
    confirm_label: fn() -> &'static str,
    on_confirm: Rc<dyn Fn()>,
) -> impl IntoElement {
    when(
        move || open.get(),
        move || {
            let on_confirm = on_confirm.clone();
            view()
                .test_id(backdrop_test_id)
                .absolute()
                .inset(px(0.0))
                .z_index(40)
                .bg(nsh_core::color::black().opacity(0.55))
                .pl_safe_area_plus(px(24.0))
                .pr_safe_area_plus(px(24.0))
                .pt_safe_area_plus(px(24.0))
                .pb_safe_area_plus(px(24.0))
                .items_center()
                .justify_center()
                .on_press(|| {})
                .child(
                    view()
                        .test_id(card_test_id)
                        .w_full()
                        .max_w(px(360.0))
                        .rounded(px(24.0))
                        .shadow_lg()
                        .bg(theme::block_surface)
                        .p(px(23.0))
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            text(title)
                                .text_size(px(theme::font_heading()))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::foreground),
                        )
                        .child(
                            text(message)
                                .text_size(px(theme::font_detail()))
                                .line_height(theme::line_height_for(theme::font_detail()))
                                .text_color(theme::text_secondary),
                        )
                        .child(
                            view()
                                .flex_row()
                                .gap(px(10.0))
                                .pt(px(10.0))
                                .child(
                                    button()
                                        .flex_1()
                                        .h(px(44.0))
                                        .rounded(px(14.0))
                                        .bg(theme::block_inset)
                                        .items_center()
                                        .justify_center()
                                        .active(|style| style.opacity(0.75))
                                        .on_press(move || open.set(false))
                                        .child(
                                            text(|| copy::text("Cancel", "取消", "取消"))
                                                .text_size(px(theme::font_detail()))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme::foreground),
                                        ),
                                )
                                .child(
                                    button()
                                        .flex_1()
                                        .h(px(44.0))
                                        .rounded(px(14.0))
                                        .bg(theme::accent_red().opacity(0.15))
                                        .items_center()
                                        .justify_center()
                                        .active(|style| style.opacity(0.75))
                                        .on_press({
                                            let on_confirm = on_confirm.clone();
                                            move || {
                                                on_confirm();
                                                open.set(false);
                                            }
                                        })
                                        .child(
                                            text(confirm_label)
                                                .text_size(px(theme::font_detail()))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::accent_red),
                                        ),
                                ),
                        ),
                )
        },
    )
}

fn plain_card(rows: Vec<AnyElement>) -> impl IntoElement {
    view()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .shadow_xs()
        .mb(px(12.0))
        .bg(theme::block_surface)
        .overflow_hidden()
        .child(view().w_full().flex_col().children(rows))
}

fn permission_status_pill(label: &'static str, ready: bool) -> impl IntoElement {
    view()
        .px(px(8.0))
        .py(px(3.0))
        .rounded_full()
        .bg(move || {
            if ready {
                theme::accent_success().opacity(0.14)
            } else {
                theme::accent_yellow().opacity(0.16)
            }
        })
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(
            svg(icon(if ready {
                include_str!("../../assets/icons/check.svg")
            } else {
                include_str!("../../assets/icons/triangle-alert.svg")
            }))
            .size(px(11.0))
            .text_color(move || {
                if ready {
                    theme::accent_success()
                } else {
                    theme::accent_yellow()
                }
            }),
        )
        .child(
            text(label)
                .text_size(px(theme::font_hint()))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if ready {
                        theme::accent_success()
                    } else {
                        theme::foreground()
                    }
                }),
        )
}

fn index_row(
    leading: ImageSrc,
    title: &'static str,
    value: impl Fn() -> String + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    index_row_with_tone(leading, title, value, || false, on_press)
}

fn index_row_with_tone(
    leading: ImageSrc,
    title: &'static str,
    value: impl Fn() -> String + 'static,
    attention: impl Fn() -> bool + 'static,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .w_full()
        .min_h(px(ROW_MIN))
        .px(px(16.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .gap(px(14.0))
        .active(|style| style.opacity(0.8))
        .accessibility_label(title)
        .on_press(on_press)
        .child(icon_tile(leading, false))
        .child(
            view().flex_1().min_w(px(0.0)).child(
                text(title)
                    .text_size(px(theme::font_body()))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::foreground),
            ),
        )
        .child(
            text(value)
                .flex_shrink_0()
                .text_size(px(theme::font_body()))
                .text_color(move || {
                    if attention() {
                        theme::accent_yellow()
                    } else {
                        subtle_text()
                    }
                }),
        )
        .child(
            svg(icon(include_str!("../../assets/icons/chevron-right.svg")))
                .w(px(theme::ICON_MD))
                .h(px(theme::ICON_MD))
                .flex_shrink_0()
                .text_color(subtle_icon),
        )
}

fn action_row(
    leading: ImageSrc,
    title: &'static str,
    detail: &'static str,
    danger: bool,
    chevron: bool,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    let color = if danger {
        theme::accent_red()
    } else {
        theme::foreground()
    };
    button()
        .w_full()
        .min_h(px(ROW_MIN))
        .px(px(16.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .gap(px(14.0))
        .active(|style| style.opacity(0.8))
        .on_press(on_press)
        .child(icon_tile(leading, danger))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(3.0))
                .child(
                    text(title)
                        .text_size(px(theme::font_body()))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color),
                )
                .child(
                    text(detail)
                        .text_size(px(theme::font_micro()))
                        .text_color(subtitle_text),
                ),
        )
        .child(when(chevron, move || {
            svg(icon(include_str!("../../assets/icons/chevron-right.svg")))
                .w(px(theme::ICON_SM))
                .h(px(theme::ICON_SM))
                .flex_shrink_0()
                .text_color(if danger {
                    theme::accent_red()
                } else {
                    subtle_icon()
                })
        }))
}

fn radio_row<T: Copy + PartialEq + 'static>(
    label: &'static str,
    detail: Option<&'static str>,
    selected: Signal<T>,
    choice: T,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .w_full()
        .min_h(px(ROW_MIN))
        .px(px(16.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .active(|style| style.opacity(0.75))
        .accessibility_label(label)
        .on_press(on_press)
        .child(radio_mark(selected, choice))
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .child(
                    text(label)
                        .text_size(px(theme::font_detail()))
                        .text_color(theme::foreground),
                )
                .child(when(
                    move || detail.is_some(),
                    move || {
                        text(detail.unwrap_or_default())
                            .text_size(px(theme::font_micro()))
                            .text_color(subtitle_text)
                    },
                )),
        )
}

fn radio_mark<T: Copy + PartialEq + 'static>(selected: Signal<T>, choice: T) -> impl IntoElement {
    view()
        .w(px(22.0))
        .h(px(22.0))
        .flex_shrink_0()
        .rounded(px(11.0))
        .border_1()
        .border_color(move || {
            if selected.with(|current| *current == choice) {
                theme::foreground()
            } else {
                theme::border_default()
            }
        })
        .bg(move || {
            if selected.with(|current| *current == choice) {
                theme::foreground()
            } else {
                theme::block_surface().opacity(0.0)
            }
        })
        .items_center()
        .justify_center()
        .child(when(
            move || selected.with(|current| *current == choice),
            || {
                view()
                    .w(px(10.0))
                    .h(px(10.0))
                    .rounded(px(5.0))
                    .bg(theme::background)
            },
        ))
}

fn text_size_stepper(percent: Signal<u32>, on_font_scale: Rc<dyn Fn(u32)>) -> impl IntoElement {
    let decrease = {
        let on_font_scale = on_font_scale.clone();
        move || on_font_scale(previous_font_scale_percent(percent.get_untracked()))
    };
    let increase = {
        let on_font_scale = on_font_scale.clone();
        move || on_font_scale(theme::next_font_scale_percent(percent.get_untracked()))
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(theme::SPACING_SM))
        .child(
            text(move || font_scale_label(percent.get()).to_owned())
                .text_size(px(theme::font_caption()))
                .text_color(subtle_text),
        )
        .child(step_button(
            "A−",
            copy::text("Decrease text size", "减小文字", "縮小文字"),
            decrease,
        ))
        .child(step_button(
            "A+",
            copy::text("Increase text size", "增大文字", "放大文字"),
            increase,
        ))
}

fn step_button(
    label: &'static str,
    accessibility: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .w(px(40.0))
        .h(px(40.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(theme::border_default)
        .bg(theme::block_inset)
        .items_center()
        .justify_center()
        .active(|style| style.opacity(0.7))
        .accessibility_label(accessibility)
        .on_press(on_press)
        .child(
            text(label)
                .text_size(px(theme::font_body()))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground),
        )
}

fn toggle_row(
    label: &'static str,
    detail: &'static str,
    enabled: Signal<bool>,
    on_toggle: Rc<dyn Fn(bool)>,
    allowed: Option<Signal<bool>>,
) -> impl IntoElement {
    button()
        .w_full()
        .min_h(px(ROW_MIN))
        .px(px(16.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .gap(px(14.0))
        .opacity(move || {
            if allowed.is_some_and(|allowed| !allowed.get()) {
                0.45_f32
            } else {
                1.0_f32
            }
        })
        .active(|style| style.opacity(0.8))
        .on_press(move || {
            if allowed.is_some_and(|allowed| !allowed.get_untracked()) {
                return;
            }
            on_toggle(!enabled.get_untracked());
        })
        .child(label_block(label, detail))
        .child(toggle_track(enabled))
}

fn toggle_track(enabled: Signal<bool>) -> impl IntoElement {
    view()
        .w(px(44.0))
        .h(px(26.0))
        .flex_shrink_0()
        .rounded(px(13.0))
        .p(px(2.0))
        .flex_row()
        .items_center()
        .bg(move || {
            if enabled.get() {
                theme::foreground()
            } else {
                theme::block_inset()
            }
        })
        .child(
            view()
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(11.0))
                .bg(move || {
                    if enabled.get() {
                        theme::background()
                    } else {
                        subtle_icon()
                    }
                })
                .ml(move || px(if enabled.get() { 16.0 } else { 0.0 })),
        )
}

fn row_shell() -> View {
    view()
        .w_full()
        .min_h(px(ROW_MIN))
        .px(px(16.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .gap(px(14.0))
}

fn label_block(label: &'static str, detail: &'static str) -> impl IntoElement {
    view()
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .gap(px(3.0))
        .child(
            text(label)
                .text_size(px(theme::font_body()))
                .text_color(theme::foreground),
        )
        .child(
            text(detail)
                .text_size(px(theme::font_micro()))
                .text_color(subtitle_text),
        )
}

fn value_row(label: &'static str, value: impl Fn() -> String + 'static) -> impl IntoElement {
    row_shell()
        .child(
            text(label)
                .flex_1()
                .text_size(px(theme::font_body()))
                .text_color(theme::foreground),
        )
        .child(
            text(value)
                .flex_shrink_0()
                .text_size(px(theme::font_body()))
                .text_color(subtle_text),
        )
}

fn nav_row(
    label: &'static str,
    leading: ImageSrc,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .w_full()
        .min_h(px(ROW_MIN))
        .px(px(16.0))
        .py(px(9.0))
        .flex_row()
        .items_center()
        .gap(px(14.0))
        .active(|style| style.opacity(0.75))
        .on_press(on_press)
        .child(
            svg(leading)
                .w(px(theme::ICON_SM))
                .h(px(theme::ICON_SM))
                .flex_shrink_0()
                .text_color(theme::text_secondary),
        )
        .child(
            text(label)
                .flex_1()
                .text_size(px(theme::font_body()))
                .text_color(theme::foreground),
        )
        .child(
            svg(icon(include_str!("../../assets/icons/chevron-right.svg")))
                .w(px(theme::ICON_MD))
                .h(px(theme::ICON_MD))
                .flex_shrink_0()
                .text_color(subtle_icon),
        )
}

fn icon_tile(image: ImageSrc, danger: bool) -> impl IntoElement {
    view()
        .w(px(TILE))
        .h(px(TILE))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(
            svg(image)
                .w(px(TILE_ICON))
                .h(px(TILE_ICON))
                .text_color(if danger {
                    theme::accent_red()
                } else {
                    theme::text_secondary()
                }),
        )
}

/// Supporting copy: one step lighter than the muted foreground.
fn subtle_text() -> Hsla {
    theme::muted_foreground().opacity(0.9)
}

/// Explanatory copy under a row title: one step lighter again.
fn subtitle_text() -> Hsla {
    theme::muted_foreground().opacity(0.8)
}

/// A trailing chevron or a quiet glyph.
fn subtle_icon() -> Hsla {
    theme::muted_foreground().opacity(0.75)
}

fn divider() -> impl IntoElement {
    divider_from(16.0)
}

fn divider_from(start: f32) -> impl IntoElement {
    view().w_full().pl(px(start)).child(
        view()
            .w_full()
            .h(px(1.0))
            .bg(theme::border_subtle().opacity(0.35)),
    )
}

fn footer_note(message: &'static str) -> impl IntoElement {
    text(message)
        .w_full()
        .px(px(16.0))
        .text_size(px(theme::font_hint()))
        .line_height(theme::line_height_for(theme::font_hint()))
        .text_color(subtitle_text)
}

fn section_label(label: &'static str) -> impl IntoElement {
    text(label)
        .w_full()
        .py(px(8.0))
        .text_size(px(theme::font_caption()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(subtle_text)
}

fn navigate(page: Signal<SettingsPage>, target: SettingsPage) -> impl Fn() + 'static {
    move || page.set(target)
}

fn appearance_label(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::System => copy::text("System", "跟随系统", "跟隨系統"),
        Appearance::Light => copy::text("Light", "浅色", "淺色"),
        Appearance::Dark => copy::text("Dark", "深色", "深色"),
    }
}

fn language_label(language: copy::LanguagePreference) -> &'static str {
    use copy::LanguagePreference as Choice;
    match language {
        Choice::System => copy::text("System", "跟随系统", "跟隨系統"),
        other => other.label(),
    }
}

fn font_scale_label(percent: u32) -> &'static str {
    match percent {
        80 => copy::text("Smallest", "最小", "最小"),
        90 => copy::text("Compact", "紧凑", "緊湊"),
        100 => copy::text("Standard", "标准", "標準"),
        115 => copy::text("Large", "较大", "較大"),
        _ => copy::text("Standard", "标准", "標準"),
    }
}

fn previous_font_scale_percent(current: u32) -> u32 {
    let steps = theme::FONT_SCALE_STEPS;
    match steps.iter().rposition(|step| *step == current) {
        Some(0) | None => steps[steps.len() - 1],
        Some(index) => steps[index - 1],
    }
}

fn open_url(url: &'static str) {
    spawn(async move {
        let _ = nsh_core::element::open_url(url).await;
    });
}

/// An SVG from this crate's assets, drawn inline.
fn icon(markup: &'static str) -> ImageSrc {
    ImageSrc::svg_markup(markup)
}

#[cfg(all(test, feature = "phone-control", not(target_os = "ios")))]
mod tests {
    use super::*;

    fn sample_entry(pkg: &str, label: &str, mode: &str) -> PhoneAppPolicyEntry {
        PhoneAppPolicyEntry {
            package_name: pkg.to_owned(),
            label: label.to_owned(),
            access_mode: mode.to_owned(),
            is_default_blocked: false,
            is_overridden: false,
            locked: false,
            reason: None,
        }
    }

    #[test]
    fn settings_page_parent_walks_nested_phone_policy_back_to_phone_control() {
        assert_eq!(
            SettingsPage::PhoneAppPolicy.parent(),
            Some(SettingsPage::PhoneControl)
        );
        assert_eq!(
            SettingsPage::PhoneControl.parent(),
            Some(SettingsPage::Root)
        );
        assert_eq!(SettingsPage::Root.parent(), None);
    }

    #[test]
    fn friendly_adb_status_message_sanitizes_raw_socket_errors() {
        let previous = copy::preference();
        copy::set_preference(copy::LanguagePreference::SimplifiedChinese);

        let raw = "failed to connect to /127.0.0.1 (port 44285) from /127.0.0.1 (port 42718) after 6000ms: isConnected failed: ECONNREFUSED (Connection refused)";
        let (msg, is_err) = friendly_adb_status_message(raw);
        assert!(is_err);
        assert!(!msg.contains("127.0.0.1"));
        assert!(!msg.contains("ECONNREFUSED"));

        let (progress, progress_err) =
            friendly_adb_status_message("Connecting to built-in virtual-screen service...");
        assert!(!progress_err);
        assert!(!progress.is_empty());

        let (prompt, prompt_err) = friendly_adb_status_message(
            "Check 'Always allow' and tap Allow on the USB debugging dialog",
        );
        assert!(!prompt_err);
        assert!(prompt.contains("USB 调试"));
        assert!(is_local_adb_status_message(
            "Check 'Always allow' and tap Allow on the USB debugging dialog"
        ));

        let (closed, closed_err) = friendly_adb_status_message(
            "Local ADB port :5555 is not open. Connect Wi-Fi to activate on-device, or run 'adb tcpip 5555' from a computer over USB.",
        );
        assert!(closed_err);
        assert!(closed.contains("adb tcpip 5555"));
        assert!(is_local_adb_status_message(
            "Local ADB port :5555 is not open. Connect Wi-Fi to activate on-device, or run 'adb tcpip 5555' from a computer over USB."
        ));

        let cancelled_raw = "Local ADB authorization was cancelled or timed out. Tap again and choose 'Always allow'.";
        let (cancelled, cancelled_err) = friendly_adb_status_message(cancelled_raw);
        assert!(cancelled_err);
        assert!(cancelled.contains("USB 调试授权"));
        assert!(is_local_adb_status_message(cancelled_raw));

        let local_connect_raw =
            "Failed to connect to local ADB port :5555. Check USB debugging and retry.";
        let (local_connect, local_connect_err) = friendly_adb_status_message(local_connect_raw);
        assert!(local_connect_err);
        assert!(local_connect.contains("USB 调试"));
        assert!(is_local_adb_status_message(local_connect_raw));

        copy::set_preference(previous);
    }

    #[test]
    fn app_policy_order_is_stable_across_mode_changes_and_pins_edited_rows_in_filters() {
        let before = vec![
            sample_entry("com.example.zeta", "Zeta", "blocked"),
            sample_entry("com.example.alpha", "Alpha", "allowed"),
            sample_entry("com.example.mid", "Mid", "read_only"),
        ];
        let mut after = before.clone();
        after[1].access_mode = "blocked".to_owned();
        after[0].access_mode = "allowed".to_owned();

        let order_before = filter_and_sort_app_policies(&before, PolicyFilter::All, "", &[]);
        let order_after = filter_and_sort_app_policies(&after, PolicyFilter::All, "", &[]);
        assert_eq!(order_before, order_after);
        let pkgs: Vec<&str> = order_before
            .iter()
            .map(|r| r.package_name.as_str())
            .collect();
        assert_eq!(
            pkgs,
            vec!["com.example.alpha", "com.example.mid", "com.example.zeta"]
        );

        // Under Blocked filter, pinning a newly allowed app keeps it in place.
        let pinned = vec!["com.example.zeta".to_owned()];
        let filtered = filter_and_sort_app_policies(&after, PolicyFilter::Blocked, "", &pinned);
        let filtered_pkgs: Vec<&str> = filtered.iter().map(|r| r.package_name.as_str()).collect();
        assert_eq!(filtered_pkgs, vec!["com.example.alpha", "com.example.zeta"]);

        // Search matches both app label and package name.
        let searched = filter_and_sort_app_policies(&before, PolicyFilter::All, "MID", &[]);
        assert_eq!(searched.len(), 1);
        assert_eq!(searched[0].package_name, "com.example.mid");
    }
}

#[cfg(test)]
mod tablet_tests {
    use std::rc::Rc;

    use nsh_core::{geometry::Size, platform::Appearance};
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;

    use super::*;

    fn test_settings_host(open: Signal<bool>, page: Signal<SettingsPage>) -> SettingsHost {
        let noop: Rc<dyn Fn()> = Rc::new(|| {});
        SettingsHost {
            open,
            page,
            appearance: signal(Appearance::Dark),
            language: signal(copy::LanguagePreference::System),
            haptics: signal(true),
            keep_screen_on: signal(false),
            font_scale: signal(100),
            reduce_motion: signal(false),
            notifications: signal(true),
            notify_completed: signal(true),
            notify_needs_input: signal(true),
            notify_failed: signal(true),
            show_token_usage: signal(true),
            show_plan_goal: signal(true),
            show_generation_status: signal(true),
            show_reasoning: signal(true),
            auto_continue: signal(false),
            update_channel: signal(update::UpdateChannel::Stable),
            show_whats_new_after_update: signal(true),
            runtime: signal(None),
            saved: signal(Vec::new()),
            #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
            phone_control: None,
            live_updates: None,
            on_appearance: Rc::new(|_| {}),
            on_language: Rc::new(|_| {}),
            on_haptics: Rc::new(|_| {}),
            on_keep_screen_on: Rc::new(|_| {}),
            on_font_scale: Rc::new(|_| {}),
            on_reduce_motion: Rc::new(|_| {}),
            on_notifications: Rc::new(|_| {}),
            on_notify_completed: Rc::new(|_| {}),
            on_notify_needs_input: Rc::new(|_| {}),
            on_notify_failed: Rc::new(|_| {}),
            on_show_token_usage: Rc::new(|_| {}),
            on_show_plan_goal: Rc::new(|_| {}),
            on_show_generation_status: Rc::new(|_| {}),
            on_show_reasoning: Rc::new(|_| {}),
            on_auto_continue: Rc::new(|_| {}),
            on_update_channel: Rc::new(|_| {}),
            on_show_whats_new_after_update: Rc::new(|_| {}),
            on_open_whats_new: noop.clone(),
            on_install_update: Rc::new(|_| {}),
            on_disconnect: noop.clone(),
            on_reconnect: noop.clone(),
            on_switch_runtime: noop.clone(),
            on_clear_runtimes: noop,
            on_close: Rc::new(move || open.set(false)),
        }
    }

    #[component]
    fn SettingsHarness() -> impl IntoElement {
        let open = signal(true);
        let page = signal(SettingsPage::Root);
        let host = test_settings_host(open, page);
        view().size_full().child(settings(host))
    }

    #[test]
    fn settings_uses_master_detail_modal_on_tablet_and_stack_on_phone() {
        assert_eq!(
            SettingsPage::Appearance.back_target(false),
            Some(SettingsPage::Root)
        );
        assert_eq!(SettingsPage::Appearance.back_target(true), None);

        let mut wide = EngineConfig::new(Root::of::<SettingsHarness>());
        wide.viewport = Size::new(px(1194.0), px(834.0));
        let mut wide_app = Headless::start(wide).unwrap();
        wide_app.wait_for("id:settings-tablet-modal").unwrap();
        let modal = wide_app
            .screen()
            .layout("id:settings-tablet-modal")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            (modal.size.width.0 - layout::SETTINGS_MODAL_MAX_WIDTH).abs() <= 2.0,
            "expected Settings modal width {}, got {}",
            layout::SETTINGS_MODAL_MAX_WIDTH,
            modal.size.width.0
        );
        // Clicking Appearance in the left column switches detail content in-place.
        wide_app.press("text:Appearance").unwrap();
        wide_app.wait_for("text:Text size").unwrap();

        let mut phone = EngineConfig::new(Root::of::<SettingsHarness>());
        phone.viewport = Size::new(px(390.0), px(844.0));
        let mut phone_app = Headless::start(phone).unwrap();
        phone_app.wait_for("text:Settings").unwrap();
        phone_app.wait_for("id:settings-compact-shell").unwrap();
        assert!(
            phone_app
                .screen()
                .layout("id:settings-tablet-modal")
                .unwrap()
                .is_none(),
            "phone viewport must keep full-screen stack navigation"
        );
        // Drilling into a setting detail page and backing out must keep the
        // opaque full-viewport shell mounted without exposing what sits behind.
        phone_app.press("text:Appearance").unwrap();
        phone_app.wait_for("text:Text size").unwrap();
        let shell = phone_app
            .screen()
            .layout("id:settings-compact-shell")
            .unwrap()
            .expect("compact settings shell stays mounted on detail pages")
            .bounds;
        assert!(
            shell.origin.x.0.abs() <= 1.0
                && shell.origin.y.0.abs() <= 1.0
                && (shell.size.width.0 - 390.0).abs() <= 1.0
                && (shell.size.height.0 - 844.0).abs() <= 1.0,
            "expected persistent full-viewport settings shell, got {shell:?}"
        );
        phone_app.press("role:button[Back]").unwrap();
        phone_app.wait_for("text:Settings").unwrap();
        phone_app.wait_for("id:settings-compact-shell").unwrap();
    }

    fn assert_dialog_centered(
        app: &mut Headless,
        backdrop_id: &str,
        card_id: &str,
        viewport_w: f32,
        viewport_h: f32,
    ) {
        let backdrop_query = format!("id:{backdrop_id}");
        let card_query = format!("id:{card_id}");
        app.wait_for(&backdrop_query).unwrap();
        app.wait_for(&card_query).unwrap();

        let backdrop = app
            .screen()
            .layout(&backdrop_query)
            .unwrap()
            .expect("dialog backdrop layout")
            .bounds;
        assert!(
            backdrop.origin.x.0.abs() <= 1.0 && backdrop.origin.y.0.abs() <= 1.0,
            "expected backdrop at viewport origin, got {backdrop:?}"
        );
        assert!(
            (backdrop.size.width.0 - viewport_w).abs() <= 1.0
                && (backdrop.size.height.0 - viewport_h).abs() <= 1.0,
            "expected backdrop to cover viewport {viewport_w}x{viewport_h}, got {backdrop:?}"
        );

        let card = app
            .screen()
            .layout(&card_query)
            .unwrap()
            .expect("dialog card layout")
            .bounds;
        assert!(
            card.origin.x.0 >= 16.0
                && card.origin.y.0 >= 16.0
                && card.origin.x.0 + card.size.width.0 <= viewport_w - 16.0
                && card.origin.y.0 + card.size.height.0 <= viewport_h - 16.0,
            "expected dialog card inside viewport {viewport_w}x{viewport_h}, got {card:?}"
        );
        let center_x = card.origin.x.0 + card.size.width.0 * 0.5;
        let center_y = card.origin.y.0 + card.size.height.0 * 0.5;
        assert!(
            (center_x - viewport_w * 0.5).abs() <= 2.0
                && (center_y - viewport_h * 0.5).abs() <= 2.0,
            "expected dialog card centered at ({}, {}), got center ({center_x}, {center_y}) for {card:?}",
            viewport_w * 0.5,
            viewport_h * 0.5,
        );
    }

    #[component]
    fn ClearDialogHarness() -> impl IntoElement {
        let open = signal(true);
        let page = signal(SettingsPage::Root);
        let cleared = signal(0u32);
        let mut host = test_settings_host(open, page);
        host.saved = signal(vec![crate::screens::pairing::SavedRuntime {
            id: "rt-1".to_owned(),
            name: "Studio Mac".to_owned(),
            status: crate::screens::pairing::RuntimeStatus::Reachable,
            kind: crate::screens::pairing::RuntimeKind::Desktop,
            address: "https://studio.local:8443".to_owned(),
            server_id: "srv-1".to_owned(),
            routes: Vec::new(),
        }]);
        host.on_clear_runtimes = Rc::new(move || cleared.update(|n| *n += 1));
        view()
            .size_full()
            .child(settings(host))
            .child(text(move || format!("cleared={}", cleared.get())))
    }

    #[test]
    fn clear_dialog_centers_over_full_viewport_on_phone_and_tablet() {
        let mut phone = EngineConfig::new(Root::of::<ClearDialogHarness>());
        phone.viewport = Size::new(px(390.0), px(844.0));
        let mut phone_app = Headless::start(phone).unwrap();
        phone_app.wait_for("text:Remove saved runtimes").unwrap();
        phone_app.press("text:Remove saved runtimes").unwrap();
        assert_dialog_centered(
            &mut phone_app,
            "settings-clear-dialog-backdrop",
            "settings-clear-dialog",
            390.0,
            844.0,
        );
        phone_app.press("text:Cancel").unwrap();
        phone_app
            .wait_for_gone(
                "id:settings-clear-dialog",
                std::time::Duration::from_secs(2),
            )
            .unwrap();
        phone_app.wait_for("cleared=0").unwrap();

        phone_app.press("text:Remove saved runtimes").unwrap();
        phone_app.wait_for("id:settings-clear-dialog").unwrap();
        phone_app.press("text:Remove").unwrap();
        phone_app.wait_for("cleared=1").unwrap();

        let mut wide = EngineConfig::new(Root::of::<ClearDialogHarness>());
        wide.viewport = Size::new(px(1194.0), px(834.0));
        let mut wide_app = Headless::start(wide).unwrap();
        wide_app.wait_for("text:Clear saved runtimes").unwrap();
        wide_app.press("text:Clear saved runtimes").unwrap();
        assert_dialog_centered(
            &mut wide_app,
            "settings-clear-dialog-backdrop",
            "settings-clear-dialog",
            1194.0,
            834.0,
        );
        wide_app.press("text:Cancel").unwrap();
        wide_app
            .wait_for_gone(
                "id:settings-clear-dialog",
                std::time::Duration::from_secs(2),
            )
            .unwrap();
        // Cancelling the dialog must keep the parent tablet Settings modal open.
        wide_app.wait_for("id:settings-tablet-modal").unwrap();
    }

    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    #[component]
    fn ResetPolicyDialogHarness() -> impl IntoElement {
        let open = signal(true);
        let page = signal(SettingsPage::PhoneAppPolicy);
        let resets = signal(0u32);
        let noop: Rc<dyn Fn()> = Rc::new(|| {});
        let noop_bool: Rc<dyn Fn(bool)> = Rc::new(|_| {});
        let noop_pair: AppAccessModeHandler = Rc::new(|_, _| {});
        let mut host = test_settings_host(open, page);
        host.phone_control = Some(PhoneControlSettingsHost {
            state: signal(PhoneControlUiState {
                api_level: 34,
                api_supported: true,
                app_policies: vec![PhoneAppPolicyEntry {
                    package_name: "com.example.demo".to_owned(),
                    label: "Demo App".to_owned(),
                    access_mode: "allowed".to_owned(),
                    is_default_blocked: false,
                    is_overridden: true,
                    locked: false,
                    reason: None,
                }],
                ..Default::default()
            }),
            on_set_enabled: noop_bool.clone(),
            on_set_auto_mute: noop_bool,
            on_wireless_adb_action: noop.clone(),
            on_wireless_adb_repair: noop.clone(),
            on_enable_local_adb_tcp: noop.clone(),
            on_request_shizuku: noop.clone(),
            on_open_overlay_settings: noop.clone(),
            on_open_a11y_settings: noop.clone(),
            on_open_battery_settings: noop.clone(),
            on_open_app_keepalive_settings: noop.clone(),
            on_toggle_self_test: noop.clone(),
            on_stop_ai: noop.clone(),
            on_open_overlay: noop.clone(),
            on_refresh: noop.clone(),
            on_open_app_policy: noop,
            on_set_app_access_mode: noop_pair.clone(),
            on_reset_app_policies: Rc::new(move || resets.update(|n| *n += 1)),
            on_capsule_action: noop_pair,
        });
        view()
            .size_full()
            .child(settings(host))
            .child(text(move || format!("resets={}", resets.get())))
    }

    #[cfg(all(feature = "phone-control", not(target_os = "ios")))]
    #[test]
    fn reset_policy_dialog_centers_over_full_viewport_on_phone_and_tablet() {
        let mut phone = EngineConfig::new(Root::of::<ResetPolicyDialogHarness>());
        phone.viewport = Size::new(px(390.0), px(844.0));
        let mut phone_app = Headless::start(phone).unwrap();
        phone_app.wait_for("text:Restore defaults").unwrap();
        phone_app.press("text:Restore defaults").unwrap();
        assert_dialog_centered(
            &mut phone_app,
            "settings-reset-policy-dialog-backdrop",
            "settings-reset-policy-dialog",
            390.0,
            844.0,
        );
        phone_app.press("text:Restore").unwrap();
        phone_app.wait_for("resets=1").unwrap();

        let mut wide = EngineConfig::new(Root::of::<ResetPolicyDialogHarness>());
        wide.viewport = Size::new(px(1194.0), px(834.0));
        let mut wide_app = Headless::start(wide).unwrap();
        wide_app.wait_for("text:Restore defaults").unwrap();
        wide_app.press("text:Restore defaults").unwrap();
        assert_dialog_centered(
            &mut wide_app,
            "settings-reset-policy-dialog-backdrop",
            "settings-reset-policy-dialog",
            1194.0,
            834.0,
        );
    }

    #[test]
    fn live_updates_system_status_computes_missing_counts_and_next_step() {
        let unreported = LiveUpdatesSystemStatus::default();
        assert!(!unreported.is_android_reported());
        assert_eq!(unreported.missing_permission_count(true), 0);
        assert_eq!(unreported.next_missing_action(true), None);
        assert!(!unreported.all_ready(true));

        let color_os_all_missing = LiveUpdatesSystemStatus {
            sdk_int: 36,
            supports_promoted: true,
            notifications_granted: false,
            promoted_granted: false,
            battery_unrestricted: false,
            oem_brand: "color_os".to_owned(),
            rom_badge: "ColorOS 16".to_owned(),
        };
        assert!(color_os_all_missing.is_oplus_family());
        assert_eq!(color_os_all_missing.missing_permission_count(true), 3);
        assert_eq!(
            color_os_all_missing.next_missing_action(true),
            Some(NotificationPermissionStep::SystemNotifications)
        );
        assert_eq!(color_os_all_missing.missing_permission_count(false), 1);

        let only_promo_and_battery = LiveUpdatesSystemStatus {
            notifications_granted: true,
            ..color_os_all_missing.clone()
        };
        assert_eq!(only_promo_and_battery.missing_permission_count(true), 2);
        assert_eq!(
            only_promo_and_battery.next_missing_action(true),
            Some(NotificationPermissionStep::PromotedLiveUpdates)
        );

        let only_battery = LiveUpdatesSystemStatus {
            promoted_granted: true,
            ..only_promo_and_battery
        };
        assert_eq!(only_battery.missing_permission_count(true), 1);
        assert_eq!(
            only_battery.next_missing_action(true),
            Some(NotificationPermissionStep::BackgroundSync)
        );

        let legacy_android = LiveUpdatesSystemStatus {
            sdk_int: 34,
            supports_promoted: false,
            notifications_granted: true,
            promoted_granted: false,
            battery_unrestricted: false,
            oem_brand: "standard".to_owned(),
            rom_badge: String::new(),
        };
        assert_eq!(legacy_android.missing_permission_count(true), 1);
        assert_eq!(
            legacy_android.next_missing_action(true),
            Some(NotificationPermissionStep::BackgroundSync)
        );
        let ready = LiveUpdatesSystemStatus {
            battery_unrestricted: true,
            ..legacy_android
        };
        assert!(ready.all_ready(true));
    }

    #[component]
    fn NotificationsReadinessHarness() -> impl IntoElement {
        let open = signal(true);
        let page = signal(SettingsPage::Root);
        let status = signal(LiveUpdatesSystemStatus {
            sdk_int: 36,
            supports_promoted: true,
            notifications_granted: false,
            promoted_granted: false,
            battery_unrestricted: false,
            oem_brand: "color_os".to_owned(),
            rom_badge: "ColorOS 16".to_owned(),
        });
        let test_secs = signal(0u8);
        let guide_opens = signal(0u32);
        let test_clicks = signal(0u32);
        let mut host = test_settings_host(open, page);
        host.live_updates = Some(LiveUpdatesSettingsHost {
            enabled: signal(true),
            lock_screen_details: signal(true),
            system_status: status,
            test_remaining_secs: test_secs,
            on_set_enabled: Rc::new(|_| {}),
            on_set_lock_screen_details: Rc::new(|_| {}),
            on_request_notifications: Rc::new(move || {
                status.update(|s| s.notifications_granted = true);
            }),
            on_open_promotion_settings: Rc::new(move || {
                status.update(|s| s.promoted_granted = true);
            }),
            on_open_battery_settings: Rc::new(move || {
                status.update(|s| s.battery_unrestricted = true);
            }),
            on_open_setup_guide: Rc::new(move || guide_opens.update(|n| *n += 1)),
            on_send_test: Rc::new(move || {
                test_clicks.update(|n| *n += 1);
                test_secs.set(10);
            }),
        });
        view()
            .size_full()
            .child(settings(host))
            .child(text(move || {
                format!("guide={},test={}", guide_opens.get(), test_clicks.get())
            }))
    }

    #[test]
    fn settings_root_and_notifications_page_reflect_missing_android_permissions() {
        let mut phone = EngineConfig::new(Root::of::<NotificationsReadinessHarness>());
        phone.viewport = Size::new(px(390.0), px(844.0));
        let mut app = Headless::start(phone).unwrap();

        // Root page shows "Blocked" rather than misleading "On" when OS notifications are off.
        app.wait_for("text:Blocked").unwrap();
        app.press("text:Notifications").unwrap();

        // Top readiness card advances through missing permissions and disappears once all ready.
        app.wait_for("id:notifications-readiness-card").unwrap();
        app.wait_for("text:3 system permissions needed").unwrap();
        app.press("id:notifications-readiness-guide-btn").unwrap();
        app.wait_for("guide=1,test=0").unwrap();

        app.press("id:notifications-readiness-next-btn").unwrap();
        app.wait_for("text:2 system permissions needed").unwrap();
        app.press("id:notifications-readiness-next-btn").unwrap();
        app.wait_for("text:1 system permission needed").unwrap();
        app.press("id:notifications-readiness-next-btn").unwrap();
        app.wait_for_gone(
            "id:notifications-readiness-card",
            std::time::Duration::from_secs(2),
        )
        .unwrap();

        // Test row triggers 10s preview and troubleshooting toggle reveals ROM tips.
        app.press("id:notifications-send-test-row").unwrap();
        app.wait_for("guide=1,test=1").unwrap();
        app.wait_for("text:10s").unwrap();
        app.press("id:notifications-troubleshoot-toggle").unwrap();
        app.wait_for("id:notifications-troubleshoot-tips").unwrap();
    }
}
