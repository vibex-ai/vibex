//! Client-local What's New controller for Vibex Mobile.
//!
//! Evaluates bundled mobile highlights from `vibex_ui::whats_new` against the
//! phone's own persisted watermark, defers automatic presentation until the
//! paired workspace settles (never interrupting Pairing, Connecting, or
//! Settings), and feeds the connected host's `server_version` into the bottom
//! sheet for inline host-upgrade hints.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    rc::Rc,
    time::Duration,
};

use nsh_core::prelude::*;
use vibex_mobile_ui::{
    screens::{connecting::ConnectionState, settings::SettingsPage},
    ui::whats_new_sheet::{WhatsNewSheetHost, WhatsNewSubtleBannerHost},
};
use vibex_ui::{
    LaunchWhatsNewDecision, LaunchWhatsNewInput, ReleaseBuildKind, WhatsNewActionKind,
    WhatsNewEntry, WhatsNewPreviewMode, WhatsNewSettingsTarget, WhatsNewSurface,
    build_preview_decision, bundled_entries, bundled_entries_up_to,
    evaluate_bundled_launch_whats_new, release_notes_url,
};

use crate::{pairing::PairingService, session::SessionService, settings::SettingsState};

const FORCE_WHATS_NEW_ENV: &str = "VIBEX_FORCE_WHATS_NEW";
const SETTLE_DELAY: Duration = Duration::from_millis(400);

#[derive(Clone)]
enum PendingLaunchPresentation {
    Modal {
        entries: Vec<WhatsNewEntry>,
        since_version: Option<String>,
        preview: bool,
    },
    Subtle {
        entries: Vec<WhatsNewEntry>,
        since_version: Option<String>,
        preview: bool,
    },
}

/// Maps a shared [`WhatsNewSettingsTarget`] onto Mobile's [`SettingsPage`].
pub const fn map_mobile_settings_target(target: WhatsNewSettingsTarget) -> SettingsPage {
    match target {
        WhatsNewSettingsTarget::General => SettingsPage::Root,
        WhatsNewSettingsTarget::Appearance | WhatsNewSettingsTarget::Layout => {
            SettingsPage::Appearance
        }
        WhatsNewSettingsTarget::Workbench => SettingsPage::Device,
        WhatsNewSettingsTarget::Session | WhatsNewSettingsTarget::Speech => {
            SettingsPage::Conversation
        }
        WhatsNewSettingsTarget::Notifications => SettingsPage::Notifications,
        WhatsNewSettingsTarget::About => SettingsPage::About,
    }
}

/// Pure launch-time evaluation helper shared by boot wiring and unit tests.
pub fn evaluate_mobile_launch(
    current_version: &str,
    show_after_update: bool,
    is_fresh_install: bool,
    last_seen_version: Option<&str>,
    dismissed_tip_ids: &BTreeSet<String>,
    force_preview: Option<WhatsNewPreviewMode>,
) -> LaunchWhatsNewDecision {
    if let Some(mode) = force_preview {
        return build_preview_decision(
            bundled_entries(),
            WhatsNewSurface::Mobile,
            current_version,
            mode,
        );
    }
    let active_features = BTreeSet::new();
    let input = LaunchWhatsNewInput {
        surface: WhatsNewSurface::Mobile,
        current_version,
        build_kind: ReleaseBuildKind::from_version_str(current_version),
        show_after_update,
        is_fresh_install,
        last_seen_version,
        dismissed_tip_ids,
        active_features: &active_features,
    };
    evaluate_bundled_launch_whats_new(&input)
}

/// Stateful controller bridging `vibex_ui::whats_new` to Mobile's `nsh` UI.
#[derive(Clone)]
pub struct WhatsNewController {
    sheet_open: Signal<bool>,
    entries: Signal<Vec<WhatsNewEntry>>,
    since_version: Signal<Option<String>>,
    subtle_visible: Signal<bool>,
    subtle_version: Signal<Option<SharedString>>,
    subtle_entries: Rc<RefCell<Vec<WhatsNewEntry>>>,
    subtle_since: Rc<RefCell<Option<String>>>,
    connected_host_version: Signal<Option<SharedString>>,
    pending: Rc<RefCell<Option<PendingLaunchPresentation>>>,
    preview_or_manual: Rc<Cell<bool>>,
    subtle_preview: Rc<Cell<bool>>,
    settle_generation: Rc<Cell<u64>>,
}

