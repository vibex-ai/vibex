//! Desktop extension slot manager (`RightRail`, `WorkbenchTab`, `BotStage`,
//! `BotInspector`, `SettingsPage`, `FloatingWindow`) for `nsh(js)` plugins.
//!
//! Coordinates [`PluginHost`], mounted [`PluginViewMount`] instances, bounded
//! floating windows (`windows.maxCount` enforced), dev-watcher hot reloads,
//! outbound URL phishing confirmations, and visibility pausing when slots hide.
//!
//! Strictly governed by `docs/specs/surfaces/plugins.md` §4.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use futures_channel::mpsc::{self, UnboundedReceiver};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Asset, Bounds, Context, Entity,
    ImageCacheError, InteractiveElement, IntoElement, KeyDownEvent, ObjectFit, ParentElement as _,
    Render, RenderImage, Styled as _, StyledImage as _, Subscription, Window, WindowBounds,
    WindowDecorations, WindowOptions, div, img, prelude::FluentBuilder as _, px, size,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Root, Sizable as _, StyledExt as _, TitleBar, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{DialogAction, DialogClose, DialogFooter},
    h_flex,
    input::{Input, InputState},
    notification::NotificationType,
    v_flex,
};
use image::{DynamicImage, ImageDecoder as _, imageops::FilterType};
use nsh_platform_gpui::titlebar_options;
use serde_json::json;
use vibex_backend::{BackendFacade, MutationRequest};
use vibex_core::{
    InstalledPlugin, PLUGIN_MAX_ARCHIVE_BYTES, PLUGIN_MAX_ICON_BYTES, PluginCustomEditorPriority,
    PluginDetailRequest, PluginHookRule, PluginId, PluginLifecycleState, PluginLocalAttachRequest,
    PluginManifest, PluginPermissionsUpdateRequest, PluginSecretSetRequest,
    PluginSetEnabledRequest, PluginSlotKind, PluginStarterTemplate, PluginUiBundleRequest,
    PluginViewContribution, TimelineLiveEvent, TimelinePayload, ToolCallStatus, VibexSessionId,
    WorkspaceId, is_safe_plugin_relative_path, is_safe_plugin_svg_bytes,
};

use crate::app::VibexWorkbench;
use crate::gpui_ext::defer_window_activation;
use crate::locale;
use crate::platform::open_external_url;
use crate::plugin_host::{
    EffectivePluginGrants, PLUGIN_DEFAULT_MAX_FLOATING_WINDOWS, PluginDevWatchEvent,
    PluginDiagnosticLevel, PluginDiagnosticsRegistry, PluginHost, PluginSessionSnapshot,
    PluginThemeSnapshot, PluginUiHostAction, PluginViewMount, PluginViewMountEvent,
    PluginWorkspaceSnapshot,
};

/// Stable composite key identifying one mounted plugin view instance.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PluginSlotKey {
    pub plugin_id: PluginId,
    pub view_id: String,
}

impl PluginSlotKey {
    pub fn new(plugin_id: PluginId, view_id: impl Into<String>) -> Self {
        Self {
            plugin_id,
            view_id: view_id.into(),
        }
    }

    pub fn persisted_id(&self) -> String {
        format!("plugin:{}:{}", self.plugin_id.as_str(), self.view_id)
    }
}

/// Summary descriptor for one contributed plugin view available in a slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSlotEntry {
    pub key: PluginSlotKey,
    pub plugin_name: String,
    pub view_title: String,
    pub slot: PluginSlotKind,
}

/// Command palette entry contributed by an enabled plugin (manifest-declared
/// or dynamically registered via `vibex.ui.registerCommand`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginCommandItem {
    pub plugin_id: PluginId,
    pub plugin_name: String,
    pub command_id: String,
    pub title: String,
    pub shortcut: Option<String>,
    pub icon: Option<String>,
}

/// Context or toolbar menu action contributed by an enabled plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMenuActionItem {
    pub plugin_id: PluginId,
    pub plugin_name: String,
    pub command_id: String,
    pub title: String,
    pub location: String,
}

/// Matched custom editor association for an opened workspace file path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginCustomEditorMatch {
    pub plugin_id: PluginId,
    pub plugin_name: String,
    pub editor_id: String,
    pub title: String,
    pub entry: String,
    pub priority: PluginCustomEditorPriority,
}

/// Decoded icon for one plugin or view slot:
/// - [`PluginSlotIcon::MonochromeSvg`] renders via GPUI [`Icon`] (`paint_svg`,
///   2× supersampled alpha mask) so it matches built-in monochrome icons in
///   crispness and adapts automatically to light, dark, and custom themes.
/// - [`PluginSlotIcon::PolychromeSvg`] keeps sanitized SVG bytes and
///   rasterizes on demand at exact `2 × device_px` via a window-cached GPUI
///   [`Asset`], preventing un-mipped GPU downscaling blur across 1×–3× DPI.
/// - [`PluginSlotIcon::Raster`] keeps a bounded [`DynamicImage`] and resamples
///   on demand with `Lanczos3` to `<= 2 × device_px` via a window-cached GPUI
///   [`Asset`].
#[derive(Clone)]
pub enum PluginSlotIcon {
    MonochromeSvg(Arc<[u8]>),
    PolychromeSvg {
        fingerprint: u64,
        bytes: Arc<[u8]>,
    },
    Raster {
        fingerprint: u64,
        image: Arc<DynamicImage>,
    },
}

/// Optional Light/Dark/default icon set for one plugin or view slot so
/// full-color icons can also adapt cleanly when switching between Light and
/// Dark themes.
#[derive(Clone, Default)]
pub struct ThemedPluginSlotIcon {
    pub default: Option<PluginSlotIcon>,
    pub light: Option<PluginSlotIcon>,
    pub dark: Option<PluginSlotIcon>,
}

impl ThemedPluginSlotIcon {
    pub fn is_empty(&self) -> bool {
        self.default.is_none() && self.light.is_none() && self.dark.is_none()
    }

    pub fn for_theme(&self, dark_mode: bool) -> Option<PluginSlotIcon> {
        if dark_mode {
            self.dark
                .clone()
                .or_else(|| self.default.clone())
                .or_else(|| self.light.clone())
        } else {
            self.light
                .clone()
                .or_else(|| self.default.clone())
                .or_else(|| self.dark.clone())
        }
    }
}

/// Optional Light/Dark/default `data:` URIs for `nsh` surfaces (such as Command
/// Palette) that render plugin icons directly from a snapshot.
#[derive(Clone, Default)]
pub struct ThemedPluginIconUris {
    pub default: Option<String>,
    pub light: Option<String>,
    pub dark: Option<String>,
}

impl ThemedPluginIconUris {
    pub fn for_theme(&self, dark_mode: bool) -> Option<&str> {
        if dark_mode {
            self.dark
                .as_deref()
                .or(self.default.as_deref())
                .or(self.light.as_deref())
        } else {
            self.light
                .as_deref()
                .or(self.default.as_deref())
                .or(self.dark.as_deref())
        }
    }
}

/// Cached decoded icon variants for one plugin or view slot so `render` never
/// touches the filesystem or runs SVG/image decoding.
#[derive(Clone)]
struct CachedPluginSlotIcon {
    fingerprint: String,
    icons: ThemedPluginSlotIcon,
    data_uris: ThemedPluginIconUris,
}

/// Standalone bounded GPUI window hosting one `FloatingWindow` plugin view.
struct PluginFloatingWindow {
    title: String,
    icon: Option<ThemedPluginSlotIcon>,
    mount: Entity<PluginViewMount>,
}

impl PluginFloatingWindow {
    fn new(
        title: String,
        icon: Option<ThemedPluginSlotIcon>,
        mount: Entity<PluginViewMount>,
    ) -> Self {
        Self { title, icon, mount }
    }
}

impl Drop for PluginFloatingWindow {
    fn drop(&mut self) {
        // `AppView`'s own Drop stops the QuickJS engine when the last Entity
        // handle drops; explicitly kept lightweight here.
    }
}

impl Render for PluginFloatingWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let dark_mode = theme.mode.is_dark();
        let mount_for_close = self.mount.clone();
        let header_icon = self
            .icon
            .as_ref()
            .and_then(|icon| icon.for_theme(dark_mode))
            .map(|icon| render_slot_icon_or_puzzle(Some(icon), 15.0, 3.5, theme));
        v_flex()
            .size_full()
            .bg(theme.background)
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    mount_for_close.read(cx).stop(cx);
                    window.remove_window();
                }
            })
            .child(
                TitleBar::new().child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .px(px(12.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .when_some(header_icon, |this, el| this.child(el))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(theme.foreground)
                                        .truncate()
                                        .child(self.title.clone()),
                                ),
                        ),
                ),
            )
            .child(div().flex_1().size_full().child(self.mount.clone()))
    }
}

/// Owns all mounted `nsh(js)` plugin surfaces across desktop extension slots.
pub struct PluginSlotManager {
    pub host: PluginHost,
    pub installed: Vec<InstalledPlugin>,
    pub grants_by_plugin: HashMap<String, BTreeMap<String, bool>>,
    pub mounts: HashMap<PluginSlotKey, Entity<PluginViewMount>>,
    pub mount_subs: HashMap<PluginSlotKey, Subscription>,
    slot_icons: HashMap<PluginSlotKey, CachedPluginSlotIcon>,
    plugin_icons: HashMap<PluginId, CachedPluginSlotIcon>,
    pub active_right_rail: Option<PluginSlotKey>,
    pub closing_right_rail: Option<PluginSlotKey>,
    pub closing_dispose_right_rail: bool,
    pub open_workbench_tabs: Vec<PluginSlotKey>,
    pub active_workbench_tab: Option<PluginSlotKey>,
    pub active_bot_stage: Option<PluginSlotKey>,
    pub active_bot_inspector: Option<PluginSlotKey>,
    pub active_settings_page: Option<PluginSlotKey>,
    pub floating_windows: HashMap<PluginSlotKey, AnyWindowHandle>,
    pub status_badges: HashMap<String, String>,
    pub registered_commands: HashMap<(PluginId, String), String>,
    pub loaded_hooks: HashMap<String, Vec<PluginHookRule>>,
    pub timeline_subscribers: HashSet<PluginSlotKey>,
    pub refresh_generation: u64,
    pub(crate) live_theme_authoring: Option<LiveThemeAuthoringSession>,
}

/// Lifecycle phase of an AI theme-plugin authoring session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveThemeAuthoringStage {
    /// Prompt was just submitted; Vibex keeps its pre-send skin untouched until
    /// the AI actually begins working.
    WaitingForAiStart,
    /// AI is actively working on the theme plugin; Vibex has put on the starter
    /// template (or existing theme) and live-updates step by step on every
    /// valid edit.
    ActivePreview,
    /// AI finished a turn and the final generated theme has been persisted as
    /// Vibex's active theme. Subsequent follow-up edits in the same session
    /// continue live-updating unless the user manually switches themes.
    Committed,
}

/// Tracks one active AI theme-plugin creation/refinement session so Vibex's
/// skin evolves smoothly from unchanged -> template -> progressive live steps
/// -> committed final theme.
#[derive(Debug, Clone)]
pub(crate) struct LiveThemeAuthoringSession {
    pub session_id: VibexSessionId,
    pub plugin_id: Option<PluginId>,
    pub plugin_slug: String,
    pub directory: Option<PathBuf>,
    pub is_local: bool,
    pub stage: LiveThemeAuthoringStage,
    pub held_theme_pair: (String, String),
    pub commit_generation: u64,
    pub user_overrode_theme: bool,
}

pub(crate) fn timeline_payload_indicates_ai_work(payload: &TimelinePayload) -> bool {
    matches!(
        payload,
        TimelinePayload::Reasoning(_)
            | TimelinePayload::Plan(_)
            | TimelinePayload::Goal(_)
            | TimelinePayload::ToolCall(_)
            | TimelinePayload::Command(_)
            | TimelinePayload::FileOperation(_)
            | TimelinePayload::AgentMessageDelta(_)
            | TimelinePayload::AgentMessage(_)
            | TimelinePayload::TodoUpdate(_)
            | TimelinePayload::ImageGeneration(_)
    )
}

fn read_validated_local_plugin_manifest(directory: &Path) -> Option<PluginManifest> {
    const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
    let raw = crate::plugin_host::router::read_regular_file_utf8_bounded(
        &directory.join("vibex-plugin.json"),
        MAX_MANIFEST_BYTES,
    )
    .ok()?;
    let manifest: PluginManifest = serde_json::from_str(&raw).ok()?;
    let findings = manifest.validate();
    if findings
        .iter()
        .any(|f| f.severity == vibex_core::PluginCheckSeverity::Error)
    {
        return None;
    }
    Some(manifest)
}

/// Computes the desired `"visibility"` boolean for each mounted slot of a
/// plugin. Actively shown slots are always visible. When none of a plugin's
/// mounted slots is actively shown but the plugin currently displays a live
/// status bar badge, one kept-alive mount (preferring `RightRail`) stays
/// visible so background timers/tickers continue updating the composer footer.
fn resolve_plugin_mount_visibility(
    slots: &[(PluginSlotKey, PluginSlotKind, bool)],
    has_active_status_badge: bool,
) -> Vec<(PluginSlotKey, bool)> {
    let any_active = slots.iter().any(|(_, _, active)| *active);
    let badge_keeper = if !any_active && has_active_status_badge {
        slots
            .iter()
            .find(|(_, kind, _)| *kind == PluginSlotKind::RightRail)
            .or_else(|| slots.first())
            .map(|(key, _, _)| key)
    } else {
        None
    };
    slots
        .iter()
        .map(|(key, _, active)| (key.clone(), *active || badge_keeper == Some(key)))
        .collect()
}

impl PluginSlotManager {
    pub fn new(
        home_dir: Option<PathBuf>,
    ) -> (
        Self,
        UnboundedReceiver<PluginUiHostAction>,
        UnboundedReceiver<PluginDevWatchEvent>,
    ) {
        let (ui_tx, ui_rx) = mpsc::unbounded();
        let (watch_tx, watch_rx) = mpsc::unbounded();
        let manager = Self {
            host: PluginHost::new(home_dir, ui_tx, watch_tx),
            installed: Vec::new(),
            grants_by_plugin: HashMap::new(),
            mounts: HashMap::new(),
            mount_subs: HashMap::new(),
            slot_icons: HashMap::new(),
            plugin_icons: HashMap::new(),
            active_right_rail: None,
            closing_right_rail: None,
            closing_dispose_right_rail: false,
            open_workbench_tabs: Vec::new(),
            active_workbench_tab: None,
            active_bot_stage: None,
            active_bot_inspector: None,
            active_settings_page: None,
            floating_windows: HashMap::new(),
            status_badges: HashMap::new(),
            registered_commands: HashMap::new(),
            loaded_hooks: HashMap::new(),
            timeline_subscribers: HashSet::new(),
            refresh_generation: 0,
            live_theme_authoring: None,
        };
        (manager, ui_rx, watch_rx)
    }

    pub fn diagnostics(&self) -> PluginDiagnosticsRegistry {
        self.host.diagnostics.clone()
    }

    pub fn set_home_dir(&mut self, home_dir: Option<PathBuf>) {
        self.host.set_home_dir(home_dir);
    }

    pub fn set_active_workspace(&self, ws: Option<PluginWorkspaceSnapshot>, cx: &App) {
        {
            let current = self
                .host
                .shared
                .active_workspace
                .read()
                .unwrap_or_else(|e| e.into_inner());
            if *current == ws {
                return;
            }
        }
        let payload = ws.as_ref().map(|w| {
            json!({
                "workspaceId": w.workspace_id.as_str(),
                "projectName": w.project_name,
                "rootPath": w.root_path.to_string_lossy(),
            })
        });
        self.host.shared.set_active_workspace(ws);
        let event_payload = payload.unwrap_or(json!(null));
        for mount in self.mounts.values() {
            mount
                .read(cx)
                .push_host_event("workspace.changed", event_payload.clone());
        }
        self.push_matching_event_hooks("workspace.changed", &event_payload, cx);
    }

    pub fn set_active_session(&self, session: Option<PluginSessionSnapshot>, cx: &App) {
        {
            let current = self
                .host
                .shared
                .active_session
                .read()
                .unwrap_or_else(|e| e.into_inner());
            if *current == session {
                return;
            }
        }
        let payload = session.as_ref().map(|s| {
            json!({
                "sessionId": s.session_id,
                "mode": s.mode,
                "title": s.title,
                "workspaceId": s.workspace_id,
            })
        });
        self.host.shared.set_active_session(session);
        let event_payload = payload.unwrap_or(json!(null));
        for mount in self.mounts.values() {
            mount
                .read(cx)
                .push_host_event("session.changed", event_payload.clone());
        }
        self.push_matching_event_hooks("session.changed", &event_payload, cx);
    }

    fn push_matching_event_hooks(&self, event_name: &str, payload: &serde_json::Value, _cx: &App) {
        self.enqueue_hook_event(event_name, payload.clone());
    }

    /// Enqueues a declarative `contributes.hooks` event onto the UI host
    /// channel when at least one enabled plugin subscribes to `event_name`.
    pub fn enqueue_hook_event(&self, event_name: &str, payload: serde_json::Value) {
        if crate::is_safe_mode() || self.loaded_hooks.is_empty() {
            return;
        }
        let has_match = self
            .loaded_hooks
            .values()
            .any(|rules| rules.iter().any(|rule| rule.event == event_name));
        if !has_match {
            return;
        }
        let _ = self
            .host
            .ui_tx
            .unbounded_send(PluginUiHostAction::TriggerHook {
                event_name: event_name.to_owned(),
                payload,
            });
    }

    /// Builds the lightweight custom-editor and `file_tree_context` menu
    /// projection mirrored into `CodeWorkbench` / `CodeRightRail`.
    pub(crate) fn workbench_extensions_snapshot(
        &self,
    ) -> crate::code_workbench::PluginWorkbenchExtensionsSnapshot {
        if crate::is_safe_mode() {
            return crate::code_workbench::PluginWorkbenchExtensionsSnapshot::default();
        }
        let mut custom_editors = Vec::new();
        let mut file_tree_menus = Vec::new();
        for plugin in &self.installed {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled {
                continue;
            }
            for editor in &plugin.manifest.contributes.custom_editors {
                custom_editors.push(crate::code_workbench::PluginCustomEditorDescriptor {
                    plugin_id: plugin.plugin_id.clone(),
                    plugin_name: plugin.display_name.clone(),
                    editor_id: editor.id.clone(),
                    title: editor.title.clone(),
                    file_patterns: editor.file_patterns.clone(),
                    priority: editor.priority,
                });
            }
            for menu in &plugin.manifest.contributes.menus {
                if !menu.location.eq_ignore_ascii_case("file_tree_context") {
                    continue;
                }
                let title = plugin
                    .manifest
                    .contributes
                    .commands
                    .iter()
                    .find(|c| c.id == menu.command)
                    .map(|c| c.title.clone())
                    .unwrap_or_else(|| menu.command.clone());
                file_tree_menus.push(crate::code_workbench::PluginFileMenuEntry {
                    plugin_id: plugin.plugin_id.clone(),
                    command_id: menu.command.clone(),
                    title,
                    when: menu.when.clone(),
                });
            }
        }
        crate::code_workbench::PluginWorkbenchExtensionsSnapshot {
            custom_editors,
            file_tree_menus,
        }
    }

    /// Broadcasts a timeline update event to every live mounted plugin view
    /// that opted in via `vibex.agent.subscribeTimeline`.
    pub fn notify_timeline_update(&self, session_id: &str, payload: serde_json::Value, cx: &App) {
        if crate::is_safe_mode() || self.timeline_subscribers.is_empty() {
            return;
        }
        let body = json!({
            "sessionId": session_id,
            "payload": payload,
        });
        for key in &self.timeline_subscribers {
            if let Some(mount) = self.mounts.get(key) {
                mount
                    .read(cx)
                    .push_host_event("agent.timeline.updated", body.clone());
            }
        }
    }

    pub fn set_current_theme(&self, theme: Option<PluginThemeSnapshot>, cx: &App) {
        {
            let current = self
                .host
                .shared
                .current_theme
                .read()
                .unwrap_or_else(|e| e.into_inner());
            if *current == theme {
                return;
            }
        }
        let payload = theme.as_ref().map(|t| {
            json!({
                "themeId": t.theme_id,
                "mode": t.mode,
                "isDark": t.is_dark,
                "catalogGeneration": t.catalog_generation,
                "reducedMotion": t.reduced_motion,
                "ambientShaderAllowed": !t.reduced_motion,
            })
        });
        self.host.shared.set_current_theme(theme);
        for mount in self.mounts.values() {
            mount
                .read(cx)
                .push_host_event("theme.changed", payload.clone().unwrap_or(json!(null)));
        }
    }

    /// Pushes a `settings.changed` host event to every currently mounted view
    /// owned by `plugin_id` so live panels refresh when settings or keychain
    /// secrets are saved in Config Center.
    pub fn notify_plugin_settings_changed(&self, plugin_id: &str, cx: &App) {
        let payload = json!({ "pluginId": plugin_id });
        for (key, mount) in &self.mounts {
            if key.plugin_id.as_str() == plugin_id {
                mount
                    .read(cx)
                    .push_host_event("settings.changed", payload.clone());
            }
        }
    }

