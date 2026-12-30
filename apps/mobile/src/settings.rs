//! The app's device preferences.
//!
//! The GPUI client keeps `app-settings.json`; the `nsh` client keeps the same
//! small set in the engine's key-value storage, so a theme or a language chosen
//! on the phone survives a restart. Appearance is applied through `nsh`'s
//! color-scheme command, and language through the copy resolver both clients
//! share.

use std::{
    collections::BTreeSet,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use nsh_core::{platform::Appearance, prelude::*, storage::Storage};
use serde::{Deserialize, Serialize};
use vibex_mobile_ui::copy::{self, LanguagePreference};

/// The storage key the app's preferences live under.
const SETTINGS_KEY: &str = "vibex.mobile.settings.v1";

/// Whether the hand wants feedback; the service reads it from here.
static HAPTICS_ENABLED: AtomicBool = AtomicBool::new(true);

/// Whether an active turn or the terminal holds the display awake.
static KEEP_SCREEN_ON: AtomicBool = AtomicBool::new(false);

/// Whether the composer shows the session's token use.
static SHOW_TOKEN_USAGE: AtomicBool = AtomicBool::new(false);
/// Whether the composer shows the plan and goal bars.
static SHOW_PLAN_GOAL: AtomicBool = AtomicBool::new(true);
/// Whether the transcript shows the live generation row.
static SHOW_GENERATION_STATUS: AtomicBool = AtomicBool::new(true);
/// Whether the transcript shows the Agent's reasoning rows.
static SHOW_REASONING: AtomicBool = AtomicBool::new(true);
/// Whether a paused turn continues on its own.
static AUTO_CONTINUE: AtomicBool = AtomicBool::new(false);

/// The notification categories the reader wants; master, completed, needs
/// input and failure are bits of one byte, read on the event path.
static NOTIFICATION_POLICY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0b1111);

/// Whether Android Live Updates (promoted ongoing status capsule & lock screen live card) are enabled.
static LIVE_UPDATES_ENABLED: AtomicBool = AtomicBool::new(true);

/// Whether session titles and approval details are shown on the lock screen.
static LOCK_SCREEN_DETAILS_ENABLED: AtomicBool = AtomicBool::new(true);

/// Which notification a turn produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    Completed,
    NeedsInput,
    Failed,
}

/// Whether the notification master switch is enabled.
pub fn notifications_master_enabled() -> bool {
    NOTIFICATION_POLICY.load(Ordering::Relaxed) & 0b0001 != 0
}

/// Whether Android Live Updates (promoted ongoing / lock screen live card) are enabled.
pub fn live_updates_enabled() -> bool {
    LIVE_UPDATES_ENABLED.load(Ordering::Relaxed)
}

/// Whether session titles and approval details may be displayed on the lock screen.
pub fn lock_screen_details_enabled() -> bool {
    LOCK_SCREEN_DETAILS_ENABLED.load(Ordering::Relaxed)
}

/// Whether the reader asked for this category.
pub fn notification_allowed(kind: NotificationKind) -> bool {
    let policy = NOTIFICATION_POLICY.load(Ordering::Relaxed);
    let category = match kind {
        NotificationKind::Completed => 0b0010,
        NotificationKind::NeedsInput => 0b0100,
        NotificationKind::Failed => 0b1000,
    };
    policy & 0b0001 != 0 && policy & category != 0
}

fn notification_policy(
    notifications: bool,
    completed: bool,
    needs_input: bool,
    failed: bool,
) -> u8 {
    u8::from(notifications)
        | (u8::from(completed) << 1)
        | (u8::from(needs_input) << 2)
        | (u8::from(failed) << 3)
}

pub fn show_token_usage() -> bool {
    SHOW_TOKEN_USAGE.load(Ordering::Relaxed)
}

pub fn show_plan_goal() -> bool {
    SHOW_PLAN_GOAL.load(Ordering::Relaxed)
}

