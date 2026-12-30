//! Post-pairing onboarding, contextual banner, and 10-second live test preview
//! controller for mobile notifications, Android Fluid Cloud / Live Updates, and
//! unrestricted background sync.
//!
//! Mirrors [`crate::whats_new::WhatsNewController`] by waiting until a paired
//! workspace settles before offering permission setup (never interrupting
//! Pairing, Connecting, Settings, or an open What's New sheet).

use std::{cell::Cell, rc::Rc, time::Duration};

use nsh_core::prelude::*;
use vibex_mobile_ui::{
    copy,
    screens::{session::NotificationSetupBannerHost, settings::LiveUpdatesSystemStatus},
    ui::notification_setup_sheet::NotificationSetupSheetHost,
};

use crate::{
    host,
    live_activity::{
        self, AgentNotificationPayload, LiveActivityParticipant, LiveActivitySnapshot,
    },
    session::SessionService,
    settings::SettingsState,
};

/// Delay after entering a connected workspace before presenting the first-time
/// notification & Fluid Cloud setup sheet.
const SETTLE_DELAY: Duration = Duration::from_millis(550);
/// Duration of the local live capsule & notification verification preview.
pub const TEST_PREVIEW_DURATION_SECS: u8 = 10;
/// Stable `lead_key` used by the 10-second synthetic live status preview card.
pub const TEST_LIVE_LEAD_KEY: &str = "test:live-preview";

/// Pure decision helper: whether the post-pairing onboarding sheet should
/// auto-open on Android once the connected workspace settles.
pub const fn should_auto_present_onboarding(
    status: &LiveUpdatesSystemStatus,
    notifications_enabled: bool,
    live_updates_enabled: bool,
    dismissed: bool,
) -> bool {
    status.is_android_reported()
        && notifications_enabled
        && !dismissed
        && status.missing_permission_count(live_updates_enabled) > 0
}

/// Pure decision helper: whether the single-line contextual session banner
/// should appear while an Agent is actively running/waiting.
pub const fn should_show_contextual_banner(
    status: &LiveUpdatesSystemStatus,
    notifications_enabled: bool,
    live_updates_enabled: bool,
    onboarding_dismissed: bool,
    banner_dismissed: bool,
    sheet_open: bool,
    has_active_session: bool,
) -> bool {
    status.is_android_reported()
        && notifications_enabled
        && onboarding_dismissed
        && !banner_dismissed
        && !sheet_open
        && has_active_session
        && status.missing_permission_count(live_updates_enabled) > 0
}

/// Pure decision helper: whether the sidebar Settings gear shows a subtle amber
/// attention dot (strictly when Vibex notifications are enabled but OS blocks them).
pub const fn should_show_settings_badge(
    status: &LiveUpdatesSystemStatus,
    notifications_enabled: bool,
) -> bool {
    status.is_android_reported() && notifications_enabled && status.needs_notifications()
}

fn locale_copy<'a>(locale: &str, en: &'a str, zh_cn: &'a str, zh_tw: &'a str) -> &'a str {
    let lower = locale.trim().to_ascii_lowercase();
    if !lower.starts_with("zh") {
        return en;
    }
    if lower.contains("hant")
        || lower.contains("-tw")
        || lower.contains("_tw")
        || lower.contains("-hk")
        || lower.contains("_hk")
        || lower.contains("-mo")
        || lower.contains("_mo")
    {
        zh_tw
    } else {
        zh_cn
    }
}

