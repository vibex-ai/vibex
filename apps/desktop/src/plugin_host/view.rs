//! Mounted GPUI view hosting one sandboxed `nsh(js)` plugin surface.
//!
//! Wraps [`nsh_platform_gpui::AppView`] with:
//! - Automatic `nsh_base::registry()` UI-set registration (once per process);
//! - Full [`NshHostEnv`] theme, scale, font, and locale synchronization;
//! - Per-slot error boundary recovery card on fatal QuickJS `AppError` (OOM,
//!   timeout, load failure, VM stopped) without affecting sibling slots or the
//!   main workbench;
//! - Inline `Permissions changed` re-approval gate when local dev edits expand
//!   manifest capabilities;
//! - Visibility pause (`visibility: "hidden"` / `"visible"` over `HostChannel`)
//!   and clean VM disposal (`view.stop()`) on drop or disable.

use std::path::PathBuf;
use std::sync::{Arc, Once};

use futures_channel::mpsc;
use futures_util::StreamExt as _;
use gpui::{
    AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    ParentElement as _, Render, Styled as _, Task, Window, div, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use nsh_engine::{App as NshApp, AppError, AppErrorKind, HostChannel};
use nsh_platform_gpui::{AppOptions, AppView, AssetBase};
use serde_json::json;
use vibex_core::{
    PluginId, PluginManifest, PluginSlotKind, PluginUiShimProfile, PluginUpdateDelta,
};

use crate::locale;
use crate::nsh_host::{
    NshHostEnv, build_nsh_theme_overrides_json, current_nsh_appearance, current_nsh_locale,
};

use super::diagnostics::{
    PluginDiagnosticLevel, PluginDiagnosticsRegistry, redact_diagnostic_text,
};
use super::router::{PluginHostContext, attach_vibex_host_channel};
use super::sandbox::{
    EffectivePluginGrants, build_sandboxed_bundle_for_surface, plugin_sandbox_limits,
};

static JS_UI_SETS_ONCE: Once = Once::new();

/// Ensures `nsh/base`'s complete UI component set is registered for JS plugin
/// engines. Safe to call repeatedly; executes once per process.
pub fn ensure_nsh_js_ui_sets_registered() {
    JS_UI_SETS_ONCE.call_once(|| {
        nsh_platform_gpui::set_ui_sets(vec![nsh_base::registry()]);
    });
}

/// Lifecycle state of a mounted plugin slot.
#[derive(Debug, Clone)]
pub enum PluginViewMountState {
    Loading,
    Running,
    Stopped {
        kind: &'static str,
        message: String,
    },
    PendingApproval {
        delta: Box<PluginUpdateDelta>,
        next_manifest: Box<PluginManifest>,
    },
}

/// Events emitted by [`PluginViewMount`] to its parent slot host.
#[derive(Debug, Clone)]
pub enum PluginViewMountEvent {
    ReloadRequested {
        plugin_id: PluginId,
        view_id: String,
    },
    OpenDiagnosticsRequested {
        plugin_id: PluginId,
    },
    DisablePluginRequested {
        plugin_id: PluginId,
    },
    ApproveAndReloadRequested {
        plugin_id: PluginId,
        next_manifest: Box<PluginManifest>,
    },
}

/// Returns `true` when an `AppError` indicates the plugin's QuickJS VM cannot
/// continue running (load failure, quota stop, or out-of-memory stop).
pub fn is_fatal_plugin_error(err: &AppError) -> bool {
    if err.is_fatal() {
        return true;
    }
    let lower = err.message.to_ascii_lowercase();
    lower.contains("out of memory") || lower.contains("and was stopped")
}

/// One mounted `nsh(js)` plugin surface with error boundary & visibility pause.
pub struct PluginViewMount {
    pub plugin_id: PluginId,
    pub plugin_name: String,
    pub view_id: String,
    pub view_title: String,
    pub slot: PluginSlotKind,
    pub entry_path: String,
    pub version: String,
    home_dir: Option<PathBuf>,
    asset_dir: Option<PathBuf>,
    last_bundle_source: Option<String>,
    nsh_view: Entity<AppView>,
    env: NshHostEnv,
    host_channel: HostChannel,
    diagnostics: PluginDiagnosticsRegistry,
    focus: FocusHandle,
    visible: bool,
    reduced_motion: bool,
    state: PluginViewMountState,
    _error_task: Task<()>,
}

impl EventEmitter<PluginViewMountEvent> for PluginViewMount {}

impl Focusable for PluginViewMount {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PluginViewMount {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        plugin_id: PluginId,
        plugin_name: String,
        view_id: String,
        view_title: String,
        slot: PluginSlotKind,
        entry_path: String,
        version: String,
        asset_dir: Option<PathBuf>,
        host_ctx: Arc<PluginHostContext>,
        reduced_motion: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        ensure_nsh_js_ui_sets_registered();

        let host_channel = HostChannel::new();
        attach_vibex_host_channel(&host_channel, host_ctx.clone());

        let text_system_font_count = cx.text_system().all_font_names().len();
        let is_dark = cx.theme().is_dark();
        let active_locale = current_nsh_locale();
        let appearance = current_nsh_appearance(reduced_motion, cx);
        let ui_scale = appearance.ui_scale();
        let font_scale = appearance.font_scale();
        let nsh_locale = active_locale.to_nsh_locale();
        let borderless = matches!(
            slot,
            PluginSlotKind::RightRail | PluginSlotKind::BotInspector | PluginSlotKind::SettingsPage
        );
        let theme_overrides_json = build_nsh_theme_overrides_json(&appearance, borderless, cx);
        let nsh_appearance = if is_dark {
            nsh_platform_gpui::Appearance::Dark
        } else {
            nsh_platform_gpui::Appearance::Light
        };

        let (err_tx, mut err_rx) = mpsc::unbounded::<AppError>();

        let options = AppOptions {
            inline_root: true,
            transparent: true,
            app_id: format!("vibex.plugin.{}.{}", plugin_id.as_str(), view_id),
            title: view_title.clone(),
            appearance: nsh_platform_gpui::Appearance::System,
            limits: plugin_sandbox_limits(),
            asset_base: asset_dir.clone().map(AssetBase::Directory),
            host: host_channel.clone(),
            ..Default::default()
        };

        let overrides_init = theme_overrides_json.clone();
        let nsh_view = cx.new(|cx| {
            let view = AppView::new(options, window, cx);
            view.set_appearance(nsh_appearance, cx);
            let _ = view.set_theme_overrides(Some(&overrides_init), cx);
            view.set_ui_scale(ui_scale, cx);
            view.set_font_scale(Some(font_scale), cx);
            view.set_locale(nsh_locale, cx);
            let tx = err_tx.clone();
            view.on_app_error(move |err| {
                let _ = tx.unbounded_send(err.clone());
            });
            view
        });

        let env = NshHostEnv {
            last_dark: is_dark,
            last_theme_overrides: Some(theme_overrides_json),
            last_ui_scale: ui_scale,
            last_font_scale: font_scale,
            last_nsh_locale: nsh_locale,
            last_locale: active_locale,
            last_appearance: appearance,
            text_system_font_count,
            revision: 1,
            borderless,
        };

        let diagnostics = host_ctx.diagnostics.clone();
        let home_dir = host_ctx.home_dir.clone();
        diagnostics.record_mount(&plugin_id, &format!("{slot:?}"), &view_id);

        let _error_task = cx.spawn(async move |this, cx| {
            while let Some(err) = err_rx.next().await {
                let _ = this.update(cx, |this, cx| {
                    this.handle_app_error(&err, cx);
                });
            }
        });

        Self {
            plugin_id,
            plugin_name,
            view_id,
            view_title,
            slot,
            entry_path,
            version,
            home_dir,
            asset_dir,
            last_bundle_source: None,
            nsh_view,
            env,
            host_channel,
            diagnostics,
            focus: cx.focus_handle(),
            visible: true,
            reduced_motion,
            state: PluginViewMountState::Loading,
            _error_task,
        }
    }

    /// Loads or reloads verified JS bundle bytes inside the isolated QuickJS VM.
    pub fn load_bundle(
        &mut self,
        version: String,
        bundle_bytes: &[u8],
        grants: &EffectivePluginGrants,
        harden: bool,
        cx: &mut Context<Self>,
    ) {
        self.version = version;
        self.last_bundle_source = std::str::from_utf8(bundle_bytes).ok().map(str::to_owned);
        match build_sandboxed_bundle_for_surface(
            &self.plugin_id,
            &self.entry_path,
            bundle_bytes,
            grants,
            harden,
            PluginUiShimProfile::Desktop,
            self.home_dir.as_deref(),
        ) {
            Ok(bundle) => {
                self.state = PluginViewMountState::Running;
                let view = self.nsh_view.read(cx);
                view.set_limits(plugin_sandbox_limits());
                view.load(NshApp::Js(bundle));
                let _ = self.host_channel.send(
                    "visibility",
                    json!(if self.visible { "visible" } else { "hidden" }),
                );
                cx.notify();
            }
            Err(err) => {
                let msg = redact_diagnostic_text(&err.message);
                self.diagnostics.record(
                    &self.plugin_id,
                    PluginDiagnosticLevel::Error,
                    "loader",
                    &err.code,
                    &msg,
                );
                self.state = PluginViewMountState::Stopped {
                    kind: "load_failed",
                    message: msg,
                };
                cx.notify();
            }
        }
    }

    /// Transitions this mount into a load/startup error boundary state.
    pub fn set_load_error(&mut self, code: &str, message: &str, cx: &mut Context<Self>) {
        let redacted = redact_diagnostic_text(message);
        self.diagnostics.record(
            &self.plugin_id,
            PluginDiagnosticLevel::Error,
            "loader",
            code,
            &redacted,
        );
        self.nsh_view.read(cx).stop();
        self.state = PluginViewMountState::Stopped {
            kind: "load_failed",
            message: redacted,
        };
        cx.notify();
    }

    /// Pauses the VM behind an inline `Permissions changed` re-approval gate.
    pub fn set_pending_approval(
        &mut self,
        delta: PluginUpdateDelta,
        next_manifest: PluginManifest,
        cx: &mut Context<Self>,
    ) {
        self.nsh_view.read(cx).stop();
        self.diagnostics.record(
            &self.plugin_id,
            PluginDiagnosticLevel::Warn,
            "watcher",
            "plugin_permission_escalation_required",
            format!(
                "Paused plugin view `{}` pending approval of {} new permission(s)",
                self.view_id,
                delta.added_permissions.len()
            ),
        );
        self.state = PluginViewMountState::PendingApproval {
            delta: Box::new(delta),
            next_manifest: Box::new(next_manifest),
        };
        cx.notify();
    }

    /// Re-attaches a refreshed `HostChannel` context (e.g. after permission
    /// changes or hot reload).
    pub fn rebind_host_context(&mut self, host_ctx: Arc<PluginHostContext>) {
        attach_vibex_host_channel(&self.host_channel, host_ctx);
    }

    /// Updates visibility state (`"visible"` / `"hidden"`) so inactive slots
    /// pause JS timers and shader animations without losing component state,
    /// while slots actively backing a live status bar badge stay `"visible"`.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        let _ = self.host_channel.send(
            "visibility",
            json!(if visible { "visible" } else { "hidden" }),
        );
        cx.notify();
    }

    /// Ensures the mount is visible and re-notifies a running view when its
    /// slot is explicitly reopened after staying `"visible"` in the background
    /// (for example while updating a live status bar badge).
    pub fn reveal(&mut self, cx: &mut Context<Self>) {
        if !self.visible {
            self.set_visible(true, cx);
            return;
        }
        if matches!(self.state, PluginViewMountState::Running) {
            let _ = self.host_channel.send("visibility", json!("visible"));
        }
    }

    /// Returns whether this mount is currently marked visible to its plugin VM.
    pub fn is_visible(&self) -> bool {
        self.visible
    }

    /// Pushes a typed host event (`workspace.changed`, `theme.changed`, etc.)
    /// into this plugin's `HostChannel`.
    pub fn push_host_event(&self, name: &str, payload: serde_json::Value) {
        let _ = self.host_channel.send(name, payload);
    }

    /// Clones the underlying `HostChannel` handle so the desktop runtime's
    /// `PluginAgentToolBridge` can route `agent.tool.invoke` calls directly to
    /// an already-mounted view.
    pub fn host_channel(&self) -> HostChannel {
        self.host_channel.clone()
    }

    /// Synchronizes desktop theme, scale, font, and locale changes onto the
    /// embedded `AppView`.
    pub fn sync_environment(&mut self, reduced_motion: bool, cx: &mut Context<Self>) {
        self.reduced_motion = reduced_motion;
        let prev_locale = self.env.last_locale;
        self.env.sync(&self.nsh_view, reduced_motion, cx);
        if self.env.last_locale != prev_locale {
            self.push_host_event(
                "locale.changed",
                json!({
                    "locale": self.env.last_locale.shared().tag(),
                    "bcp47": self.env.last_locale.bcp47(),
                }),
            );
        }
    }

    /// Immediately stops the plugin's QuickJS engine and releases GPU textures.
    pub fn stop(&self, cx: &gpui::App) {
        self.nsh_view.read(cx).stop();
    }

    fn handle_app_error(&mut self, err: &AppError, cx: &mut Context<Self>) {
        let remapped = vibex_config_switch::remap_plugin_error_with_sourcemap(
            self.asset_dir.as_deref(),
            &self.entry_path,
            self.last_bundle_source.as_deref(),
            &err.message,
        );
        let redacted = redact_diagnostic_text(&remapped);
        let (level, code, kind_label) = match err.kind {
            AppErrorKind::Stopped => (
                PluginDiagnosticLevel::ResourceLimit,
                "plugin_resource_limit_exceeded",
                "stopped",
            ),
            AppErrorKind::Load => (PluginDiagnosticLevel::Error, "plugin_load_failed", "load"),
            AppErrorKind::Uncaught => (
                PluginDiagnosticLevel::Warn,
                "plugin_uncaught_exception",
                "uncaught",
            ),
            AppErrorKind::HotUpdate => (
                PluginDiagnosticLevel::Warn,
                "plugin_hot_update_failed",
                "hot_update",
            ),
            AppErrorKind::Asset => (PluginDiagnosticLevel::Warn, "plugin_asset_error", "asset"),
            _ => (
                PluginDiagnosticLevel::Error,
                "plugin_runtime_error",
                "error",
            ),
        };

        self.diagnostics
            .record(&self.plugin_id, level, "quickjs", code, &redacted);

        if is_fatal_plugin_error(err) {
            self.state = PluginViewMountState::Stopped {
                kind: kind_label,
                message: redacted,
            };
            cx.notify();
        }
    }

    fn render_error_boundary(&self, message: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let plugin_id_reload = self.plugin_id.clone();
        let view_id_reload = self.view_id.clone();
        let plugin_id_diag = self.plugin_id.clone();
        let plugin_id_disable = self.plugin_id.clone();

        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(20.0))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(420.0))
                    .gap(px(12.0))
                    .p(px(16.0))
                    .rounded(px(10.0))
                    .bg(theme.secondary)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Icon::default()
                                    .path("icons/vibex/circle-slash.svg")
                                    .size(px(16.0))
                                    .text_color(theme.danger),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(theme.foreground)
                                    .child(locale::text(
                                        "This plugin stopped working",
                                        "该插件已停止运行",
                                        "此外掛已停止運作",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{} · {}", self.plugin_name, self.view_title)),
                    )
                    .child(
                        div()
                            .w_full()
                            .p(px(10.0))
                            .rounded(px(6.0))
                            .bg(theme.background)
                            .border_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.foreground)
                            .child(message.to_owned()),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .flex_wrap()
                            .child(
                                Button::new("plugin-eb-reload")
                                    .primary()
                                    .small()
                                    .label(locale::text("Reload plugin", "重新加载", "重新載入"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(PluginViewMountEvent::ReloadRequested {
                                            plugin_id: plugin_id_reload.clone(),
                                            view_id: view_id_reload.clone(),
                                        });
                                    })),
                            )
                            .child(
                                Button::new("plugin-eb-diagnostics")
                                    .outline()
                                    .small()
                                    .label(locale::text("Open diagnostics", "查看诊断", "檢視診斷"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(PluginViewMountEvent::OpenDiagnosticsRequested {
                                            plugin_id: plugin_id_diag.clone(),
                                        });
                                    })),
                            )
                            .child(
                                Button::new("plugin-eb-disable")
                                    .ghost()
                                    .small()
                                    .label(locale::text("Disable plugin", "停用插件", "停用外掛"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(PluginViewMountEvent::DisablePluginRequested {
                                            plugin_id: plugin_id_disable.clone(),
                                        });
                                    })),
                            ),
                    ),
            )
    }

    fn render_pending_approval(
        &self,
        delta: &PluginUpdateDelta,
        next_manifest: &PluginManifest,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let plugin_id_approve = self.plugin_id.clone();
        let manifest_approve = next_manifest.clone();
        let plugin_id_disable = self.plugin_id.clone();
        let added_summary = if delta.added_permissions.is_empty() {
            delta.added_mcp_servers.join(", ")
        } else {
            delta.added_permissions.join(", ")
        };

        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(20.0))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(440.0))
                    .gap(px(12.0))
                    .p(px(16.0))
                    .rounded(px(10.0))
                    .bg(theme.secondary)
                    .border_1()
                    .border_color(theme.warning)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(theme.foreground)
                            .child(locale::text(
                                "Permissions changed — review and approve",
                                "插件权限已变更，请确认后重新加载",
                                "外掛權限已變更，請確認後重新載入",
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{}: {}",
                                locale::text("New permissions", "新增权限", "新增權限"),
                                added_summary
                            )),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .child(
                                Button::new("plugin-approve-reload")
                                    .primary()
                                    .small()
                                    .label(locale::text(
                                        "Approve & Reload",
                                        "批准并重载",
                                        "核准並重載",
                                    ))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(PluginViewMountEvent::ApproveAndReloadRequested {
                                            plugin_id: plugin_id_approve.clone(),
                                            next_manifest: Box::new(manifest_approve.clone()),
                                        });
                                    })),
                            )
                            .child(
                                Button::new("plugin-pending-disable")
                                    .ghost()
                                    .small()
                                    .label(locale::text("Disable plugin", "停用插件", "停用外掛"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(PluginViewMountEvent::DisablePluginRequested {
                                            plugin_id: plugin_id_disable.clone(),
                                        });
                                    })),
                            ),
                    ),
            )
    }
}

impl Drop for PluginViewMount {
    fn drop(&mut self) {
        self.diagnostics
            .record_unmount(&self.plugin_id, &self.view_id);
    }
}

impl Render for PluginViewMount {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_environment(self.reduced_motion, cx);
        match &self.state {
            PluginViewMountState::Loading => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(locale::text(
                    "Loading plugin",
                    "正在加载插件",
                    "正在載入外掛",
                ))
                .into_any_element(),
            PluginViewMountState::Running => div()
                .size_full()
                .child(self.nsh_view.clone())
                .into_any_element(),
            PluginViewMountState::Stopped { message, .. } => {
                self.render_error_boundary(message, cx).into_any_element()
            }
            PluginViewMountState::PendingApproval {
                delta,
                next_manifest,
            } => self
                .render_pending_approval(delta, next_manifest, cx)
                .into_any_element(),
        }
    }
}