impl WhatsNewController {
    pub fn new() -> Self {
        Self {
            sheet_open: signal(false),
            entries: signal(Vec::new()),
            since_version: signal(None),
            subtle_visible: signal(false),
            subtle_version: signal(None),
            subtle_entries: Rc::new(RefCell::new(Vec::new())),
            subtle_since: Rc::new(RefCell::new(None)),
            connected_host_version: signal(None),
            pending: Rc::new(RefCell::new(None)),
            preview_or_manual: Rc::new(Cell::new(false)),
            subtle_preview: Rc::new(Cell::new(false)),
            settle_generation: Rc::new(Cell::new(0)),
        }
    }

    pub fn is_sheet_open(&self) -> bool {
        self.sheet_open.get_untracked()
    }

    pub fn sheet_open(&self) -> Signal<bool> {
        self.sheet_open
    }

    /// Evaluates whether this launch should display a What's New sheet or
    /// subtle banner once the paired workspace settles.
    pub fn evaluate_on_boot(&self, settings: &SettingsState, has_saved_hosts: bool) {
        let current_version = env!("CARGO_PKG_VERSION");
        let force_preview = std::env::var(FORCE_WHATS_NEW_ENV)
            .ok()
            .and_then(|raw| WhatsNewPreviewMode::parse_env(&raw));
        let is_preview = force_preview.is_some();
        let is_fresh_install = !settings.had_persisted_state_before_boot() && !has_saved_hosts;
        let dismissed = settings.dismissed_whats_new_tips_set();
        let seen = settings.whats_new_seen_version.get_untracked();

        let decision = evaluate_mobile_launch(
            current_version,
            settings.show_whats_new_after_update.get_untracked(),
            is_fresh_install,
            seen.as_deref(),
            &dismissed,
            force_preview,
        );

        match decision {
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: Some(version),
            } if !is_preview => {
                settings.acknowledge_whats_new(&version);
            }
            LaunchWhatsNewDecision::Silent { .. } => {}
            LaunchWhatsNewDecision::ShowSubtle {
                entries,
                since_version,
            } => {
                *self.pending.borrow_mut() = Some(PendingLaunchPresentation::Subtle {
                    entries,
                    since_version,
                    preview: is_preview,
                });
            }
            LaunchWhatsNewDecision::ShowModal {
                entries,
                since_version,
            } => {
                *self.pending.borrow_mut() = Some(PendingLaunchPresentation::Modal {
                    entries,
                    since_version,
                    preview: is_preview,
                });
            }
        }
    }

    /// Watches connection, switcher, and Settings state so pending launch
    /// notices appear only after the paired workspace is online and settled
    /// (never over Pairing, Connecting, Offline, Switcher, or Settings).
    pub fn install_presentation_effect(
        &self,
        services: Signal<Option<Rc<SessionService>>>,
        pairing: PairingService,
        settings_open: Signal<bool>,
    ) {
        let controller = self.clone();
        let switcher = pairing.switcher();
        effect(move || {
            let active_service = services.get();
            let connection_state = active_service
                .as_ref()
                .map(|service| service.connection().get());
            let in_settings = settings_open.get();
            let in_switcher = switcher.get();
            controller.sync_host_version(active_service.as_deref());

            let generation = controller.settle_generation.get().wrapping_add(1);
            controller.settle_generation.set(generation);

            if !can_present_launch_notice(
                connection_state,
                in_settings,
                in_switcher,
                pairing.overlay_open(),
            ) {
                return;
            }
            if controller.pending.borrow().is_none() {
                return;
            }
            let controller_for_timer = controller.clone();
            let pairing_for_timer = pairing.clone();
            spawn(async move {
                nsh_core::element::timer(SETTLE_DELAY).await;
                if controller_for_timer.settle_generation.get() != generation {
                    return;
                }
                let Some(service) = services.get_untracked() else {
                    return;
                };
                if !can_present_launch_notice(
                    Some(service.connection().get_untracked()),
                    settings_open.get_untracked(),
                    switcher.get_untracked(),
                    pairing_for_timer.overlay_open(),
                ) {
                    return;
                }
                controller_for_timer.sync_host_version(Some(&service));
                controller_for_timer.present_pending();
            });
        });
    }

    fn sync_host_version(&self, service: Option<&SessionService>) {
        let next = service
            .and_then(SessionService::host_server_version)
            .map(SharedString::from);
        if self.connected_host_version.get_untracked() != next {
            self.connected_host_version.set(next);
        }
    }

    fn present_pending(&self) {
        let Some(pending) = self.pending.borrow_mut().take() else {
            return;
        };
        match pending {
            PendingLaunchPresentation::Modal {
                entries,
                since_version,
                preview,
            } => {
                self.subtle_visible.set(false);
                self.preview_or_manual.set(preview);
                self.entries.set(entries);
                self.since_version.set(since_version);
                self.sheet_open.set(true);
            }
            PendingLaunchPresentation::Subtle {
                entries,
                since_version,
                preview,
            } => {
                let version = entries
                    .first()
                    .map(|entry| SharedString::from(entry.version.clone()));
                *self.subtle_entries.borrow_mut() = entries;
                *self.subtle_since.borrow_mut() = since_version;
                self.subtle_preview.set(preview);
                self.subtle_version.set(version);
                self.subtle_visible.set(true);
            }
        }
    }

    /// Manually opens the in-app What's New sheet from Settings -> About
    /// without mutating the stored read watermark.
    pub fn open_manual(&self, services: Signal<Option<Rc<SessionService>>>) {
        let mut entries = bundled_entries_up_to(WhatsNewSurface::Mobile, env!("CARGO_PKG_VERSION"));
        if entries.is_empty() {
            entries = bundled_entries()
                .iter()
                .filter_map(|entry| entry.filter_for_surface(WhatsNewSurface::Mobile))
                .collect();
        }
        if entries.is_empty() {
            launch_external_url(vibex_mobile_ui::update::releases_page().to_string());
            return;
        }
        let active_service = services.get_untracked();
        self.sync_host_version(active_service.as_deref());
        self.subtle_visible.set(false);
        self.preview_or_manual.set(true);
        self.entries.set(entries);
        self.since_version.set(None);
        self.sheet_open.set(true);
    }

    /// Promotes the subtle patch banner into the full bottom sheet.
    pub fn open_from_subtle(&self, services: Signal<Option<Rc<SessionService>>>) {
        let entries = std::mem::take(&mut *self.subtle_entries.borrow_mut());
        let since_version = self.subtle_since.borrow_mut().take();
        self.subtle_visible.set(false);
        if entries.is_empty() {
            return;
        }
        let active_service = services.get_untracked();
        self.sync_host_version(active_service.as_deref());
        self.preview_or_manual.set(self.subtle_preview.get());
        self.entries.set(entries);
        self.since_version.set(since_version);
        self.sheet_open.set(true);
    }

    /// Dismisses the subtle banner and acknowledges the current version.
    pub fn dismiss_subtle(&self, settings: &SettingsState) {
        self.subtle_visible.set(false);
        self.subtle_entries.borrow_mut().clear();
        self.subtle_since.borrow_mut().take();
        if !self.subtle_preview.get() {
            settings.acknowledge_whats_new(env!("CARGO_PKG_VERSION"));
        }
    }

    /// Dismisses the bottom sheet and acknowledges the current version unless
    /// opened manually or in preview mode.
    pub fn dismiss_sheet(&self, settings: &SettingsState) {
        if !self.sheet_open.get_untracked() {
            return;
        }
        self.sheet_open.set(false);
        if !self.preview_or_manual.get() {
            settings.acknowledge_whats_new(env!("CARGO_PKG_VERSION"));
        }
    }

    /// Builds the [`WhatsNewSheetHost`] wired to Mobile navigation and Settings.
    pub fn sheet_host(
        &self,
        settings: &SettingsState,
        pairing: &PairingService,
        settings_open: Signal<bool>,
        settings_page: Signal<SettingsPage>,
    ) -> WhatsNewSheetHost {
        let controller_close = self.clone();
        let settings_close = settings.clone();
        let controller_action = self.clone();
        let settings_action = settings.clone();
        let pairing_action = pairing.clone();
        let controller_notes = self.clone();
        let settings_notes = settings.clone();

        WhatsNewSheetHost {
            open: self.sheet_open,
            entries: self.entries,
            since_version: self.since_version,
            connected_host_version: self.connected_host_version,
            on_close: Rc::new(move || controller_close.dismiss_sheet(&settings_close)),
            on_action: Rc::new(move |action| {
                controller_action.dismiss_sheet(&settings_action);
                match action {
                    WhatsNewActionKind::OpenSettingsSection { section } => {
                        settings_page.set(map_mobile_settings_target(section));
                        settings_open.set(true);
                    }
                    WhatsNewActionKind::OpenPairing => {
                        pairing_action.open_switcher();
                    }
                    WhatsNewActionKind::OpenReleaseNotes => {
                        settings_page.set(SettingsPage::About);
                        settings_open.set(true);
                    }
                    WhatsNewActionKind::OpenBotLink | WhatsNewActionKind::OpenPlugins => {}
                }
            }),
            on_open_full_notes: Rc::new(move |version| {
                controller_notes.dismiss_sheet(&settings_notes);
                let url = release_notes_url(version, ReleaseBuildKind::from_version_str(version));
                launch_external_url(url);
            }),
        }
    }

    /// Builds the [`WhatsNewSubtleBannerHost`] for patch releases.
    pub fn subtle_banner_host(
        &self,
        settings: &SettingsState,
        services: Signal<Option<Rc<SessionService>>>,
    ) -> WhatsNewSubtleBannerHost {
        let controller_open = self.clone();
        let controller_dismiss = self.clone();
        let settings_dismiss = settings.clone();
        WhatsNewSubtleBannerHost {
            visible: self.subtle_visible,
            version: self.subtle_version,
            on_open: Rc::new(move || controller_open.open_from_subtle(services)),
            on_dismiss: Rc::new(move || controller_dismiss.dismiss_subtle(&settings_dismiss)),
        }
    }
}