/// Builds a 10-second synthetic running [`LiveActivitySnapshot`] so users can
/// immediately verify the status-bar capsule and lock-screen live card without
/// waiting for a real desktop Agent turn.
pub fn build_test_live_snapshot(
    started_at_ms: i64,
    expires_at_ms: i64,
    lock_screen_details: bool,
    locale: String,
    host_name: String,
) -> LiveActivitySnapshot {
    let title = locale_copy(
        &locale,
        "Live status & notification test",
        "流体云与实时状态测试",
        "流體雲與即時狀態測試",
    )
    .to_owned();
    let detail = locale_copy(
        &locale,
        "Previewing status pill & lock screen card (auto-hides in 10s)",
        "正在演示顶部胶囊与锁屏卡片（10 秒后自动消失）",
        "正在示範頂部膠囊與鎖定畫面卡片（10 秒後自動消失）",
    )
    .to_owned();

    LiveActivitySnapshot {
        phase: "running",
        enabled: true,
        lock_screen_details,
        locale,
        host_name,
        lead_key: TEST_LIVE_LEAD_KEY.to_owned(),
        lead_session_id: None,
        lead_title: title,
        lead_agent_id: "vibex".to_owned(),
        lead_agent_name: "Vibex".to_owned(),
        lead_project_name: String::new(),
        lead_is_bot: false,
        lead_bot_id: None,
        lead_bot_expression: None,
        lead_bot_avatar_revision: 0,
        lead_detail: detail,
        is_heterogeneous: false,
        waiting_count: 0,
        running_count: 1,
        total_active_count: 1,
        started_at_ms,
        ended_at_ms: 0,
        expires_at_ms,
        elapsed_minutes: 0,
        plan: None,
        approval: None,
        participants: vec![LiveActivityParticipant {
            kind: "agent",
            id: "vibex".to_owned(),
            name: "Vibex".to_owned(),
            expression: String::new(),
            avatar_revision: 0,
        }],
        active_items: Vec::new(),
    }
}

/// Builds a rich native test notification payload paired with the 10s capsule test.
pub fn build_test_notification_payload(
    now_ms: i64,
    lock_screen_details: bool,
    locale: String,
) -> AgentNotificationPayload {
    let title = locale_copy(
        &locale,
        "Vibex notifications are working",
        "Vibex 通知测试正常",
        "Vibex 通知測試正常",
    )
    .to_owned();
    let body = locale_copy(
        &locale,
        "Alerts and live status cards are ready while Vibex runs in the background.",
        "系统通知与流体云提醒已就绪，切后台或锁屏也能及时收到 Agent 进度。",
        "系統通知與即時提醒已就緒，切至背景或鎖定畫面也能及時收到 Agent 進度。",
    )
    .to_owned();

    AgentNotificationPayload {
        notification_id: format!("vibex:test-notif:{now_ms}"),
        session_id: String::new(),
        kind: "completed",
        locale,
        lock_screen_details,
        title,
        body: body.clone(),
        expanded_body: body,
        sub_text: None,
        agent_id: "vibex".to_owned(),
        agent_name: "Vibex".to_owned(),
        is_bot: false,
        bot_id: None,
        bot_expression: String::new(),
        bot_avatar_revision: 0,
        approval: None,
    }
}

/// Stateful controller coordinating post-pairing permission setup, contextual
/// missing-permission nudges, and 10-second verification previews.
#[derive(Clone)]
pub struct NotificationSetupController {
    sheet_open: Signal<bool>,
    banner_visible: Signal<bool>,
    missing_base_notifications: Signal<bool>,
    supports_promoted: Signal<bool>,
    settings_badge: Signal<bool>,
    test_remaining_secs: Signal<u8>,
    test_window_ms: Rc<Cell<Option<(i64, i64)>>>,
    test_generation: Rc<Cell<u64>>,
    settle_scheduled: Rc<Cell<bool>>,
    #[cfg(target_os = "ios")]
    ios_prompted: Rc<Cell<bool>>,
}

impl NotificationSetupController {
    pub fn new() -> Self {
        Self {
            sheet_open: signal(false),
            banner_visible: signal(false),
            missing_base_notifications: signal(false),
            supports_promoted: signal(false),
            settings_badge: signal(false),
            test_remaining_secs: signal(0),
            test_window_ms: Rc::new(Cell::new(None)),
            test_generation: Rc::new(Cell::new(0)),
            settle_scheduled: Rc::new(Cell::new(false)),
            #[cfg(target_os = "ios")]
            ios_prompted: Rc::new(Cell::new(false)),
        }
    }

    pub fn is_sheet_open(&self) -> bool {
        self.sheet_open.get_untracked()
    }

    pub fn test_remaining_secs(&self) -> Signal<u8> {
        self.test_remaining_secs
    }

