//! Shared Native Shell (`nsh`) host adapter for the three Vibex desktop topbar
//! surfaces: Global Search, Remote Instances / Runtime Manager, and Mobile
//! Device Pairing.
//!
//! Centralizes theme palette projection, NSH CSS-variable overrides, live font
//! family/scale syncing, Linux `TextSystem` font reload detection, and
//! 10-language locale propagation so all three surfaces stay visually unified
//! and react instantaneously to appearance, font, theme, and language changes.

use std::sync::Arc;

use futures_util::StreamExt as _;
use gpui::{
    App, Context, Entity, FocusHandle, Focusable, Hsla, ParentElement as _, Render, Styled as _,
    Task, WeakEntity, Window, div,
};
use gpui_component::ActiveTheme as _;
use vibex_topbar_ui::{
    GlobalSearchBridge, GlobalSearchSnapshot, RuntimeManagerBridge, RuntimeManagerSnapshot,
    SshHomeConflictBridge, SshHomeConflictCommand, SshHomeConflictRoot, SshHomeConflictSnapshot,
    TopbarAppearance, TopbarLocale, TopbarThemePalette,
};

use crate::nsh_host::{
    self, NshHostEnv, build_nsh_theme_palette, current_nsh_appearance, current_nsh_locale,
    hsla_to_theme_rgba, mount_nsh_view,
};

/// Mounted Native Shell (`nsh`) host for the Global Search overlay.
pub(crate) struct GlobalSearchNshHost {
    pub(crate) view: Entity<nsh_platform_gpui::AppView>,
    pub(crate) bridge: Arc<GlobalSearchBridge>,
    pub(crate) env: TopbarNshEnv,
    pub(crate) last_snapshot: Arc<GlobalSearchSnapshot>,
    pub(crate) _command_task: Task<()>,
}

/// Mounted Native Shell (`nsh`) host for the Remote Instances popover.
pub(crate) struct RuntimeManagerNshHost {
    pub(crate) view: Entity<nsh_platform_gpui::AppView>,
    pub(crate) bridge: Arc<RuntimeManagerBridge>,
    pub(crate) env: TopbarNshEnv,
    pub(crate) last_snapshot: RuntimeManagerSnapshot,
    pub(crate) _command_task: Task<()>,
}

/// Tracked host environment state delegated to the shared [`NshHostEnv`].
pub(crate) type TopbarNshEnv = NshHostEnv;

/// Mount an inline NSH root component (`GlobalSearchRoot`, `RuntimeManagerRoot`,
/// or `MobilePairingRoot`) inside a GPUI `AppView` with full theme, font, and
/// locale wiring via [`crate::nsh_host::mount_nsh_view`].
pub(crate) fn mount_topbar_nsh_view<C, B, T>(
    app_id: &'static str,
    bridge: Arc<B>,
    reduced_motion: bool,
    window: &mut Window,
    cx: &mut Context<T>,
) -> (Entity<nsh_platform_gpui::AppView>, TopbarNshEnv)
where
    C: nsh_core::prelude::Component<Props = ()> + 'static,
    B: Send + Sync + 'static,
{
    mount_nsh_view::<C, B, T>(app_id, bridge, reduced_motion, false, window, cx)
}

pub(crate) fn current_topbar_locale() -> TopbarLocale {
    current_nsh_locale()
}

pub(crate) fn current_topbar_appearance<T>(
    reduced_motion: bool,
    cx: &Context<T>,
) -> TopbarAppearance {
    current_nsh_appearance(reduced_motion, cx)
}

pub(crate) fn build_topbar_theme_palette<T>(cx: &Context<T>) -> TopbarThemePalette {
    build_nsh_theme_palette(cx).into()
}

/// Lifted floating popover surface that stays visibly distinct from the sidebar
/// in dark themes while remaining pure popover surface in light themes.
pub(crate) fn elevated_popover_surface<T>(cx: &Context<T>) -> Hsla {
    nsh_host::elevated_popover_surface(cx)
}

/// Theme palette for the sidebar-anchored Runtime Manager popover, aligning
/// NSH's `shell_bg` with the lifted GPUI popover shell.
pub(crate) fn build_runtime_manager_theme_palette<T>(cx: &Context<T>) -> TopbarThemePalette {
    let mut palette = build_topbar_theme_palette(cx);
    palette.surface_elevated = hsla_to_theme_rgba(elevated_popover_surface(cx));
    palette
}

/// Static conflict inspection metadata passed into [`SshHomeConflictDialogView`].
pub(crate) struct SshHomeConflictDialogSpec {
    pub(crate) owner_label: Arc<dyn Fn() -> String + Send + Sync>,
    pub(crate) version_suffix: String,
    pub(crate) home_path: String,
    pub(crate) controllable: bool,
    pub(crate) active_turns: usize,
    pub(crate) active_terminals: usize,
    pub(crate) connected_clients: usize,
    pub(crate) can_attach: bool,
    pub(crate) can_yield: bool,
    pub(crate) upgrade_required: bool,
    pub(crate) reduced_motion: bool,
}

