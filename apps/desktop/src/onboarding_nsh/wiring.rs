//! GPUI workbench host adapter, snapshot projection, command dispatch, and
//! lifecycle integration for [`super::OnboardingNshRoot`].

use std::path::Path;
use std::sync::Arc;

use gpui::{AnyElement, Context, Focusable as _, IntoElement, Window, div, prelude::*, px};
use gpui_component::ActiveTheme as _;
use vibex_core::{AgentId, AgentManagedInstallStage, LocalHistoryImportStatus, agent_install_url};
use vibex_desktop_model::NewSessionLocation;
use vibex_nsh_ui::{NshLocale, NshThemePalette};
use vibex_ui::{GpuiThemeMode, ThemeDefinition, resolve_selection, themes_for};

use super::{
    OnboardingAgentRowSnapshot, OnboardingHistoryFolderSnapshot, OnboardingHistorySnapshot,
    OnboardingLaunchTarget, OnboardingNshBridge, OnboardingNshCommand, OnboardingNshRoot,
    OnboardingNshSnapshot, OnboardingNshStep, OnboardingRenderer, OnboardingThemeSwatch,
    WelcomeShowcaseTab,
};
use crate::app::{TITLE_BAR_HEIGHT, VibexWorkbench};
use crate::nsh_host::{
    NshSurfaceHost, build_nsh_theme_palette, current_nsh_appearance, current_nsh_locale,
    hsla_to_theme_rgba, mount_nsh_view,
};
use crate::onboarding::{
    self, OnboardingHistoryScanState, OnboardingPostAction, agent_readiness_status,
    partition_onboarding_agents, selected_history_import_items,
};
use crate::theme;

const HISTORY_PREVIEW_FOLDER_LIMIT: usize = 3;

/// Resolves an opaque authored theme palette for onboarding so the full-window
/// takeover stays solid and crisp even when a wallpaper is active underneath.
pub fn build_onboarding_nsh_palette<T>(cx: &Context<T>) -> NshThemePalette {
    let mut p = build_nsh_theme_palette(cx);
    let is_dark = p.dark;
    let mode = if is_dark {
        GpuiThemeMode::Dark
    } else {
        GpuiThemeMode::Light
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

fn build_theme_swatch(def: &ThemeDefinition) -> OnboardingThemeSwatch {
    let solid = |name: &str| hsla_to_theme_rgba(theme::semantic_color_for(def, name).alpha(1.0));
    let raw = |name: &str| hsla_to_theme_rgba(theme::semantic_color_for(def, name));
    OnboardingThemeSwatch {
        id: def.id.to_string(),
        name: def.name.to_string(),
        background: solid("background"),
        sidebar: solid("sidebar"),
        sidebar_accent: solid("sidebar-accent"),
        sidebar_primary: solid("sidebar-primary"),
        card: solid("card"),
        composer_surface: solid("composer-surface"),
        muted: solid("muted"),
        border: raw("border"),
        primary: solid("primary"),
        primary_fg: solid("primary-foreground"),
        fg: solid("foreground"),
        muted_fg: solid("muted-foreground"),
    }
}

fn folder_display_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| path.to_string())
}

fn format_install_stage_label(stage: AgentManagedInstallStage, locale: NshLocale) -> String {
    match stage {
        AgentManagedInstallStage::ResolvingRelease => locale
            .tr("Resolving release", "正在解析版本信息", "正在解析版本資訊")
            .to_string(),
        AgentManagedInstallStage::DownloadingPackage => locale
            .tr(
                "Downloading package",
                "正在下载托管组件",
                "正在下載託管元件",
            )
            .to_string(),
        AgentManagedInstallStage::ExtractingAndVerifying => locale
            .tr(
                "Extracting & verifying",
                "正在解压并校验完整性",
                "正在解壓並驗證完整性",
            )
            .to_string(),
        AgentManagedInstallStage::ProbingRuntime => locale
            .tr("Verifying runtime", "正在校验运行时", "正在驗證執行環境")
            .to_string(),
    }
}