    /// Replaces the cached installed plugin inventory, updates local dev
    /// watchers, and disposes any mounted views for plugins that were disabled,
    /// uninstalled, or blocked by a security advisory.
    ///
    /// Returns the list of still-mounted plugin IDs whose effective permission
    /// grants or active version changed so callers can hot-reload them in place
    /// immediately (ensuring permission revocations take effect right away).
    pub fn sync_installed(
        &mut self,
        installed: Vec<InstalledPlugin>,
        grants: HashMap<String, BTreeMap<String, bool>>,
        cx: &mut App,
    ) -> Vec<PluginId> {
        if crate::is_safe_mode() {
            let all_keys: Vec<PluginSlotKey> = self.mounts.keys().cloned().collect();
            for key in all_keys {
                self.dispose_slot_mount(&key, cx);
            }
            self.loaded_hooks.clear();
            self.registered_commands.clear();
            self.timeline_subscribers.clear();
            self.status_badges.clear();
            self.host.clear_kv_stores();
            self.host.sync_dev_watchers(&[]);
            self.installed = installed;
            self.grants_by_plugin = grants;
            return Vec::new();
        }

        let enabled_ids: HashMap<String, &InstalledPlugin> = installed
            .iter()
            .filter(|p| p.lifecycle_state == PluginLifecycleState::Enabled)
            .map(|p| (p.plugin_id.as_str().to_owned(), p))
            .collect();

        let keys_to_remove: Vec<PluginSlotKey> = self
            .mounts
            .keys()
            .filter(|key| !enabled_ids.contains_key(key.plugin_id.as_str()))
            .cloned()
            .collect();
        for key in keys_to_remove {
            self.dispose_slot_mount(&key, cx);
        }

        self.registered_commands
            .retain(|(pid, _), _| enabled_ids.contains_key(pid.as_str()));
        self.timeline_subscribers
            .retain(|key| enabled_ids.contains_key(key.plugin_id.as_str()));
        self.status_badges
            .retain(|pid, _| enabled_ids.contains_key(pid));
        self.host
            .kv_stores
            .retain_plugins(|pid| enabled_ids.contains_key(pid.as_str()));

        let mut next_hooks: HashMap<String, Vec<PluginHookRule>> = HashMap::new();
        for plugin in &installed {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled
                || plugin.manifest.contributes.hooks.is_empty()
            {
                continue;
            }
            if let Some(dir) = self.host.resolve_asset_dir(plugin) {
                let rules = crate::plugin_host::load_plugin_hooks(&dir, &plugin.manifest);
                if !rules.is_empty() {
                    next_hooks.insert(plugin.plugin_id.as_str().to_owned(), rules);
                }
            }
        }
        self.loaded_hooks = next_hooks;

        let prev_versions: HashMap<&str, (&str, &str)> = self
            .installed
            .iter()
            .map(|p| {
                (
                    p.plugin_id.as_str(),
                    (
                        p.installed_version.as_str(),
                        p.active_content_sha256.as_str(),
                    ),
                )
            })
            .collect();

        let mut reload_plugin_ids: Vec<PluginId> = Vec::new();
        for key in self.mounts.keys() {
            let pid_str = key.plugin_id.as_str();
            if reload_plugin_ids.contains(&key.plugin_id) {
                continue;
            }
            let grants_changed = self.grants_by_plugin.get(pid_str) != grants.get(pid_str);
            let version_changed = enabled_ids.get(pid_str).is_some_and(|next| {
                prev_versions.get(pid_str)
                    != Some(&(
                        next.installed_version.as_str(),
                        next.active_content_sha256.as_str(),
                    ))
            });
            if grants_changed || version_changed {
                reload_plugin_ids.push(key.plugin_id.clone());
            }
        }

        let mut next_icons: HashMap<PluginSlotKey, CachedPluginSlotIcon> = HashMap::new();
        let mut next_plugin_icons: HashMap<PluginId, CachedPluginSlotIcon> = HashMap::new();
        for plugin in &installed {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled {
                continue;
            }
            let asset_dir = self.host.resolve_asset_dir(plugin);
            let manifest_default = non_empty_trimmed(plugin.manifest.icon.as_deref());
            let manifest_light = non_empty_trimmed(plugin.manifest.icon_light.as_deref());
            let manifest_dark = non_empty_trimmed(plugin.manifest.icon_dark.as_deref());
            if let Some(dir) = asset_dir.as_deref()
                && (manifest_default.is_some()
                    || manifest_light.is_some()
                    || manifest_dark.is_some())
            {
                let fingerprint = themed_icon_cache_fingerprint(
                    plugin,
                    dir,
                    manifest_default,
                    manifest_light,
                    manifest_dark,
                );
                if let Some(prev) = self.plugin_icons.get(&plugin.plugin_id)
                    && prev.fingerprint == fingerprint
                {
                    next_plugin_icons.insert(plugin.plugin_id.clone(), prev.clone());
                } else {
                    let (icons, data_uris) = load_confined_themed_plugin_slot_icon(
                        dir,
                        manifest_default,
                        manifest_light,
                        manifest_dark,
                    );
                    next_plugin_icons.insert(
                        plugin.plugin_id.clone(),
                        CachedPluginSlotIcon {
                            fingerprint,
                            icons,
                            data_uris,
                        },
                    );
                }
            } else if asset_dir.is_none() && plugin_declares_any_icon(plugin) {
                let remote_fp = remote_icon_cache_fingerprint(plugin);
                if let Some(prev) = self.plugin_icons.get(&plugin.plugin_id)
                    && prev.fingerprint == remote_fp
                {
                    next_plugin_icons.insert(plugin.plugin_id.clone(), prev.clone());
                }
            }
            for view in &plugin.manifest.contributes.views {
                let key = PluginSlotKey::new(plugin.plugin_id.clone(), view.id.clone());
                let view_default = non_empty_trimmed(view.icon.as_deref()).or(manifest_default);
                let view_light = non_empty_trimmed(view.icon_light.as_deref()).or(manifest_light);
                let view_dark = non_empty_trimmed(view.icon_dark.as_deref()).or(manifest_dark);
                if view_default.is_none() && view_light.is_none() && view_dark.is_none() {
                    continue;
                }
                let Some(dir) = asset_dir.as_deref() else {
                    continue;
                };
                let fingerprint =
                    themed_icon_cache_fingerprint(plugin, dir, view_default, view_light, view_dark);
                if let Some(prev) = self.slot_icons.get(&key)
                    && prev.fingerprint == fingerprint
                {
                    next_icons.insert(key, prev.clone());
                    continue;
                }
                if let Some(manifest_cached) = next_plugin_icons.get(&plugin.plugin_id)
                    && manifest_cached.fingerprint == fingerprint
                {
                    next_icons.insert(key, manifest_cached.clone());
                    continue;
                }
                let (icons, data_uris) =
                    load_confined_themed_plugin_slot_icon(dir, view_default, view_light, view_dark);
                next_icons.insert(
                    key,
                    CachedPluginSlotIcon {
                        fingerprint,
                        icons,
                        data_uris,
                    },
                );
            }
        }
        self.slot_icons = next_icons;
        self.plugin_icons = next_plugin_icons;

        self.host.sync_dev_watchers(&installed);
        self.installed = installed;
        self.grants_by_plugin = grants;
        reload_plugin_ids
    }

    /// Returns enabled plugins on a remote authority (no local `asset_dir`)
    /// whose icon has not yet been fetched and decoded for the active version.
    pub fn plugins_needing_remote_icons(&self) -> Vec<(PluginId, String)> {
        let mut out = Vec::new();
        for plugin in &self.installed {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled {
                continue;
            }
            if self.host.resolve_asset_dir(plugin).is_some() || !plugin_declares_any_icon(plugin) {
                continue;
            }
            let remote_fp = remote_icon_cache_fingerprint(plugin);
            if self
                .plugin_icons
                .get(&plugin.plugin_id)
                .is_some_and(|cached| cached.fingerprint == remote_fp)
            {
                continue;
            }
            out.push((plugin.plugin_id.clone(), remote_fp));
        }
        out
    }

    /// Caches decoded light/dark/default plugin icons fetched asynchronously
    /// over remote RPC.
    pub fn insert_remote_plugin_icon(
        &mut self,
        plugin_id: PluginId,
        fingerprint: String,
        icons: ThemedPluginSlotIcon,
        data_uris: ThemedPluginIconUris,
    ) {
        self.plugin_icons.insert(
            plugin_id,
            CachedPluginSlotIcon {
                fingerprint,
                icons,
                data_uris,
            },
        );
    }

    /// Returns the full themed icon set for a plugin view slot (used by
    /// long-lived floating windows so their titlebar icon switches live on
    /// dark/light changes).
    pub fn themed_icon_for_slot(&self, key: &PluginSlotKey) -> Option<ThemedPluginSlotIcon> {
        self.slot_icons
            .get(key)
            .filter(|cached| !cached.icons.is_empty())
            .map(|cached| cached.icons.clone())
            .or_else(|| {
                self.plugin_icons
                    .get(&key.plugin_id)
                    .filter(|cached| !cached.icons.is_empty())
                    .map(|cached| cached.icons.clone())
            })
    }

    /// Returns the cached decoded custom icon for a plugin view slot matching
    /// `dark_mode`, if the view or plugin manifest declared a valid icon asset.
    pub fn icon_for_slot(&self, key: &PluginSlotKey, dark_mode: bool) -> Option<PluginSlotIcon> {
        self.slot_icons
            .get(key)
            .and_then(|cached| cached.icons.for_theme(dark_mode))
            .or_else(|| self.icon_for_plugin(&key.plugin_id, dark_mode))
    }

    /// Returns the cached decoded custom icon for a plugin's manifest icon
    /// matching `dark_mode`.
    pub fn icon_for_plugin(&self, plugin_id: &PluginId, dark_mode: bool) -> Option<PluginSlotIcon> {
        self.plugin_icons
            .get(plugin_id)
            .and_then(|cached| cached.icons.for_theme(dark_mode))
    }

    /// Returns a `data:<mime>;base64,...` URI for a plugin's local or remote
    /// icon matching `dark_mode`, used by `nsh` surfaces such as Command
    /// Palette (`GlobalSearch`).
    pub fn icon_data_uri_for_plugin(&self, plugin_id: &PluginId, dark_mode: bool) -> Option<&str> {
        self.plugin_icons
            .get(plugin_id)
            .and_then(|cached| cached.data_uris.for_theme(dark_mode))
    }

    /// Returns all command palette entries contributed by enabled plugins
    /// (combining manifest `contributes.commands` and dynamically registered
    /// commands via `vibex.ui.registerCommand`).
    pub fn all_enabled_commands(&self) -> Vec<PluginCommandItem> {
        if crate::is_safe_mode() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for plugin in &self.installed {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled {
                continue;
            }
            for cmd in &plugin.manifest.contributes.commands {
                seen.insert((plugin.plugin_id.as_str().to_owned(), cmd.id.clone()));
                out.push(PluginCommandItem {
                    plugin_id: plugin.plugin_id.clone(),
                    plugin_name: plugin.display_name.clone(),
                    command_id: cmd.id.clone(),
                    title: cmd.title.clone(),
                    shortcut: cmd.shortcut.clone(),
                    icon: None,
                });
            }
        }
        for ((plugin_id, command_id), title) in &self.registered_commands {
            if seen.contains(&(plugin_id.as_str().to_owned(), command_id.clone())) {
                continue;
            }
            if let Some(plugin) = self.installed.iter().find(|p| {
                p.plugin_id == *plugin_id && p.lifecycle_state == PluginLifecycleState::Enabled
            }) {
                out.push(PluginCommandItem {
                    plugin_id: plugin_id.clone(),
                    plugin_name: plugin.display_name.clone(),
                    command_id: command_id.clone(),
                    title: title.clone(),
                    shortcut: None,
                    icon: None,
                });
            }
        }
        out
    }

    /// Returns all menu actions declared by enabled plugins for a given shell
    /// `location` (e.g., `"rightRail/header"`, `"session/toolbar"`).
    pub fn menus_for_location(&self, location: &str) -> Vec<PluginMenuActionItem> {
        if crate::is_safe_mode() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for plugin in &self.installed {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled {
                continue;
            }
            for menu in &plugin.manifest.contributes.menus {
                if menu.location != location {
                    continue;
                }
                let title = plugin
                    .manifest
                    .contributes
                    .commands
                    .iter()
                    .find(|c| c.id == menu.command)
                    .map(|c| c.title.clone())
                    .or_else(|| {
                        self.registered_commands
                            .get(&(plugin.plugin_id.clone(), menu.command.clone()))
                            .cloned()
                    })
                    .unwrap_or_else(|| menu.command.clone());
                out.push(PluginMenuActionItem {
                    plugin_id: plugin.plugin_id.clone(),
                    plugin_name: plugin.display_name.clone(),
                    command_id: menu.command.clone(),
                    title,
                    location: menu.location.clone(),
                });
            }
        }
        out
    }

    /// Returns all enabled plugin view contributions targeting `slot`.
    pub fn entries_for_slot(&self, slot: PluginSlotKind) -> Vec<PluginSlotEntry> {
        if crate::is_safe_mode() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for plugin in &self.installed {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled {
                continue;
            }
            for view in &plugin.manifest.contributes.views {
                if view.slot == slot {
                    out.push(PluginSlotEntry {
                        key: PluginSlotKey::new(plugin.plugin_id.clone(), view.id.clone()),
                        plugin_name: plugin.display_name.clone(),
                        view_title: view.title.clone(),
                        slot: view.slot,
                    });
                }
            }
        }
        out
    }