struct SshHomeConflictHost {
    view: Entity<nsh_platform_gpui::AppView>,
    bridge: Arc<SshHomeConflictBridge>,
    env: TopbarNshEnv,
    last_snapshot: SshHomeConflictSnapshot,
    _command_task: Task<()>,
}

type SshHomeConflictCommandHandler =
    Arc<dyn Fn(SshHomeConflictCommand, &mut Window, &mut App) + 'static>;

/// Lightweight GPUI entity that embeds [`SshHomeConflictRoot`] inside a
/// borderless dialog frame while keeping theme, font, and locale live-synced.
pub(crate) struct SshHomeConflictDialogView {
    spec: SshHomeConflictDialogSpec,
    focus_handle: FocusHandle,
    host: Option<SshHomeConflictHost>,
    closing_dialog: bool,
    on_command: SshHomeConflictCommandHandler,
}

impl SshHomeConflictDialogView {
    pub(crate) fn new(
        spec: SshHomeConflictDialogSpec,
        on_command: impl Fn(SshHomeConflictCommand, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            spec,
            focus_handle: cx.focus_handle(),
            host: None,
            closing_dialog: false,
            on_command: Arc::new(on_command),
        }
    }

    pub(crate) fn dismiss(&mut self, _cx: &mut Context<Self>) {
        // Keep the NSH host frozen while the dialog's exit fade plays;
        // `AppView::drop` stops the NSH surface when the closed dialog drops us.
        self.closing_dialog = true;
    }

    fn build_snapshot(&self, revision: u64, cx: &Context<Self>) -> SshHomeConflictSnapshot {
        SshHomeConflictSnapshot {
            revision,
            locale: current_topbar_locale(),
            dark_mode: cx.theme().is_dark(),
            theme_palette: Some(build_topbar_theme_palette(cx)),
            appearance: current_topbar_appearance(self.spec.reduced_motion, cx),
            owner_label: (self.spec.owner_label)(),
            version_suffix: self.spec.version_suffix.clone(),
            home_path: self.spec.home_path.clone(),
            controllable: self.spec.controllable,
            active_turns: self.spec.active_turns,
            active_terminals: self.spec.active_terminals,
            connected_clients: self.spec.connected_clients,
            can_attach: self.spec.can_attach,
            can_yield: self.spec.can_yield,
            upgrade_required: self.spec.upgrade_required,
        }
    }

    fn ensure_host(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<nsh_platform_gpui::AppView> {
        if self.closing_dialog
            && let Some(host) = self.host.as_ref()
        {
            return host.view.clone();
        }

        let needs_reset = self
            .host
            .as_ref()
            .is_some_and(|host| host.env.needs_font_table_reset(cx));
        if needs_reset && let Some(old) = self.host.take() {
            old.view.read(cx).stop();
        }

        if self.host.is_none() {
            let initial = self.build_snapshot(1, cx);
            let (bridge, mut cmd_rx) = SshHomeConflictBridge::new(initial.clone());
            let (view, env) = mount_topbar_nsh_view::<SshHomeConflictRoot, _, _>(
                "vibex.desktop.ssh_home_conflict",
                bridge.clone(),
                self.spec.reduced_motion,
                window,
                cx,
            );
            let on_command = self.on_command.clone();
            let command_task = cx.spawn_in(
                window,
                async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncWindowContext| {
                    while let Some(cmd) = cmd_rx.next().await {
                        let closing = entity
                            .read_with(cx, |this, _| this.closing_dialog)
                            .unwrap_or(true);
                        if closing {
                            continue;
                        }
                        let cb = on_command.clone();
                        let _ = cx.update(|window, cx| {
                            cb(cmd, window, cx);
                        });
                    }
                },
            );
            self.host = Some(SshHomeConflictHost {
                view,
                bridge,
                env,
                last_snapshot: initial,
                _command_task: command_task,
            });
            return self
                .host
                .as_ref()
                .expect("ssh home conflict NSH host initialized")
                .view
                .clone();
        }

        let Some(mut host) = self.host.take() else {
            unreachable!("ssh home conflict NSH host initialized");
        };
        let env_changed = host.env.sync(&host.view, self.spec.reduced_motion, cx);
        let mut next_snapshot = self.build_snapshot(host.last_snapshot.revision, cx);
        if env_changed || next_snapshot != host.last_snapshot {
            next_snapshot.revision = host.env.next_revision();
            host.bridge.set_reduced_motion(self.spec.reduced_motion);
            host.bridge.push_snapshot(next_snapshot.clone());
            host.last_snapshot = next_snapshot;
        }
        let view_handle = host.view.clone();
        self.host = Some(host);

        view_handle
    }
}

impl Focusable for SshHomeConflictDialogView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SshHomeConflictDialogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let nsh_view = self.ensure_host(window, cx);
        div()
            .size_full()
            .rounded(gpui::px(16.0))
            .overflow_hidden()
            .child(nsh_view.cached(gpui::StyleRefinement::default().size_full()))
    }
}
