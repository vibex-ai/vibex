//! Desktop workbench lifecycle, NSH modal host synchronization, overlay
//! arbitration, watermark persistence, and typed CTA routing for post-update
//! What's New notifications.

use super::*;
use crate::nsh_host::{NshSurfaceHost, current_nsh_appearance, current_nsh_locale, mount_nsh_view};
use crate::whats_new_dialog::{
    WhatsNewModalSession, WhatsNewSubtleSession, build_whats_new_modal_palette,
    can_auto_present_whats_new, compute_modal_bounds, configured_preview_mode, map_settings_target,
};
use crate::whats_new_nsh::{
    WhatsNewNshBridge, WhatsNewNshCommand, WhatsNewNshRoot, WhatsNewNshSnapshot,
};
use vibex_ui::{
    LaunchWhatsNewDecision, LaunchWhatsNewInput, ReleaseBuildKind, WhatsNewActionKind,
    WhatsNewPreviewMode, WhatsNewSurface, advance_seen_version, build_preview_decision,
    bundled_entries, bundled_entries_up_to, evaluate_bundled_launch_whats_new, release_notes_url,
};

impl VibexWorkbench {
    /// Builds the current immutable NSH snapshot for the open What's New modal.
    pub(crate) fn build_whats_new_nsh_snapshot(
        &self,
        revision: u64,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<WhatsNewNshSnapshot> {
        let session = self.whats_new.modal.as_ref()?;
        let (dialog_width_px, max_body_height_px, lightbox_max_width_px, lightbox_max_height_px) =
            compute_modal_bounds(window.viewport_size());
        Some(WhatsNewNshSnapshot {
            revision,
            locale: current_nsh_locale(),
            palette: build_whats_new_modal_palette(cx),
            appearance: current_nsh_appearance(self.ui_state.appearance.reduced_motion, cx),
            entries: session.entries.clone(),
            since_version: session.since_version.clone(),
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            dialog_width_px,
            max_body_height_px,
            lightbox_max_width_px,
            lightbox_max_height_px,
        })
    }

    /// Lazily mounts or dirty-syncs the NSH host backing the centered What's New
    /// modal dialog.
    pub(crate) fn ensure_whats_new_nsh_host(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.whats_new.is_modal_open() {
            self.whats_new.stop_nsh_host(cx);
            return;
        }

        let reduced_motion = self.ui_state.appearance.reduced_motion;
        if let Some(host) = self.whats_new.nsh_host.as_ref()
            && host.env.needs_host_reset(window, cx)
        {
            self.whats_new.stop_nsh_host(cx);
        }

        if self.whats_new.nsh_host.is_none() {
            let Some(initial) = self.build_whats_new_nsh_snapshot(1, window, cx) else {
                return;
            };
            let initial = Arc::new(initial);
            let (bridge, mut cmd_rx) = WhatsNewNshBridge::new(Arc::clone(&initial));
            bridge.set_reduced_motion(reduced_motion);
            let (view, env) = mount_nsh_view::<WhatsNewNshRoot, _, _>(
                "ai.vibex.whats_new",
                bridge.clone(),
                reduced_motion,
                false,
                window,
                cx,
            );
            let window_handle = window.window_handle();
            let command_task = cx.spawn(async move |entity, cx| {
                use futures_util::StreamExt as _;
                while let Some(cmd) = cmd_rx.next().await {
                    let updated = window_handle.update(cx, |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            this.handle_whats_new_nsh_command(cmd, window, cx);
                        })
                    });
                    if updated.is_err() || matches!(updated, Ok(Err(_))) {
                        if entity.upgrade().is_none() {
                            break;
                        }
                        tracing::warn!(
                            ?updated,
                            "whats-new NSH command failed to dispatch onto its bound window"
                        );
                    }
                }
            });
            view.read(cx).focus_handle(cx).focus(window, cx);
            self.whats_new.nsh_host = Some(NshSurfaceHost {
                view,
                bridge,
                env,
                last_snapshot: initial,
                _command_task: command_task,
            });
            return;
        }

        let Some(mut host) = self.whats_new.nsh_host.take() else {
            return;
        };
        let env_changed = host.sync_env(reduced_motion, cx);
        if let Some(mut next) =
            self.build_whats_new_nsh_snapshot(host.last_snapshot.revision, window, cx)
            && (env_changed || next != *host.last_snapshot)
        {
            next.revision = host.env.next_revision();
            host.push_if_changed(Arc::new(next), true);
        }
        self.whats_new.nsh_host = Some(host);
    }

    pub(crate) fn handle_whats_new_nsh_command(
        &mut self,
        cmd: WhatsNewNshCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.whats_new.is_modal_open() {
            return;
        }
        match cmd {
            WhatsNewNshCommand::Dismiss => {
                self.dismiss_whats_new_modal(window, cx);
            }
            WhatsNewNshCommand::TriggerAction(action) => {
                self.trigger_whats_new_action(action, window, cx);
            }
            WhatsNewNshCommand::OpenFullReleaseNotes(version) => {
                self.open_whats_new_full_release_notes(&version, window, cx);
            }
            WhatsNewNshCommand::OpenUrl(url) => {
                let trimmed = url.trim();
                if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                    cx.open_url(trimmed);
                }
            }
        }
    }

    /// Records `version` monotonically as the user's seen What's New watermark.
    pub(crate) fn stamp_whats_new_seen(&mut self, version: &str) {
        let next = advance_seen_version(
            self.ui_state.whats_new.last_seen_version.as_deref(),
            version,
        );
        if self.ui_state.whats_new.last_seen_version.as_deref() != Some(next.as_str()) {
            self.ui_state.whats_new.last_seen_version = Some(next);
            self.queue_ui_state();
        }
    }

    /// Evaluates What's New once after startup settles, obeying overlay
    /// priority: StartupLoading > RuntimeFailure/Lock > SafeMode > Onboarding > Settings > What's New.
    pub(crate) fn evaluate_whats_new_on_launch(&mut self, cx: &mut Context<Self>) {
        if self.whats_new.launch_evaluated {
            return;
        }
        let current_version = env!("CARGO_PKG_VERSION");

        if let Some(preview_mode) = configured_preview_mode() {
            if self.startup_loading || self.onboarding.open {
                return;
            }
            self.whats_new.launch_evaluated = true;
            self.apply_whats_new_preview(preview_mode, cx);
            return;
        }

        let runtime_ready = matches!(self.runtime_status, RuntimeStatus::Ready);
        if self.startup_loading || !runtime_ready {
            return;
        }
        if crate::is_safe_mode() {
            self.whats_new.launch_evaluated = true;
            return;
        }
        if self.onboarding.open {
            // First-run onboarding owns startup; its completion/dismissal
            // silently stamps the watermark so fresh installs never see a changelog.
            return;
        }
        if !can_auto_present_whats_new(
            self.startup_loading,
            runtime_ready,
            crate::is_safe_mode(),
            self.onboarding.open,
            self.settings_open || self.open_settings_on_start,
        ) {
            self.whats_new.launch_evaluated = true;
            return;
        }

        let active_features = BTreeSet::new();
        let is_fresh_install = !self.whats_new.ui_state_existed_on_disk
            || self.ui_state.onboarding.should_show_on_launch();
        let input = LaunchWhatsNewInput {
            surface: WhatsNewSurface::Desktop,
            current_version,
            build_kind: ReleaseBuildKind::from_version_str(current_version),
            show_after_update: self.ui_state.whats_new.show_after_update,
            is_fresh_install,
            last_seen_version: self.ui_state.whats_new.last_seen_version.as_deref(),
            dismissed_tip_ids: &self.ui_state.whats_new.dismissed_tip_ids,
            active_features: &active_features,
        };

        self.whats_new.launch_evaluated = true;
        match evaluate_bundled_launch_whats_new(&input) {
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: Some(version),
            } => {
                self.stamp_whats_new_seen(&version);
            }
            LaunchWhatsNewDecision::Silent {
                silent_mark_seen: None,
            } => {}
            LaunchWhatsNewDecision::ShowSubtle {
                entries,
                since_version,
            } => {
                self.whats_new.subtle = Some(WhatsNewSubtleSession {
                    entries,
                    since_version,
                    preview: false,
                });
                cx.notify();
            }
            LaunchWhatsNewDecision::ShowModal {
                entries,
                since_version,
            } => {
                self.whats_new.stop_nsh_host(cx);
                self.whats_new.modal = Some(WhatsNewModalSession {
                    entries,
                    since_version,
                    preview_or_manual: false,
                });
                cx.notify();
            }
        }
    }

    /// Opens a preview session (used by `VIBEX_FORCE_WHATS_NEW` and `VIBEX_UI_DRIVER`)
    /// without mutating the persisted watermark.
    pub(crate) fn apply_whats_new_preview(
        &mut self,
        mode: WhatsNewPreviewMode,
        cx: &mut Context<Self>,
    ) {
        let decision = build_preview_decision(
            bundled_entries(),
            WhatsNewSurface::Desktop,
            env!("CARGO_PKG_VERSION"),
            mode,
        );
        match decision {
            LaunchWhatsNewDecision::ShowModal {
                entries,
                since_version,
            } => {
                self.whats_new.subtle = None;
                self.whats_new.stop_nsh_host(cx);
                self.whats_new.modal = Some(WhatsNewModalSession {
                    entries,
                    since_version,
                    preview_or_manual: true,
                });
            }
            LaunchWhatsNewDecision::ShowSubtle {
                entries,
                since_version,
            } => {
                self.whats_new.modal = None;
                self.whats_new.stop_nsh_host(cx);
                self.whats_new.subtle = Some(WhatsNewSubtleSession {
                    entries,
                    since_version,
                    preview: true,
                });
            }
            LaunchWhatsNewDecision::Silent { .. } => {
                self.whats_new.modal = None;
                self.whats_new.stop_nsh_host(cx);
                self.whats_new.subtle = None;
            }
        }
        cx.notify();
    }

    /// Manually opens What's New from Settings -> About without mutating the watermark.
    pub(crate) fn open_whats_new_manual(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut entries =
            bundled_entries_up_to(WhatsNewSurface::Desktop, env!("CARGO_PKG_VERSION"));
        if entries.is_empty() {
            entries = bundled_entries()
                .iter()
                .filter_map(|entry| entry.filter_for_surface(WhatsNewSurface::Desktop))
                .collect();
        }
        if entries.is_empty() {
            return;
        }
        self.whats_new.subtle = None;
        self.whats_new.stop_nsh_host(cx);
        self.whats_new.modal = Some(WhatsNewModalSession {
            entries,
            since_version: None,
            preview_or_manual: true,
        });
        self.ensure_whats_new_nsh_host(window, cx);
        cx.notify();
    }

    /// Promotes the floating subtle sidebar card into the centered NSH dialog.
    pub(crate) fn open_whats_new_from_subtle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(subtle) = self.whats_new.subtle.take() else {
            return;
        };
        self.whats_new.stop_nsh_host(cx);
        self.whats_new.modal = Some(WhatsNewModalSession {
            entries: subtle.entries,
            since_version: subtle.since_version,
            preview_or_manual: subtle.preview,
        });
        self.ensure_whats_new_nsh_host(window, cx);
        cx.notify();
    }

    /// Dismisses the floating subtle sidebar card and acknowledges the version.
    pub(crate) fn dismiss_whats_new_subtle(&mut self, cx: &mut Context<Self>) {
        if let Some(subtle) = self.whats_new.subtle.take()
            && !subtle.preview
        {
            self.stamp_whats_new_seen(env!("CARGO_PKG_VERSION"));
        }
        cx.notify();
    }

    /// Dismisses the What's New NSH modal, stops its NSH host, advances watermark
    /// if non-preview, and restores focus to the workbench.
    pub(crate) fn dismiss_whats_new_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.whats_new.modal.take()
            && !session.preview_or_manual
        {
            self.stamp_whats_new_seen(env!("CARGO_PKG_VERSION"));
        }
        self.whats_new.stop_nsh_host(cx);
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Closes any active What's New preview/surface for UI driver teardown.
    pub(crate) fn close_whats_new_for_driver(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let had_modal = self.whats_new.modal.take().is_some();
        self.whats_new.stop_nsh_host(cx);
        self.whats_new.subtle = None;
        if had_modal {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    /// Executes an in-app CTA from a What's New item after acknowledging the dialog.
    pub(crate) fn trigger_whats_new_action(
        &mut self,
        action: WhatsNewActionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_whats_new_modal(window, cx);
        match action {
            WhatsNewActionKind::OpenSettingsSection { section } => {
                self.open_settings_section(map_settings_target(section), window, cx);
            }
            WhatsNewActionKind::OpenPlugins => {
                self.open_management(cx);
                self.management_view.update(cx, |management, cx| {
                    management.select_section(
                        vibex_desktop_model::ManagementSection::Plugins,
                        false,
                        cx,
                    );
                });
            }
            WhatsNewActionKind::OpenBotLink => {
                if !self.ui_state.bot_sidebar.enabled {
                    self.ui_state.bot_sidebar.enabled = true;
                    self.queue_ui_state();
                }
                self.enter_bot_mode(cx);
            }
            WhatsNewActionKind::OpenPairing => {
                self.open_pairing(window, cx);
            }
            WhatsNewActionKind::OpenReleaseNotes => {
                self.open_settings_section(SettingsSection::About, window, cx);
            }
        }
    }

    /// Opens the full release notes from the modal footer (in-app About notes
    /// when loaded, otherwise the official GitHub release page).
    pub(crate) fn open_whats_new_full_release_notes(
        &mut self,
        version: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_whats_new_modal(window, cx);
        if self.update_snapshot.current_notes.is_some() {
            self.open_settings_section(SettingsSection::About, window, cx);
        } else {
            let url = release_notes_url(version, ReleaseBuildKind::from_version_str(version));
            cx.open_url(&url);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;
    use vibex_ui::WhatsNewPresentation;

    fn expected_desktop_launch_presentation(version: &str) -> WhatsNewPresentation {
        bundled_entries()
            .iter()
            .find(|entry| entry.version == version)
            .and_then(|entry| entry.filter_for_surface(WhatsNewSurface::Desktop))
            .map(|entry| entry.effective_presentation())
            .unwrap_or(WhatsNewPresentation::Silent)
    }

    #[gpui::test]
    fn whats_new_launch_shows_for_legacy_upgrade_and_advances_watermark_on_dismiss(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        cx.update(gpui_component::init);
        let (workbench, cx) = cx.add_window_view(|window, cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.onboarding.mark_completed(1_000);
            ui_state.whats_new.last_seen_version = None;
            VibexWorkbench::with_initial_state_and_disk_flag(None, ui_state, None, true, window, cx)
        });
        cx.run_until_parked();

        workbench.update(cx, |this, cx| {
            this.startup_loading = false;
            this.runtime_status = RuntimeStatus::Ready;
            this.evaluate_whats_new_on_launch(cx);
        });

        let expected_version = env!("CARGO_PKG_VERSION");
        let expected_presentation = expected_desktop_launch_presentation(expected_version);
        let is_modal = workbench.read_with(cx, |this, _| this.whats_new.is_modal_open());
        let is_subtle = workbench.read_with(cx, |this, _| this.whats_new.is_subtle_visible());
        let seen_before_dismiss = workbench.read_with(cx, |this, _| {
            this.ui_state.whats_new.last_seen_version.clone()
        });
        match expected_presentation {
            WhatsNewPresentation::Modal => {
                assert!(
                    is_modal && !is_subtle,
                    "existing user upgrading to {expected_version} should see modal"
                );
            }
            WhatsNewPresentation::Subtle => {
                assert!(
                    is_subtle && !is_modal,
                    "existing user upgrading to {expected_version} should see subtle notice"
                );
            }
            WhatsNewPresentation::Silent => {
                panic!("bundled Desktop catalog entry for {expected_version} should not be silent");
            }
        }
        assert_eq!(
            seen_before_dismiss, None,
            "watermark must not advance until explicit dismiss"
        );

        if expected_presentation == WhatsNewPresentation::Subtle {
            workbench.update_in(cx, |this, window, cx| {
                this.open_whats_new_from_subtle(window, cx);
            });
            assert!(workbench.read_with(cx, |this, _| this.whats_new.is_modal_open()));
            assert!(!workbench.read_with(cx, |this, _| this.whats_new.is_subtle_visible()));
            assert_eq!(
                workbench.read_with(cx, |this, _| this
                    .ui_state
                    .whats_new
                    .last_seen_version
                    .clone()),
                None,
                "promoting subtle notice to modal must not advance watermark before dismiss"
            );
        }

        workbench.update_in(cx, |this, window, cx| {
            this.handle_whats_new_nsh_command(WhatsNewNshCommand::Dismiss, window, cx);
        });
        assert!(!workbench.read_with(cx, |this, _| this.whats_new.is_modal_open()));
        assert!(!workbench.read_with(cx, |this, _| this.whats_new.is_subtle_visible()));
        assert!(workbench.read_with(cx, |this, _| this.whats_new.nsh_host.is_none()));
        assert_eq!(
            workbench.read_with(cx, |this, _| this
                .ui_state
                .whats_new
                .last_seen_version
                .clone()),
            Some(expected_version.to_string())
        );
    }

    #[gpui::test]
    fn fresh_install_stays_silent_and_stamps_watermark_when_onboarding_finishes(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let (workbench, cx) = cx.add_window_view(|window, cx| {
            let ui_state = DesktopUiStateV1::default();
            VibexWorkbench::with_initial_state_and_disk_flag(
                None, ui_state, None, false, window, cx,
            )
        });
        cx.run_until_parked();

        workbench.update(cx, |this, cx| {
            this.startup_loading = false;
            this.runtime_status = RuntimeStatus::Ready;
            this.onboarding.open = true;
            this.evaluate_whats_new_on_launch(cx);
        });
        assert!(!workbench.read_with(cx, |this, _| this.whats_new.is_modal_open()));

        workbench.update_in(cx, |this, window, cx| {
            this.dismiss_onboarding(window, cx);
        });
        assert!(!workbench.read_with(cx, |this, _| this.whats_new.is_modal_open()));
        assert_eq!(
            workbench.read_with(cx, |this, _| this
                .ui_state
                .whats_new
                .last_seen_version
                .clone()),
            Some(env!("CARGO_PKG_VERSION").to_string())
        );
    }

    #[gpui::test]
    fn manual_and_preview_sessions_do_not_mutate_persisted_watermark(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(gpui_component::init);
        let (workbench, cx) = cx.add_window_view(|window, cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.onboarding.mark_completed(1_000);
            ui_state.whats_new.last_seen_version = Some("0.1.9".to_string());
            VibexWorkbench::with_initial_state_and_disk_flag(None, ui_state, None, true, window, cx)
        });
        cx.run_until_parked();

        workbench.update(cx, |this, cx| {
            this.apply_whats_new_preview(WhatsNewPreviewMode::Subtle, cx);
        });
        assert!(workbench.read_with(cx, |this, _| this.whats_new.is_subtle_visible()));

        workbench.update_in(cx, |this, window, cx| {
            this.open_whats_new_from_subtle(window, cx);
        });
        assert!(workbench.read_with(cx, |this, _| this.whats_new.is_modal_open()));
        assert!(workbench.read_with(cx, |this, _| this.whats_new.nsh_host.is_some()));
        assert!(!workbench.read_with(cx, |this, _| this.whats_new.is_subtle_visible()));

        workbench.update_in(cx, |this, window, cx| {
            this.dismiss_whats_new_modal(window, cx);
        });
        assert!(workbench.read_with(cx, |this, _| this.whats_new.nsh_host.is_none()));
        assert_eq!(
            workbench.read_with(cx, |this, _| this
                .ui_state
                .whats_new
                .last_seen_version
                .clone()),
            Some("0.1.9".to_string()),
            "preview dismissal must leave watermark untouched"
        );
    }

    #[gpui::test]
    fn cta_routing_acknowledges_and_navigates_to_plugins(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(gpui_component::init);
        let (workbench, cx) = cx.add_window_view(|window, cx| {
            let mut ui_state = DesktopUiStateV1::default();
            ui_state.onboarding.mark_completed(1_000);
            VibexWorkbench::with_initial_state_and_disk_flag(None, ui_state, None, true, window, cx)
        });
        cx.run_until_parked();

        workbench.update(cx, |this, cx| {
            this.startup_loading = false;
            this.runtime_status = RuntimeStatus::Ready;
            this.evaluate_whats_new_on_launch(cx);
        });
        match expected_desktop_launch_presentation(env!("CARGO_PKG_VERSION")) {
            WhatsNewPresentation::Modal => {
                assert!(workbench.read_with(cx, |this, _| this.whats_new.is_modal_open()));
            }
            WhatsNewPresentation::Subtle => {
                assert!(workbench.read_with(cx, |this, _| this.whats_new.is_subtle_visible()));
                workbench.update_in(cx, |this, window, cx| {
                    this.open_whats_new_from_subtle(window, cx);
                });
                assert!(workbench.read_with(cx, |this, _| this.whats_new.is_modal_open()));
            }
            WhatsNewPresentation::Silent => {
                panic!("bundled Desktop catalog entry should not be silent");
            }
        }

        workbench.update_in(cx, |this, window, cx| {
            this.handle_whats_new_nsh_command(
                WhatsNewNshCommand::TriggerAction(WhatsNewActionKind::OpenPlugins),
                window,
                cx,
            );
        });
        assert!(!workbench.read_with(cx, |this, _| this.whats_new.is_modal_open()));
        assert_eq!(
            workbench.read_with(cx, |this, _| this.ui_state.workbench.active_tab.clone()),
            "management"
        );
        assert_eq!(
            workbench.read_with(cx, |this, _| this
                .ui_state
                .whats_new
                .last_seen_version
                .clone()),
            Some(env!("CARGO_PKG_VERSION").to_string())
        );
    }
}