    /// Resolves all enabled plugin custom editors matching `relative_path` via
    /// glob patterns, ordering `Default` priority before `Option`.
    pub fn matching_custom_editors_for_path(
        &self,
        relative_path: &str,
    ) -> Vec<PluginCustomEditorMatch> {
        let normalized = relative_path.trim().replace('\\', "/");
        let file_name = std::path::Path::new(&normalized)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&normalized);
        let mut matches = Vec::new();
        for plugin in &self.installed {
            if plugin.lifecycle_state != PluginLifecycleState::Enabled {
                continue;
            }
            for editor in &plugin.manifest.contributes.custom_editors {
                let matched = editor.file_patterns.iter().any(|pat| {
                    glob::Pattern::new(pat)
                        .is_ok_and(|g| g.matches(&normalized) || g.matches(file_name))
                });
                if matched {
                    matches.push(PluginCustomEditorMatch {
                        plugin_id: plugin.plugin_id.clone(),
                        plugin_name: plugin.display_name.clone(),
                        editor_id: editor.id.clone(),
                        title: editor.title.clone(),
                        entry: editor.entry.clone(),
                        priority: editor.priority,
                    });
                }
            }
        }
        matches.sort_by_key(|m| match m.priority {
            PluginCustomEditorPriority::Default => 0u8,
            PluginCustomEditorPriority::Option => 1u8,
        });
        matches
    }

    /// Looks up an enabled plugin and either a declared view or custom editor
    /// projected as a view contribution.
    pub fn find_enabled_view_or_editor(
        &self,
        plugin_id: &PluginId,
        view_id: &str,
    ) -> Option<(&InstalledPlugin, PluginViewContribution)> {
        let plugin = self.installed.iter().find(|p| {
            p.plugin_id == *plugin_id && p.lifecycle_state == PluginLifecycleState::Enabled
        })?;
        if let Some(view) = plugin
            .manifest
            .contributes
            .views
            .iter()
            .find(|v| v.id == view_id)
        {
            return Some((plugin, view.clone()));
        }
        let editor = plugin
            .manifest
            .contributes
            .custom_editors
            .iter()
            .find(|e| e.id == view_id)?;
        Some((
            plugin,
            PluginViewContribution {
                id: editor.id.clone(),
                title: editor.title.clone(),
                slot: PluginSlotKind::CustomEditor,
                entry: editor.entry.clone(),
                icon: None,
                icon_light: None,
                icon_dark: None,
                supports_compact_mobile: false,
            },
        ))
    }

    /// Looks up an enabled plugin and one of its declared views.
    pub fn find_enabled_view(
        &self,
        plugin_id: &PluginId,
        view_id: &str,
    ) -> Option<(&InstalledPlugin, &PluginViewContribution)> {
        let plugin = self.installed.iter().find(|p| {
            p.plugin_id == *plugin_id && p.lifecycle_state == PluginLifecycleState::Enabled
        })?;
        let view = plugin
            .manifest
            .contributes
            .views
            .iter()
            .find(|v| v.id == view_id)?;
        Some((plugin, view))
    }

    /// Computes effective grants for an installed plugin using its explicitly
    /// approved grant map. Fails closed (denies all declared capabilities)
    /// when no persisted grants have been loaded for this plugin.
    pub fn effective_grants_for(&self, plugin: &InstalledPlugin) -> EffectivePluginGrants {
        let grants_map = self
            .grants_by_plugin
            .get(plugin.plugin_id.as_str())
            .cloned()
            .unwrap_or_default();
        EffectivePluginGrants::compute(
            &plugin.manifest,
            &grants_map,
            plugin.source_kind,
            &self.host.policy_ceiling,
        )
    }

    /// Returns whether `key` is currently shown in any primary plugin slot.
    pub fn is_slot_actively_shown(&self, key: &PluginSlotKey) -> bool {
        self.active_right_rail.as_ref() == Some(key)
            || self.closing_right_rail.as_ref() == Some(key)
            || self.active_workbench_tab.as_ref() == Some(key)
            || self.active_bot_stage.as_ref() == Some(key)
            || self.active_bot_inspector.as_ref() == Some(key)
            || self.active_settings_page.as_ref() == Some(key)
    }

    /// Returns whether `plugin_id` currently owns a non-empty status bar badge
    /// rendered in the composer footer.
    pub fn has_active_status_badge(&self, plugin_id: &PluginId) -> bool {
        self.status_badges
            .get(plugin_id.as_str())
            .is_some_and(|badge| !badge.trim().is_empty())
    }

    /// Synchronizes `"visibility"` (`"visible"` / `"hidden"`) across all
    /// mounted views of `plugin_id`.
    ///
    /// Actively shown slots are always visible. When a plugin currently owns a
    /// live status bar badge (`vibex.ui.setStatusBadge`) and none of its
    /// mounted slots is open, one kept-alive mount (preferring `RightRail`)
    /// remains `"visible"` so background timers/tickers keep updating the
    /// composer footer until the badge is cleared.
    pub fn reconcile_plugin_visibility(&self, plugin_id: &PluginId, cx: &mut App) {
        let mut plugin_keys: Vec<PluginSlotKey> = self
            .mounts
            .keys()
            .filter(|k| &k.plugin_id == plugin_id)
            .cloned()
            .collect();
        if plugin_keys.is_empty() {
            return;
        }
        plugin_keys.sort_by(|a, b| a.view_id.cmp(&b.view_id));

        let slots: Vec<(PluginSlotKey, PluginSlotKind, bool)> = plugin_keys
            .into_iter()
            .filter_map(|key| {
                let kind = self.mounts.get(&key)?.read(cx).slot;
                let active = self.is_slot_actively_shown(&key);
                Some((key, kind, active))
            })
            .collect();
        let resolved =
            resolve_plugin_mount_visibility(&slots, self.has_active_status_badge(plugin_id));
        for (key, should_be_visible) in resolved {
            if let Some(mount) = self.mounts.get(&key) {
                mount.update(cx, |m, cx| m.set_visible(should_be_visible, cx));
            }
        }
    }

    /// Moves the active right-rail plugin into a transient closing state so the
    /// docked slide-out collapse animation keeps painting the plugin's own
    /// surface instead of flashing native Files/Git panels while closing.
    pub fn begin_right_rail_close(&mut self, dispose_on_finish: bool) {
        if let Some(key) = self.active_right_rail.take() {
            self.closing_right_rail = Some(key);
            self.closing_dispose_right_rail = dispose_on_finish;
        }
    }

    /// Finalizes a pending right-rail plugin collapse once the docked slide-out
    /// animation completes (either reconciling visibility or disposing the
    /// mount).
    pub fn finish_right_rail_close(&mut self, cx: &mut App) {
        let dispose = self.closing_dispose_right_rail;
        self.closing_dispose_right_rail = false;
        if let Some(key) = self.closing_right_rail.take() {
            if dispose {
                self.dispose_slot_mount(&key, cx);
            } else {
                self.reconcile_plugin_visibility(&key.plugin_id, cx);
            }
        }
    }

    /// Deactivates the currently active right-rail plugin mount without
    /// destroying its state, and clears any closing transition immediately
    /// (used when switching directly to another native right-rail panel).
    pub fn deactivate_right_rail(&mut self, cx: &mut App) {
        self.finish_right_rail_close(cx);
        if let Some(key) = self.active_right_rail.take() {
            self.reconcile_plugin_visibility(&key.plugin_id, cx);
        }
    }

    /// Stops and removes a single mounted plugin view and closes any floating
    /// window hosting it.
    pub fn dispose_slot_mount(&mut self, key: &PluginSlotKey, cx: &mut App) {
        if self.active_right_rail.as_ref() == Some(key) {
            self.active_right_rail = None;
        }
        if self.closing_right_rail.as_ref() == Some(key) {
            self.closing_right_rail = None;
            self.closing_dispose_right_rail = false;
        }
        if self.active_workbench_tab.as_ref() == Some(key) {
            self.active_workbench_tab = None;
        }
        self.open_workbench_tabs.retain(|k| k != key);
        if self.active_workbench_tab.is_none() {
            self.active_workbench_tab = self.open_workbench_tabs.last().cloned();
        }
        if self.active_bot_stage.as_ref() == Some(key) {
            self.active_bot_stage = None;
        }
        if self.active_bot_inspector.as_ref() == Some(key) {
            self.active_bot_inspector = None;
        }
        if self.active_settings_page.as_ref() == Some(key) {
            self.active_settings_page = None;
        }
        if let Some(handle) = self.floating_windows.remove(key) {
            let _ = handle.update(cx, |_, window, _| {
                window.remove_window();
            });
        }
        self.mount_subs.remove(key);
        self.timeline_subscribers.remove(key);
        if let Some(mount) = self.mounts.remove(key) {
            mount.read(cx).stop(cx);
        }
        if let Some((_, replacement)) = self
            .mounts
            .iter()
            .find(|(other_key, _)| other_key.plugin_id == key.plugin_id)
        {
            self.host
                .tool_bridge
                .register_live_channel(&key.plugin_id, replacement.read(cx).host_channel());
            self.reconcile_plugin_visibility(&key.plugin_id, cx);
        } else {
            self.host
                .tool_bridge
                .unregister_live_channel(&key.plugin_id);
        }
    }

    /// Stops all mounted plugin VMs for a plugin (e.g. disable / uninstall).
    pub fn dispose_plugin(&mut self, plugin_id: &PluginId, cx: &mut App) {
        let keys: Vec<PluginSlotKey> = self
            .mounts
            .keys()
            .filter(|k| &k.plugin_id == plugin_id)
            .cloned()
            .collect();
        for key in keys {
            self.dispose_slot_mount(&key, cx);
        }
        self.status_badges.remove(plugin_id.as_str());
        self.loaded_hooks.remove(plugin_id.as_str());
        self.registered_commands
            .retain(|(pid, _), _| pid != plugin_id);
        self.timeline_subscribers
            .retain(|k| &k.plugin_id != plugin_id);
        self.host.tool_bridge.unregister_live_channel(plugin_id);
        self.host.tool_bridge.invalidate_warm_worker(plugin_id);
        self.host.evict_kv_store(plugin_id);
    }

    /// Tears down all mounted plugin views, floating windows, cached grants,
    /// status badges, and local dev watchers before switching between local
    /// and remote authorities so plugins never bleed across authorities.
    pub fn clear_all_for_authority_switch(&mut self, cx: &mut App) {
        self.refresh_generation = self.refresh_generation.wrapping_add(1);
        let keys: Vec<PluginSlotKey> = self.mounts.keys().cloned().collect();
        for key in keys {
            self.dispose_slot_mount(&key, cx);
        }
        for (_, handle) in self.floating_windows.drain() {
            let _ = handle.update(cx, |_, window, _| {
                window.remove_window();
            });
        }
        self.active_right_rail = None;
        self.closing_right_rail = None;
        self.closing_dispose_right_rail = false;
        self.open_workbench_tabs.clear();
        self.active_workbench_tab = None;
        self.active_bot_stage = None;
        self.active_bot_inspector = None;
        self.active_settings_page = None;
        self.installed.clear();
        self.grants_by_plugin.clear();
        self.slot_icons.clear();
        self.plugin_icons.clear();
        self.status_badges.clear();
        self.registered_commands.clear();
        self.loaded_hooks.clear();
        self.timeline_subscribers.clear();
        self.host.tool_bridge.clear_warm_workers();
        self.host.clear_kv_stores();
        self.host.set_home_dir(None);
        self.host.sync_dev_watchers(&[]);
    }

    /// Creates or retrieves the mounted [`PluginViewMount`] for `key` and
    /// hydrates its SHA-256 verified JS bundle asynchronously.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_mount(
        &mut self,
        key: &PluginSlotKey,
        backend: Option<Arc<BackendFacade>>,
        tokio_handle: Option<tokio::runtime::Handle>,
        reduced_motion: bool,
        window: &mut Window,
        cx: &mut Context<VibexWorkbench>,
    ) -> Option<Entity<PluginViewMount>> {
        if crate::is_safe_mode() {
            return None;
        }
        if let Some(existing) = self.mounts.get(key) {
            return Some(existing.clone());
        }

        let (plugin, view) = self.find_enabled_view_or_editor(&key.plugin_id, &key.view_id)?;
        let plugin = plugin.clone();
        let user_grants = self
            .grants_by_plugin
            .get(plugin.plugin_id.as_str())
            .cloned()
            .unwrap_or_default();
        let (grants, host_ctx) = self.host.build_context(
            &plugin,
            &user_grants,
            view.slot,
            view.id.clone(),
            backend.clone(),
            tokio_handle.clone(),
        );
        let asset_dir = self.host.resolve_asset_dir(&plugin);

        let mount = cx.new(|cx| {
            PluginViewMount::new(
                plugin.plugin_id.clone(),
                plugin.display_name.clone(),
                view.id.clone(),
                view.title.clone(),
                view.slot,
                view.entry.clone(),
                plugin.installed_version.clone(),
                asset_dir,
                host_ctx,
                reduced_motion,
                window,
                cx,
            )
        });

        let sub = cx.subscribe_in(
            &mount,
            window,
            |this, _, event: &PluginViewMountEvent, window, cx| {
                this.handle_plugin_mount_event(event.clone(), window, cx);
            },
        );
        self.mounts.insert(key.clone(), mount.clone());
        self.mount_subs.insert(key.clone(), sub);
        self.host
            .tool_bridge
            .register_live_channel(&plugin.plugin_id, mount.read(cx).host_channel());

        hydrate_mount_bundle(
            mount.clone(),
            plugin,
            view,
            grants,
            backend,
            tokio_handle,
            cx,
        );

        Some(mount)
    }

    /// Reloads an existing mounted view in place with fresh bundle bytes and
    /// effective grants.
    pub fn reload_mount(
        &mut self,
        key: &PluginSlotKey,
        backend: Option<Arc<BackendFacade>>,
        tokio_handle: Option<tokio::runtime::Handle>,
        cx: &mut Context<VibexWorkbench>,
    ) {
        let Some(mount) = self.mounts.get(key).cloned() else {
            return;
        };
        let Some((plugin, view)) = self.find_enabled_view_or_editor(&key.plugin_id, &key.view_id)
        else {
            return;
        };
        let plugin = plugin.clone();
        let user_grants = self
            .grants_by_plugin
            .get(plugin.plugin_id.as_str())
            .cloned()
            .unwrap_or_default();
        let (grants, host_ctx) = self.host.build_context(
            &plugin,
            &user_grants,
            view.slot,
            view.id.clone(),
            backend.clone(),
            tokio_handle.clone(),
        );
        mount.update(cx, |m, _| m.rebind_host_context(host_ctx));
        self.host
            .tool_bridge
            .invalidate_warm_worker(&plugin.plugin_id);
        self.host
            .diagnostics
            .record_reload(&plugin.plugin_id, &format!("Reloaded view `{}`", view.id));
        hydrate_mount_bundle(mount, plugin, view, grants, backend, tokio_handle, cx);
    }

    /// Opens a bounded standalone floating window for `(plugin_id, view_id)`,
    /// strictly enforcing `windows.maxCount` (hard ceiling 2).
    #[allow(clippy::too_many_arguments)]
    pub fn open_floating_window(
        &mut self,
        key: PluginSlotKey,
        title_override: Option<String>,
        width: Option<f32>,
        height: Option<f32>,
        backend: Option<Arc<BackendFacade>>,
        tokio_handle: Option<tokio::runtime::Handle>,
        reduced_motion: bool,
        cx: &mut Context<VibexWorkbench>,
    ) -> Result<(), String> {
        if crate::is_safe_mode() {
            return Err(
                "Safe mode active (--safe-mode): third-party plugin windows are disabled"
                    .to_owned(),
            );
        }
        let (plugin, view) = self
            .find_enabled_view(&key.plugin_id, &key.view_id)
            .ok_or_else(|| {
                format!(
                    "plugin view `{}:{}` is not enabled",
                    key.plugin_id, key.view_id
                )
            })?;
        let plugin = plugin.clone();
        let view = view.clone();
        let grants = self.effective_grants_for(&plugin);
        let max_windows = grants
            .max_windows
            .max(if view.slot == PluginSlotKind::FloatingWindow {
                1
            } else {
                0
            })
            .min(PLUGIN_DEFAULT_MAX_FLOATING_WINDOWS);
        if max_windows == 0 {
            return Err(
                "permission/plugin_capability_denied: floating windows not permitted".to_owned(),
            );
        }

        // Prune closed floating windows first.
        self.floating_windows
            .retain(|_, handle| handle.update(cx, |_, _, _| ()).is_ok());

        if let Some(existing) = self.floating_windows.get(&key) {
            defer_window_activation(*existing, cx, false, |_, _| {});
            return Ok(());
        }

        let open_for_plugin = self
            .floating_windows
            .keys()
            .filter(|k| k.plugin_id == key.plugin_id)
            .count();
        if open_for_plugin >= usize::from(max_windows) {
            return Err(format!(
                "permission/plugin_window_limit_reached: plugin `{}` reached its maximum of {max_windows} floating window(s)",
                key.plugin_id
            ));
        }

        let title =
            title_override.unwrap_or_else(|| format!("{} — {}", plugin.display_name, view.title));
        let win_w = width.unwrap_or(560.0).clamp(320.0, 1440.0);
        let win_h = height.unwrap_or(440.0).clamp(240.0, 1080.0);
        let asset_dir = self.host.resolve_asset_dir(&plugin);
        let user_grants = self
            .grants_by_plugin
            .get(plugin.plugin_id.as_str())
            .cloned()
            .unwrap_or_default();
        let (effective, host_ctx) = self.host.build_context(
            &plugin,
            &user_grants,
            PluginSlotKind::FloatingWindow,
            view.id.clone(),
            backend.clone(),
            tokio_handle.clone(),
        );

        let plugin_clone = plugin.clone();
        let view_clone = view.clone();
        let title_clone = title.clone();
        let floating_icon = self.themed_icon_for_slot(&key);
        let key_insert = key.clone();
        let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
        let open_task = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_decorations: Some(WindowDecorations::Client),
                titlebar: Some(titlebar_options(&title)),
                ..Default::default()
            },
            move |window, cx| {
                let mount = cx.new(|cx| {
                    PluginViewMount::new(
                        plugin_clone.plugin_id.clone(),
                        plugin_clone.display_name.clone(),
                        view_clone.id.clone(),
                        view_clone.title.clone(),
                        PluginSlotKind::FloatingWindow,
                        view_clone.entry.clone(),
                        plugin_clone.installed_version.clone(),
                        asset_dir,
                        host_ctx,
                        reduced_motion,
                        window,
                        cx,
                    )
                });
                hydrate_mount_bundle_on_app(
                    mount.clone(),
                    plugin_clone,
                    view_clone,
                    effective,
                    backend,
                    tokio_handle,
                    cx,
                );
                let root_view =
                    cx.new(|_| PluginFloatingWindow::new(title_clone, floating_icon, mount));
                cx.new(|cx| Root::new(root_view, window, cx))
            },
        );
        cx.spawn(async move |this, cx| {
            if let Ok(handle) = open_task.await {
                let _ = this.update(cx, |this, _| {
                    this.plugin_slots
                        .floating_windows
                        .insert(key_insert, handle.into());
                });
            }
        })
        .detach();
        Ok(())
    }

    /// Renders the active `RightRail` plugin view panel (painting
    /// `right-rail-surface`) with a compact header bar, keeping a closing
    /// plugin surface painted throughout the right rail's slide-out animation.
    pub fn render_right_rail_panel(&self, cx: &mut Context<VibexWorkbench>) -> Option<AnyElement> {
        let key = self
            .active_right_rail
            .as_ref()
            .or(self.closing_right_rail.as_ref())?;
        let mount = self.mounts.get(key)?.clone();
        let title = mount.read(cx).view_title.clone();
        let plugin_name = mount.read(cx).plugin_name.clone();
        let reload_key = key.clone();
        let header_menus: Vec<PluginMenuActionItem> = self
            .menus_for_location("rightRail/header")
            .into_iter()
            .filter(|m| m.plugin_id == key.plugin_id)
            .take(3)
            .collect();
        let theme = cx.theme();

        let mut header_actions = h_flex().items_center().gap(px(4.0));
        for (idx, item) in header_menus.into_iter().enumerate() {
            let pid = item.plugin_id.clone();
            let cid = item.command_id.clone();
            header_actions = header_actions.child(
                Button::new(("plugin-rail-menu-action", idx))
                    .ghost()
                    .xsmall()
                    .label(item.title)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch_plugin_command(
                            &pid,
                            &cid,
                            json!({ "source": "rightRail/header" }),
                            window,
                            cx,
                        );
                    })),
            );
        }
        header_actions = header_actions
            .child(
                Button::new("plugin-rail-reload")
                    .ghost()
                    .xsmall()
                    .label(locale::text("Reload", "重载", "重載"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.reload_plugin_slot(&reload_key, cx);
                    })),
            )
            .child(
                Button::new("plugin-rail-close")
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Close))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_right_rail(cx);
                    })),
            );

        let header_icon = render_slot_icon_or_puzzle(
            self.icon_for_slot(key, theme.mode.is_dark()),
            15.0,
            3.5,
            theme,
        );

        Some(
            v_flex()
                .size_full()
                .bg(theme.sidebar)
                .child(
                    h_flex()
                        .w_full()
                        .h(px(36.0))
                        .px(px(12.0))
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .child(header_icon)
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(theme.foreground)
                                        .truncate()
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(plugin_name),
                                ),
                        )
                        .child(header_actions),
                )
                .child(div().flex_1().size_full().child(mount))
                .into_any_element(),
        )
    }

    /// Renders a mounted `RightRail` plugin view inside an on-demand workbench
    /// tab (`RightWorkbenchStyle::UnifiedPanel`), omitting the outer rail's
    /// close button because the folder tab owns closing.
    pub fn render_right_rail_plugin_tab(
        &self,
        key: &PluginSlotKey,
        cx: &mut Context<VibexWorkbench>,
    ) -> Option<AnyElement> {
        let mount = self.mounts.get(key)?.clone();
        let title = mount.read(cx).view_title.clone();
        let plugin_name = mount.read(cx).plugin_name.clone();
        let reload_key = key.clone();
        let header_menus: Vec<PluginMenuActionItem> = self
            .menus_for_location("rightRail/header")
            .into_iter()
            .filter(|m| m.plugin_id == key.plugin_id)
            .take(3)
            .collect();
        let theme = cx.theme();

        let mut header_actions = h_flex().items_center().gap(px(4.0));
        for (idx, item) in header_menus.into_iter().enumerate() {
            let pid = item.plugin_id.clone();
            let cid = item.command_id.clone();
            header_actions = header_actions.child(
                Button::new(("plugin-tab-menu-action", idx))
                    .ghost()
                    .xsmall()
                    .label(item.title)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.dispatch_plugin_command(
                            &pid,
                            &cid,
                            json!({ "source": "rightRail/header" }),
                            window,
                            cx,
                        );
                    })),
            );
        }
        header_actions = header_actions.child(
            Button::new("plugin-tab-reload")
                .ghost()
                .xsmall()
                .label(locale::text("Reload", "重载", "重載"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.reload_plugin_slot(&reload_key, cx);
                })),
        );

        let header_icon = render_slot_icon_or_puzzle(
            self.icon_for_slot(key, theme.mode.is_dark()),
            15.0,
            3.5,
            theme,
        );

        Some(
            v_flex()
                .size_full()
                .bg(theme.background)
                .child(
                    h_flex()
                        .w_full()
                        .h(px(34.0))
                        .px(px(12.0))
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .child(header_icon)
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(theme.foreground)
                                        .truncate()
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(plugin_name),
                                ),
                        )
                        .child(header_actions),
                )
                .child(div().flex_1().size_full().child(mount))
                .into_any_element(),
        )
    }

    /// Renders compact status-bar plugin pills (`PluginSlotKind::StatusBar`
    /// views + live `vibex.ui.setStatusBadge` chips) and a quiet Safe Mode
    /// indicator when `--safe-mode` is active.
    pub fn render_status_bar_plugin_widgets(
        &self,
        cx: &mut Context<VibexWorkbench>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let mut pills: Vec<AnyElement> = Vec::new();
        if crate::is_safe_mode() {
            pills.push(
                div()
                    .id("plugin-safe-mode-badge")
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(theme.warning.opacity(0.16))
                    .text_xs()
                    .font_medium()
                    .text_color(theme.warning)
                    .child(locale::text("Safe Mode", "安全模式", "安全模式"))
                    .into_any_element(),
            );
            return pills;
        }

        let mut covered_plugins: HashSet<String> = HashSet::new();
        for (idx, entry) in self
            .entries_for_slot(PluginSlotKind::StatusBar)
            .into_iter()
            .take(4)
            .enumerate()
        {
            let pid_str = entry.key.plugin_id.as_str().to_owned();
            covered_plugins.insert(pid_str.clone());
            let label = self
                .status_badges
                .get(&pid_str)
                .cloned()
                .unwrap_or_else(|| entry.view_title.clone());
            let tooltip_text = format!("{} · {}", entry.plugin_name, entry.view_title);
            let click_pid = pid_str.clone();
            let preferred_view = self
                .installed
                .iter()
                .find(|p| p.plugin_id == entry.key.plugin_id)
                .and_then(|p| {
                    p.manifest
                        .contributes
                        .views
                        .iter()
                        .find(|v| v.slot == PluginSlotKind::RightRail)
                        .or_else(|| {
                            p.manifest
                                .contributes
                                .views
                                .iter()
                                .find(|v| v.slot == PluginSlotKind::FloatingWindow)
                        })
                        .map(|v| v.id.clone())
                })
                .unwrap_or_else(|| entry.key.view_id.clone());
            let widget_icon = self.icon_for_slot(&entry.key, theme.mode.is_dark());
            pills.push(
                Button::new(("plugin-statusbar-widget", idx))
                    .ghost()
                    .xsmall()
                    .tooltip(tooltip_text)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(render_slot_icon_or_puzzle(widget_icon, 13.0, 3.0, theme))
                            .child(div().text_xs().child(label)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_plugin_view_by_id(&click_pid, &preferred_view, window, cx);
                    }))
                    .into_any_element(),
            );
        }

        for (idx, (pid_str, badge)) in self.status_badges.iter().enumerate() {
            if covered_plugins.contains(pid_str) || badge.trim().is_empty() {
                continue;
            }
            let click_pid = pid_str.clone();
            let badge_plugin = self
                .installed
                .iter()
                .find(|p| p.plugin_id.as_str() == pid_str);
            let first_view = badge_plugin
                .and_then(|p| p.manifest.contributes.views.first().map(|v| v.id.clone()));
            let Some(view_id) = first_view else {
                continue;
            };
            let badge_icon =
                badge_plugin.and_then(|p| self.icon_for_plugin(&p.plugin_id, theme.mode.is_dark()));
            pills.push(
                Button::new(("plugin-statusbar-badge", idx))
                    .ghost()
                    .xsmall()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(render_slot_icon_or_puzzle(badge_icon, 13.0, 3.0, theme))
                            .child(div().text_xs().child(badge.clone())),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_plugin_view_by_id(&click_pid, &view_id, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        pills
    }

    /// Renders open `WorkbenchTab` plugin views inside a closable tab strip
    /// drawer when one or more workbench plugin tabs are open.
    pub fn render_workbench_plugin_pane(
        &self,
        cx: &mut Context<VibexWorkbench>,
    ) -> Option<AnyElement> {
        if self.open_workbench_tabs.is_empty() {
            return None;
        }
        let active_key = self
            .active_workbench_tab
            .as_ref()
            .or_else(|| self.open_workbench_tabs.first())?;
        let active_mount = self.mounts.get(active_key)?.clone();
        let theme = cx.theme();

        let mut tab_strip = h_flex()
            .w_full()
            .h(px(34.0))
            .px(px(8.0))
            .gap(px(4.0))
            .items_center()
            .bg(theme.tab_bar)
            .border_b_1()
            .border_color(theme.border);

        for (idx, tab_key) in self.open_workbench_tabs.iter().enumerate() {
            let selected = tab_key == active_key;
            let label = self
                .mounts
                .get(tab_key)
                .map(|m| m.read(cx).view_title.clone())
                .unwrap_or_else(|| tab_key.view_id.clone());
            let select_key = tab_key.clone();
            let close_key = tab_key.clone();
            let tab_icon = self.icon_for_slot(tab_key, theme.mode.is_dark());
            tab_strip = tab_strip.child(
                h_flex()
                    .id(("plugin-wb-tab", idx))
                    .h(px(26.0))
                    .px(px(8.0))
                    .gap(px(6.0))
                    .items_center()
                    .rounded(px(6.0))
                    .when(selected, |this| this.bg(theme.secondary))
                    .child(
                        Button::new(("plugin-wb-tab-btn", idx))
                            .ghost()
                            .xsmall()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(render_slot_icon_or_puzzle(tab_icon, 14.0, 3.5, theme))
                                    .child(div().text_xs().child(label)),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.activate_workbench_plugin_tab(select_key.clone(), cx);
                            })),
                    )
                    .child(
                        Button::new(("plugin-wb-tab-close", idx))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(IconName::Close))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_plugin_slot(&close_key, cx);
                            })),
                    ),
            );
        }

        Some(
            v_flex()
                .size_full()
                .bg(theme.background)
                .child(tab_strip)
                .child(div().flex_1().size_full().child(active_mount))
                .into_any_element(),
        )
    }

    /// Renders active `BotStage` or `BotInspector` plugin slot inside Bot mode
    /// without opening Project `CodeWorkbench`.
    pub fn render_bot_plugin_slot(&self, cx: &mut Context<VibexWorkbench>) -> Option<AnyElement> {
        let key = self
            .active_bot_stage
            .as_ref()
            .or(self.active_bot_inspector.as_ref())?;
        let mount = self.mounts.get(key)?.clone();
        let title = mount.read(cx).view_title.clone();
        let close_key = key.clone();
        let theme = cx.theme();
        let header_icon = self.icon_for_slot(key, theme.mode.is_dark());

        Some(
            v_flex()
                .w(px(380.0))
                .h_full()
                .flex_none()
                .bg(theme.sidebar)
                .border_l_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .w_full()
                        .h(px(36.0))
                        .px(px(12.0))
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .child(render_slot_icon_or_puzzle(header_icon, 15.0, 3.5, theme))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .text_color(theme.foreground)
                                        .truncate()
                                        .child(title),
                                ),
                        )
                        .child(
                            Button::new("plugin-bot-slot-close")
                                .ghost()
                                .xsmall()
                                .icon(Icon::new(IconName::Close))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.close_plugin_slot(&close_key, cx);
                                })),
                        ),
                )
                .child(div().flex_1().size_full().child(mount))
                .into_any_element(),
        )
    }

    /// Renders the active `SettingsPage` plugin view with a back-to-settings
    /// header when opened inside the Settings dialog.
    pub fn render_settings_plugin_page(
        &self,
        workbench: gpui::WeakEntity<VibexWorkbench>,
        cx: &App,
    ) -> Option<AnyElement> {
        let key = self.active_settings_page.as_ref()?;
        let mount = self.mounts.get(key)?.clone();
        let theme = cx.theme();
        let page_title = self
            .find_enabled_view(&key.plugin_id, &key.view_id)
            .map(|(plugin, view)| format!("{} · {}", plugin.display_name, view.title))
            .unwrap_or_else(|| key.view_id.clone());
        let back_wb = workbench;
        Some(
            v_flex()
                .size_full()
                .bg(theme.background)
                .child(
                    h_flex()
                        .w_full()
                        .h(px(40.0))
                        .px(px(14.0))
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    Button::new("plugin-settings-page-back")
                                        .ghost()
                                        .xsmall()
                                        .label(locale::text(
                                            "Back to Settings",
                                            "返回设置",
                                            "返回設定",
                                        ))
                                        .on_click(move |_, _, cx| {
                                            let _ = back_wb.update(cx, |this, cx| {
                                                if let Some(active) =
                                                    this.plugin_slots.active_settings_page.take()
                                                {
                                                    this.plugin_slots.reconcile_plugin_visibility(
                                                        &active.plugin_id,
                                                        cx,
                                                    );
                                                }
                                                cx.notify();
                                            });
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(theme.foreground)
                                        .child(page_title),
                                ),
                        ),
                )
                .child(div().flex_1().min_h_0().size_full().child(mount))
                .into_any_element(),
        )
    }

    /// Renders a compact footer strip inside the Settings dialog listing any
    /// enabled `SettingsPage` plugin views so users can open them in place.
    pub fn render_settings_plugin_pages_bar(
        &self,
        workbench: gpui::WeakEntity<VibexWorkbench>,
        cx: &App,
    ) -> Option<AnyElement> {
        let entries = self.entries_for_slot(PluginSlotKind::SettingsPage);
        if entries.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let mut row = h_flex()
            .w_full()
            .px(px(16.0))
            .py(px(8.0))
            .items_center()
            .gap(px(8.0))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(locale::text("Plugin settings:", "插件设置：", "外掛設定：")),
            );
        for (idx, entry) in entries.into_iter().enumerate() {
            let wb = workbench.clone();
            let pid = entry.key.plugin_id.as_str().to_owned();
            let vid = entry.key.view_id.clone();
            let entry_icon = self.icon_for_slot(&entry.key, theme.mode.is_dark());
            let label = format!("{} · {}", entry.plugin_name, entry.view_title);
            row = row.child(
                Button::new(("plugin-settings-entry", idx))
                    .ghost()
                    .xsmall()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(render_slot_icon_or_puzzle(entry_icon, 13.0, 3.0, theme))
                            .child(div().text_xs().child(label)),
                    )
                    .on_click(move |_, window, cx| {
                        let _ = wb.update(cx, |this, cx| {
                            this.open_plugin_view_by_id(&pid, &vid, window, cx);
                        });
                    }),
            );
        }
        Some(row.into_any_element())
    }
}