    /// Watches connection state, What's New / Settings visibility, and Android
    /// OS permission snapshots so onboarding presents cleanly right after
    /// pairing settles and badges stay live in real time.
    pub fn install_effects(
        &self,
        settings: &SettingsState,
        services: Signal<Option<Rc<SessionService>>>,
        settings_open: Signal<bool>,
        whats_new_open: Signal<bool>,
        system_status: Signal<LiveUpdatesSystemStatus>,
    ) {
        let controller = self.clone();
        let settings_clone = settings.clone();
        effect(move || {
            let status = system_status.get();
            let notif_on = settings_clone.notifications.get();
            let live_on = settings_clone.live_updates.get();
            let dismissed = settings_clone.notification_setup_dismissed.get();
            let active_service = services.get();
            let in_settings = settings_open.get();
            let in_whats_new = whats_new_open.get();

            controller.supports_promoted.set(status.supports_promoted);
            controller
                .missing_base_notifications
                .set(status.needs_notifications());
            controller
                .settings_badge
                .set(should_show_settings_badge(&status, notif_on));

            // If the user already granted everything on Android, quietly stamp
            // setup as completed so we never prompt unnecessarily later.
            if status.all_ready(live_on) && !dismissed {
                settings_clone.set_notification_setup_dismissed(true);
            }

            if active_service.is_none() || in_settings || in_whats_new {
                return;
            }

            #[cfg(target_os = "ios")]
            {
                if !dismissed && notif_on && !controller.ios_prompted.replace(true) {
                    let settings_for_ios = settings_clone.clone();
                    spawn(async move {
                        nsh_core::element::timer(SETTLE_DELAY).await;
                        if settings_open.get_untracked()
                            || whats_new_open.get_untracked()
                            || services.get_untracked().is_none()
                        {
                            return;
                        }
                        settings_for_ios.set_notification_setup_dismissed(true);
                        let _ = request_notification_permission().await;
                    });
                }
            }

            if !should_auto_present_onboarding(&status, notif_on, live_on, dismissed)
                || controller.sheet_open.get_untracked()
            {
                return;
            }
            if controller.settle_scheduled.replace(true) {
                return;
            }
            let ctrl_timer = controller.clone();
            let settings_timer = settings_clone.clone();
            spawn(async move {
                nsh_core::element::timer(SETTLE_DELAY).await;
                ctrl_timer.settle_scheduled.set(false);
                if settings_open.get_untracked()
                    || whats_new_open.get_untracked()
                    || services.get_untracked().is_none()
                    || ctrl_timer.sheet_open.get_untracked()
                {
                    return;
                }
                let latest = system_status.get_untracked();
                if should_auto_present_onboarding(
                    &latest,
                    settings_timer.notifications.get_untracked(),
                    settings_timer.live_updates.get_untracked(),
                    settings_timer.notification_setup_dismissed.get_untracked(),
                ) {
                    ctrl_timer.sheet_open.set(true);
                }
            });
        });
    }

    /// Synchronizes the contextual session banner visibility from the host poll loop.
    pub fn sync_active_session_presence(
        &self,
        settings: &SettingsState,
        status: &LiveUpdatesSystemStatus,
        has_active_session: bool,
    ) {
        let next = should_show_contextual_banner(
            status,
            settings.notifications.get_untracked(),
            settings.live_updates.get_untracked(),
            settings.notification_setup_dismissed.get_untracked(),
            settings.notification_banner_dismissed.get_untracked(),
            self.sheet_open.get_untracked(),
            has_active_session,
        );
        if self.banner_visible.get_untracked() != next {
            self.banner_visible.set(next);
        }
    }

    /// Opens the setup guide manually (from Settings or the contextual banner).
    pub fn open_manual(&self) {
        self.sheet_open.set(true);
    }

    /// Dismisses the setup sheet and remembers that onboarding was acknowledged.
    pub fn dismiss_sheet(&self, settings: &SettingsState) {
        if !self.sheet_open.get_untracked() {
            return;
        }
        self.sheet_open.set(false);
        settings.set_notification_setup_dismissed(true);
    }

    /// Dismisses the contextual session banner permanently on this device.
    pub fn dismiss_banner(&self, settings: &SettingsState) {
        self.banner_visible.set(false);
        settings.set_notification_banner_dismissed(true);
    }