pub fn show_generation_status() -> bool {
    SHOW_GENERATION_STATUS.load(Ordering::Relaxed)
}

pub fn show_reasoning() -> bool {
    SHOW_REASONING.load(Ordering::Relaxed)
}

pub fn auto_continue() -> bool {
    AUTO_CONTINUE.load(Ordering::Relaxed)
}

/// Plays `haptic` when the reader left feedback on.
pub fn haptic(haptic: Haptic) {
    if HAPTICS_ENABLED.load(Ordering::Relaxed) {
        nsh_core::element::haptic(haptic);
    }
}

fn default_haptics() -> bool {
    true
}

fn default_font_scale() -> u32 {
    100
}

fn default_true() -> bool {
    true
}

/// Whether the reader asked the screen to stay awake during work.
pub fn keep_screen_on() -> bool {
    KEEP_SCREEN_ON.load(Ordering::Relaxed)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSettings {
    #[serde(default)]
    appearance: String,
    #[serde(default)]
    language: String,
    #[serde(default = "default_haptics")]
    haptics: bool,
    #[serde(default)]
    keep_screen_on: bool,
    #[serde(default = "default_font_scale")]
    font_scale: u32,
    #[serde(default)]
    reduce_motion: bool,
    #[serde(default = "default_true")]
    notifications: bool,
    #[serde(default = "default_true")]
    notify_completed: bool,
    #[serde(default = "default_true")]
    notify_needs_input: bool,
    #[serde(default = "default_true")]
    notify_failed: bool,
    #[serde(default = "default_true")]
    live_updates: bool,
    #[serde(default = "default_true")]
    lock_screen_details: bool,
    #[serde(default)]
    show_token_usage: bool,
    #[serde(default = "default_true")]
    show_plan_goal: bool,
    #[serde(default = "default_true")]
    show_generation_status: bool,
    #[serde(default = "default_true")]
    show_reasoning: bool,
    #[serde(default)]
    auto_continue: bool,
    #[serde(default)]
    update_channel: String,
    #[serde(default)]
    tablet_sidebar_width: Option<f32>,
    #[serde(default)]
    tablet_workbench_width: Option<f32>,
    #[serde(default)]
    whats_new_seen_version: Option<String>,
    #[serde(default = "default_true")]
    show_whats_new_after_update: bool,
    #[serde(default)]
    whats_new_dismissed_tips: Vec<String>,
    #[serde(default)]
    notification_setup_dismissed: bool,
    #[serde(default)]
    notification_banner_dismissed: bool,
}

impl Default for StoredSettings {
    fn default() -> Self {
        Self {
            appearance: String::new(),
            language: String::new(),
            haptics: default_haptics(),
            keep_screen_on: false,
            font_scale: default_font_scale(),
            reduce_motion: false,
            notifications: true,
            notify_completed: true,
            notify_needs_input: true,
            notify_failed: true,
            live_updates: true,
            lock_screen_details: true,
            show_token_usage: false,
            show_plan_goal: true,
            show_generation_status: true,
            show_reasoning: true,
            auto_continue: false,
            update_channel: String::new(),
            tablet_sidebar_width: None,
            tablet_workbench_width: None,
            whats_new_seen_version: None,
            show_whats_new_after_update: true,
            whats_new_dismissed_tips: Vec::new(),
            notification_setup_dismissed: false,
            notification_banner_dismissed: false,
        }
    }
}

/// The preferences the app can act on today, as signals the screens read.
#[derive(Clone)]
pub struct SettingsState {
    /// The appearance the phone is pinned to, or `System`.
    pub appearance: Signal<Appearance>,
    /// The language the phone is pinned to, or `System`.
    pub language: Signal<LanguagePreference>,
    /// Whether the hand gets feedback for finished actions.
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
    /// Whether Android Live Updates (promoted ongoing capsule & lock screen card) are enabled.
    pub live_updates: Signal<bool>,
    /// Whether session titles and request details are shown on the lock screen.
    pub lock_screen_details: Signal<bool>,
    /// Whether the composer and transcript show their optional chrome.
    pub show_token_usage: Signal<bool>,
    pub show_plan_goal: Signal<bool>,
    pub show_generation_status: Signal<bool>,
    pub show_reasoning: Signal<bool>,
    pub auto_continue: Signal<bool>,
    /// The release channel the app checks for updates (`Stable` or `Nightly`).
    pub update_channel: Signal<vibex_mobile_ui::update::UpdateChannel>,
    /// User-resized tablet left sidebar width in `Expanded` mode, if customized.
    pub tablet_sidebar_width: Signal<Option<f32>>,
    /// User-resized tablet right Workbench width in `Expanded` mode, if customized.
    pub tablet_workbench_width: Signal<Option<f32>>,
    /// Highest SemVer version whose What's New summary the user acknowledged.
    pub whats_new_seen_version: Signal<Option<String>>,
    /// Whether What's New displays automatically after stable updates.
    pub show_whats_new_after_update: Signal<bool>,
    /// Dismissed individual What's New tip IDs.
    pub whats_new_dismissed_tips: Signal<Vec<String>>,
    /// Whether the post-pairing notification & Fluid Cloud setup sheet has been completed or skipped.
    pub notification_setup_dismissed: Signal<bool>,
    /// Whether the contextual missing-permission session banner has been explicitly dismissed.
    pub notification_banner_dismissed: Signal<bool>,
    /// Whether this device already held persisted settings (current or legacy)
    /// prior to this launch — used to distinguish fresh installs from upgrades.
    had_persisted_state_before_boot: bool,
    /// Bumped on every language change: the root rebuilds the copy in place.
    pub revision: Signal<u64>,
}

impl SettingsState {
    /// Reads the stored preferences and publishes them.
    ///
    /// A phone that ran the GPUI client has its appearance and language in
    /// `app-settings.json`; when this app has no settings yet, that file is
    /// read once and written into the new store.
    pub fn new(data_dir: &Path) -> Self {
        let stored_text = Storage::get_item(SETTINGS_KEY);
        let imported = stored_text.is_none();
        let (stored, had_persisted_state_before_boot) =
            match stored_text.and_then(|text| serde_json::from_str::<StoredSettings>(&text).ok()) {
                Some(stored) => (stored, true),
                None => match crate::migration::import_settings(data_dir) {
                    Some(legacy) => (StoredSettings::from(legacy), true),
                    None => (StoredSettings::default(), false),
                },
            };
        let initial_channel =
            vibex_mobile_ui::update::UpdateChannel::from_storage(&stored.update_channel)
                .unwrap_or_else(|| {
                    vibex_mobile_ui::update::UpdateChannel::default_for_version(env!(
                        "CARGO_PKG_VERSION"
                    ))
                });
        let state = Self {
            appearance: signal(appearance_from_storage(&stored.appearance)),
            language: signal(LanguagePreference::from_storage(&stored.language)),
            haptics: signal(stored.haptics),
            keep_screen_on: signal(stored.keep_screen_on),
            font_scale: signal(normalized_font_scale(stored.font_scale)),
            reduce_motion: signal(stored.reduce_motion),
            notifications: signal(stored.notifications),
            notify_completed: signal(stored.notify_completed),
            notify_needs_input: signal(stored.notify_needs_input),
            notify_failed: signal(stored.notify_failed),
            live_updates: signal(stored.live_updates),
            lock_screen_details: signal(stored.lock_screen_details),
            show_token_usage: signal(stored.show_token_usage),
            show_plan_goal: signal(stored.show_plan_goal),
            show_generation_status: signal(stored.show_generation_status),
            show_reasoning: signal(stored.show_reasoning),
            auto_continue: signal(stored.auto_continue),
            update_channel: signal(initial_channel),
            tablet_sidebar_width: signal(stored.tablet_sidebar_width),
            tablet_workbench_width: signal(stored.tablet_workbench_width),
            whats_new_seen_version: signal(stored.whats_new_seen_version),
            show_whats_new_after_update: signal(stored.show_whats_new_after_update),
            whats_new_dismissed_tips: signal(stored.whats_new_dismissed_tips),
            notification_setup_dismissed: signal(stored.notification_setup_dismissed),
            notification_banner_dismissed: signal(stored.notification_banner_dismissed),
            had_persisted_state_before_boot,
            revision: signal(0),
        };
        if imported {
            state.persist();
        }
        state
    }

    /// Whether settings already existed on this device before this launch.
    pub fn had_persisted_state_before_boot(&self) -> bool {
        self.had_persisted_state_before_boot
    }

    /// Toggles automatic post-update What's New presentation.
    pub fn set_show_whats_new_after_update(&self, enabled: bool) {
        if self.show_whats_new_after_update.get_untracked() == enabled {
            return;
        }
        self.show_whats_new_after_update.set(enabled);
        self.persist();
    }

    /// Monotonically advances the acknowledged What's New version watermark.
    pub fn acknowledge_whats_new(&self, version: &str) {
        let current = self.whats_new_seen_version.get_untracked();
        let next = vibex_ui::advance_seen_version(current.as_deref(), version);
        if current.as_deref() == Some(next.as_str()) {
            return;
        }
        self.whats_new_seen_version.set(Some(next));
        self.persist();
    }

    /// Returns dismissed tip IDs as a set for launch evaluation.
    pub fn dismissed_whats_new_tips_set(&self) -> BTreeSet<String> {
        self.whats_new_dismissed_tips
            .get_untracked()
            .into_iter()
            .collect()
    }

    /// Puts the stored preferences into effect. Called once, before the first
    /// window is drawn so the first frame already has the chosen language and
    /// palette.
    pub fn apply(&self) {
        nsh_core::element::set_color_scheme(self.appearance.get_untracked());
        copy::set_preference(self.language.get_untracked());
        crate::host::sync_connection_service_language();
        HAPTICS_ENABLED.store(self.haptics.get_untracked(), Ordering::Relaxed);
        vibex_mobile_ui::motion::set_haptics(self.haptics.get_untracked());
        KEEP_SCREEN_ON.store(self.keep_screen_on.get_untracked(), Ordering::Relaxed);
        SHOW_TOKEN_USAGE.store(self.show_token_usage.get_untracked(), Ordering::Relaxed);
        SHOW_PLAN_GOAL.store(self.show_plan_goal.get_untracked(), Ordering::Relaxed);
        SHOW_GENERATION_STATUS.store(
            self.show_generation_status.get_untracked(),
            Ordering::Relaxed,
        );
        vibex_mobile_ui::theme::set_font_scale_percent(self.font_scale.get_untracked());
        self.refresh_notifications();
        LIVE_UPDATES_ENABLED.store(self.live_updates.get_untracked(), Ordering::Relaxed);
        LOCK_SCREEN_DETAILS_ENABLED
            .store(self.lock_screen_details.get_untracked(), Ordering::Relaxed);
        vibex_mobile_ui::motion::set_reduce_motion(self.reduce_motion.get_untracked());
        vibex_mobile_ui::update::set_channel(self.update_channel.get_untracked());
        vibex_mobile_ui::layout::set_preferred_pane_widths(
            self.tablet_sidebar_width.get_untracked(),
            self.tablet_workbench_width.get_untracked(),
        );
    }

    /// Persists user-resized `Expanded` tablet split column widths.
    pub fn set_tablet_pane_widths(&self, sidebar: Option<f32>, workbench: Option<f32>) {
        if self.tablet_sidebar_width.get_untracked() == sidebar
            && self.tablet_workbench_width.get_untracked() == workbench
        {
            return;
        }
        self.tablet_sidebar_width.set(sidebar);
        self.tablet_workbench_width.set(workbench);
        self.persist();
    }

    /// Chooses an appearance and keeps it.
    pub fn set_appearance(&self, appearance: Appearance) {
        if self.appearance.get_untracked() == appearance {
            return;
        }
        self.appearance.set(appearance);
        nsh_core::element::set_color_scheme(appearance);
        self.persist();
    }

    /// Chooses a language and keeps it.
    pub fn set_language(&self, language: LanguagePreference) {
        if self.language.get_untracked() == language {
            return;
        }
        self.language.set(language);
        copy::set_preference(language);
        crate::host::sync_connection_service_language();
        self.revision
            .update(|revision| *revision = revision.wrapping_add(1));
        self.persist();
    }

    /// Chooses whether the app skips its own motion.
    pub fn set_reduce_motion(&self, reduce: bool) {
        if self.reduce_motion.get_untracked() == reduce {
            return;
        }
        self.reduce_motion.set(reduce);
        vibex_mobile_ui::motion::set_reduce_motion(reduce);
        self.persist();
    }

    /// Chooses whether finished actions play the device's feedback.
    pub fn set_haptics(&self, enabled: bool) {
        if self.haptics.get_untracked() == enabled {
            return;
        }
        self.haptics.set(enabled);
        HAPTICS_ENABLED.store(enabled, Ordering::Relaxed);
        vibex_mobile_ui::motion::set_haptics(enabled);
        self.persist();
    }

    /// Chooses whether a running turn or the terminal holds the screen awake.
    pub fn set_keep_screen_on(&self, enabled: bool) {
        if self.keep_screen_on.get_untracked() == enabled {
            return;
        }
        self.keep_screen_on.set(enabled);
        KEEP_SCREEN_ON.store(enabled, Ordering::Relaxed);
        self.persist();
    }

    /// Chooses a text-size step and keeps it.
    pub fn set_font_scale(&self, percent: u32) {
        let percent = normalized_font_scale(percent);
        if self.font_scale.get_untracked() == percent {
            return;
        }
        self.font_scale.set(percent);
        vibex_mobile_ui::theme::set_font_scale_percent(percent);
        // Type is read while the tree is built, so a step change rebuilds the
        // surface the same way a language change does.
        self.revision
            .update(|revision| *revision = revision.wrapping_add(1));
        self.persist();
    }

    /// Turns the notification master switch, or one of its categories, on or
    /// off.
    pub fn set_notifications(&self, enabled: bool) {
        self.notifications.set(enabled);
        self.refresh_notifications();
        self.persist();
    }

    pub fn set_notify_completed(&self, enabled: bool) {
        self.notify_completed.set(enabled);
        self.refresh_notifications();
        self.persist();
    }

    pub fn set_notify_needs_input(&self, enabled: bool) {
        self.notify_needs_input.set(enabled);
        self.refresh_notifications();
        self.persist();
    }

    pub fn set_show_token_usage(&self, enabled: bool) {
        self.show_token_usage.set(enabled);
        SHOW_TOKEN_USAGE.store(enabled, Ordering::Relaxed);
        self.persist();
    }

    pub fn set_show_plan_goal(&self, enabled: bool) {
        self.show_plan_goal.set(enabled);
        SHOW_PLAN_GOAL.store(enabled, Ordering::Relaxed);
        self.persist();
    }

    pub fn set_show_generation_status(&self, enabled: bool) {
        self.show_generation_status.set(enabled);
        SHOW_GENERATION_STATUS.store(enabled, Ordering::Relaxed);
        self.persist();
    }

    pub fn set_show_reasoning(&self, enabled: bool) {
        self.show_reasoning.set(enabled);
        SHOW_REASONING.store(enabled, Ordering::Relaxed);
        self.persist();
    }

    pub fn set_auto_continue(&self, enabled: bool) {
        self.auto_continue.set(enabled);
        AUTO_CONTINUE.store(enabled, Ordering::Relaxed);
        self.persist();
    }

    pub fn set_notify_failed(&self, enabled: bool) {
        self.notify_failed.set(enabled);
        self.refresh_notifications();
        self.persist();
    }

    pub fn set_live_updates(&self, enabled: bool) {
        if self.live_updates.get_untracked() == enabled {
            return;
        }
        self.live_updates.set(enabled);
        LIVE_UPDATES_ENABLED.store(enabled, Ordering::Relaxed);
        self.persist();
    }

    pub fn set_lock_screen_details(&self, enabled: bool) {
        if self.lock_screen_details.get_untracked() == enabled {
            return;
        }
        self.lock_screen_details.set(enabled);
        LOCK_SCREEN_DETAILS_ENABLED.store(enabled, Ordering::Relaxed);
        self.persist();
    }

    pub fn set_notification_setup_dismissed(&self, dismissed: bool) {
        if self.notification_setup_dismissed.get_untracked() == dismissed {
            return;
        }
        self.notification_setup_dismissed.set(dismissed);
        self.persist();
    }

    pub fn set_notification_banner_dismissed(&self, dismissed: bool) {
        if self.notification_banner_dismissed.get_untracked() == dismissed {
            return;
        }
        self.notification_banner_dismissed.set(dismissed);
        self.persist();
    }

    pub fn set_update_channel(&self, channel: vibex_mobile_ui::update::UpdateChannel) {
        if self.update_channel.get_untracked() == channel {
            return;
        }
        self.update_channel.set(channel);
        vibex_mobile_ui::update::set_channel(channel);
        vibex_mobile_ui::update::refresh();
        self.persist();
    }

    fn refresh_notifications(&self) {
        NOTIFICATION_POLICY.store(
            notification_policy(
                self.notifications.get_untracked(),
                self.notify_completed.get_untracked(),
                self.notify_needs_input.get_untracked(),
                self.notify_failed.get_untracked(),
            ),
            Ordering::Relaxed,
        );
    }

    fn persist(&self) {
        let stored = StoredSettings {
            appearance: appearance_to_storage(self.appearance.get_untracked()).to_owned(),
            language: self.language.get_untracked().to_storage().to_owned(),
            haptics: self.haptics.get_untracked(),
            keep_screen_on: self.keep_screen_on.get_untracked(),
            font_scale: self.font_scale.get_untracked(),
            reduce_motion: self.reduce_motion.get_untracked(),
            notifications: self.notifications.get_untracked(),
            notify_completed: self.notify_completed.get_untracked(),
            notify_needs_input: self.notify_needs_input.get_untracked(),
            notify_failed: self.notify_failed.get_untracked(),
            live_updates: self.live_updates.get_untracked(),
            lock_screen_details: self.lock_screen_details.get_untracked(),
            show_token_usage: self.show_token_usage.get_untracked(),
            show_plan_goal: self.show_plan_goal.get_untracked(),
            show_generation_status: self.show_generation_status.get_untracked(),
            show_reasoning: self.show_reasoning.get_untracked(),
            auto_continue: self.auto_continue.get_untracked(),
            update_channel: self.update_channel.get_untracked().to_storage().to_owned(),
            tablet_sidebar_width: self.tablet_sidebar_width.get_untracked(),
            tablet_workbench_width: self.tablet_workbench_width.get_untracked(),
            whats_new_seen_version: self.whats_new_seen_version.get_untracked(),
            show_whats_new_after_update: self.show_whats_new_after_update.get_untracked(),
            whats_new_dismissed_tips: self.whats_new_dismissed_tips.get_untracked(),
            notification_setup_dismissed: self.notification_setup_dismissed.get_untracked(),
            notification_banner_dismissed: self.notification_banner_dismissed.get_untracked(),
        };
        if let Ok(text) = serde_json::to_string(&stored) {
            let _ = Storage::set_item(SETTINGS_KEY, text);
        }
    }
}

impl From<crate::migration::ImportedSettings> for StoredSettings {
    fn from(settings: crate::migration::ImportedSettings) -> Self {
        Self {
            appearance: settings.theme.unwrap_or_default(),
            language: settings.language.unwrap_or_default(),
            haptics: settings.haptics.unwrap_or_else(default_haptics),
            keep_screen_on: settings.keep_screen_on.unwrap_or_default(),
            font_scale: settings
                .font_scale_percent
                .unwrap_or_else(default_font_scale),
            reduce_motion: settings.reduce_motion.unwrap_or_default(),
            notifications: settings.notifications.unwrap_or_else(default_true),
            notify_completed: settings.notify_completed.unwrap_or_else(default_true),
            notify_needs_input: settings.notify_needs_input.unwrap_or_else(default_true),
            notify_failed: settings.notify_failed.unwrap_or_else(default_true),
            live_updates: true,
            lock_screen_details: true,
            show_token_usage: false,
            show_plan_goal: true,
            show_generation_status: true,
            show_reasoning: true,
            auto_continue: false,
            update_channel: String::new(),
            tablet_sidebar_width: None,
            tablet_workbench_width: None,
            whats_new_seen_version: None,
            show_whats_new_after_update: true,
            whats_new_dismissed_tips: Vec::new(),
            notification_setup_dismissed: false,
            notification_banner_dismissed: false,
        }
    }
}

fn normalized_font_scale(percent: u32) -> u32 {
    *vibex_mobile_ui::theme::FONT_SCALE_STEPS
        .iter()
        .min_by_key(|step| step.abs_diff(percent))
        .unwrap_or(&100)
}

fn appearance_from_storage(value: &str) -> Appearance {
    match value {
        "light" => Appearance::Light,
        "dark" => Appearance::Dark,
        "system" => Appearance::System,
        // Nothing stored yet, or a value from a build that wrote none: the app
        // paints a light page, so it starts light. Following the system here
        // left a phone in dark mode drawing white status-bar glyphs over that
        // light page, since the bar reads the appearance and the page does not.
        _ => Appearance::Light,
    }
}

fn appearance_to_storage(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::System => "system",
        Appearance::Light => "light",
        Appearance::Dark => "dark",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversation_chrome_defaults_to_on() {
        let stored = StoredSettings::default();
        assert!(!stored.show_token_usage);
        assert!(stored.show_plan_goal);
        assert!(stored.show_generation_status);
    }

    #[test]
    fn appearance_names_round_trip() {
        for appearance in [Appearance::System, Appearance::Light, Appearance::Dark] {
            assert_eq!(
                appearance_from_storage(appearance_to_storage(appearance)),
                appearance
            );
        }
    }

    #[test]
    fn stored_settings_decodes_legacy_json_without_whats_new_fields() {
        let legacy = r#"{"appearance":"dark","language":"zh-cn","haptics":true}"#;
        let decoded: StoredSettings = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.whats_new_seen_version, None);
        assert!(decoded.show_whats_new_after_update);
        assert!(decoded.whats_new_dismissed_tips.is_empty());
        assert!(decoded.notifications);
        assert!(decoded.live_updates);
        assert!(decoded.lock_screen_details);
        assert!(!decoded.notification_setup_dismissed);
        assert!(!decoded.notification_banner_dismissed);
    }

    #[test]
    fn fresh_install_defaults_keep_live_status_and_lock_screen_details_enabled() {
        let defaults = StoredSettings::default();
        assert!(defaults.notifications);
        assert!(defaults.notify_completed);
        assert!(defaults.notify_needs_input);
        assert!(defaults.notify_failed);
        assert!(defaults.live_updates);
        assert!(defaults.lock_screen_details);
        assert!(!defaults.notification_setup_dismissed);
        assert!(!defaults.notification_banner_dismissed);
    }
}