/// Hydrates verified UI bundle bytes via `PluginBackend::fetch_plugin_ui_bundle`
/// (with local dev fallback) off the GPUI thread and loads them into `mount`.
fn hydrate_mount_bundle(
    mount: Entity<PluginViewMount>,
    plugin: InstalledPlugin,
    view: PluginViewContribution,
    grants: EffectivePluginGrants,
    backend: Option<Arc<BackendFacade>>,
    tokio_handle: Option<tokio::runtime::Handle>,
    cx: &mut Context<VibexWorkbench>,
) {
    let version = plugin.installed_version.clone();
    let plugin_id = plugin.plugin_id.clone();
    let entry = view.entry.clone();
    let source_dir = plugin.source_uri.clone();
    let is_local = matches!(
        plugin.source_kind,
        vibex_core::PluginSourceKind::LocalDirectory | vibex_core::PluginSourceKind::AiAuthored
    );

    cx.spawn(async move |_this, cx| {
        let loaded = fetch_bundle_bytes_async(
            backend,
            tokio_handle,
            plugin_id,
            version.clone(),
            entry,
            is_local,
            source_dir,
        )
        .await;
        mount.update(cx, |m, cx| match loaded {
            Ok(bytes) => m.load_bundle(version, &bytes, &grants, true, cx),
            Err((code, msg)) => m.set_load_error(&code, &msg, cx),
        });
    })
    .detach();
}

fn hydrate_mount_bundle_on_app(
    mount: Entity<PluginViewMount>,
    plugin: InstalledPlugin,
    view: PluginViewContribution,
    grants: EffectivePluginGrants,
    backend: Option<Arc<BackendFacade>>,
    tokio_handle: Option<tokio::runtime::Handle>,
    cx: &mut App,
) {
    let version = plugin.installed_version.clone();
    let plugin_id = plugin.plugin_id.clone();
    let entry = view.entry.clone();
    let source_dir = plugin.source_uri.clone();
    let is_local = matches!(
        plugin.source_kind,
        vibex_core::PluginSourceKind::LocalDirectory | vibex_core::PluginSourceKind::AiAuthored
    );

    cx.spawn(async move |cx| {
        let loaded = fetch_bundle_bytes_async(
            backend,
            tokio_handle,
            plugin_id,
            version.clone(),
            entry,
            is_local,
            source_dir,
        )
        .await;
        mount.update(cx, |m, cx| match loaded {
            Ok(bytes) => m.load_bundle(version, &bytes, &grants, true, cx),
            Err((code, msg)) => m.set_load_error(&code, &msg, cx),
        });
    })
    .detach();
}

fn verify_plugin_ui_bundle_integrity(
    bundle: &vibex_core::PluginUiBundleBytes,
) -> Result<(), (String, String)> {
    use sha2::{Digest, Sha256};

    let expected = bundle.sha256.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err((
            "plugin_integrity_failed".to_owned(),
            format!(
                "plugin UI bundle `{}` v{} has an invalid SHA-256 digest",
                bundle.plugin_id.as_str(),
                bundle.version
            ),
        ));
    }
    let digest = Sha256::digest(&bundle.bytes);
    let mut actual = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut actual, "{byte:02x}");
    }
    if !actual.eq_ignore_ascii_case(expected) {
        return Err((
            "plugin_integrity_failed".to_owned(),
            format!(
                "plugin UI bundle `{}` v{} failed SHA-256 verification (expected {}, got {})",
                bundle.plugin_id.as_str(),
                bundle.version,
                expected,
                actual
            ),
        ));
    }
    Ok(())
}

/// Opens a local dev plugin UI bundle once without following symlinks or
/// blocking on FIFOs, verifies it is a regular file, and caps reads at
/// [`PLUGIN_MAX_ARCHIVE_BYTES`] (16 MiB).
fn read_local_dev_plugin_bundle(path: &Path) -> Result<Vec<u8>, (String, String)> {
    use std::io::Read as _;

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let lstat = fs::symlink_metadata(path)
            .map_err(|err| ("plugin_bundle_read_failed".to_owned(), err.to_string()))?;
        if lstat.file_type().is_symlink() {
            return Err((
                "plugin_bundle_read_failed".to_owned(),
                "plugin bundle must not be a symbolic link".to_owned(),
            ));
        }
    }

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NOFOLLOW 0x0100`, `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0100 | 0x0004);
    }

    let file = options
        .open(path)
        .map_err(|err| ("plugin_bundle_read_failed".to_owned(), err.to_string()))?;
    let meta = file
        .metadata()
        .map_err(|err| ("plugin_bundle_read_failed".to_owned(), err.to_string()))?;
    if !meta.is_file() {
        return Err((
            "plugin_bundle_read_failed".to_owned(),
            "plugin bundle is not a regular file".to_owned(),
        ));
    }
    if meta.len() > PLUGIN_MAX_ARCHIVE_BYTES {
        return Err((
            "plugin_bundle_read_failed".to_owned(),
            format!("plugin bundle exceeds maximum size of {PLUGIN_MAX_ARCHIVE_BYTES} bytes"),
        ));
    }

    let initial_cap = meta.len().min(PLUGIN_MAX_ARCHIVE_BYTES).min(256 * 1024) as usize;
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take(PLUGIN_MAX_ARCHIVE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| ("plugin_bundle_read_failed".to_owned(), err.to_string()))?;
    if (bytes.len() as u64) > PLUGIN_MAX_ARCHIVE_BYTES {
        return Err((
            "plugin_bundle_read_failed".to_owned(),
            format!("plugin bundle exceeds maximum size of {PLUGIN_MAX_ARCHIVE_BYTES} bytes"),
        ));
    }
    Ok(bytes)
}

async fn fetch_bundle_bytes_async(
    backend: Option<Arc<BackendFacade>>,
    tokio_handle: Option<tokio::runtime::Handle>,
    plugin_id: PluginId,
    version: String,
    entry: String,
    is_local: bool,
    source_dir: Option<String>,
) -> Result<Vec<u8>, (String, String)> {
    if let (Some(backend), Some(handle)) = (backend, tokio_handle) {
        let req = PluginUiBundleRequest {
            plugin_id,
            version,
            entry,
        };
        let joined = handle
            .spawn(async move { backend.plugin().fetch_plugin_ui_bundle(req).await })
            .await
            .map_err(|err| ("plugin_bundle_task_failed".to_owned(), err.to_string()))?;
        let bundle = joined.map_err(|err| (err.code, err.message))?;
        verify_plugin_ui_bundle_integrity(&bundle)?;
        return Ok(bundle.bytes);
    }
    if is_local && let Some(dir) = source_dir {
        let path =
            crate::plugin_host::resolve_confined_workspace_path(std::path::Path::new(&dir), &entry)
                .map_err(|e| (e.code, e.message))?;
        return read_local_dev_plugin_bundle(&path);
    }
    Err((
        "plugin_backend_unavailable".to_owned(),
        "plugin backend is unavailable".to_owned(),
    ))
}

/// Helper methods wired into [`VibexWorkbench`] so slot orchestration,
/// dev-watcher reloads, and `@vibex/api` UI host actions stay cleanly isolated
/// in this module instead of bloating `app.rs`.
impl VibexWorkbench {
    /// Records recent usage (`last_used_at_ms`) for an active plugin on a
    /// background blocking task, throttled per plugin to at most one SQLite
    /// write every 30 minutes so active panels and themes are never falsely
    /// marked idle.
    pub(crate) fn touch_plugin_last_used_async(&self, plugin_id: PluginId, cx: &App) {
        if let Some(runtime) = self.plugin_runtime() {
            let home_dir = runtime.config().home_dir.clone();
            let db_path = home_dir.join("vibex.db");
            let service = vibex_config_switch::PluginConfigService::new(home_dir, db_path);
            if !service.is_last_used_touch_due(&plugin_id) {
                return;
            }
            let Some(handle) = self.plugin_tokio_handle(cx) else {
                return;
            };
            handle.spawn_blocking(move || {
                let _ = service.touch_plugin_last_used_throttled(&plugin_id);
            });
            return;
        }
        let (Some(backend), Some(handle)) = (self.plugin_backend(), self.plugin_tokio_handle(cx))
        else {
            return;
        };
        const REMOTE_TOUCH_THROTTLE: Duration = Duration::from_secs(30 * 60);
        const REMOTE_TOUCH_MAX_ENTRIES: usize = 512;
        static REMOTE_TOUCH_CACHE: OnceLock<Mutex<HashMap<(usize, String), Instant>>> =
            OnceLock::new();
        let key = (
            Arc::as_ptr(&backend) as usize,
            plugin_id.as_str().to_owned(),
        );
        {
            let mut guard = REMOTE_TOUCH_CACHE
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard
                .get(&key)
                .is_some_and(|at| at.elapsed() < REMOTE_TOUCH_THROTTLE)
            {
                return;
            }
            if guard.len() >= REMOTE_TOUCH_MAX_ENTRIES {
                guard.retain(|_, at| at.elapsed() < REMOTE_TOUCH_THROTTLE);
                if guard.len() >= REMOTE_TOUCH_MAX_ENTRIES {
                    guard.clear();
                }
            }
            guard.insert(key, Instant::now());
        }
        handle.spawn(async move {
            let _ = backend.plugin().touch_plugin_last_used(plugin_id).await;
        });
    }

    /// Refreshes installed plugins + permission grants from the active backend
    /// into [`PluginSlotManager`].
    pub(crate) fn refresh_plugin_slots(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.plugin_backend() else {
            return;
        };
        let home_dir = self.plugin_runtime().map(|rt| rt.config().home_dir.clone());
        self.plugin_slots.set_home_dir(home_dir);
        self.plugin_slots.refresh_generation = self.plugin_slots.refresh_generation.wrapping_add(1);
        let generation = self.plugin_slots.refresh_generation;
        let Some(handle) = self.plugin_tokio_handle(cx) else {
            return;
        };
        let backend_icons = backend.clone();
        let handle_icons = handle.clone();

        cx.spawn(async move |this, cx| {
            let fetched = handle
                .spawn(async move {
                    let list = backend.plugin().list_installed_plugins().await?;
                    let mut grants = HashMap::new();
                    for plugin in &list.plugins {
                        if let Ok(detail) = backend
                            .plugin()
                            .get_plugin_detail(PluginDetailRequest {
                                plugin_id: plugin.plugin_id.clone(),
                            })
                            .await
                        {
                            let map = detail
                                .permissions
                                .into_iter()
                                .map(|g| (g.capability_key, g.granted))
                                .collect();
                            grants.insert(plugin.plugin_id.as_str().to_owned(), map);
                        }
                    }
                    Ok::<_, vibex_backend::BackendError>((list.plugins, grants))
                })
                .await;

            if let Ok(Ok((plugins, grants))) = fetched {
                let mut missing_remote_icons: Vec<(PluginId, String)> = Vec::new();
                let _ = this.update(cx, |this, cx| {
                    if this.plugin_slots.refresh_generation != generation {
                        return;
                    }
                    let changed_plugins = this.plugin_slots.sync_installed(plugins, grants, cx);
                    missing_remote_icons = this.plugin_slots.plugins_needing_remote_icons();
                    this.sync_code_workbench_plugin_extensions(cx);
                    if !changed_plugins.is_empty() {
                        let keys_to_reload: Vec<PluginSlotKey> = this
                            .plugin_slots
                            .mounts
                            .keys()
                            .filter(|k| changed_plugins.contains(&k.plugin_id))
                            .cloned()
                            .collect();
                        for key in keys_to_reload {
                            this.reload_plugin_slot(&key, cx);
                        }
                    }
                    cx.notify();
                });

                if !missing_remote_icons.is_empty() {
                    let decoded_icons = handle_icons
                        .spawn(async move {
                            let mut join_set = tokio::task::JoinSet::new();
                            for (plugin_id, fingerprint) in missing_remote_icons {
                                let b = backend_icons.clone();
                                join_set.spawn(async move {
                                    let res =
                                        b.plugin().get_plugin_market_icon(plugin_id.clone()).await;
                                    match res {
                                        Ok(icon) => {
                                            let (icons, data_uris) =
                                                decode_themed_market_icon(&icon);
                                            Some((plugin_id, fingerprint, icons, data_uris))
                                        }
                                        Err(_) => None,
                                    }
                                });
                            }
                            let mut resolved = Vec::new();
                            while let Some(joined) = join_set.join_next().await {
                                if let Ok(Some(item)) = joined {
                                    resolved.push(item);
                                }
                            }
                            resolved
                        })
                        .await;

                    if let Ok(resolved) = decoded_icons
                        && !resolved.is_empty()
                    {
                        let _ = this.update(cx, |this, cx| {
                            if this.plugin_slots.refresh_generation != generation {
                                return;
                            }
                            for (plugin_id, fingerprint, image, data_uri) in resolved {
                                this.plugin_slots.insert_remote_plugin_icon(
                                    plugin_id,
                                    fingerprint,
                                    image,
                                    data_uri,
                                );
                            }
                            cx.notify();
                        });
                    }
                }
            }
        })
        .detach();
    }

    /// Opens a plugin view in its declared extension slot (`RightRail`,
    /// `WorkbenchTab`, `BotStage`, `BotInspector`, `SettingsPage`, or
    /// `FloatingWindow`).
    pub(crate) fn open_plugin_view_by_id(
        &mut self,
        plugin_id_str: &str,
        view_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_plugin_shared_runtime_state(cx);
        let Ok(plugin_id) = PluginId::parse(plugin_id_str) else {
            return;
        };
        let Some((_, view)) = self.plugin_slots.find_enabled_view(&plugin_id, view_id) else {
            self.refresh_plugin_slots(cx);
            return;
        };
        let slot = view.slot;
        self.touch_plugin_last_used_async(plugin_id.clone(), cx);
        let key = PluginSlotKey::new(plugin_id, view_id);
        let backend = self.plugin_backend();
        let tokio_handle = self.plugin_tokio_handle(cx);
        let reduced_motion = self.plugin_reduced_motion();

        match slot {
            PluginSlotKind::FloatingWindow => {
                if let Err(err) = self.plugin_slots.open_floating_window(
                    key,
                    None,
                    None,
                    None,
                    backend,
                    tokio_handle,
                    reduced_motion,
                    cx,
                ) {
                    window.push_notification((NotificationType::Warning, err), cx);
                }
            }
            PluginSlotKind::RightRail => {
                self.activate_right_rail_plugin(key, window, cx);
            }
            PluginSlotKind::WorkbenchTab | PluginSlotKind::CustomEditor => {
                if let Some(mount) = self.plugin_slots.ensure_mount(
                    &key,
                    backend,
                    tokio_handle,
                    reduced_motion,
                    window,
                    cx,
                ) {
                    if !self.plugin_slots.open_workbench_tabs.contains(&key) {
                        self.plugin_slots.open_workbench_tabs.push(key.clone());
                    }
                    let prev = self.plugin_slots.active_workbench_tab.replace(key.clone());
                    if let Some(prev_key) = prev.as_ref()
                        && prev_key != &key
                    {
                        self.plugin_slots
                            .reconcile_plugin_visibility(&prev_key.plugin_id, cx);
                    }
                    mount.update(cx, |m, cx| {
                        if prev.as_ref() != Some(&key) {
                            m.reveal(cx);
                        } else {
                            m.set_visible(true, cx);
                        }
                    });
                    self.leave_management_for_plugin_slot(cx);
                    cx.notify();
                }
            }
            PluginSlotKind::BotStage => {
                if let Some(mount) = self.plugin_slots.ensure_mount(
                    &key,
                    backend,
                    tokio_handle,
                    reduced_motion,
                    window,
                    cx,
                ) {
                    let prev = self.plugin_slots.active_bot_stage.replace(key.clone());
                    if let Some(prev_key) = prev.as_ref()
                        && prev_key != &key
                    {
                        self.plugin_slots
                            .reconcile_plugin_visibility(&prev_key.plugin_id, cx);
                    }
                    mount.update(cx, |m, cx| {
                        if prev.as_ref() != Some(&key) {
                            m.reveal(cx);
                        } else {
                            m.set_visible(true, cx);
                        }
                    });
                    self.leave_management_for_plugin_slot(cx);
                    cx.notify();
                }
            }
            PluginSlotKind::BotInspector => {
                if let Some(mount) = self.plugin_slots.ensure_mount(
                    &key,
                    backend,
                    tokio_handle,
                    reduced_motion,
                    window,
                    cx,
                ) {
                    let prev = self.plugin_slots.active_bot_inspector.replace(key.clone());
                    if let Some(prev_key) = prev.as_ref()
                        && prev_key != &key
                    {
                        self.plugin_slots
                            .reconcile_plugin_visibility(&prev_key.plugin_id, cx);
                    }
                    mount.update(cx, |m, cx| {
                        if prev.as_ref() != Some(&key) {
                            m.reveal(cx);
                        } else {
                            m.set_visible(true, cx);
                        }
                    });
                    self.leave_management_for_plugin_slot(cx);
                    cx.notify();
                }
            }
            PluginSlotKind::SettingsPage => {
                if self.plugin_settings_open() {
                    if let Some(mount) = self.plugin_slots.ensure_mount(
                        &key,
                        backend,
                        tokio_handle,
                        reduced_motion,
                        window,
                        cx,
                    ) {
                        let prev = self.plugin_slots.active_settings_page.replace(key.clone());
                        if let Some(prev_key) = prev.as_ref()
                            && prev_key != &key
                        {
                            self.plugin_slots
                                .reconcile_plugin_visibility(&prev_key.plugin_id, cx);
                        }
                        mount.update(cx, |m, cx| {
                            if prev.as_ref() != Some(&key) {
                                m.reveal(cx);
                            } else {
                                m.set_visible(true, cx);
                            }
                        });
                        cx.notify();
                    }
                } else {
                    // Mount SettingsPage inside a bounded floating settings panel
                    // when opened directly from Config Center so it is immediately
                    // interactive without opening the full Settings dialog.
                    if let Err(err) = self.plugin_slots.open_floating_window(
                        key.clone(),
                        None,
                        Some(640.0),
                        Some(520.0),
                        backend,
                        tokio_handle,
                        reduced_motion,
                        cx,
                    ) {
                        window.push_notification((NotificationType::Warning, err), cx);
                    } else {
                        self.plugin_slots.active_settings_page = Some(key);
                    }
                }
            }
            PluginSlotKind::StatusBar => {
                if let Err(err) = self.plugin_slots.open_floating_window(
                    key,
                    None,
                    Some(380.0),
                    Some(260.0),
                    backend,
                    tokio_handle,
                    reduced_motion,
                    cx,
                ) {
                    window.push_notification((NotificationType::Warning, err), cx);
                }
            }
        }
    }