/// Mounts the full-window NSH onboarding overlay paired with GPUI's native
/// OS window chrome drag/control strip along the top `TITLE_BAR_HEIGHT` band.
pub fn render_onboarding_nsh_overlay(
    workbench: &mut VibexWorkbench,
    window: &mut Window,
    cx: &mut Context<VibexWorkbench>,
) -> AnyElement {
    workbench.ensure_onboarding_nsh_host(window, cx);
    let Some(nsh_view) = workbench
        .onboarding
        .nsh_host
        .as_ref()
        .map(|host| host.view.clone())
    else {
        return onboarding::render_onboarding_overlay(workbench, window, cx);
    };

    let chrome = onboarding::render_window_chrome_strip(window, cx);

    div()
        .id("vibex-onboarding-overlay")
        .absolute()
        .inset_0()
        .size_full()
        .occlude()
        .child(
            div()
                .absolute()
                .inset_0()
                .size_full()
                .child(nsh_view.cached(gpui::StyleRefinement::default().size_full())),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(TITLE_BAR_HEIGHT))
                .child(chrome),
        )
        .into_any_element()
}

impl VibexWorkbench {
    /// Dispatches the active onboarding overlay according to the chosen
    /// renderer (`Nsh` vs `Gpui`).
    pub(crate) fn render_active_onboarding_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.onboarding.renderer {
            OnboardingRenderer::Nsh => render_onboarding_nsh_overlay(self, window, cx),
            OnboardingRenderer::Gpui => {
                self.onboarding.stop_nsh_host(cx);
                onboarding::render_onboarding_overlay(self, window, cx)
            }
        }
    }

    /// Builds the current immutable NSH snapshot from desktop workbench state.
    pub(crate) fn build_onboarding_nsh_snapshot(
        &self,
        revision: u64,
        window: &Window,
        cx: &Context<Self>,
    ) -> OnboardingNshSnapshot {
        let locale = current_nsh_locale();
        let ui_state = self.ui_state();
        let appearance = &ui_state.appearance;
        let is_dark = cx.theme().is_dark();
        let active_mode = if is_dark {
            GpuiThemeMode::Dark
        } else {
            GpuiThemeMode::Light
        };
        let opposite_mode = if is_dark {
            GpuiThemeMode::Light
        } else {
            GpuiThemeMode::Dark
        };

        let light_def = resolve_selection(&appearance.theme_selection, GpuiThemeMode::Light);
        let dark_def = resolve_selection(&appearance.theme_selection, GpuiThemeMode::Dark);
        let active_def = resolve_selection(&appearance.theme_selection, active_mode);
        let opposite_def = resolve_selection(&appearance.theme_selection, opposite_mode);

        let active_palettes: Vec<OnboardingThemeSwatch> = themes_for(active_mode)
            .map(|def| build_theme_swatch(&def))
            .collect();
        let opposite_palettes: Vec<OnboardingThemeSwatch> = themes_for(opposite_mode)
            .map(|def| build_theme_swatch(&def))
            .collect();

        // Agents projection (preserving primary vs secondary ordering)
        let agents_slice = self.onboarding_agent_snapshots();
        let (primary, secondary) = partition_onboarding_agents(agents_slice);
        let can_local_install = self.onboarding_is_local_authority();

        let project_agent = |agent: &vibex_core::AgentSnapshotEntry, is_primary: bool| {
            let id_str = agent.id.as_str().to_string();
            let installing_locally = self.onboarding.installing_agent_ids.contains(&id_str);
            let status = agent_readiness_status(agent, installing_locally);
            let error = self
                .onboarding
                .agent_install_errors
                .get(&id_str)
                .cloned()
                .or_else(|| {
                    (status == onboarding::OnboardingAgentStatus::Failed)
                        .then(|| agent.managed_install.last_error_message.clone())
                        .flatten()
                });
            let progress_stage = agent
                .managed_install
                .progress
                .as_ref()
                .map(|p| format_install_stage_label(p.stage, locale));
            let progress_percent = agent
                .managed_install
                .progress
                .as_ref()
                .and_then(|p| p.percent.map(|v| v.min(100)));

            OnboardingAgentRowSnapshot {
                id: id_str,
                label: agent.label.clone(),
                installed_version: agent
                    .managed_install
                    .installed_version
                    .as_deref()
                    .filter(|v| !v.trim().is_empty())
                    .map(str::to_string),
                status,
                is_primary,
                can_local_install,
                progress_stage,
                progress_percent,
                error,
                install_url: agent_install_url(agent).map(str::to_string),
            }
        };

        let mut agent_rows = Vec::with_capacity(primary.len() + secondary.len());
        for a in primary {
            agent_rows.push(project_agent(a, true));
        }
        for a in secondary {
            agent_rows.push(project_agent(a, false));
        }

        let ready_agent_count = agent_rows
            .iter()
            .filter(|a| {
                matches!(
                    a.status,
                    onboarding::OnboardingAgentStatus::Ready
                        | onboarding::OnboardingAgentStatus::Installed
                )
            })
            .count();
        let total_agent_count = agent_rows.len();

        // History scan projection
        let history = if !can_local_install {
            OnboardingHistorySnapshot::Hidden
        } else {
            match &self.onboarding.history_scan {
                OnboardingHistoryScanState::Idle | OnboardingHistoryScanState::Failed(_) => {
                    OnboardingHistorySnapshot::Hidden
                }
                OnboardingHistoryScanState::Scanning => OnboardingHistorySnapshot::Scanning,
                OnboardingHistoryScanState::Ready(scan) => {
                    let importable: Vec<(&str, usize)> = scan
                        .folders
                        .iter()
                        .filter_map(|folder| {
                            let count = folder
                                .sessions
                                .iter()
                                .filter(|s| s.status == LocalHistoryImportStatus::New)
                                .count();
                            (count > 0).then_some((folder.workspace_root.as_str(), count))
                        })
                        .collect();
                    if importable.is_empty() {
                        OnboardingHistorySnapshot::Hidden
                    } else {
                        let total_new: usize = importable.iter().map(|(_, c)| *c).sum();
                        let selected_sessions = selected_history_import_items(
                            scan,
                            &self.onboarding.selected_history_folders,
                        )
                        .len();
                        let folders = importable
                            .into_iter()
                            .take(HISTORY_PREVIEW_FOLDER_LIMIT)
                            .map(|(root, count)| OnboardingHistoryFolderSnapshot {
                                workspace_root: root.to_string(),
                                display_name: folder_display_name(root),
                                new_count: count,
                                selected: self.onboarding.selected_history_folders.contains(root),
                            })
                            .collect();
                        OnboardingHistorySnapshot::Ready {
                            total_new,
                            selected_sessions,
                            folders,
                        }
                    }
                }
            }
        };

        let viewport = window.viewport_size();
        let selected_workspace_path = self.onboarding.selected_workspace_path.clone();
        let selected_workspace_name = selected_workspace_path.as_deref().map(folder_display_name);

        OnboardingNshSnapshot {
            revision,
            locale,
            locale_mode: appearance.locale,
            palette: build_onboarding_nsh_palette(cx),
            appearance: current_nsh_appearance(appearance.reduced_motion, cx),
            version: env!("CARGO_PKG_VERSION").to_string(),
            viewport_width_px: f32::from(viewport.width).round().max(260.0) as u32,
            viewport_height_px: f32::from(viewport.height).round().max(320.0) as u32,
            title_bar_height_px: TITLE_BAR_HEIGHT.round() as u32,
            step: self.onboarding.nsh_step,
            reentry: self.onboarding.reentry,
            welcome_tab: self.onboarding.nsh_welcome_tab,
            theme_mode: appearance.theme,
            active_light_swatch: build_theme_swatch(&light_def),
            active_dark_swatch: build_theme_swatch(&dark_def),
            active_palette: build_theme_swatch(&active_def),
            opposite_palette: build_theme_swatch(&opposite_def),
            active_palettes,
            opposite_palettes,
            close_behavior: ui_state.desktop_behavior.close_behavior,
            sidebar_frosted_glass: appearance.sidebar_frosted_glass,
            surface_style: appearance.surface_style,
            sidebar_layout_style: ui_state.sidebar.layout_style,
            right_workbench_style: ui_state.right_rail.style,
            is_local_authority: can_local_install,
            refreshing_agents: self.onboarding.refreshing_agents,
            agents: agent_rows,
            ready_agent_count,
            total_agent_count,
            network_proxy: ui_state.network_proxy.clone(),
            bot_space_enabled: ui_state.bot_sidebar.enabled,
            computer_use_enabled: ui_state.computer.enabled,
            speech_enabled: ui_state.speech.enabled,
            worktree_default_enabled: ui_state.workbench.default_new_session_location
                == NewSessionLocation::NewWorktree,
            selected_workspace_path,
            selected_workspace_name,
            history,
            open_pairing_after_finish: self.onboarding.open_pairing_after_finish,
            launch_target: self.onboarding.nsh_launch_target,
        }
    }

    /// Lazily mounts or dirty-syncs the NSH host backing desktop onboarding.
    pub(crate) fn ensure_onboarding_nsh_host(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.onboarding.open || self.onboarding.renderer != OnboardingRenderer::Nsh {
            self.onboarding.stop_nsh_host(cx);
            return;
        }

        let reduced_motion = self.ui_state().appearance.reduced_motion;
        if let Some(host) = self.onboarding.nsh_host.as_ref()
            && host.env.needs_host_reset(window, cx)
        {
            self.onboarding.stop_nsh_host(cx);
        }

        if self.onboarding.nsh_host.is_none() {
            let initial = Arc::new(self.build_onboarding_nsh_snapshot(1, window, cx));
            let (bridge, mut cmd_rx) = OnboardingNshBridge::new(Arc::clone(&initial));
            bridge.set_reduced_motion(reduced_motion);
            let (view, env) = mount_nsh_view::<OnboardingNshRoot, _, _>(
                "ai.vibex.onboarding",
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
                            this.handle_onboarding_nsh_command(cmd, window, cx);
                        })
                    });
                    if updated.is_err() || matches!(updated, Ok(Err(_))) {
                        if entity.upgrade().is_none() {
                            break;
                        }
                        tracing::warn!(
                            ?updated,
                            "onboarding NSH command failed to dispatch onto its bound window"
                        );
                    }
                }
            });
            view.read(cx).focus_handle(cx).focus(window, cx);
            self.onboarding.nsh_host = Some(NshSurfaceHost {
                view,
                bridge,
                env,
                last_snapshot: initial,
                _command_task: command_task,
            });
            return;
        }

        let Some(mut host) = self.onboarding.nsh_host.take() else {
            return;
        };
        let env_changed = host.sync_env(reduced_motion, cx);
        let mut next = self.build_onboarding_nsh_snapshot(host.last_snapshot.revision, window, cx);
        if env_changed || next != *host.last_snapshot {
            next.revision = host.env.next_revision();
            host.push_if_changed(Arc::new(next), true);
        }
        self.onboarding.nsh_host = Some(host);
    }

    /// Handles commands emitted from [`OnboardingNshRoot`] back to the desktop host.
    pub(crate) fn handle_onboarding_nsh_command(
        &mut self,
        cmd: OnboardingNshCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.onboarding.open {
            return;
        }
        match cmd {
            OnboardingNshCommand::SetStep(step) => {
                self.set_onboarding_nsh_step(step, cx);
            }
            OnboardingNshCommand::Dismiss => {
                self.dismiss_onboarding(window, cx);
            }
            OnboardingNshCommand::Complete { launch_target } => {
                self.onboarding.nsh_launch_target = launch_target;
                let post_action = match launch_target {
                    OnboardingLaunchTarget::Workbench => None,
                    OnboardingLaunchTarget::BotSpace => Some(OnboardingPostAction::OpenBotSpace),
                    OnboardingLaunchTarget::ConfigCenter => {
                        Some(OnboardingPostAction::OpenConfigCenter)
                    }
                };
                self.complete_onboarding_with_action(post_action, window, cx);
            }
            OnboardingNshCommand::SetLocale(mode) => {
                self.onboarding_set_locale(mode, window, cx);
            }
            OnboardingNshCommand::SetThemeMode(mode) => {
                self.onboarding_set_theme(mode, window, cx);
            }
            OnboardingNshCommand::SetThemeVariant { is_dark, theme_id } => {
                let mode = if is_dark {
                    GpuiThemeMode::Dark
                } else {
                    GpuiThemeMode::Light
                };
                self.onboarding_set_theme_variant(mode, &theme_id, window, cx);
            }
            OnboardingNshCommand::SetCloseBehavior(behavior) => {
                self.onboarding_set_close_behavior(behavior, cx);
            }
            OnboardingNshCommand::SetSidebarFrostedGlass(enabled) => {
                self.onboarding_set_sidebar_frosted_glass(enabled, window, cx);
            }
            OnboardingNshCommand::SetWorkspaceSurfaceStyle(style) => {
                self.onboarding_set_workspace_surface_style(style, cx);
            }
            OnboardingNshCommand::SetSidebarLayoutStyle(style) => {
                self.onboarding_set_sidebar_layout_style(style, cx);
            }
            OnboardingNshCommand::SetRightWorkbenchStyle(style) => {
                self.onboarding_set_right_workbench_style(style, cx);
            }
            OnboardingNshCommand::RefreshAgents => {
                self.onboarding_refresh_agents(cx);
            }
            OnboardingNshCommand::InstallManagedAgent(agent_id) => {
                self.onboarding_install_managed_agent(agent_id, cx);
            }
            OnboardingNshCommand::ConfigureAgent(agent_id) => {
                if let Ok(parsed) = AgentId::parse(agent_id) {
                    self.suspend_onboarding_for_agent_config(parsed, window, cx);
                }
            }
            OnboardingNshCommand::OpenExternalUrl(url) => {
                if let Ok(valid) = vibex_desktop_runtime::validate_external_open_url(&url) {
                    cx.open_url(&valid.url);
                }
            }
            OnboardingNshCommand::ApplyNetworkProxy(next) => {
                self.onboarding_apply_network_proxy(next, cx);
            }
            OnboardingNshCommand::SetBotSpaceEnabled(enabled) => {
                self.onboarding_set_bot_space_enabled(enabled, cx);
            }
            OnboardingNshCommand::SetComputerUseEnabled(enabled) => {
                self.onboarding_set_computer_use_enabled(enabled, cx);
            }
            OnboardingNshCommand::SetSpeechEnabled(enabled) => {
                self.onboarding_set_speech_enabled(enabled, cx);
            }
            OnboardingNshCommand::SetWorktreeDefault(enabled) => {
                self.onboarding_set_worktree_default(enabled, cx);
            }
            OnboardingNshCommand::ChooseWorkspaceFolder => {
                self.onboarding_open_directory_picker(window, cx);
            }
            OnboardingNshCommand::ClearWorkspaceFolder => {
                self.onboarding.selected_workspace_path = None;
                cx.notify();
            }
            OnboardingNshCommand::ToggleHistoryFolder(root) => {
                if !self.onboarding.selected_history_folders.remove(&root) {
                    self.onboarding.selected_history_folders.insert(root);
                }
                cx.notify();
            }
            OnboardingNshCommand::OpenHistoryReviewDialog => {
                self.onboarding_open_history_import_dialog(window, cx);
            }
            OnboardingNshCommand::SetOpenPairingAfterFinish(open) => {
                self.onboarding.open_pairing_after_finish = open;
                cx.notify();
            }
            OnboardingNshCommand::SetLaunchTarget(target) => {
                self.onboarding.nsh_launch_target = target;
                cx.notify();
            }
            OnboardingNshCommand::SelectWelcomeTab(tab) => {
                self.onboarding_select_nsh_welcome_tab(tab, cx);
            }
            OnboardingNshCommand::HoverWelcomeTab { tab, hovered } => {
                self.onboarding_hover_nsh_welcome_tab(tab, hovered, cx);
            }
        }
    }

    pub(crate) fn open_onboarding_reentry_with_renderer(
        &mut self,
        renderer: OnboardingRenderer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.onboarding.stop_nsh_host(cx);
        self.onboarding.renderer = renderer;
        self.onboarding.nsh_step = OnboardingNshStep::Welcome;
        self.onboarding.nsh_welcome_tab = WelcomeShowcaseTab::Workbench;
        self.onboarding.nsh_welcome_hovered = None;
        self.onboarding.nsh_launch_target = OnboardingLaunchTarget::Workbench;
        self.open_onboarding_reentry(window, cx);
        if renderer == OnboardingRenderer::Nsh {
            self.ensure_onboarding_nsh_host(window, cx);
        }
    }

    pub(crate) fn onboarding_select_nsh_welcome_tab(
        &mut self,
        tab: WelcomeShowcaseTab,
        cx: &mut Context<Self>,
    ) {
        self.onboarding.nsh_welcome_tab = tab;
        self.onboarding.welcome_showcase_surface = tab.to_legacy();
        self.onboarding.welcome_carousel_task = None;
        self.sync_onboarding_welcome_carousel(cx);
        cx.notify();
    }

    pub(crate) fn onboarding_hover_nsh_welcome_tab(
        &mut self,
        tab: WelcomeShowcaseTab,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            self.onboarding.nsh_welcome_hovered = Some(tab);
            self.onboarding.nsh_welcome_tab = tab;
            self.onboarding.welcome_showcase_surface = tab.to_legacy();
            self.onboarding.welcome_carousel_task = None;
            cx.notify();
        } else if self.onboarding.nsh_welcome_hovered == Some(tab) {
            self.onboarding.nsh_welcome_hovered = None;
            self.sync_onboarding_welcome_carousel(cx);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onboarding_nsh::{NshStageMetrics, validate_proxy_url};

    #[test]
    fn nsh_steps_navigate_five_stage_flow_cleanly() {
        assert_eq!(OnboardingNshStep::ALL.len(), 5);
        assert_eq!(OnboardingNshStep::Welcome.previous(), None);
        assert_eq!(
            OnboardingNshStep::Welcome.next(),
            Some(OnboardingNshStep::Appearance)
        );
        assert_eq!(
            OnboardingNshStep::Appearance.next(),
            Some(OnboardingNshStep::Agents)
        );
        assert_eq!(
            OnboardingNshStep::Agents.next(),
            Some(OnboardingNshStep::Capabilities)
        );
        assert_eq!(
            OnboardingNshStep::Capabilities.next(),
            Some(OnboardingNshStep::Launchpad)
        );
        assert_eq!(OnboardingNshStep::Launchpad.next(), None);
        assert_eq!(
            OnboardingNshStep::from_index(99),
            OnboardingNshStep::Launchpad
        );
    }

    #[test]
    fn welcome_tabs_rotate_all_four_surfaces() {
        assert_eq!(
            WelcomeShowcaseTab::Workbench.next(),
            WelcomeShowcaseTab::BotSpace
        );
        assert_eq!(
            WelcomeShowcaseTab::BotSpace.next(),
            WelcomeShowcaseTab::Mobile
        );
        assert_eq!(WelcomeShowcaseTab::Mobile.next(), WelcomeShowcaseTab::Tui);
        assert_eq!(
            WelcomeShowcaseTab::Tui.next(),
            WelcomeShowcaseTab::Workbench
        );
    }

    #[test]
    fn proxy_url_validation_accepts_http_socks_and_rejects_malformed() {
        assert!(validate_proxy_url("http://127.0.0.1:7890"));
        assert!(validate_proxy_url("https://proxy.example.com:8443"));
        assert!(validate_proxy_url("socks5://127.0.0.1:1080"));
        assert!(validate_proxy_url("127.0.0.1:7890"));
        assert!(!validate_proxy_url(""));
        assert!(!validate_proxy_url("   "));
        assert!(!validate_proxy_url("ftp://example.com:21"));
        assert!(!validate_proxy_url("http://127.0.0.1:7890 bad"));
    }

    #[test]
    fn theme_swatch_preserves_translucent_border_hairline_alpha() {
        let dark_def = resolve_selection(&Default::default(), GpuiThemeMode::Dark);
        let dark_sw = build_theme_swatch(&dark_def);
        assert!(
            dark_sw.border.a() < 76,
            "dark theme swatch border should preserve subtle translucent alpha, got {}",
            dark_sw.border.a()
        );

        let light_def = resolve_selection(&Default::default(), GpuiThemeMode::Light);
        let light_sw = build_theme_swatch(&light_def);
        assert!(
            light_sw.border.a() < 76,
            "light theme swatch border should preserve subtle translucent alpha, got {}",
            light_sw.border.a()
        );
    }

    #[test]
    fn default_snapshot_carries_modern_layout_defaults() {
        use vibex_desktop_model::{RightWorkbenchStyle, SidebarLayoutStyle, WorkspaceSurfaceStyle};
        let snap = OnboardingNshSnapshot::default();
        assert_eq!(snap.surface_style, WorkspaceSurfaceStyle::FloatingSheets);
        assert_eq!(snap.sidebar_layout_style, SidebarLayoutStyle::Classic);
        assert_eq!(
            snap.right_workbench_style,
            RightWorkbenchStyle::ActivityRail
        );
    }

    #[test]
    fn stage_metrics_adapt_between_split_and_compact_viewports() {
        let wide = NshStageMetrics::for_viewport(1280.0, 820.0, 38.0);
        assert!(wide.show_step_rail);
        assert!(wide.step_rail_width >= 196.0);
        assert!(wide.content_width >= 720.0);

        let narrow = NshStageMetrics::for_viewport(760.0, 680.0, 38.0);
        assert!(!narrow.show_step_rail);
        assert_eq!(narrow.step_rail_width, 0.0);
        assert!(narrow.stage_width <= 760.0);
        assert!(narrow.content_width >= 500.0);

        let minimum = NshStageMetrics::for_viewport(360.0, 620.0, 38.0);
        assert!(!minimum.show_step_rail);
        assert!(minimum.content_width >= 280.0);

        let split = NshStageMetrics::for_viewport(920.0, 680.0, 38.0);
        assert!(split.show_step_rail);
        assert!(split.content_width >= 550.0);
    }
}