fn can_present_launch_notice(
    connection_state: Option<ConnectionState>,
    settings_open: bool,
    switcher_open: bool,
    pairing_overlay_open: bool,
) -> bool {
    connection_state == Some(ConnectionState::Online)
        && !settings_open
        && !switcher_open
        && !pairing_overlay_open
}

fn launch_external_url(url: String) {
    Owner::detached().run(move || {
        drop(spawn(async move {
            let _ = nsh_core::element::open_url(&url).await;
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_fresh_install_stays_silent_and_stamps_watermark() {
        let empty = BTreeSet::new();
        let decision = evaluate_mobile_launch("0.2.1", true, true, None, &empty, None);
        assert_eq!(
            decision,
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: Some("0.2.1".to_string()),
            }
        );
    }

    #[test]
    fn mobile_legacy_upgrade_surfaces_only_mobile_items() {
        let empty = BTreeSet::new();
        let decision = evaluate_mobile_launch("0.2.1", true, false, None, &empty, None);
        match decision {
            LaunchWhatsNewDecision::ShowModal {
                entries,
                since_version,
            } => {
                assert_eq!(since_version, None);
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].version, "0.2.1");
                assert!(
                    entries[0]
                        .items
                        .iter()
                        .all(|item| item.applies_to(WhatsNewSurface::Mobile))
                );
                assert!(
                    entries[0]
                        .items
                        .iter()
                        .any(|item| item.id == "mobile-tablet-and-voice")
                );
                assert!(
                    entries[0]
                        .items
                        .iter()
                        .all(|item| item.id != "sidebar-frosted-glass")
                );
            }
            other => panic!("expected ShowModal for mobile upgrade, got {other:?}"),
        }
    }

    #[test]
    fn mobile_settings_target_mapping_is_complete() {
        assert_eq!(
            map_mobile_settings_target(WhatsNewSettingsTarget::General),
            SettingsPage::Root
        );
        assert_eq!(
            map_mobile_settings_target(WhatsNewSettingsTarget::Appearance),
            SettingsPage::Appearance
        );
        assert_eq!(
            map_mobile_settings_target(WhatsNewSettingsTarget::Layout),
            SettingsPage::Appearance
        );
        assert_eq!(
            map_mobile_settings_target(WhatsNewSettingsTarget::Workbench),
            SettingsPage::Device
        );
        assert_eq!(
            map_mobile_settings_target(WhatsNewSettingsTarget::Session),
            SettingsPage::Conversation
        );
        assert_eq!(
            map_mobile_settings_target(WhatsNewSettingsTarget::Speech),
            SettingsPage::Conversation
        );
        assert_eq!(
            map_mobile_settings_target(WhatsNewSettingsTarget::Notifications),
            SettingsPage::Notifications
        );
        assert_eq!(
            map_mobile_settings_target(WhatsNewSettingsTarget::About),
            SettingsPage::About
        );
    }

    #[test]
    fn launch_presentation_waits_for_online_workspace_without_overlays() {
        assert!(!can_present_launch_notice(None, false, false, false));
        assert!(!can_present_launch_notice(
            Some(ConnectionState::Connecting),
            false,
            false,
            false
        ));
        assert!(!can_present_launch_notice(
            Some(ConnectionState::Offline),
            false,
            false,
            false
        ));
        assert!(!can_present_launch_notice(
            Some(ConnectionState::Online),
            true,
            false,
            false
        ));
        assert!(!can_present_launch_notice(
            Some(ConnectionState::Online),
            false,
            true,
            false
        ));
        assert!(!can_present_launch_notice(
            Some(ConnectionState::Online),
            false,
            false,
            true
        ));
        assert!(can_present_launch_notice(
            Some(ConnectionState::Online),
            false,
            false,
            false
        ));
    }
}