    /// Dispatches a plugin command (from Command Palette, context menu, or
    /// declarative hook) to live mounts of `plugin_id`, auto-opening the
    /// plugin's primary view when none is currently mounted.
    pub(crate) fn dispatch_plugin_command(
        &mut self,
        plugin_id: &PluginId,
        command_id: &str,
        payload: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::is_safe_mode() {
            window.push_notification(
                (
                    NotificationType::Warning,
                    locale::text(
                        "Safe mode active: plugin commands are disabled",
                        "安全模式已启用：插件命令已禁用",
                        "安全模式已啟用：外掛命令已停用",
                    )
                    .to_string(),
                ),
                cx,
            );
            return;
        }
        self.touch_plugin_last_used_async(plugin_id.clone(), cx);
        let event_payload = json!({
            "pluginId": plugin_id.as_str(),
            "commandId": command_id,
            "payload": payload,
        });
        let live_mounts: Vec<Entity<PluginViewMount>> = self
            .plugin_slots
            .mounts
            .iter()
            .filter(|(k, _)| &k.plugin_id == plugin_id)
            .map(|(_, m)| m.clone())
            .collect();
        if !live_mounts.is_empty() {
            for mount in live_mounts {
                mount
                    .read(cx)
                    .push_host_event("command.invoked", event_payload.clone());
            }
            return;
        }
        // Auto-open the plugin's primary view (preferring RightRail, then
        // FloatingWindow, then first view) and deliver the command once hydrated.
        let primary_view_id = self
            .plugin_slots
            .installed
            .iter()
            .find(|p| {
                p.plugin_id == *plugin_id && p.lifecycle_state == PluginLifecycleState::Enabled
            })
            .and_then(|p| {
                p.manifest
                    .contributes
                    .views
                    .iter()
                    .find(|v| v.slot == PluginSlotKind::RightRail)
                    .or_else(|| p.manifest.contributes.views.first())
                    .map(|v| v.id.clone())
            });
        if let Some(view_id) = primary_view_id {
            self.open_plugin_view_by_id(plugin_id.as_str(), &view_id, window, cx);
            let target_key = PluginSlotKey::new(plugin_id.clone(), view_id);
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(240))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(mount) = this.plugin_slots.mounts.get(&target_key) {
                        mount
                            .read(cx)
                            .push_host_event("command.invoked", event_payload);
                    }
                });
            })
            .detach();
        }
    }

    /// Evaluates loaded declarative plugin hook rules for `event_name` and
    /// executes matching notifications, commands, or JS events.
    #[allow(dead_code)]
    pub(crate) fn dispatch_plugin_hook_event(
        &mut self,
        event_name: &str,
        payload: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::is_safe_mode() || self.plugin_slots.loaded_hooks.is_empty() {
            return;
        }
        let mut to_notify: Vec<String> = Vec::new();
        let mut to_run_commands: Vec<(PluginId, String)> = Vec::new();
        for (plugin_id_str, rules) in &self.plugin_slots.loaded_hooks {
            let Ok(plugin_id) = PluginId::parse(plugin_id_str) else {
                continue;
            };
            for rule in rules {
                if rule.event != event_name {
                    continue;
                }
                if let Some(serde_json::Value::Object(filter_map)) = rule.filter.as_ref() {
                    let matched = payload.as_object().is_some_and(|obj| {
                        filter_map
                            .iter()
                            .all(|(k, expected)| obj.get(k) == Some(expected))
                    });
                    if !matched {
                        continue;
                    }
                }
                if let Some(msg) = rule.toast_message.as_deref()
                    && !msg.trim().is_empty()
                {
                    to_notify.push(msg.to_owned());
                }
                if let Some(cmd_id) = rule.command.as_deref()
                    && !cmd_id.trim().is_empty()
                {
                    to_run_commands.push((plugin_id.clone(), cmd_id.to_owned()));
                }
                if let Some(tool_name) = rule
                    .tool_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && let Some(handle) = self.plugin_tokio_handle(cx)
                {
                    let bridge = self.plugin_slots.host.tool_bridge.clone();
                    let full_tool_name = vibex_config_switch::canonical_plugin_tool_name(
                        plugin_id.slug(),
                        tool_name,
                    );
                    let hook_payload = json!({
                        "event": event_name,
                        "payload": payload,
                    });
                    handle.spawn(async move {
                        use vibex_desktop_runtime::PluginAgentToolRuntime as _;
                        let _ = bridge.invoke_tool(&full_tool_name, hook_payload).await;
                    });
                }
                for (key, mount) in &self.plugin_slots.mounts {
                    if key.plugin_id != plugin_id {
                        continue;
                    }
                    if let Some(target_view) = rule.view_id.as_deref()
                        && key.view_id != target_view
                    {
                        continue;
                    }
                    mount.read(cx).push_host_event(
                        "hook.triggered",
                        json!({
                            "event": event_name,
                            "commandId": rule.command,
                            "viewId": rule.view_id,
                            "payload": payload,
                        }),
                    );
                }
            }
        }
        for msg in to_notify {
            window.push_notification((NotificationType::Info, msg), cx);
        }
        for (pid, cmd_id) in to_run_commands {
            self.dispatch_plugin_command(&pid, &cmd_id, payload.clone(), window, cx);
        }
    }

    pub(crate) fn toggle_right_rail_plugin(
        &mut self,
        key: PluginSlotKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let already_active = self.plugin_slots.active_right_rail.as_ref() == Some(&key)
            && self.plugin_right_rail_open();
        if already_active {
            self.plugin_slots.begin_right_rail_close(false);
            self.set_right_rail_panel_visible(false, cx);
        } else {
            self.activate_right_rail_plugin(key, window, cx);
        }
    }

    pub(crate) fn activate_right_rail_plugin(
        &mut self,
        key: PluginSlotKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugin_slots.closing_right_rail.as_ref() == Some(&key) {
            self.plugin_slots.closing_right_rail = None;
            self.plugin_slots.closing_dispose_right_rail = false;
        } else {
            self.plugin_slots.finish_right_rail_close(cx);
        }
        self.sync_plugin_shared_runtime_state(cx);
        self.touch_plugin_last_used_async(key.plugin_id.clone(), cx);
        let backend = self.plugin_backend();
        let tokio_handle = self.plugin_tokio_handle(cx);
        let reduced_motion = self.plugin_reduced_motion();
        if let Some(mount) =
            self.plugin_slots
                .ensure_mount(&key, backend, tokio_handle, reduced_motion, window, cx)
        {
            let was_open_on_key = self.plugin_slots.active_right_rail.as_ref() == Some(&key)
                && self.plugin_right_rail_open();
            let prev = self.plugin_slots.active_right_rail.replace(key.clone());
            if let Some(prev_key) = prev.as_ref()
                && prev_key != &key
            {
                self.plugin_slots
                    .reconcile_plugin_visibility(&prev_key.plugin_id, cx);
            }
            mount.update(cx, |m, cx| {
                if !was_open_on_key {
                    m.reveal(cx);
                } else {
                    m.set_visible(true, cx);
                }
            });
            let view_title = mount.read(cx).view_title.clone();
            if self.is_unified_right_panel_style() {
                self.open_unified_right_rail_tool_tab(
                    key.persisted_id(),
                    Some(view_title),
                    None,
                    cx,
                );
            } else {
                self.open_right_rail_for_plugin(cx);
            }
            self.leave_management_for_plugin_slot(cx);
            cx.notify();
        }
    }

    pub(crate) fn ensure_right_rail_plugin_mounted(
        &mut self,
        key: &PluginSlotKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.sync_plugin_shared_runtime_state(cx);
        self.touch_plugin_last_used_async(key.plugin_id.clone(), cx);
        let backend = self.plugin_backend();
        let tokio_handle = self.plugin_tokio_handle(cx);
        let reduced_motion = self.plugin_reduced_motion();
        let mount = self.plugin_slots.ensure_mount(
            key,
            backend,
            tokio_handle,
            reduced_motion,
            window,
            cx,
        )?;
        mount.update(cx, |m, cx| {
            m.reveal(cx);
        });
        Some(mount.read(cx).view_title.clone())
    }

    /// Opens a plugin `CustomEditor` bound to a specific workspace file path,
    /// pushing a scoped `customEditor.fileOpened` event to the mounted VM.
    pub(crate) fn open_custom_editor_for_file(
        &mut self,
        plugin_id: PluginId,
        editor_id: String,
        workspace_id: WorkspaceId,
        relative_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_plugin_shared_runtime_state(cx);
        self.touch_plugin_last_used_async(plugin_id.clone(), cx);
        let key = PluginSlotKey::new(plugin_id, editor_id);
        let backend = self.plugin_backend();
        let tokio_handle = self.plugin_tokio_handle(cx);
        let reduced_motion = self.plugin_reduced_motion();
        if let Some(mount) =
            self.plugin_slots
                .ensure_mount(&key, backend, tokio_handle, reduced_motion, window, cx)
        {
            if !self.plugin_slots.open_workbench_tabs.contains(&key) {
                self.plugin_slots.open_workbench_tabs.push(key.clone());
            }
            let prev = self.plugin_slots.active_workbench_tab.replace(key.clone());
            if let Some(prev_key) = prev.as_ref()
                && prev_key != &key
            {
                self.plugin_slots
                    .reconcile_plugin_visibility(&prev_key.plugin_id, cx);
            }
            mount.update(cx, |m, cx| {
                if prev.as_ref() != Some(&key) {
                    m.reveal(cx);
                } else {
                    m.set_visible(true, cx);
                }
                m.push_host_event(
                    "customEditor.fileOpened",
                    json!({
                        "workspaceId": workspace_id.as_str(),
                        "path": relative_path,
                    }),
                );
            });
            self.leave_management_for_plugin_slot(cx);
            cx.notify();
        }
    }

    pub(crate) fn activate_workbench_plugin_tab(
        &mut self,
        key: PluginSlotKey,
        cx: &mut Context<Self>,
    ) {
        self.touch_plugin_last_used_async(key.plugin_id.clone(), cx);
        let prev = self.plugin_slots.active_workbench_tab.replace(key.clone());
        if let Some(prev_key) = prev.as_ref()
            && prev_key != &key
        {
            self.plugin_slots
                .reconcile_plugin_visibility(&prev_key.plugin_id, cx);
        }
        if let Some(mount) = self.plugin_slots.mounts.get(&key) {
            mount.update(cx, |m, cx| {
                if prev.as_ref() != Some(&key) {
                    m.reveal(cx);
                } else {
                    m.set_visible(true, cx);
                }
            });
        }
        cx.notify();
    }

    pub(crate) fn reload_plugin_slot(&mut self, key: &PluginSlotKey, cx: &mut Context<Self>) {
        let backend = self.plugin_backend();
        let tokio_handle = self.plugin_tokio_handle(cx);
        self.plugin_slots
            .reload_mount(key, backend, tokio_handle, cx);
        cx.notify();
    }

    pub(crate) fn close_plugin_slot(&mut self, key: &PluginSlotKey, cx: &mut Context<Self>) {
        let is_right_rail = self.plugin_slots.active_right_rail.as_ref() == Some(key)
            || self.plugin_slots.closing_right_rail.as_ref() == Some(key)
            || self
                .plugin_slots
                .mounts
                .get(key)
                .is_some_and(|mount| mount.read(cx).slot == PluginSlotKind::RightRail);
        if is_right_rail {
            if self.plugin_slots.active_right_rail.as_ref() == Some(key)
                && self.plugin_right_rail_open()
            {
                self.plugin_slots.begin_right_rail_close(false);
                self.set_right_rail_panel_visible(false, cx);
                cx.notify();
                return;
            }
            if self.plugin_slots.active_right_rail.as_ref() == Some(key) {
                self.plugin_slots.deactivate_right_rail(cx);
                self.set_right_rail_panel_visible(false, cx);
            } else {
                self.plugin_slots
                    .reconcile_plugin_visibility(&key.plugin_id, cx);
            }
            cx.notify();
            return;
        }
        self.plugin_slots.dispose_slot_mount(key, cx);
        cx.notify();
    }

    pub(crate) fn handle_plugin_mount_event(
        &mut self,
        event: PluginViewMountEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PluginViewMountEvent::ReloadRequested { plugin_id, view_id } => {
                self.reload_plugin_slot(&PluginSlotKey::new(plugin_id, view_id), cx);
            }
            PluginViewMountEvent::OpenDiagnosticsRequested { plugin_id } => {
                self.open_plugin_diagnostics_in_management(&plugin_id, cx);
            }
            PluginViewMountEvent::DisablePluginRequested { plugin_id } => {
                self.plugin_slots.dispose_plugin(&plugin_id, cx);
                if let (Some(backend), Some(handle)) =
                    (self.plugin_backend(), self.plugin_tokio_handle(cx))
                {
                    cx.spawn(async move |this, cx| {
                        let _ = handle
                            .spawn(async move {
                                backend
                                    .plugin()
                                    .set_plugin_enabled(MutationRequest::new(
                                        PluginSetEnabledRequest {
                                            plugin_id,
                                            enabled: false,
                                        },
                                    ))
                                    .await
                            })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            this.refresh_plugin_slots(cx);
                        });
                    })
                    .detach();
                }
            }
            PluginViewMountEvent::ApproveAndReloadRequested {
                plugin_id,
                next_manifest,
            } => {
                self.plugin_slots
                    .host
                    .dev_watcher
                    .approve_manifest(&plugin_id, (*next_manifest).clone());
                let grants: BTreeMap<String, bool> = next_manifest
                    .capabilities
                    .canonical_keys()
                    .into_iter()
                    .map(|k| (k, true))
                    .collect();
                self.plugin_slots
                    .grants_by_plugin
                    .insert(plugin_id.as_str().to_owned(), grants.clone());
                if let Some(installed) = self
                    .plugin_slots
                    .installed
                    .iter_mut()
                    .find(|p| p.plugin_id == plugin_id)
                {
                    installed.manifest = (*next_manifest).clone();
                }

                // Persist newly approved grants asynchronously and reload mounted views.
                let pid_persist = plugin_id.clone();
                if let (Some(backend), Some(handle)) =
                    (self.plugin_backend(), self.plugin_tokio_handle(cx))
                {
                    handle.spawn(async move {
                        let _ = backend
                            .plugin()
                            .set_plugin_permissions(MutationRequest::new(
                                PluginPermissionsUpdateRequest {
                                    plugin_id: pid_persist,
                                    grants,
                                },
                            ))
                            .await;
                    });
                }

                let keys: Vec<PluginSlotKey> = self
                    .plugin_slots
                    .mounts
                    .keys()
                    .filter(|k| k.plugin_id == plugin_id)
                    .cloned()
                    .collect();
                for key in keys {
                    self.reload_plugin_slot(&key, cx);
                }
            }
        }
    }

    pub(crate) fn begin_live_theme_authoring(
        &mut self,
        session_id: VibexSessionId,
        draft: &crate::management::PluginAuthoringDraft,
    ) {
        if draft.template != PluginStarterTemplate::Theme {
            return;
        }
        let held_theme_pair = crate::theme::current_displayed_theme_pair();
        let directory = draft
            .is_local
            .then(|| PathBuf::from(&draft.target_dir_display))
            .filter(|path| path.is_absolute());
        self.plugin_slots.live_theme_authoring = Some(LiveThemeAuthoringSession {
            session_id,
            plugin_id: None,
            plugin_slug: draft.slug.clone(),
            directory,
            is_local: draft.is_local,
            stage: LiveThemeAuthoringStage::WaitingForAiStart,
            held_theme_pair,
            commit_generation: 0,
            user_overrode_theme: false,
        });
    }

    pub(crate) fn on_live_theme_authoring_scaffold_ready(
        &mut self,
        session_id: &VibexSessionId,
        plugin_id: Option<PluginId>,
        directory: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.plugin_slots.live_theme_authoring.as_mut() else {
            return;
        };
        if live.session_id != *session_id {
            return;
        }
        if plugin_id.is_some() {
            live.plugin_id = plugin_id;
        }
        if live.is_local
            && let Some(dir) = directory
            && Path::new(&dir).is_absolute()
        {
            live.directory = Some(PathBuf::from(dir));
        }
        // Start watching the newly scaffolded plugin directory immediately so
        // the AI's very first file write triggers a live hot reload.
        self.refresh_plugin_slots(cx);
        if self
            .plugin_slots
            .live_theme_authoring
            .as_ref()
            .is_some_and(|live| live.stage == LiveThemeAuthoringStage::ActivePreview)
        {
            self.apply_live_authored_theme_preview(None, cx);
        }
    }

    pub(crate) fn on_live_theme_authoring_submit_failed(&mut self, session_id: &VibexSessionId) {
        if self
            .plugin_slots
            .live_theme_authoring
            .as_ref()
            .is_some_and(|live| {
                live.session_id == *session_id
                    && live.stage == LiveThemeAuthoringStage::WaitingForAiStart
            })
        {
            self.plugin_slots.live_theme_authoring = None;
        }
    }

    pub(crate) fn mark_live_theme_authoring_user_override(&mut self) {
        if let Some(live) = self.plugin_slots.live_theme_authoring.as_mut() {
            live.user_overrode_theme = true;
            live.commit_generation = live.commit_generation.wrapping_add(1);
        }
    }

    pub(crate) fn clear_live_theme_authoring(
        &mut self,
        revert_preview: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(previous) = self.plugin_slots.live_theme_authoring.take() else {
            return;
        };
        if revert_preview
            && !previous.user_overrode_theme
            && previous.stage == LiveThemeAuthoringStage::ActivePreview
            && let Some(home_dir) = self.plugin_local_home_dir()
        {
            crate::theme::revert_live_plugin_theme_preview(&home_dir, None, cx);
            self.reload_settings_theme_palette_cards(cx);
            self.sync_workbench_window_backdrop_from_handle(cx);
            cx.notify();
        }
    }

    pub(crate) fn on_live_theme_authoring_sessions_removed(
        &mut self,
        removed_ids: &std::collections::BTreeSet<String>,
        cx: &mut Context<Self>,
    ) {
        let should_clear = self
            .plugin_slots
            .live_theme_authoring
            .as_ref()
            .is_some_and(|live| removed_ids.contains(live.session_id.as_str()));
        if should_clear {
            self.clear_live_theme_authoring(true, cx);
        }
    }

    pub(crate) fn on_live_theme_authoring_timeline_events(
        &mut self,
        events: &[TimelineLiveEvent],
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.plugin_slots.live_theme_authoring.as_ref() else {
            return;
        };
        if live.user_overrode_theme {
            return;
        }
        let session_id = live.session_id.clone();
        let stage = live.stage;
        let is_local = live.is_local;

        let mut ai_work_started = false;
        let mut remote_edit_settled = false;
        for event in events {
            if event.session_id != session_id {
                continue;
            }
            if timeline_payload_indicates_ai_work(&event.item.payload) {
                ai_work_started = true;
            }
            if !is_local {
                match &event.item.payload {
                    TimelinePayload::ToolCall(tool)
                        if matches!(tool.status, ToolCallStatus::Completed) =>
                    {
                        remote_edit_settled = true;
                    }
                    TimelinePayload::FileOperation(_) => {
                        remote_edit_settled = true;
                    }
                    _ => {}
                }
            }
        }

        if stage == LiveThemeAuthoringStage::WaitingForAiStart && ai_work_started {
            if let Some(live) = self.plugin_slots.live_theme_authoring.as_mut() {
                live.stage = LiveThemeAuthoringStage::ActivePreview;
            }
            self.apply_live_authored_theme_preview(None, cx);
        } else if !is_local
            && remote_edit_settled
            && matches!(
                stage,
                LiveThemeAuthoringStage::ActivePreview | LiveThemeAuthoringStage::Committed
            )
        {
            self.sync_remote_plugin_themes_for_authoring(cx);
        }
    }

    pub(crate) fn apply_live_authored_theme_preview(
        &mut self,
        manifest_override: Option<PluginManifest>,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.plugin_slots.live_theme_authoring.clone() else {
            return;
        };
        if live.user_overrode_theme {
            return;
        }
        if !live.is_local {
            self.sync_remote_plugin_themes_for_authoring(cx);
            return;
        }
        let Some(runtime) = self.plugin_runtime() else {
            return;
        };
        let home_dir = runtime.config().home_dir.clone();
        let installed_match =
            self.plugin_slots.installed.iter().find(|p| {
                live.plugin_id.as_ref() == Some(&p.plugin_id) || p.slug == live.plugin_slug
            });
        let Some(dir) = live
            .directory
            .clone()
            .or_else(|| {
                installed_match
                    .and_then(|p| p.source_uri.as_deref())
                    .map(PathBuf::from)
            })
            .filter(|dir| dir.is_dir())
        else {
            return;
        };
        let Some(manifest) = manifest_override
            .or_else(|| read_validated_local_plugin_manifest(&dir))
            .or_else(|| installed_match.map(|p| p.manifest.clone()))
        else {
            return;
        };
        let plugin_id = live
            .plugin_id
            .clone()
            .unwrap_or_else(|| manifest.id.clone());
        let plugin_slug = if manifest.slug.is_empty() {
            live.plugin_slug.clone()
        } else {
            manifest.slug.clone()
        };
        if let Some(current) = self.plugin_slots.live_theme_authoring.as_mut() {
            if current.plugin_id.is_none() {
                current.plugin_id = Some(plugin_id.clone());
            }
            if current.directory.is_none() {
                current.directory = Some(dir.clone());
            }
            current.plugin_slug = plugin_slug.clone();
        }
        if let Ok((light_id, dark_id)) = crate::theme::preview_live_plugin_theme_from_dir(
            &home_dir,
            &plugin_id,
            &plugin_slug,
            &dir,
            &manifest,
            None,
            cx,
        ) {
            if live.stage == LiveThemeAuthoringStage::Committed {
                self.commit_authored_plugin_theme_pair(light_id.as_deref(), dark_id.as_deref(), cx);
            } else {
                self.reload_settings_theme_palette_cards(cx);
                self.sync_workbench_window_backdrop_from_handle(cx);
                cx.notify();
            }
        }
    }

    /// Handles `DesktopEvent::PluginsChanged(CatalogChanged)` while an AI theme
    /// authoring session is active. Returns `true` when theme reloading was
    /// handled here so the caller does not overwrite the held or live preview
    /// appearance.
    pub(crate) fn handle_plugins_catalog_changed_for_theme_authoring(
        &mut self,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(live) = self.plugin_slots.live_theme_authoring.clone() else {
            return false;
        };
        if live.user_overrode_theme {
            return false;
        }
        if let Some(runtime) = self.plugin_runtime() {
            let home_dir = runtime.config().home_dir.clone();
            match live.stage {
                LiveThemeAuthoringStage::WaitingForAiStart => {
                    let (held_light, held_dark) = live.held_theme_pair;
                    crate::theme::reload_installed_themes_keeping_active_pair(
                        &home_dir,
                        &held_light,
                        &held_dark,
                        None,
                        cx,
                    );
                    self.reload_settings_theme_palette_cards(cx);
                    self.sync_workbench_window_backdrop_from_handle(cx);
                    cx.notify();
                }
                LiveThemeAuthoringStage::ActivePreview | LiveThemeAuthoringStage::Committed => {
                    self.apply_live_authored_theme_preview(None, cx);
                }
            }
            return true;
        }
        self.sync_remote_plugin_themes_for_authoring(cx);
        true
    }

    /// Applies remote enabled theme payloads while respecting any active AI
    /// theme authoring session (`WaitingForAiStart` holds the pre-send skin,
    /// `ActivePreview` previews the authored theme live, `Committed` keeps the
    /// authored theme synced even if palette IDs changed).
    pub(crate) fn apply_remote_plugin_themes_with_authoring(
        &mut self,
        local_home: &Path,
        payloads: Vec<vibex_core::PluginEnabledThemePayload>,
        cx: &mut Context<Self>,
    ) {
        if let Some(live) = self.plugin_slots.live_theme_authoring.clone()
            && !live.user_overrode_theme
        {
            match live.stage {
                LiveThemeAuthoringStage::WaitingForAiStart => {
                    let (held_light, held_dark) = live.held_theme_pair;
                    crate::theme::reload_remote_plugin_themes_keeping_active_pair(
                        local_home,
                        payloads,
                        &held_light,
                        &held_dark,
                        None,
                        cx,
                    );
                }
                LiveThemeAuthoringStage::ActivePreview => {
                    if crate::theme::preview_live_plugin_theme_from_remote_payloads(
                        local_home,
                        live.plugin_id.as_ref(),
                        &live.plugin_slug,
                        payloads,
                        None,
                        cx,
                    )
                    .is_err()
                    {
                        return;
                    }
                }
                LiveThemeAuthoringStage::Committed => {
                    crate::theme::reapply_remote_plugin_themes(local_home, payloads, None, cx);
                    let (light_id, dark_id) =
                        crate::theme::resolved_plugin_theme_pair(&live.plugin_slug);
                    if light_id.is_some() || dark_id.is_some() {
                        self.commit_authored_plugin_theme_pair(
                            light_id.as_deref(),
                            dark_id.as_deref(),
                            cx,
                        );
                        return;
                    }
                }
            }
            self.reload_settings_theme_palette_cards(cx);
            self.sync_workbench_window_backdrop_from_handle(cx);
            cx.notify();
            return;
        }
        crate::theme::reapply_remote_plugin_themes(local_home, payloads, None, cx);
        self.reload_settings_theme_palette_cards(cx);
        self.sync_workbench_window_backdrop_from_handle(cx);
        cx.notify();
    }

    pub(crate) fn on_live_theme_authoring_turn_completed(
        &mut self,
        session_id: &VibexSessionId,
        cx: &mut Context<Self>,
    ) {
        let Some(live) = self.plugin_slots.live_theme_authoring.as_mut() else {
            return;
        };
        if live.session_id != *session_id || live.user_overrode_theme {
            return;
        }
        if live.stage == LiveThemeAuthoringStage::WaitingForAiStart {
            live.stage = LiveThemeAuthoringStage::ActivePreview;
        }
        live.commit_generation = live.commit_generation.wrapping_add(1);
        let commit_generation = live.commit_generation;
        let plugin_id = live.plugin_id.clone();
        let plugin_slug = live.plugin_slug.clone();
        let directory = live.directory.clone();
        let is_local = live.is_local;
        let authority_generation = self.plugin_authority_generation();

        let Some(backend) = self.plugin_backend() else {
            return;
        };

        if is_local {
            let Some(home_dir) = self
                .plugin_runtime()
                .map(|runtime| runtime.config().home_dir.clone())
            else {
                return;
            };
            let dir = directory.or_else(|| {
                self.plugin_slots
                    .installed
                    .iter()
                    .find(|p| plugin_id.as_ref() == Some(&p.plugin_id) || p.slug == plugin_slug)
                    .and_then(|p| p.source_uri.as_deref())
                    .map(PathBuf::from)
            });
            let resolved_plugin_id = plugin_id.or_else(|| {
                dir.as_deref()
                    .and_then(read_validated_local_plugin_manifest)
                    .map(|manifest| manifest.id)
            });
            let sid = session_id.clone();
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                // Sync the final on-disk `vibex-plugin.json` into SQLite while
                // preserving already-granted permissions (keeping any escalated
                // capabilities fail-closed) so Theme Pack v2 visuals persist
                // across app restarts.
                if let Some(dir_path) = dir.as_deref().filter(|p| p.is_dir()) {
                    let approved_permissions = if let Some(pid) = resolved_plugin_id {
                        backend
                            .plugin()
                            .get_plugin_detail(PluginDetailRequest { plugin_id: pid })
                            .await
                            .ok()
                            .map(|detail| {
                                detail
                                    .permissions
                                    .into_iter()
                                    .filter(|grant| grant.granted)
                                    .map(|grant| grant.capability_key)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let _ = backend
                        .plugin()
                        .attach_local_plugin(MutationRequest::new(PluginLocalAttachRequest {
                            directory: dir_path.to_string_lossy().into_owned(),
                            created_by_session_id: Some(sid),
                            approved_permissions,
                        }))
                        .await;
                }
                dir
            });
            cx.spawn(async move |this, cx| {
                let synced_dir = runner.await.ok().flatten();
                let _ = this.update(cx, |this, cx| {
                    if this.plugin_authority_generation() != authority_generation {
                        return;
                    }
                    let still_valid =
                        this.plugin_slots
                            .live_theme_authoring
                            .as_ref()
                            .is_some_and(|live| {
                                live.commit_generation == commit_generation
                                    && !live.user_overrode_theme
                            });
                    if !still_valid {
                        return;
                    }
                    let _ = crate::theme::reload_installed_themes(&home_dir);
                    let mut effective_slug = plugin_slug.clone();
                    if let Some(dir_path) = synced_dir.as_deref()
                        && let Some(manifest) = read_validated_local_plugin_manifest(dir_path)
                        && !manifest.slug.is_empty()
                    {
                        effective_slug = manifest.slug;
                    }
                    let (light_id, dark_id) =
                        crate::theme::resolved_plugin_theme_pair(&effective_slug);
                    if light_id.is_some() || dark_id.is_some() {
                        if let Some(live) = this.plugin_slots.live_theme_authoring.as_mut() {
                            live.stage = LiveThemeAuthoringStage::Committed;
                            live.plugin_slug = effective_slug;
                        }
                        this.commit_authored_plugin_theme_pair(
                            light_id.as_deref(),
                            dark_id.as_deref(),
                            cx,
                        );
                        this.refresh_plugin_slots(cx);
                    } else {
                        this.apply_live_authored_theme_preview(None, cx);
                    }
                });
            })
            .detach();
        } else {
            let Some(local_home) = self.plugin_local_home_dir() else {
                return;
            };
            let runner = gpui_tokio::Tokio::spawn(cx, async move {
                backend.plugin().list_enabled_plugin_themes().await
            });
            cx.spawn(async move |this, cx| {
                let outcome = runner.await;
                let _ = this.update(cx, |this, cx| {
                    if this.plugin_authority_generation() != authority_generation {
                        return;
                    }
                    let still_valid =
                        this.plugin_slots
                            .live_theme_authoring
                            .as_ref()
                            .is_some_and(|live| {
                                live.commit_generation == commit_generation
                                    && !live.user_overrode_theme
                            });
                    if !still_valid {
                        return;
                    }
                    if let Ok(Ok(payloads)) = outcome {
                        crate::theme::reapply_remote_plugin_themes(&local_home, payloads, None, cx);
                        let (light_id, dark_id) =
                            crate::theme::resolved_plugin_theme_pair(&plugin_slug);
                        if light_id.is_some() || dark_id.is_some() {
                            if let Some(live) = this.plugin_slots.live_theme_authoring.as_mut() {
                                live.stage = LiveThemeAuthoringStage::Committed;
                            }
                            this.commit_authored_plugin_theme_pair(
                                light_id.as_deref(),
                                dark_id.as_deref(),
                                cx,
                            );
                        }
                    }
                });
            })
            .detach();
        }
    }

    pub(crate) fn handle_plugin_dev_watch_event(
        &mut self,
        event: PluginDevWatchEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            PluginDevWatchEvent::HotReload {
                plugin_id,
                manifest,
                themes_changed,
                ..
            } => {
                let watched_dir = self
                    .plugin_slots
                    .installed
                    .iter()
                    .find(|p| p.plugin_id == plugin_id)
                    .and_then(|p| p.source_uri.as_deref().map(PathBuf::from));
                if let Some(installed) = self
                    .plugin_slots
                    .installed
                    .iter_mut()
                    .find(|p| p.plugin_id == plugin_id)
                {
                    installed.manifest = (*manifest).clone();
                }
                if themes_changed {
                    let matches_live_authoring = self
                        .plugin_slots
                        .live_theme_authoring
                        .as_ref()
                        .is_some_and(|live| {
                            !live.user_overrode_theme
                                && (live.plugin_id.as_ref() == Some(&plugin_id)
                                    || live.plugin_slug == plugin_id.slug())
                        });
                    if matches_live_authoring {
                        if let Some(live) = self.plugin_slots.live_theme_authoring.as_mut() {
                            if live.plugin_id.is_none() {
                                live.plugin_id = Some(plugin_id.clone());
                            }
                            if live.directory.is_none() {
                                live.directory = watched_dir.clone();
                            }
                            if live.stage == LiveThemeAuthoringStage::WaitingForAiStart {
                                live.stage = LiveThemeAuthoringStage::ActivePreview;
                            }
                        }
                        self.apply_live_authored_theme_preview(Some((*manifest).clone()), cx);
                    } else if let Some(runtime) = self.plugin_runtime() {
                        let home_dir = runtime.config().home_dir.clone();
                        if let Some(dir) = watched_dir.as_deref().filter(|d| d.is_dir()) {
                            if crate::theme::reapply_installed_themes_with_live_dir_override(
                                &home_dir,
                                &plugin_id,
                                plugin_id.slug(),
                                dir,
                                &manifest,
                                None,
                                cx,
                            )
                            .is_err()
                            {
                                crate::theme::reapply_installed_themes(&home_dir, None, cx);
                            }
                        } else {
                            crate::theme::reapply_installed_themes(&home_dir, None, cx);
                        }
                        self.reload_settings_theme_palette_cards(cx);
                        self.sync_workbench_window_backdrop_from_handle(cx);
                        cx.notify();
                    }
                }
                let keys: Vec<PluginSlotKey> = self
                    .plugin_slots
                    .mounts
                    .keys()
                    .filter(|k| k.plugin_id == plugin_id)
                    .cloned()
                    .collect();
                for key in keys {
                    self.reload_plugin_slot(&key, cx);
                }
            }
            PluginDevWatchEvent::PermissionsChanged {
                plugin_id,
                delta,
                next_manifest,
            } => {
                let mounts: Vec<Entity<PluginViewMount>> = self
                    .plugin_slots
                    .mounts
                    .iter()
                    .filter(|(k, _)| k.plugin_id == plugin_id)
                    .map(|(_, m)| m.clone())
                    .collect();
                for mount in mounts {
                    let delta = (*delta).clone();
                    let next_manifest = (*next_manifest).clone();
                    mount.update(cx, |m, cx| {
                        m.set_pending_approval(delta, next_manifest, cx);
                    });
                }
                cx.notify();
            }
            PluginDevWatchEvent::CheckFailed {
                plugin_id,
                findings,
            } => {
                let summary = findings
                    .first()
                    .map(|f| f.message.as_str())
                    .unwrap_or("Local plugin check failed");
                self.plugin_slots.host.diagnostics.record(
                    &plugin_id,
                    PluginDiagnosticLevel::Error,
                    "watcher",
                    "plugin_manifest_invalid",
                    summary,
                );
            }
        }
    }

    pub(crate) fn handle_plugin_ui_action(
        &mut self,
        action: PluginUiHostAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PluginUiHostAction::Toast {
                title,
                message,
                level,
                ..
            } => {
                let kind = match level.as_str() {
                    "success" => NotificationType::Success,
                    "warning" => NotificationType::Warning,
                    "error" | "danger" => NotificationType::Error,
                    _ => NotificationType::Info,
                };
                let text = if message.is_empty() {
                    title
                } else {
                    format!("{title}: {message}")
                };
                window.push_notification((kind, text), cx);
            }
            PluginUiHostAction::ConfirmDialog {
                plugin_name,
                title,
                message,
                confirm_label,
                cancel_label,
                destructive,
                responder,
                ..
            } => {
                struct ConfirmResponder(Mutex<Option<tokio::sync::oneshot::Sender<bool>>>);
                impl ConfirmResponder {
                    fn send(&self, confirmed: bool) {
                        if let Some(tx) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
                            let _ = tx.send(confirmed);
                        }
                    }
                }
                impl Drop for ConfirmResponder {
                    fn drop(&mut self) {
                        self.send(false);
                    }
                }
                let gate = Arc::new(ConfirmResponder(Mutex::new(Some(responder))));
                let gate_cancel = gate.clone();
                let gate_confirm = gate.clone();
                let dialog_title = if title.eq_ignore_ascii_case(&plugin_name) {
                    title
                } else {
                    format!("{title} ({plugin_name})")
                };
                let cancel_text = cancel_label
                    .unwrap_or_else(|| locale::text("Cancel", "取消", "取消").to_owned());
                let confirm_text = confirm_label
                    .unwrap_or_else(|| locale::text("Confirm", "确认", "確認").to_owned());
                window.open_dialog(cx, move |dialog, _, _| {
                    let gate_cancel = gate_cancel.clone();
                    let gate_confirm = gate_confirm.clone();
                    let confirm_btn = if destructive {
                        Button::new("plugin-confirm-ok")
                            .danger()
                            .label(confirm_text.clone())
                    } else {
                        Button::new("plugin-confirm-ok")
                            .primary()
                            .label(confirm_text.clone())
                    };
                    dialog
                        .title(dialog_title.clone())
                        .child(div().text_sm().child(message.clone()))
                        .footer(
                            DialogFooter::new()
                                .child(
                                    DialogClose::new().child(
                                        Button::new("plugin-confirm-cancel")
                                            .outline()
                                            .label(cancel_text.clone()),
                                    ),
                                )
                                .child(DialogAction::new().child(confirm_btn)),
                        )
                        .on_ok(move |_, _, _| {
                            gate_confirm.send(true);
                            true
                        })
                        .on_cancel(move |_, _, _| {
                            gate_cancel.send(false);
                            true
                        })
                });
            }
            PluginUiHostAction::RequestSetSecret {
                plugin_id,
                plugin_name,
                setting_key,
                setting_title,
                reason,
                responder,
            } => {
                struct SecretResponder(
                    Mutex<Option<tokio::sync::oneshot::Sender<Result<bool, String>>>>,
                );
                impl SecretResponder {
                    fn send(&self, outcome: Result<bool, String>) {
                        if let Some(tx) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
                            let _ = tx.send(outcome);
                        }
                    }
                }
                impl Drop for SecretResponder {
                    fn drop(&mut self) {
                        self.send(Ok(false));
                    }
                }
                let Some(backend) = self.plugin_backend() else {
                    let _ = responder.send(Err(
                        "capability/backend_unavailable: active backend is unavailable".to_owned(),
                    ));
                    return;
                };
                let Some(tokio_handle) = self.plugin_tokio_handle(cx) else {
                    let _ = responder.send(Err(
                        "capability/runtime_unavailable: async runtime is unavailable".to_owned(),
                    ));
                    return;
                };
                let gate = Arc::new(SecretResponder(Mutex::new(Some(responder))));
                let gate_cancel = gate.clone();
                let gate_save = gate.clone();
                let wb_weak = cx.entity().downgrade();
                let dialog_title = format!(
                    "{} · {plugin_name}",
                    locale::text("Set plugin secret", "配置插件密钥", "設定外掛金鑰")
                );
                let body_note = reason.unwrap_or_else(|| {
                    locale::text(
                        "This secret is stored securely on the Vibex host and is never returned to plugin code.",
                        "该密钥仅安全保存在 Vibex 宿主中，永远不会以明文返回给插件脚本。",
                        "該金鑰僅安全儲存在 Vibex 主機中，永遠不會以明文回傳給外掛腳本。",
                    )
                    .to_owned()
                });
                let key_label = format!("{setting_title} ({setting_key})");
                let on_submit: PluginSecretSubmitHandler = std::rc::Rc::new(move |value, cx| {
                    let gate_task = gate_save.clone();
                    let backend = backend.clone();
                    let plugin_id = plugin_id.clone();
                    let setting_key = setting_key.clone();
                    let wb_weak = wb_weak.clone();
                    let handle = tokio_handle.clone();
                    cx.spawn(async move |cx| {
                        let res = handle
                            .spawn(async move {
                                backend
                                    .plugin()
                                    .set_plugin_secret(MutationRequest::new(
                                        PluginSecretSetRequest {
                                            plugin_id: plugin_id.clone(),
                                            setting_key,
                                            plaintext_value: Some(value),
                                        },
                                    ))
                                    .await
                                    .map(|_| plugin_id)
                            })
                            .await;
                        match res {
                            Ok(Ok(pid)) => {
                                gate_task.send(Ok(true));
                                let _ = wb_weak.update(cx, |this, cx| {
                                    this.plugin_slots
                                        .notify_plugin_settings_changed(pid.as_str(), cx);
                                });
                            }
                            Ok(Err(err)) => {
                                gate_task.send(Err(format!("{}: {}", err.code, err.message)));
                            }
                            Err(err) => {
                                gate_task.send(Err(format!("storage/secret_task_failed: {err}")));
                            }
                        }
                    })
                    .detach();
                });
                let on_cancel: PluginSecretCancelHandler = std::rc::Rc::new(move |_| {
                    gate_cancel.send(Ok(false));
                });
                open_plugin_secret_dialog(
                    dialog_title,
                    body_note,
                    key_label,
                    on_submit,
                    on_cancel,
                    window,
                    cx,
                );
            }
            PluginUiHostAction::SetStatusBadge { plugin_id, text } => {
                let had_badge = self.plugin_slots.has_active_status_badge(&plugin_id);
                match text {
                    Some(badge) => {
                        self.plugin_slots
                            .status_badges
                            .insert(plugin_id.as_str().to_owned(), badge);
                    }
                    None => {
                        self.plugin_slots.status_badges.remove(plugin_id.as_str());
                    }
                }
                let has_badge = self.plugin_slots.has_active_status_badge(&plugin_id);
                if had_badge != has_badge {
                    self.plugin_slots
                        .reconcile_plugin_visibility(&plugin_id, cx);
                }
                cx.notify();
            }
            PluginUiHostAction::OpenSlot { plugin_id, view_id } => {
                self.open_plugin_view_by_id(plugin_id.as_str(), &view_id, window, cx);
            }
            PluginUiHostAction::CloseSlot { plugin_id, view_id } => {
                self.close_plugin_slot(&PluginSlotKey::new(plugin_id, view_id), cx);
            }
            PluginUiHostAction::OpenFloatingWindow {
                plugin_id,
                view_id,
                title,
                width,
                height,
            } => {
                let backend = self.plugin_backend();
                let tokio_handle = self.plugin_tokio_handle(cx);
                let reduced_motion = self.plugin_reduced_motion();
                if let Err(err) = self.plugin_slots.open_floating_window(
                    PluginSlotKey::new(plugin_id, view_id),
                    Some(title),
                    width,
                    height,
                    backend,
                    tokio_handle,
                    reduced_motion,
                    cx,
                ) {
                    window.push_notification((NotificationType::Warning, err), cx);
                }
            }
            PluginUiHostAction::OpenFileAt {
                workspace_id,
                relative_path,
                ..
            } => {
                if let Some(editor) = self
                    .plugin_slots
                    .matching_custom_editors_for_path(&relative_path)
                    .into_iter()
                    .find(|m| m.priority == PluginCustomEditorPriority::Default)
                {
                    self.open_custom_editor_for_file(
                        editor.plugin_id,
                        editor.editor_id,
                        workspace_id,
                        relative_path,
                        window,
                        cx,
                    );
                } else {
                    window.push_notification(
                        (
                            NotificationType::Info,
                            format!(
                                "{}: {relative_path}",
                                locale::text("Opened file", "已打开文件", "已開啟檔案")
                            ),
                        ),
                        cx,
                    );
                }
            }
            PluginUiHostAction::ThemeApplyPreview {
                plugin_id,
                theme_json,
            }
            | PluginUiHostAction::ThemeRegisterRuntimeVariant {
                plugin_id,
                theme_json,
            } => {
                if let Some(runtime) = self.plugin_runtime() {
                    let theme_id = format!("{}--runtime", plugin_id.slug());
                    let _ = crate::theme::preview_live_plugin_theme(
                        &runtime.config().home_dir,
                        &plugin_id,
                        plugin_id.slug(),
                        &theme_id,
                        &theme_json,
                        None,
                        Some(window),
                        cx,
                    );
                    self.sync_workbench_window_backdrop(window, cx);
                    self.reload_settings_theme_palette_cards(cx);
                }
            }
            PluginUiHostAction::ThemeClearPreview { .. } => {
                if let Some(runtime) = self.plugin_runtime() {
                    crate::theme::revert_live_plugin_theme_preview(
                        &runtime.config().home_dir,
                        Some(window),
                        cx,
                    );
                    self.sync_workbench_window_backdrop(window, cx);
                    self.reload_settings_theme_palette_cards(cx);
                }
            }
            PluginUiHostAction::ConfirmOpenUrl {
                plugin_id,
                display_url,
                ascii_host,
                request,
            } => {
                // Outbound URL phishing confirmation dialog (§5.5): always
                // displays the ASCII punycode host alongside the full URL
                // before invoking the OS URL opener.
                let request_slot = Arc::new(std::sync::Mutex::new(Some(request)));
                let req_open = request_slot.clone();
                let req_cancel = request_slot.clone();
                let url_for_open = display_url.clone();
                let host_label = if ascii_host.is_empty() {
                    display_url.clone()
                } else {
                    ascii_host.clone()
                };
                let body = format!(
                    "{}\n\n{}: {}\nURL: {}",
                    locale::text(
                        "A plugin asked to open an external link. Verify the destination host before continuing.",
                        "插件请求打开外部链接，请在继续前核对目标域名。",
                        "外掛請求開啟外部連結，請繼續前核對目標網域。",
                    ),
                    locale::text("Destination host", "目标主机", "目標主機"),
                    host_label,
                    display_url
                );
                let title = format!(
                    "{} ({})",
                    locale::text("Open external link", "打开外部链接", "開啟外部連結"),
                    plugin_id.as_str()
                );
                window.open_dialog(cx, move |dialog, _, _| {
                    let req_open = req_open.clone();
                    let req_cancel = req_cancel.clone();
                    let url_for_open = url_for_open.clone();
                    dialog
                        .title(title.clone())
                        .child(div().text_sm().child(body.clone()))
                        .footer(
                            DialogFooter::new()
                                .child(
                                    DialogClose::new().child(
                                        Button::new("plugin-url-cancel")
                                            .outline()
                                            .label(locale::text("Cancel", "取消", "取消")),
                                    ),
                                )
                                .child(DialogAction::new().child(
                                    Button::new("plugin-url-open").primary().label(locale::text(
                                        "Open link",
                                        "打开链接",
                                        "開啟連結",
                                    )),
                                )),
                        )
                        .on_ok(move |_, _, _| {
                            if let Some(req) =
                                req_open.lock().unwrap_or_else(|e| e.into_inner()).take()
                            {
                                req.handled();
                            }
                            let _ = open_external_url(&url_for_open);
                            true
                        })
                        .on_cancel(move |_, _, _| {
                            if let Some(req) =
                                req_cancel.lock().unwrap_or_else(|e| e.into_inner()).take()
                            {
                                req.handled();
                            }
                            true
                        })
                });
            }
            PluginUiHostAction::AgentSendMessage {
                plugin_id,
                plugin_name,
                text,
                session_id,
            } => {
                self.touch_plugin_last_used_async(plugin_id, cx);
                self.submit_plugin_agent_message(&plugin_name, text, session_id, window, cx);
            }
            PluginUiHostAction::AgentPostCard {
                plugin_id,
                plugin_name,
                title,
                markdown,
                tone,
            } => {
                self.touch_plugin_last_used_async(plugin_id.clone(), cx);
                let kind = match tone.as_str() {
                    "success" => NotificationType::Success,
                    "warning" => NotificationType::Warning,
                    "error" | "danger" => NotificationType::Error,
                    _ => NotificationType::Info,
                };
                let snippet = markdown
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or_default()
                    .trim();
                let summary = if snippet.is_empty() {
                    format!("[{plugin_name}] {title}")
                } else {
                    format!("[{plugin_name}] {title} — {snippet}")
                };
                self.plugin_slots.host.diagnostics.record(
                    &plugin_id,
                    PluginDiagnosticLevel::Info,
                    "agent.postCard",
                    "plugin_card_posted",
                    &summary,
                );
                window.push_notification((kind, summary), cx);
            }
            PluginUiHostAction::SubscribeTimeline {
                plugin_id,
                view_id,
                subscribe,
            } => {
                let key = PluginSlotKey::new(plugin_id, view_id);
                if subscribe {
                    self.plugin_slots.timeline_subscribers.insert(key);
                } else {
                    self.plugin_slots.timeline_subscribers.remove(&key);
                }
            }
            PluginUiHostAction::RegisterCommand {
                plugin_id,
                command_id,
                title,
            } => {
                self.plugin_slots
                    .registered_commands
                    .insert((plugin_id, command_id), title);
                cx.notify();
            }
            PluginUiHostAction::TriggerHook {
                event_name,
                payload,
            } => {
                self.dispatch_plugin_hook_event(&event_name, payload, window, cx);
            }
        }
    }
}