    /// Starts (or refreshes) the 10-second live status capsule & test notification preview.
    pub fn trigger_test_preview(
        &self,
        settings: &SettingsState,
        system_status: Signal<LiveUpdatesSystemStatus>,
    ) {
        if system_status.with_untracked(LiveUpdatesSystemStatus::needs_notifications) {
            host::request_notification_permission_prompt();
            return;
        }

        let now_ms = crate::refresh_policy::unix_now_ms();
        let expires_at_ms = now_ms.saturating_add(i64::from(TEST_PREVIEW_DURATION_SECS) * 1_000);
        self.test_window_ms.set(Some((now_ms, expires_at_ms)));
        self.test_remaining_secs.set(TEST_PREVIEW_DURATION_SECS);

        let generation = self.test_generation.get().wrapping_add(1);
        self.test_generation.set(generation);

        let lock_details = settings.lock_screen_details.get_untracked();
        let locale = copy::language().locale().tag().to_owned();
        let payload = build_test_notification_payload(now_ms, lock_details, locale);
        if !live_activity::push_agent_notification(&payload) {
            let id = payload.notification_id;
            let title = payload.title;
            let body = payload.body;
            spawn(async move {
                let _ = request_notification_permission().await;
                let _ =
                    show_notification(nsh_core::notifications::Notification::new(id, title, body))
                        .await;
            });
        }

        let ctrl = self.clone();
        spawn(async move {
            for remaining in (0..TEST_PREVIEW_DURATION_SECS).rev() {
                nsh_core::element::timer(Duration::from_secs(1)).await;
                if ctrl.test_generation.get() != generation {
                    return;
                }
                if ctrl.test_window_ms.get().is_none() {
                    ctrl.test_remaining_secs.set(0);
                    return;
                }
                ctrl.test_remaining_secs.set(remaining);
            }
            if ctrl.test_generation.get() == generation {
                ctrl.test_window_ms.set(None);
                ctrl.test_remaining_secs.set(0);
            }
        });
    }

    /// Clears the active test preview if the user swiped it away from the shade.
    pub fn clear_test_if_dismissed(&self, lead_key: &str) {
        if lead_key.trim() == TEST_LIVE_LEAD_KEY {
            self.test_window_ms.set(None);
            self.test_remaining_secs.set(0);
        }
    }

    /// Returns the synthetic live preview snapshot while the 10s test is active.
    pub fn active_test_snapshot(
        &self,
        now_ms: i64,
        lock_screen_details: bool,
        locale: &str,
        host_name: &str,
    ) -> Option<LiveActivitySnapshot> {
        let (started_at_ms, expires_at_ms) = self.test_window_ms.get()?;
        if now_ms >= expires_at_ms {
            self.test_window_ms.set(None);
            if self.test_remaining_secs.get_untracked() != 0 {
                self.test_remaining_secs.set(0);
            }
            return None;
        }
        Some(build_test_live_snapshot(
            started_at_ms,
            expires_at_ms,
            lock_screen_details,
            locale.to_owned(),
            host_name.to_owned(),
        ))
    }

    /// Builds the [`NotificationSetupSheetHost`] bound to native host actions.
    pub fn sheet_host(
        &self,
        settings: &SettingsState,
        system_status: Signal<LiveUpdatesSystemStatus>,
    ) -> NotificationSetupSheetHost {
        let ctrl_close = self.clone();
        let settings_close = settings.clone();
        let ctrl_test = self.clone();
        let settings_test = settings.clone();
        NotificationSetupSheetHost {
            open: self.sheet_open,
            live_updates_enabled: settings.live_updates,
            system_status,
            test_remaining_secs: self.test_remaining_secs(),
            on_request_notifications: Rc::new(host::request_notification_permission_prompt),
            on_open_promotion_settings: Rc::new(host::request_live_updates_settings),
            on_open_battery_settings: Rc::new(host::request_background_keepalive_settings),
            on_send_test: Rc::new(move || {
                ctrl_test.trigger_test_preview(&settings_test, system_status);
            }),
            on_close: Rc::new(move || ctrl_close.dismiss_sheet(&settings_close)),
        }
    }