#[derive(Clone)]
struct PluginPolychromeSvgSource {
    fingerprint: u64,
    target_px: u32,
    bytes: Arc<[u8]>,
}

impl PartialEq for PluginPolychromeSvgSource {
    fn eq(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint && self.target_px == other.target_px
    }
}

impl Eq for PluginPolychromeSvgSource {}

impl Hash for PluginPolychromeSvgSource {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.fingerprint.hash(state);
        self.target_px.hash(state);
    }
}

enum PluginPolychromeSvgAsset {}

impl Asset for PluginPolychromeSvgAsset {
    type Source = PluginPolychromeSvgSource;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    #[allow(clippy::manual_async_fn)]
    fn load(
        source: Self::Source,
        _cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        async move {
            rasterize_svg_plugin_icon(&source.bytes, source.target_px)
                .ok_or_else(|| ImageCacheError::Asset("failed to rasterize plugin SVG icon".into()))
        }
    }
}

#[derive(Clone)]
struct PluginRasterIconSource {
    fingerprint: u64,
    target_px: u32,
    image: Arc<DynamicImage>,
}

impl PartialEq for PluginRasterIconSource {
    fn eq(&self, other: &Self) -> bool {
        self.fingerprint == other.fingerprint && self.target_px == other.target_px
    }
}

impl Eq for PluginRasterIconSource {}

impl Hash for PluginRasterIconSource {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.fingerprint.hash(state);
        self.target_px.hash(state);
    }
}

enum PluginRasterIconAsset {}

impl Asset for PluginRasterIconAsset {
    type Source = PluginRasterIconSource;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    #[allow(clippy::manual_async_fn)]
    fn load(
        source: Self::Source,
        _cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        async move {
            Ok(rasterize_dynamic_plugin_icon(
                &source.image,
                source.target_px,
            ))
        }
    }
}

/// Computes the exact 2× supersampled pixel edge length for a plugin icon
/// rendered at `logical_size_px` on a display with `scale_factor`. Matches
/// GPUI's `SMOOTH_SVG_SCALE_FACTOR = 2.0` so GPU bilinear sampling performs a
/// clean 2×2 box downsample with zero skipped texels on 1× screens and crisp
/// HiDPI rendering on 2×/3× displays.
fn plugin_icon_raster_target_px(logical_size_px: f32, scale_factor: f32) -> u32 {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let device_px = (logical_size_px * scale).ceil().max(1.0);
    ((device_px * 2.0).round() as u32).clamp(16, PLUGIN_SLOT_ICON_MAX_RASTER_EDGE_PX)
}

/// Renders a full-color (`PolychromeSvg` or `Raster`) [`PluginSlotIcon`] at
/// exact `2 × device_px` via window-cached GPUI assets so icons stay crisp at
/// every slot size and display scale factor.
pub fn render_colored_plugin_slot_icon(
    icon: PluginSlotIcon,
    size_px: f32,
    radius_px: f32,
) -> AnyElement {
    match icon {
        PluginSlotIcon::PolychromeSvg { fingerprint, bytes } => {
            img(move |window: &mut Window, cx: &mut App| {
                let source = PluginPolychromeSvgSource {
                    fingerprint,
                    target_px: plugin_icon_raster_target_px(size_px, window.scale_factor()),
                    bytes: bytes.clone(),
                };
                window.use_asset::<PluginPolychromeSvgAsset>(&source, cx)
            })
            .size(px(size_px))
            .rounded(px(radius_px))
            .object_fit(ObjectFit::Contain)
            .flex_none()
            .into_any_element()
        }
        PluginSlotIcon::Raster { fingerprint, image } => {
            img(move |window: &mut Window, cx: &mut App| {
                let source = PluginRasterIconSource {
                    fingerprint,
                    target_px: plugin_icon_raster_target_px(size_px, window.scale_factor()),
                    image: image.clone(),
                };
                window.use_asset::<PluginRasterIconAsset>(&source, cx)
            })
            .size(px(size_px))
            .rounded(px(radius_px))
            .object_fit(ObjectFit::Contain)
            .flex_none()
            .into_any_element()
        }
        PluginSlotIcon::MonochromeSvg(svg_bytes) => Icon::default()
            .data(&svg_bytes)
            .size(px(size_px))
            .into_any_element(),
    }
}

pub(crate) fn plugin_slot_icon_fingerprint(icon: &Option<PluginSlotIcon>) -> u64 {
    match icon {
        None => 0,
        Some(PluginSlotIcon::MonochromeSvg(bytes)) => {
            Arc::as_ptr(bytes) as *const () as usize as u64
        }
        Some(PluginSlotIcon::PolychromeSvg { fingerprint, .. })
        | Some(PluginSlotIcon::Raster { fingerprint, .. }) => *fingerprint,
    }
}

pub(crate) fn render_slot_icon_or_puzzle(
    custom_icon: Option<PluginSlotIcon>,
    size_px: f32,
    radius_px: f32,
    theme: &gpui_component::Theme,
) -> AnyElement {
    let mono_px = if size_px >= 14.0 { 14.0 } else { 12.0 };
    match custom_icon {
        Some(PluginSlotIcon::MonochromeSvg(svg_bytes)) => Icon::default()
            .data(&svg_bytes)
            .size(px(mono_px))
            .text_color(theme.muted_foreground)
            .into_any_element(),
        Some(colored_icon) => render_colored_plugin_slot_icon(colored_icon, size_px, radius_px),
        None => Icon::default()
            .path("icons/vibex/puzzle.svg")
            .size(px(mono_px))
            .text_color(theme.muted_foreground)
            .into_any_element(),
    }
}

fn non_empty_trimmed(opt: Option<&str>) -> Option<&str> {
    opt.map(str::trim).filter(|s| !s.is_empty())
}

fn plugin_declares_any_icon(plugin: &InstalledPlugin) -> bool {
    non_empty_trimmed(plugin.manifest.icon.as_deref()).is_some()
        || non_empty_trimmed(plugin.manifest.icon_light.as_deref()).is_some()
        || non_empty_trimmed(plugin.manifest.icon_dark.as_deref()).is_some()
        || plugin.manifest.contributes.views.iter().any(|v| {
            non_empty_trimmed(v.icon.as_deref()).is_some()
                || non_empty_trimmed(v.icon_light.as_deref()).is_some()
                || non_empty_trimmed(v.icon_dark.as_deref()).is_some()
        })
}

fn remote_icon_cache_fingerprint(plugin: &InstalledPlugin) -> String {
    format!(
        "remote|{}|{}",
        plugin.installed_version, plugin.active_content_sha256
    )
}

fn single_icon_mtime_tag(dir: &Path, icon_rel: Option<&str>) -> String {
    let Some(rel) = icon_rel else {
        return String::new();
    };
    let mtime_tag = fs::symlink_metadata(dir.join(rel))
        .ok()
        .map(|m| {
            let secs = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{}:{secs}", m.len())
        })
        .unwrap_or_default();
    format!("{rel}:{mtime_tag}")
}

fn themed_icon_cache_fingerprint(
    plugin: &InstalledPlugin,
    dir: &Path,
    default_rel: Option<&str>,
    light_rel: Option<&str>,
    dark_rel: Option<&str>,
) -> String {
    format!(
        "{}|{}|d={}|l={}|k={}",
        plugin.installed_version,
        plugin.active_content_sha256,
        single_icon_mtime_tag(dir, default_rel),
        single_icon_mtime_tag(dir, light_rel),
        single_icon_mtime_tag(dir, dark_rel),
    )
}

fn load_confined_themed_plugin_slot_icon(
    dir: &Path,
    default_rel: Option<&str>,
    light_rel: Option<&str>,
    dark_rel: Option<&str>,
) -> (ThemedPluginSlotIcon, ThemedPluginIconUris) {
    let (default_icon, default_uri) = default_rel
        .map(|rel| load_confined_plugin_slot_icon_and_uri(dir, rel))
        .unwrap_or((None, None));
    let (light_icon, light_uri) = match light_rel {
        Some(rel) if Some(rel) == default_rel => (default_icon.clone(), default_uri.clone()),
        Some(rel) => load_confined_plugin_slot_icon_and_uri(dir, rel),
        None => (None, None),
    };
    let (dark_icon, dark_uri) = match dark_rel {
        Some(rel) if Some(rel) == default_rel => (default_icon.clone(), default_uri.clone()),
        Some(rel) if Some(rel) == light_rel => (light_icon.clone(), light_uri.clone()),
        Some(rel) => load_confined_plugin_slot_icon_and_uri(dir, rel),
        None => (None, None),
    };
    (
        ThemedPluginSlotIcon {
            default: default_icon,
            light: light_icon,
            dark: dark_icon,
        },
        ThemedPluginIconUris {
            default: default_uri,
            light: light_uri,
            dark: dark_uri,
        },
    )
}

fn decode_themed_market_icon(
    icon: &vibex_core::MarketIcon,
) -> (ThemedPluginSlotIcon, ThemedPluginIconUris) {
    let (default_icon, default_uri) = decode_plugin_icon_bytes(&icon.bytes, icon.mime.as_deref());
    let (light_icon, light_uri) =
        decode_plugin_icon_bytes(&icon.light_bytes, icon.light_mime.as_deref());
    let (dark_icon, dark_uri) =
        decode_plugin_icon_bytes(&icon.dark_bytes, icon.dark_mime.as_deref());
    (
        ThemedPluginSlotIcon {
            default: default_icon,
            light: light_icon,
            dark: dark_icon,
        },
        ThemedPluginIconUris {
            default: default_uri,
            light: light_uri,
            dark: dark_uri,
        },
    )
}

fn sniff_plugin_icon_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if let Ok(text) = std::str::from_utf8(bytes)
        && text.trim_start().contains("<svg")
    {
        Some("image/svg+xml")
    } else {
        None
    }
}

const PLUGIN_SLOT_ICON_MAX_RASTER_EDGE_PX: u32 = 256;

fn plugin_icon_fingerprint(bytes: &[u8]) -> u64 {
    use sha2::{Digest as _, Sha256};

    let digest = Sha256::digest(bytes);
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(head)
}

/// Reads a plugin view's local icon asset strictly confined inside
/// `install_dir` via a single `O_NOFOLLOW | O_NONBLOCK` regular-file open,
/// verifying `(dev, ino)` identity against the canonicalized path on Unix and
/// bounding the read to [`PLUGIN_MAX_ICON_BYTES`].
fn read_confined_plugin_slot_icon_bytes(install_dir: &Path, rel_path: &str) -> Option<Vec<u8>> {
    use std::io::Read as _;

    if !is_safe_plugin_relative_path(rel_path) {
        return None;
    }
    let candidate = install_dir.join(rel_path);
    let lstat = fs::symlink_metadata(&candidate).ok()?;
    if lstat.file_type().is_symlink() || !lstat.is_file() {
        return None;
    }
    let canonical_root = fs::canonicalize(install_dir).ok()?;
    let canonical_file = fs::canonicalize(&candidate).ok()?;
    if !canonical_file.starts_with(&canonical_root) {
        return None;
    }
    #[cfg(unix)]
    let canonical_meta = {
        let meta = fs::symlink_metadata(&canonical_file).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return None;
        }
        meta
    };

    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        // macOS `<sys/fcntl.h>`: `#define O_NOFOLLOW 0x0100`, `#define O_NONBLOCK 0x0004` (stable Darwin ABI).
        options.custom_flags(0x0100 | 0x0004);
    }

    let file = options.open(&candidate).ok()?;
    let file_meta = file.metadata().ok()?;
    if !file_meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (file_meta.dev(), file_meta.ino()) != (canonical_meta.dev(), canonical_meta.ino()) {
            return None;
        }
    }
    if file_meta.len() > PLUGIN_MAX_ICON_BYTES {
        return None;
    }

    let initial_cap = file_meta.len().min(PLUGIN_MAX_ICON_BYTES).min(64 * 1024) as usize;
    let mut bytes = Vec::with_capacity(initial_cap);
    file.take(PLUGIN_MAX_ICON_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || (bytes.len() as u64) > PLUGIN_MAX_ICON_BYTES {
        return None;
    }
    Some(bytes)
}

/// Loads and decodes a plugin view's local icon asset (`svg` or raster image)
/// strictly confined inside `install_dir`, also returning a base64 data URI
/// for `nsh` surfaces such as Command Palette.
fn load_confined_plugin_slot_icon_and_uri(
    install_dir: &Path,
    rel_path: &str,
) -> (Option<PluginSlotIcon>, Option<String>) {
    let Some(bytes) = read_confined_plugin_slot_icon_bytes(install_dir, rel_path) else {
        return (None, None);
    };
    let mime_hint = rel_path
        .to_ascii_lowercase()
        .ends_with(".svg")
        .then_some("image/svg+xml");
    decode_plugin_icon_bytes(&bytes, mime_hint)
}

/// Validates and decodes raw plugin icon bytes (SVG or raster) into a
/// [`PluginSlotIcon`] (theme-tinted monochrome SVG, DPI-adaptive polychrome
/// SVG, or bounded Lanczos3-resampled raster) plus a base64 `data:` URI for
/// `nsh` surfaces.
fn decode_plugin_icon_bytes(
    bytes: &[u8],
    mime_hint: Option<&str>,
) -> (Option<PluginSlotIcon>, Option<String>) {
    if bytes.is_empty() || (bytes.len() as u64) > PLUGIN_MAX_ICON_BYTES {
        return (None, None);
    }

    let detected_mime = sniff_plugin_icon_mime(bytes).or(mime_hint);
    if detected_mime == Some("image/svg+xml") {
        if !is_safe_plugin_svg_bytes(bytes) || !validate_svg_dimensions(bytes) {
            return (None, None);
        }
        let icon = if std::str::from_utf8(bytes)
            .ok()
            .is_some_and(vibex_nsh_ui::icons::svg_uses_current_color)
        {
            PluginSlotIcon::MonochromeSvg(Arc::from(bytes))
        } else {
            PluginSlotIcon::PolychromeSvg {
                fingerprint: plugin_icon_fingerprint(bytes),
                bytes: Arc::from(bytes),
            }
        };
        let uri = format!(
            "data:image/svg+xml;base64,{}",
            BASE64_STANDARD.encode(bytes)
        );
        return (Some(icon), Some(uri));
    }

    let Some(decoded) = decode_raster_plugin_icon(bytes) else {
        return (None, None);
    };
    let uri = detected_mime.map(|m| format!("data:{m};base64,{}", BASE64_STANDARD.encode(bytes)));
    let icon = PluginSlotIcon::Raster {
        fingerprint: plugin_icon_fingerprint(bytes),
        image: decoded,
    };
    (Some(icon), uri)
}

fn validate_svg_dimensions(bytes: &[u8]) -> bool {
    let options = resvg::usvg::Options::default();
    let Ok(tree) = resvg::usvg::Tree::from_data(bytes, &options) else {
        return false;
    };
    let size = tree.size();
    let (sw, sh) = (size.width(), size.height());
    sw.is_finite() && sh.is_finite() && sw > 0.0 && sh > 0.0
}

#[cfg(test)]
fn load_confined_plugin_slot_icon(install_dir: &Path, rel_path: &str) -> Option<PluginSlotIcon> {
    load_confined_plugin_slot_icon_and_uri(install_dir, rel_path).0
}

fn decode_raster_plugin_icon(bytes: &[u8]) -> Option<Arc<DynamicImage>> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut decoded = DynamicImage::from_decoder(decoder).ok()?;
    decoded.apply_orientation(orientation);
    let (w, h) = (decoded.width().max(1), decoded.height().max(1));
    let (target_w, target_h) = fit_icon_dimensions(w, h, PLUGIN_SLOT_ICON_MAX_RASTER_EDGE_PX);
    let bounded = if (target_w, target_h) != (w, h) {
        decoded.resize_exact(target_w, target_h, FilterType::Lanczos3)
    } else {
        decoded
    };
    Some(Arc::new(bounded))
}

fn rasterize_dynamic_plugin_icon(decoded: &DynamicImage, max_edge: u32) -> Arc<RenderImage> {
    let (w, h) = (decoded.width().max(1), decoded.height().max(1));
    let (target_w, target_h) = fit_icon_dimensions(w, h, max_edge);
    let mut rgba = if (target_w, target_h) != (w, h) {
        decoded
            .resize_exact(target_w, target_h, FilterType::Lanczos3)
            .into_rgba8()
    } else {
        decoded.to_rgba8()
    };
    let pixels: &mut [u8] = rgba.as_mut();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(rgba)]))
}

fn fit_icon_dimensions(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let w = width.max(1);
    let h = height.max(1);
    let longest = w.max(h);
    if longest <= max_edge {
        return (w, h);
    }
    let scale = max_edge as f32 / longest as f32;
    let tw = ((w as f32 * scale).round() as u32).clamp(1, max_edge);
    let th = ((h as f32 * scale).round() as u32).clamp(1, max_edge);
    (tw, th)
}