    /// Builds the [`NotificationSetupBannerHost`] wired into the session shell.
    pub fn banner_host(&self, settings: &SettingsState) -> NotificationSetupBannerHost {
        let ctrl_open = self.clone();
        let ctrl_dismiss = self.clone();
        let settings_dismiss = settings.clone();
        NotificationSetupBannerHost {
            banner_visible: self.banner_visible,
            missing_base_notifications: self.missing_base_notifications,
            supports_promoted: self.supports_promoted,
            settings_badge: self.settings_badge,
            on_open_setup: Rc::new(move || ctrl_open.open_manual()),
            on_dismiss_banner: Rc::new(move || ctrl_dismiss.dismiss_banner(&settings_dismiss)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color_os_16(notif: bool, promo: bool, battery: bool) -> LiveUpdatesSystemStatus {
        LiveUpdatesSystemStatus {
            sdk_int: 36,
            supports_promoted: true,
            notifications_granted: notif,
            promoted_granted: promo,
            battery_unrestricted: battery,
            oem_brand: "color_os".to_owned(),
            rom_badge: "ColorOS 16".to_owned(),
        }
    }

    #[test]
    fn onboarding_auto_presents_only_when_android_reports_missing_permissions() {
        let unreported = LiveUpdatesSystemStatus::default();
        assert!(!should_auto_present_onboarding(
            &unreported,
            true,
            true,
            false
        ));

        let missing_all = color_os_16(false, false, false);
        assert!(should_auto_present_onboarding(
            &missing_all,
            true,
            true,
            false
        ));
        assert!(!should_auto_present_onboarding(
            &missing_all,
            false,
            true,
            false
        ));
        assert!(!should_auto_present_onboarding(
            &missing_all,
            true,
            true,
            true
        ));

        let only_promoted_missing = color_os_16(true, false, true);
        assert!(should_auto_present_onboarding(
            &only_promoted_missing,
            true,
            true,
            false
        ));
        // If user turned off live status card, missing Fluid Cloud alone does not trigger onboarding.
        assert!(!should_auto_present_onboarding(
            &only_promoted_missing,
            true,
            false,
            false
        ));

        let all_ready = color_os_16(true, true, true);
        assert!(!should_auto_present_onboarding(
            &all_ready, true, true, false
        ));
    }

    #[test]
    fn contextual_banner_triggers_only_after_skip_while_agent_is_active() {
        let missing_promo = color_os_16(true, false, true);
        // Before onboarding is dismissed: don't duplicate with sheet.
        assert!(!should_show_contextual_banner(
            &missing_promo,
            true,
            true,
            false,
            false,
            false,
            true
        ));
        // Idle workspace: don't nag.
        assert!(!should_show_contextual_banner(
            &missing_promo,
            true,
            true,
            true,
            false,
            false,
            false
        ));
        // Active session after onboarding skipped: show banner.
        assert!(should_show_contextual_banner(
            &missing_promo,
            true,
            true,
            true,
            false,
            false,
            true
        ));
        // Dismissed or sheet open or permissions fixed: hide banner.
        assert!(!should_show_contextual_banner(
            &missing_promo,
            true,
            true,
            true,
            true,
            false,
            true
        ));
        assert!(!should_show_contextual_banner(
            &missing_promo,
            true,
            true,
            true,
            false,
            true,
            true
        ));
        let all_ready = color_os_16(true, true, true);
        assert!(!should_show_contextual_banner(
            &all_ready, true, true, true, false, false, true
        ));
    }

    #[test]
    fn settings_badge_only_marks_blocked_base_notifications() {
        assert!(!should_show_settings_badge(
            &LiveUpdatesSystemStatus::default(),
            true
        ));
        assert!(should_show_settings_badge(
            &color_os_16(false, false, false),
            true
        ));
        assert!(!should_show_settings_badge(
            &color_os_16(false, false, false),
            false
        ));
        assert!(!should_show_settings_badge(
            &color_os_16(true, false, false),
            true
        ));
    }

    #[test]
    fn test_live_snapshot_and_notification_avoid_duplicate_app_subtext() {
        let snap = build_test_live_snapshot(1_000, 11_000, true, "zh-CN".to_owned(), "Mac".into());
        assert_eq!(snap.phase, "running");
        assert_eq!(snap.lead_key, TEST_LIVE_LEAD_KEY);
        assert_eq!(snap.running_count, 1);
        assert_eq!(snap.total_active_count, 1);
        assert!(snap.plan.is_none());
        assert!(snap.lock_screen_details);
        assert_eq!(snap.participants.len(), 1);

        let notif = build_test_notification_payload(1_000, true, "zh-CN".to_owned());
        assert!(notif.sub_text.is_none());
    }
}