fn rasterize_svg_plugin_icon(bytes: &[u8], max_edge: u32) -> Option<Arc<RenderImage>> {
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(bytes, &options).ok()?;
    let size = tree.size();
    let (sw, sh) = (size.width(), size.height());
    if !sw.is_finite() || !sh.is_finite() || sw <= 0.0 || sh <= 0.0 {
        return None;
    }
    let scale = max_edge as f32 / sw.max(sh);
    let target_w = ((sw * scale).round() as u32).clamp(1, max_edge);
    let target_h = ((sh * scale).round() as u32).clamp(1, max_edge);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(target_w, target_h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(target_w as f32 / sw, target_h as f32 / sh),
        &mut pixmap.as_mut(),
    );
    let mut pixels = pixmap.take();
    // Unpremultiply tiny-skia RGBA and swap to BGRA for GPUI RenderImage.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                if let Some(unpremultiplied) =
                    (u16::from(*channel) * 255 + alpha / 2).checked_div(alpha)
                {
                    *channel = unpremultiplied.min(255) as u8;
                }
            }
        }
        pixel.swap(0, 2);
    }
    let bgra = image::RgbaImage::from_raw(target_w, target_h, pixels)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(bgra)])))
}

type PluginSecretSubmitHandler = std::rc::Rc<dyn Fn(String, &mut App) + 'static>;
type PluginSecretCancelHandler = std::rc::Rc<dyn Fn(&mut App) + 'static>;

fn open_plugin_secret_dialog(
    dialog_title: String,
    body_note: String,
    key_label: String,
    on_submit: PluginSecretSubmitHandler,
    on_cancel: PluginSecretCancelHandler,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    let secret_input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(locale::text(
                "Enter secret value",
                "输入密钥值",
                "輸入金鑰值",
            ))
            .masked(true)
    });
    let input_for_dialog = secret_input.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let on_submit = on_submit.clone();
        let on_cancel = on_cancel.clone();
        let input_for_view = input_for_dialog.clone();
        let input_for_save = input_for_dialog.clone();
        dialog
            .title(dialog_title.clone())
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child(body_note.clone()))
                    .child(div().text_xs().font_medium().child(key_label.clone()))
                    .child(Input::new(&input_for_view).mask_toggle()),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new().child(
                            Button::new("plugin-secret-cancel")
                                .outline()
                                .label(locale::text("Cancel", "取消", "取消")),
                        ),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("plugin-secret-save")
                                .primary()
                                .label(locale::text("Save secret", "保存密钥", "儲存金鑰")),
                        ),
                    ),
            )
            .on_ok(move |_, _, cx| {
                let value = input_for_save.read(cx).value().to_string();
                if value.trim().is_empty() {
                    return false;
                }
                (on_submit)(value, cx);
                true
            })
            .on_cancel(move |_, _, cx| {
                (on_cancel)(cx);
                true
            })
    });
    secret_input
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn load_confined_plugin_slot_icon_renders_valid_svg_and_rejects_unsafe_paths() {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        fs::create_dir_all(&assets).unwrap();
        let valid_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#2dd4bf"/></svg>"##;
        fs::write(assets.join("icon.svg"), valid_svg).unwrap();
        let unsafe_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><script>alert(1)</script></svg>"#;
        fs::write(assets.join("evil.svg"), unsafe_svg).unwrap();

        let rendered = load_confined_plugin_slot_icon(dir.path(), "assets/icon.svg");
        assert!(rendered.is_some(), "valid plugin SVG should rasterize");
        assert!(
            load_confined_plugin_slot_icon(dir.path(), "../outside.svg").is_none(),
            "path traversal must be rejected"
        );
        assert!(
            load_confined_plugin_slot_icon(dir.path(), "assets/evil.svg").is_none(),
            "scripted SVG must be rejected"
        );
    }

    #[test]
    fn decode_plugin_icon_bytes_supports_remote_svg_and_caches_slot_fallback() {
        let light_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#18181b"/></svg>"##;
        let dark_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#fafafa"/></svg>"##;
        let market_icon = vibex_core::MarketIcon {
            mime: Some("image/svg+xml".to_owned()),
            bytes: dark_svg.to_vec(),
            light_mime: Some("image/svg+xml".to_owned()),
            light_bytes: light_svg.to_vec(),
            dark_mime: Some("image/svg+xml".to_owned()),
            dark_bytes: dark_svg.to_vec(),
        };
        let (icons, uris) = decode_themed_market_icon(&market_icon);
        assert!(matches!(
            icons.light,
            Some(PluginSlotIcon::PolychromeSvg { .. })
        ));
        assert!(matches!(
            icons.dark,
            Some(PluginSlotIcon::PolychromeSvg { .. })
        ));
        assert_ne!(uris.for_theme(false), uris.for_theme(true));

        let (mut mgr, _, _) = PluginSlotManager::new(None);
        let pid = PluginId::parse("vibex-ai.focus-pomodoro").unwrap();
        let slot_key = PluginSlotKey::new(pid.clone(), "focus-studio");
        assert!(mgr.icon_for_slot(&slot_key, true).is_none());

        mgr.insert_remote_plugin_icon(pid.clone(), "remote|0.1.0|abc".to_owned(), icons, uris);
        assert!(mgr.icon_for_slot(&slot_key, true).is_some());
        assert!(mgr.icon_for_slot(&slot_key, false).is_some());
        assert_ne!(
            mgr.icon_data_uri_for_plugin(&pid, false),
            mgr.icon_data_uri_for_plugin(&pid, true)
        );
    }

    #[test]
    fn plugin_icon_raster_target_px_matches_two_x_device_pixels_across_dpis() {
        // 1x display: 18px right-rail icon rasterizes at 36px (exact 2x box filter, never 64->18).
        assert_eq!(plugin_icon_raster_target_px(18.0, 1.0), 36);
        assert_eq!(plugin_icon_raster_target_px(14.0, 1.0), 28);
        // 2x Retina: 18px -> 72px; 3x HiDPI: 18px -> 108px.
        assert_eq!(plugin_icon_raster_target_px(18.0, 2.0), 72);
        assert_eq!(plugin_icon_raster_target_px(18.0, 3.0), 108);
        // Guard against invalid/zero scale factors.
        assert_eq!(plugin_icon_raster_target_px(18.0, 0.0), 36);
        assert_eq!(plugin_icon_raster_target_px(18.0, f32::NAN), 36);

        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#2dd4bf"/></svg>"##;
        let rendered_1x = rasterize_svg_plugin_icon(svg, plugin_icon_raster_target_px(18.0, 1.0))
            .expect("1x polychrome svg should rasterize");
        assert_eq!(rendered_1x.size(0).width.0, 36);
        assert_eq!(rendered_1x.size(0).height.0, 36);

        let rendered_2x = rasterize_svg_plugin_icon(svg, plugin_icon_raster_target_px(18.0, 2.0))
            .expect("2x polychrome svg should rasterize");
        assert_eq!(rendered_2x.size(0).width.0, 72);
        assert_eq!(rendered_2x.size(0).height.0, 72);
    }

    #[test]
    fn decode_plugin_icon_bytes_routes_current_color_iconify_svgs_to_monochrome() {
        let notion = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path fill="currentColor" d="M4 4h16v16H4z"/></svg>"#;
        let todo = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="none"><path stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" d="M21.38 6h-9.81m9.81 6h-9.81m9.81 6h-9.81M2.66 7.21l.88 1.08c.36.44.54.66.78.66s.42-.22.77-.67l2.72-3.35"/><rect width="5.15" height="5.15" fill="currentColor" opacity=".2" rx="1.5" transform="matrix(0 -1 -1 0 7.81 18.04)"/><rect width="5.15" height="5.15" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" stroke-width="1.5" rx="1.5" transform="matrix(0 -1 -1 0 7.81 18.04)"/></g></svg>"#;
        let clock = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="currentColor" transform="translate(2 2) scale(1.25)"><path d="M8 3.5a.5.5 0 0 0-1 0V9a.5.5 0 0 0 .252.434l3.5 2a.5.5 0 0 0 .496-.868L8 8.71z"/><path d="M8 16A8 8 0 1 0 8 0a8 8 0 0 0 0 16m7-8A7 7 0 1 1 1 8a7 7 0 0 1 14 0"/></g></svg>"#;
        for sample in [notion.as_slice(), todo.as_slice(), clock.as_slice()] {
            let (icon, uri) = decode_plugin_icon_bytes(sample, Some("image/svg+xml"));
            assert!(
                matches!(icon, Some(PluginSlotIcon::MonochromeSvg(_))),
                "currentColor Iconify SVG should decode as theme-adaptive MonochromeSvg"
            );
            let uri = uri.expect("monochrome SVG should still expose data URI");
            assert!(
                vibex_nsh_ui::icons::decode_monochrome_svg_data_uri(&uri).is_some(),
                "nsh surfaces should detect monochrome SVG data URI"
            );
        }
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        let digest = Sha256::digest(bytes);
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }

    #[test]
    fn verify_plugin_ui_bundle_integrity_accepts_matching_and_rejects_tampered() {
        let bytes = b"export default function render() { return null; }".to_vec();
        let digest = sha256_hex(&bytes);
        let valid = vibex_core::PluginUiBundleBytes {
            plugin_id: PluginId::parse("acme.demo").unwrap(),
            version: "1.0.0".to_owned(),
            sha256: digest.clone(),
            bytes: bytes.clone(),
        };
        assert!(verify_plugin_ui_bundle_integrity(&valid).is_ok());

        // Case-insensitive valid hex also succeeds.
        let mut upper = valid.clone();
        upper.sha256 = digest.to_uppercase();
        assert!(verify_plugin_ui_bundle_integrity(&upper).is_ok());

        // A single modified byte must fail with `plugin_integrity_failed`.
        let mut tampered = valid.clone();
        tampered.bytes[0] ^= 0xFF;
        let err = verify_plugin_ui_bundle_integrity(&tampered).unwrap_err();
        assert_eq!(err.0, "plugin_integrity_failed");

        // Malformed or truncated hash must also fail closed.
        let mut malformed = valid;
        malformed.sha256 = "not-a-valid-sha256".to_owned();
        let err = verify_plugin_ui_bundle_integrity(&malformed).unwrap_err();
        assert_eq!(err.0, "plugin_integrity_failed");
    }

    #[test]
    fn read_local_dev_plugin_bundle_bounds_size_and_rejects_symlinks_and_non_files() {
        let dir = tempfile::tempdir().unwrap();
        let valid = dir.path().join("bundle.js");
        fs::write(&valid, b"export default {};").unwrap();
        assert_eq!(
            read_local_dev_plugin_bundle(&valid).expect("valid bundle"),
            b"export default {};"
        );

        let oversized = dir.path().join("oversized.js");
        let oversized_file = fs::File::create(&oversized).unwrap();
        oversized_file
            .set_len(PLUGIN_MAX_ARCHIVE_BYTES + 1)
            .unwrap();
        drop(oversized_file);
        let err = read_local_dev_plugin_bundle(&oversized).expect_err("oversized bundle must fail");
        assert_eq!(err.0, "plugin_bundle_read_failed");

        let subdir = dir.path().join("subdir");
        fs::create_dir(&subdir).unwrap();
        let err = read_local_dev_plugin_bundle(&subdir).expect_err("directory bundle must fail");
        assert_eq!(err.0, "plugin_bundle_read_failed");

        #[cfg(unix)]
        {
            let link = dir.path().join("linked.js");
            std::os::unix::fs::symlink(&valid, &link).unwrap();
            let err = read_local_dev_plugin_bundle(&link).expect_err("symlink bundle must fail");
            assert_eq!(err.0, "plugin_bundle_read_failed");
        }

        #[cfg(target_os = "linux")]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            let fifo = dir.path().join("bundle.fifo");
            let c_path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
            let err =
                read_local_dev_plugin_bundle(&fifo).expect_err("FIFO bundle must fail immediately");
            assert_eq!(err.0, "plugin_bundle_read_failed");
        }
    }

    #[test]
    fn load_confined_plugin_slot_icon_rejects_oversized_empty_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let install_dir = dir.path().join("plugin");
        let assets = install_dir.join("assets");
        fs::create_dir_all(&assets).unwrap();

        let valid_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="#2dd4bf"/></svg>"##;
        let valid_path = assets.join("valid.svg");
        fs::write(&valid_path, valid_svg).unwrap();
        assert!(load_confined_plugin_slot_icon(&install_dir, "assets/valid.svg").is_some());

        let empty_path = assets.join("empty.svg");
        fs::write(&empty_path, b"").unwrap();
        assert!(load_confined_plugin_slot_icon(&install_dir, "assets/empty.svg").is_none());

        let oversized_path = assets.join("oversized.svg");
        let oversized_file = fs::File::create(&oversized_path).unwrap();
        oversized_file.set_len(PLUGIN_MAX_ICON_BYTES + 1).unwrap();
        drop(oversized_file);
        assert!(load_confined_plugin_slot_icon(&install_dir, "assets/oversized.svg").is_none());

        #[cfg(unix)]
        {
            let link_path = assets.join("symlink.svg");
            std::os::unix::fs::symlink(&valid_path, &link_path).unwrap();
            assert!(
                load_confined_plugin_slot_icon(&install_dir, "assets/symlink.svg").is_none(),
                "symlinked icon file must be rejected"
            );

            let outside_dir = dir.path().join("outside");
            fs::create_dir_all(&outside_dir).unwrap();
            fs::write(outside_dir.join("escape.svg"), valid_svg).unwrap();
            std::os::unix::fs::symlink(&outside_dir, install_dir.join("linked_dir")).unwrap();
            assert!(
                load_confined_plugin_slot_icon(&install_dir, "linked_dir/escape.svg").is_none(),
                "icon behind symlinked directory escaping install_dir must be rejected"
            );
        }
    }

    #[test]
    fn right_rail_close_collapses_without_disposing_mount() {
        let (mut mgr, _, _) = PluginSlotManager::new(None);
        let pid = PluginId::parse("vibex-ai.focus-pomodoro").unwrap();
        let key = PluginSlotKey::new(pid.clone(), "focus-studio");
        mgr.active_right_rail = Some(key.clone());
        mgr.status_badges
            .insert(pid.as_str().to_owned(), "24:59".to_owned());

        mgr.begin_right_rail_close(false);
        assert!(mgr.active_right_rail.is_none());
        assert_eq!(mgr.closing_right_rail.as_ref(), Some(&key));
        assert!(!mgr.closing_dispose_right_rail);
        assert_eq!(
            mgr.status_badges.get(pid.as_str()).map(String::as_str),
            Some("24:59")
        );

        let source = include_str!("plugin_slots.rs");
        let render_panel = source
            .split_once("    pub fn render_right_rail_panel(")
            .and_then(|(_, tail)| {
                tail.split_once("\n    /// Renders compact status-bar plugin pills")
            })
            .map(|(body, _)| body)
            .expect("render_right_rail_panel should remain inspectable");
        assert!(
            render_panel.contains("this.close_right_rail(cx)"),
            "plugin-rail-close button must collapse via close_right_rail"
        );
        assert!(
            !render_panel.contains("this.close_plugin_slot(&close_key, cx)"),
            "plugin-rail-close button must not dispose the mount"
        );

        let close_slot = source
            .split_once("    pub(crate) fn close_plugin_slot(")
            .and_then(|(_, tail)| tail.split_once("\n    pub(crate) fn handle_plugin_mount_event("))
            .map(|(body, _)| body)
            .expect("close_plugin_slot should remain inspectable");
        assert!(
            close_slot.contains("self.plugin_slots.begin_right_rail_close(false)"),
            "closing a RightRail slot must collapse without disposing the mount"
        );
        assert!(
            !close_slot.contains("begin_right_rail_close(true)"),
            "closing a RightRail slot must not schedule disposal"
        );
    }

    #[test]
    fn status_badge_keeper_preserves_visibility_when_panel_collapses() {
        let pid = PluginId::parse("vibex-ai.focus-pomodoro").unwrap();
        let rail_key = PluginSlotKey::new(pid.clone(), "focus-studio");
        let tab_key = PluginSlotKey::new(pid.clone(), "focus-tab");

        // Collapsed right-rail mount with an active status badge stays visible
        // so JS timers (e.g. countdown badges) keep ticking after panel close.
        assert_eq!(
            resolve_plugin_mount_visibility(
                &[(rail_key.clone(), PluginSlotKind::RightRail, false)],
                true,
            ),
            vec![(rail_key.clone(), true)]
        );

        // Once the badge is cleared, the collapsed mount pauses to hidden.
        assert_eq!(
            resolve_plugin_mount_visibility(
                &[(rail_key.clone(), PluginSlotKind::RightRail, false)],
                false,
            ),
            vec![(rail_key.clone(), false)]
        );

        // When another slot of the same plugin is actively shown, inactive
        // sibling mounts can pause even while a status badge is active.
        assert_eq!(
            resolve_plugin_mount_visibility(
                &[
                    (rail_key.clone(), PluginSlotKind::RightRail, false),
                    (tab_key.clone(), PluginSlotKind::WorkbenchTab, true),
                ],
                true,
            ),
            vec![(rail_key.clone(), false), (tab_key.clone(), true)]
        );

        // When all mounts are inactive and a badge is active, prefer RightRail
        // as the single background keeper so timers are not duplicated.
        assert_eq!(
            resolve_plugin_mount_visibility(
                &[
                    (tab_key.clone(), PluginSlotKind::WorkbenchTab, false),
                    (rail_key.clone(), PluginSlotKind::RightRail, false),
                ],
                true,
            ),
            vec![(tab_key.clone(), false), (rail_key.clone(), true)]
        );

        // Without a RightRail mount, fall back to the first mounted slot.
        assert_eq!(
            resolve_plugin_mount_visibility(
                &[(tab_key.clone(), PluginSlotKind::WorkbenchTab, false)],
                true,
            ),
            vec![(tab_key.clone(), true)]
        );

        // Verify PluginSlotManager active/badge helpers stay consistent.
        let (mut mgr, _, _) = PluginSlotManager::new(None);
        assert!(!mgr.has_active_status_badge(&pid));
        assert!(!mgr.is_slot_actively_shown(&rail_key));

        mgr.active_right_rail = Some(rail_key.clone());
        mgr.status_badges
            .insert(pid.as_str().to_owned(), "24:59".to_owned());
        assert!(mgr.has_active_status_badge(&pid));
        assert!(mgr.is_slot_actively_shown(&rail_key));

        mgr.begin_right_rail_close(false);
        assert!(mgr.is_slot_actively_shown(&rail_key));

        mgr.closing_right_rail = None;
        assert!(!mgr.is_slot_actively_shown(&rail_key));
        assert!(mgr.has_active_status_badge(&pid));

        mgr.status_badges
            .insert(pid.as_str().to_owned(), "   ".to_owned());
        assert!(!mgr.has_active_status_badge(&pid));
    }

    struct EmptyDialogHost;

    impl Render for EmptyDialogHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    #[gpui::test]
    fn plugin_secret_dialog_enter_submits_non_empty_secret_and_closes(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| EmptyDialogHost);
            gpui_component::Root::new(host, window, cx)
        });
        let submitted: std::rc::Rc<std::cell::RefCell<Vec<String>>> = std::rc::Rc::default();
        let cancelled = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let submitted_cb = submitted.clone();
        let cancelled_cb = cancelled.clone();
        let secret_input = cx.update(|window, cx| {
            open_plugin_secret_dialog(
                "Set plugin secret · Demo".to_string(),
                "Stored securely.".to_string(),
                "API Key (api_key)".to_string(),
                std::rc::Rc::new(move |value, _| {
                    submitted_cb.borrow_mut().push(value);
                }),
                std::rc::Rc::new(move |_| {
                    cancelled_cb.set(cancelled_cb.get() + 1);
                }),
                window,
                cx,
            )
        });
        cx.update(|window, cx| {
            secret_input.update(cx, |input, cx| input.focus(window, cx));
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.simulate_input("sk-secret-123");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();

        assert_eq!(*submitted.borrow(), vec!["sk-secret-123".to_string()]);
        assert_eq!(cancelled.get(), 0);
        cx.update(|window, cx| {
            assert!(
                !window.has_active_dialog(cx),
                "Enter with a non-empty secret must submit and close the dialog"
            );
        });
    }

    #[gpui::test]
    fn plugin_secret_dialog_enter_with_empty_secret_keeps_dialog_open_and_escape_cancels(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let host = cx.new(|_| EmptyDialogHost);
            gpui_component::Root::new(host, window, cx)
        });
        let submitted: std::rc::Rc<std::cell::RefCell<Vec<String>>> = std::rc::Rc::default();
        let cancelled = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let submitted_cb = submitted.clone();
        let cancelled_cb = cancelled.clone();
        let secret_input = cx.update(|window, cx| {
            open_plugin_secret_dialog(
                "Set plugin secret · Demo".to_string(),
                "Stored securely.".to_string(),
                "API Key (api_key)".to_string(),
                std::rc::Rc::new(move |value, _| {
                    submitted_cb.borrow_mut().push(value);
                }),
                std::rc::Rc::new(move |_| {
                    cancelled_cb.set(cancelled_cb.get() + 1);
                }),
                window,
                cx,
            )
        });
        cx.update(|window, cx| {
            secret_input.update(cx, |input, cx| input.focus(window, cx));
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        cx.simulate_input("   ");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();

        assert!(submitted.borrow().is_empty());
        assert_eq!(cancelled.get(), 0);
        cx.update(|window, cx| {
            assert!(
                window.has_active_dialog(cx),
                "Enter with whitespace-only secret must keep the dialog open"
            );
        });

        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();

        assert_eq!(cancelled.get(), 1);
        cx.update(|window, cx| {
            assert!(
                !window.has_active_dialog(cx),
                "Escape must cancel and close the plugin secret dialog"
            );
        });
    }
}
