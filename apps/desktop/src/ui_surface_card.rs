use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, Image, ImageFormat, ObjectFit, SharedString,
    WeakEntity, Window, div, img, prelude::*, px, relative,
};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    tab::{Tab, TabBar},
    v_flex,
};
use vibex_backend::MutationRequest;
use vibex_core::{
    DismissUiSurfaceRequest, ReadUiSurfaceHtmlRequest, ReadUiSurfaceSnapshotRequest,
    SetUiSurfacePinnedRequest, TimelinePayload, UiButtonKind, UiChartKind, UiGap,
    UiInteractionMode, UiNode, UiNodeKind, UiNumber, UiSemanticTone, UiSpecDocument,
    UiStackDirection, UiSurfaceActionPayload, UiSurfaceMode, UiSurfacePayload,
    UiSurfaceQuoteReference, UiSurfaceStatus, UiTableColumn, format_ui_surface_quote_attachment,
};
use vibex_desktop_model::{ComposerAttachment, TimelineRow};
use vibex_ui::{
    ResolvedUiSurface, UiSurfaceFormState, build_ui_surface_quote_reference,
    resolve_session_ui_surfaces,
};

use super::{
    InlineComposerAttachment, VibexWorkbench, inline_composer_attachment_insertion,
    inline_composer_attachment_marker,
};
use crate::code_workbench::UiSurfacePreviewMeta;
use crate::locale;

pub(super) enum UiSurfaceInputEntity {
    Single(Entity<InputState>),
    Multi(Entity<TextareaState>),
}

#[derive(Clone)]
pub(super) enum UiSurfaceSnapshotEntry {
    Loading,
    Ready {
        image: Arc<Image>,
        png_bytes: Vec<u8>,
        cache_path: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
    },
    Failed,
}

fn parse_png_dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 24 || bytes[..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return (None, None);
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        (None, None)
    } else {
        (Some(width), Some(height))
    }
}

pub(super) fn should_auto_activate_inline_ui_surface(
    latest_timestamp_ms: Option<i64>,
    app_started_at_ms: i64,
    inline_browser_capable: bool,
    already_auto_activated: bool,
) -> bool {
    inline_browser_capable
        && !already_auto_activated
        && latest_timestamp_ms.is_some_and(|ts| ts >= app_started_at_ms)
}

impl VibexWorkbench {
    pub(super) fn ui_surface_input_key(surface_id: &str, state_key: &str) -> String {
        format!("{surface_id}:{state_key}")
    }

    pub(super) fn resolved_ui_surfaces_cached(
        &self,
    ) -> std::rc::Rc<std::collections::BTreeMap<vibex_core::UiSurfaceId, ResolvedUiSurface>> {
        let timeline = self.active_timeline();
        let revision = timeline.revision;
        let item_count = timeline.items.len();
        if let Some(entry) = self.timeline_resolved_ui_surfaces_cache.borrow().as_ref()
            && entry.session_id == timeline.session_id
            && entry.revision == revision
            && entry.item_count == item_count
        {
            return entry.surfaces.clone();
        }
        let surfaces = std::rc::Rc::new(resolve_session_ui_surfaces(&timeline.items));
        *self.timeline_resolved_ui_surfaces_cache.borrow_mut() =
            Some(super::ResolvedUiSurfacesCacheEntry {
                session_id: timeline.session_id.clone(),
                revision,
                item_count,
                surfaces: surfaces.clone(),
            });
        surfaces
    }

    pub(super) fn ui_surface_in_resolved<'a>(
        &self,
        resolved: &'a std::collections::BTreeMap<vibex_core::UiSurfaceId, ResolvedUiSurface>,
        row: &TimelineRow,
    ) -> Option<&'a ResolvedUiSurface> {
        if let Some(surface_id_str) = row.id.strip_prefix("ui-surface:")
            && let Ok(surface_id) = vibex_core::UiSurfaceId::parse(surface_id_str.to_string())
            && let Some(entry) = resolved.get(&surface_id)
        {
            return Some(entry);
        }
        let item = self.timeline_row_latest_item(row)?;
        let TimelinePayload::UiSurface(surface) = &item.payload else {
            return None;
        };
        resolved.get(&surface.surface_id)
    }

    pub(super) fn ui_surface_for_row(&self, row: &TimelineRow) -> Option<ResolvedUiSurface> {
        let resolved = self.resolved_ui_surfaces_cached();
        if let Some(entry) = self.ui_surface_in_resolved(&resolved, row) {
            return Some(entry.clone());
        }
        let item = self.timeline_row_latest_item(row)?;
        let TimelinePayload::UiSurface(surface) = &item.payload else {
            return None;
        };
        Some(ResolvedUiSurface {
            effective_status: surface.status,
            payload: surface.clone(),
            action: None,
            latest_sequence: item.sequence,
        })
    }

    fn ui_surface_latest_timestamp_ms(&self, resolved: &ResolvedUiSurface) -> Option<i64> {
        self.active_timeline()
            .items
            .iter()
            .rev()
            .find(|item| item.sequence == resolved.latest_sequence)
            .map(|item| item.timestamp_ms)
    }

    pub(super) fn inline_html_canvas_height(&self, surface: &UiSurfacePayload) -> f32 {
        let raw_height = self
            .ui_surface_measured_heights
            .get(surface.surface_id.as_str())
            .copied()
            .or_else(|| {
                surface
                    .html_meta
                    .as_ref()
                    .and_then(|meta| meta.preferred_height_px)
            })
            .unwrap_or(480);
        raw_height.clamp(240, 960) as f32
    }

    pub(super) fn estimated_ui_surface_height(
        &self,
        row: &TimelineRow,
        surface: &UiSurfacePayload,
    ) -> f32 {
        let resolved = self.ui_surface_for_row(row);
        let settled = resolved
            .as_ref()
            .map(ResolvedUiSurface::collapsed_by_default)
            .unwrap_or_else(|| surface.status.is_terminal());
        let expanded = self
            .ui_surface_forms
            .get(surface.surface_id.as_str())
            .is_some_and(|form| form.expanded_after_settled);
        if settled && !expanded {
            return 44.0;
        }
        if matches!(surface.mode, UiSurfaceMode::Html | UiSurfaceMode::McpApp) {
            let surface_id = surface.surface_id.as_str();
            let auto_key = format!("{surface_id}:{}", surface.revision);
            let latest_ts = resolved
                .as_ref()
                .and_then(|entry| self.ui_surface_latest_timestamp_ms(entry));
            let will_show_inline = self.ui_surface_inline_activated.contains(surface_id)
                || should_auto_activate_inline_ui_surface(
                    latest_ts,
                    self.app_started_at_ms,
                    true,
                    self.ui_surface_auto_activated.contains(&auto_key),
                );
            if will_show_inline {
                return self.inline_html_canvas_height(surface) + 108.0;
            }
            let has_snapshot = surface
                .html_meta
                .as_ref()
                .and_then(|meta| meta.snapshot_artifact_id.as_ref())
                .is_some();
            return if has_snapshot { 368.0 } else { 160.0 };
        }
        let node_count = surface
            .spec
            .as_ref()
            .map(UiSpecDocument::node_count)
            .unwrap_or(2);
        let field_count = surface
            .spec
            .as_ref()
            .map(UiSpecDocument::input_field_count)
            .unwrap_or(0);
        (110.0 + (node_count as f32 * 24.0) + (field_count as f32 * 36.0)).clamp(120.0, 560.0)
    }

    fn ensure_ui_surface_form(
        &mut self,
        surface: &UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id = surface.surface_id.to_string();
        let entry = self
            .ui_surface_forms
            .entry(surface_id.clone())
            .or_insert_with(|| UiSurfaceFormState::from_spec(surface.spec.as_ref()));
        if let Some(spec) = &surface.spec {
            entry.sync_defaults_from_spec(spec);
            let mut text_inputs = Vec::new();
            collect_text_inputs(&spec.root, &mut text_inputs);
            for (state_key, placeholder, multiline) in text_inputs {
                let key = Self::ui_surface_input_key(&surface_id, &state_key);
                if self.ui_surface_inputs.contains_key(&key) {
                    continue;
                }
                let initial = self
                    .ui_surface_forms
                    .get(&surface_id)
                    .map(|form| form.string_value(&state_key))
                    .unwrap_or_default();
                let placeholder_text = placeholder.unwrap_or_default();
                let input = if multiline {
                    UiSurfaceInputEntity::Multi(cx.new(|cx| {
                        let mut state = TextareaState::new(window, cx)
                            .auto_grow(2, 6)
                            .placeholder(placeholder_text);
                        if !initial.is_empty() {
                            state.set_value(initial, window, cx);
                        }
                        state
                    }))
                } else {
                    UiSurfaceInputEntity::Single(cx.new(|cx| {
                        let mut state = InputState::new(window, cx).placeholder(placeholder_text);
                        if !initial.is_empty() {
                            state.set_value(initial, window, cx);
                        }
                        state
                    }))
                };
                self.ui_surface_inputs.insert(key, input);
            }
        }
    }

    pub(super) fn submit_ui_surface(
        &mut self,
        surface: UiSurfacePayload,
        action_id: Option<String>,
        label: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        let surface_id = surface.surface_id.to_string();
        // Sync current text inputs into the shared form state.
        let mut live_text_values: Vec<(String, String)> = Vec::new();
        if let Some(spec) = &surface.spec {
            let mut text_inputs = Vec::new();
            collect_text_inputs(&spec.root, &mut text_inputs);
            for (state_key, _, _) in text_inputs {
                let key = Self::ui_surface_input_key(&surface_id, &state_key);
                if let Some(input) = self.ui_surface_inputs.get(&key) {
                    let value = match input {
                        UiSurfaceInputEntity::Single(entity) => entity.read(cx).value().to_string(),
                        UiSurfaceInputEntity::Multi(entity) => entity.read(cx).value().to_string(),
                    };
                    live_text_values.push((state_key, value));
                }
            }
        }
        let form = self
            .ui_surface_forms
            .entry(surface_id.clone())
            .or_insert_with(|| UiSurfaceFormState::from_spec(surface.spec.as_ref()));
        for (state_key, value) in live_text_values {
            form.set_string(state_key, value);
        }
        if let Some(spec) = &surface.spec
            && let Err(message) = form.validate(spec)
        {
            self.agent_error = Some(message);
            cx.notify();
            return;
        }
        let request = form.build_submit_request(session_id, &surface, action_id, label, None);
        form.submitting = true;
        self.agent_action_pending = true;
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .submit_ui_surface(MutationRequest::new(request))
                .await
        });
        self.agent_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    if let Some(form) = this.ui_surface_forms.get_mut(&surface_id) {
                        form.submitting = false;
                    }
                    if this.session_generation != generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(_)) => {
                            let prefix = format!("{surface_id}:");
                            this.ui_surface_inputs
                                .retain(|key, _| !key.starts_with(&prefix));
                        }
                        Ok(Err(error)) => {
                            let message = format!("{}: {}", error.code, error.message);
                            if let Some(form) = this.ui_surface_forms.get_mut(&surface_id) {
                                form.submit_error = Some(message.clone());
                            }
                            this.agent_error = Some(message);
                        }
                        Err(error) => {
                            this.agent_error = Some(error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    pub(super) fn dismiss_ui_surface(
        &mut self,
        surface: UiSurfacePayload,
        reason: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.agent_action_pending {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        let surface_id = surface.surface_id.to_string();
        let request = DismissUiSurfaceRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: surface.revision,
            reason,
            actor_device_id: None,
        };
        self.agent_action_pending = true;
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .dismiss_ui_surface(MutationRequest::new(request))
                .await
        });
        self.agent_action_task = Some(cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    this.agent_action_pending = false;
                    if this.session_generation != generation {
                        return;
                    }
                    match outcome {
                        Ok(Ok(_)) => {
                            let prefix = format!("{surface_id}:");
                            this.ui_surface_inputs
                                .retain(|key, _| !key.starts_with(&prefix));
                        }
                        Ok(Err(error)) => {
                            this.agent_error = Some(format!("{}: {}", error.code, error.message));
                        }
                        Err(error) => {
                            this.agent_error = Some(error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        ));
        cx.notify();
    }

    fn ui_surface_preview_dir(&self) -> PathBuf {
        let base = self
            .config
            .as_ref()
            .map(|config| config.home_dir.clone())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".vibex")))
            .unwrap_or_else(|| PathBuf::from(".vibex"));
        base.join("ui-surface-preview")
    }

    fn ui_surface_safe_filename(surface_id: &str) -> String {
        let safe: String = surface_id
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
            .take(64)
            .collect();
        if safe.is_empty() {
            "surface".to_string()
        } else {
            safe
        }
    }

    pub(super) fn write_ui_surface_preview_html(
        &self,
        surface_id: &str,
        html: &str,
    ) -> Result<PathBuf, String> {
        let dir = self.ui_surface_preview_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|err| format!("failed to prepare preview directory: {err}"))?;
        let path = dir.join(format!(
            "{}.html",
            Self::ui_surface_safe_filename(surface_id)
        ));
        let normalized = normalize_legacy_sandbox_html(html);
        std::fs::write(&path, normalized.as_bytes())
            .map_err(|err| format!("failed to write preview HTML: {err}"))?;
        Ok(path)
    }

    pub(super) fn insert_ui_surface_html_cache(&mut self, cache_key: String, html: String) {
        const MAX_UI_SURFACE_HTML_CACHE: usize = 16;
        if !self.ui_surface_html_cache.contains_key(&cache_key) {
            while self.ui_surface_html_cache.len() >= MAX_UI_SURFACE_HTML_CACHE {
                if self.ui_surface_html_cache.pop_first().is_none() {
                    break;
                }
            }
        }
        self.ui_surface_html_cache.insert(cache_key, html);
    }

    fn insert_ui_surface_snapshot_cache(
        &mut self,
        cache_key: String,
        entry: UiSurfaceSnapshotEntry,
    ) {
        const MAX_UI_SURFACE_SNAPSHOT_CACHE: usize = 12;
        if !self.ui_surface_snapshots.contains_key(&cache_key) {
            while self.ui_surface_snapshots.len() >= MAX_UI_SURFACE_SNAPSHOT_CACHE {
                if self.ui_surface_snapshots.pop_first().is_none() {
                    break;
                }
            }
        }
        self.ui_surface_snapshots.insert(cache_key, entry);
    }

    fn write_ui_surface_snapshot_cache_png(
        &self,
        surface_id: &str,
        revision: u32,
        png_bytes: &[u8],
    ) -> Option<String> {
        let dir = self.ui_surface_preview_dir().join("snapshots");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(format!(
            "{}-r{revision}.png",
            Self::ui_surface_safe_filename(surface_id)
        ));
        std::fs::write(&path, png_bytes).ok()?;
        Some(path.to_string_lossy().to_string())
    }

    fn record_ui_surface_error(&mut self, for_bot: bool, message: String) {
        if for_bot {
            self.bot_shell.set_action_error(message);
        } else {
            self.agent_error = Some(message);
        }
    }

    pub(super) fn resolve_ui_surface_workspace_id(
        &self,
        session_id: &vibex_core::VibexSessionId,
        bot_id: Option<&vibex_core::BotId>,
    ) -> Option<vibex_core::WorkspaceId> {
        self.registered_session(session_id.as_str())
            .map(|session| session.workspace_id.clone())
            .or_else(|| {
                bot_id.and_then(|bid| {
                    self.bot_shell
                        .bots
                        .iter()
                        .find(|bot| &bot.id == bid)
                        .map(|bot| bot.home_workspace_id.clone())
                })
            })
            .or_else(|| {
                self.selected_session()
                    .map(|session| session.workspace_id.clone())
            })
            .or_else(|| self.workspaces.first().map(|(_, ws)| ws.id.clone()))
    }

    fn ensure_ui_surface_snapshot_loaded(
        &mut self,
        surface: &UiSurfacePayload,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.ensure_ui_surface_snapshot_loaded_for(&session_id, surface, cx);
    }

    pub(super) fn ensure_ui_surface_snapshot_loaded_for(
        &mut self,
        session_id: &vibex_core::VibexSessionId,
        surface: &UiSurfacePayload,
        cx: &mut Context<Self>,
    ) {
        let has_snapshot = surface
            .html_meta
            .as_ref()
            .and_then(|meta| meta.snapshot_artifact_id.as_ref())
            .is_some();
        if !has_snapshot {
            return;
        }
        let cache_key = format!("{}:{}", surface.surface_id, surface.revision);
        if self.ui_surface_snapshots.contains_key(&cache_key) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.insert_ui_surface_snapshot_cache(cache_key.clone(), UiSurfaceSnapshotEntry::Loading);

        let surface_id_str = surface.surface_id.to_string();
        let revision = surface.revision;
        let request = ReadUiSurfaceSnapshotRequest {
            session_id: session_id.clone(),
            surface_id: surface.surface_id.clone(),
            revision: Some(revision),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_snapshot(request).await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    let entry = match outcome {
                        Ok(Ok(response)) => BASE64_STANDARD
                            .decode(response.png_base64.as_bytes())
                            .ok()
                            .filter(|bytes| !bytes.is_empty())
                            .map(|png_bytes| {
                                let cache_path = this.write_ui_surface_snapshot_cache_png(
                                    &surface_id_str,
                                    revision,
                                    &png_bytes,
                                );
                                let (width, height) = parse_png_dimensions(&png_bytes);
                                let image = Arc::new(Image::from_bytes(
                                    ImageFormat::Png,
                                    png_bytes.clone(),
                                ));
                                UiSurfaceSnapshotEntry::Ready {
                                    image,
                                    png_bytes,
                                    cache_path,
                                    width,
                                    height,
                                }
                            })
                            .unwrap_or(UiSurfaceSnapshotEntry::Failed),
                        _ => UiSurfaceSnapshotEntry::Failed,
                    };
                    this.insert_ui_surface_snapshot_cache(cache_key, entry);
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(super) fn open_ui_surface_in_preview(
        &mut self,
        surface: UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.open_ui_surface_in_preview_for(session_id, surface, None, window, cx);
    }

    pub(super) fn open_ui_surface_in_preview_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        bot_id: Option<vibex_core::BotId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let for_bot = bot_id.is_some();
        let workspace_id = self.resolve_ui_surface_workspace_id(&session_id, bot_id.as_ref());
        let preview_meta = UiSurfacePreviewMeta {
            session_id: session_id.clone(),
            workspace_id,
            surface_id: surface.surface_id.clone(),
            revision: surface.revision,
            mode: surface.mode,
            title: surface.title.clone(),
            origin_label: if surface.origin_label.trim().is_empty() {
                match surface.mode {
                    UiSurfaceMode::McpApp => {
                        locale::text("MCP App", "MCP 应用", "MCP 應用").to_string()
                    }
                    UiSurfaceMode::Html => {
                        locale::text("Agent Canvas", "Agent 画布", "Agent 畫布").to_string()
                    }
                    UiSurfaceMode::Spec => {
                        locale::text("Agent UI", "Agent 界面", "Agent 介面").to_string()
                    }
                }
            } else {
                surface.origin_label.clone()
            },
            fallback_markdown: surface.fallback_markdown.clone(),
        };
        let is_dark = cx.theme().is_dark();
        let surface_id_str = surface.surface_id.to_string();
        let revision = surface.revision;
        let cache_key = format!(
            "{}:{}:{}",
            surface_id_str,
            revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            match self.write_ui_surface_preview_html(&surface_id_str, &html) {
                Ok(path) => {
                    self.code_workbench.update(cx, |workbench, cx| {
                        workbench.open_ui_surface_html_preview(path, preview_meta, window, cx);
                    });
                    self.reveal_code_preview(cx);
                }
                Err(error) => {
                    self.record_ui_surface_error(for_bot, error);
                    cx.notify();
                }
            }
            return;
        }

        let expected_session_id = session_id.clone();
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(revision),
            dark_mode: Some(is_dark),
        };
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                let still_active = if for_bot {
                    this.bot_shell.bot_mode
                        && this.active_bot_direct_session_id().as_ref()
                            == Some(&expected_session_id)
                } else {
                    this.session_generation == generation
                };
                if !still_active {
                    return;
                }
                match outcome {
                    Ok(Ok(response)) => {
                        this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                        match this.write_ui_surface_preview_html(&surface_id_str, &response.html) {
                            Ok(path) => {
                                this.code_workbench.update(cx, |workbench, cx| {
                                    workbench.open_ui_surface_html_preview(
                                        path,
                                        preview_meta.clone(),
                                        window,
                                        cx,
                                    );
                                });
                                this.reveal_code_preview(cx);
                            }
                            Err(error) => {
                                this.record_ui_surface_error(for_bot, error);
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        this.record_ui_surface_error(
                            for_bot,
                            format!("{}: {}", error.code, error.message),
                        );
                    }
                    Err(error) => {
                        this.record_ui_surface_error(for_bot, error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn toggle_ui_surface_pin(
        &mut self,
        surface: UiSurfacePayload,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.toggle_ui_surface_pin_for(session_id, surface, pinned, None, cx);
    }

    pub(super) fn toggle_ui_surface_pin_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        pinned: bool,
        bot_id: Option<vibex_core::BotId>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let for_bot = bot_id.is_some();
        let expected_session_id = session_id.clone();
        let request = SetUiSurfacePinnedRequest {
            session_id,
            surface_id: surface.surface_id,
            pinned,
            actor_device_id: None,
        };
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .agent()
                .set_ui_surface_pinned(MutationRequest::new(request))
                .await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    let still_active = if for_bot {
                        this.bot_shell.bot_mode
                            && this.active_bot_direct_session_id().as_ref()
                                == Some(&expected_session_id)
                    } else {
                        this.session_generation == generation
                    };
                    if !still_active {
                        return;
                    }
                    match outcome {
                        Ok(Ok(_)) => {
                            if let Some(bid) = bot_id.clone() {
                                this.refresh_bot_detail(bid, cx);
                            }
                        }
                        Ok(Err(error)) => {
                            this.record_ui_surface_error(
                                for_bot,
                                format!("{}: {}", error.code, error.message),
                            );
                        }
                        Err(error) => {
                            this.record_ui_surface_error(for_bot, error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    pub(crate) fn quote_ui_surface_reference(
        &mut self,
        reference: UiSurfaceQuoteReference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bot_shell.bot_mode
            && let Some(scope_key) = self.active_bot_composer_scope_key()
        {
            let excerpt = reference
                .selected_summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&reference.title)
                .to_string();
            self.bot_shell.reply_quote_seq = self.bot_shell.reply_quote_seq.wrapping_add(1).max(1);
            let seq = self.bot_shell.reply_quote_seq;
            self.bot_shell.pending_reply_quote = Some((seq, scope_key, reference.title, excerpt));
            cx.notify();
            return;
        }
        let attachment = format_ui_surface_quote_attachment(&reference);
        self.composer_attachment_serial = self.composer_attachment_serial.saturating_add(1);
        let serial = self.composer_attachment_serial;
        let marker = inline_composer_attachment_marker(serial);
        let inline_attachment = InlineComposerAttachment {
            attachment: ComposerAttachment {
                id: format!("ui-surface-quote:{serial}"),
                label: attachment.label,
                path: attachment.uri,
                mime_type: attachment.mime_type,
            },
            marker: marker.clone(),
        };
        self.composer_attachments.push(inline_attachment);
        let input = self.ensure_composer_input(window, cx);
        input.update(cx, |input, cx| {
            input.replace(inline_composer_attachment_insertion(&marker), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn quote_ui_surface(
        &mut self,
        surface: &UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let form = self.ui_surface_forms.get(surface.surface_id.as_str());
        let reference = build_ui_surface_quote_reference(surface, form);
        self.quote_ui_surface_reference(reference, window, cx);
    }

    pub(super) fn reveal_ui_surface_in_timeline(
        &mut self,
        surface_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.ui_surface_forms
            .entry(surface_id.to_string())
            .or_default()
            .expanded_after_settled = true;

        let target_row_id = format!("ui-surface:{surface_id}");
        let turns = self.conversation_turns_cached();
        let target = turns
            .iter()
            .enumerate()
            .rev()
            .find_map(|(turn_index, turn)| {
                let row = turn.process_rows.iter().rev().find(|row| {
                    row.kind == vibex_desktop_model::TimelineRowKind::UiSurface
                        && (row.id == target_row_id
                            || self.ui_surface_for_row(row).is_some_and(|resolved| {
                                resolved.payload.surface_id.as_str() == surface_id
                            }))
                })?;
                let item_id = row.item_ids.last()?.clone();
                Some((turn.id.clone(), turn_index, item_id))
            });

        if let Some((turn_id, turn_index, item_id)) = target {
            self.timeline_scroll_wheel_idle_task = None;
            self.timeline_follow.set_following_bottom(false);
            self.timeline_scroll_to_latest_pending = false;
            self.timeline_scroll_anchor_pending = false;
            self.pending_session_search_reveal_item_id = None;
            self.invalidate_timeline_turn_measurement(&turn_id);
            self.rebuild_timeline_sizes();
            self.pending_permission_reveal_item_id = Some(item_id);
            self.timeline_scroll.scroll_to_reveal_item(turn_index);
        }
        cx.notify();
    }

    pub(super) fn invalidate_ui_surface_turn_measurement(&mut self, surface_id: &str) {
        let target_row_id = format!("ui-surface:{surface_id}");
        let turns = self.conversation_turns_cached();
        let turn_id = turns.iter().rev().find_map(|turn| {
            let matches = turn.process_rows.iter().any(|row| {
                row.kind == vibex_desktop_model::TimelineRowKind::UiSurface
                    && (row.id == target_row_id
                        || self.ui_surface_for_row(row).is_some_and(|resolved| {
                            resolved.payload.surface_id.as_str() == surface_id
                        }))
            });
            matches.then(|| turn.id.clone())
        });
        if let Some(turn_id) = turn_id {
            self.invalidate_timeline_turn_measurement(&turn_id);
            self.rebuild_timeline_sizes();
        }
    }

    pub(super) fn render_pinned_ui_surfaces_strip(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let resolved = self.resolved_ui_surfaces_cached();
        let mut pinned: Vec<ResolvedUiSurface> = resolved
            .values()
            .filter(|surface| surface.payload.pinned)
            .cloned()
            .collect();
        if pinned.is_empty() {
            return None;
        }
        pinned.sort_by_key(|surface| surface.latest_sequence);
        Some(
            h_flex()
                .id("pinned-ui-surfaces-strip")
                .w_full()
                .flex_none()
                .items_center()
                .gap_2()
                .px_4()
                .py_1p5()
                .border_b_1()
                .border_color(cx.theme().border.opacity(0.75))
                .bg(cx.theme().secondary.opacity(0.42))
                .overflow_x_hidden()
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            Icon::new(IconName::StarFill)
                                .size(px(11.0))
                                .text_color(cx.theme().warning),
                        )
                        .child(locale::text("Pinned", "已置顶", "已釘選")),
                )
                .children(pinned.into_iter().map(|entry| {
                    let surface = entry.payload;
                    let surface_id = surface.surface_id.to_string();
                    let is_mcp_app = surface.mode == UiSurfaceMode::McpApp;
                    let reveal_surface_id = surface_id.clone();
                    let unpin_surface = surface.clone();
                    let origin = if surface.origin_label.trim().is_empty() {
                        "UI".to_string()
                    } else {
                        surface.origin_label.clone()
                    };
                    let origin_color = if is_mcp_app {
                        cx.theme().primary
                    } else {
                        cx.theme().info
                    };
                    h_flex()
                        .id(format!("pinned-ui-chip:{surface_id}"))
                        .flex_none()
                        .items_center()
                        .gap_1p5()
                        .rounded_full()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .pl_2()
                        .pr_1()
                        .py(px(2.0))
                        .child(
                            h_flex()
                                .id(format!("pinned-ui-open:{surface_id}"))
                                .items_center()
                                .gap_1p5()
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reveal_ui_surface_in_timeline(&reveal_surface_id, cx);
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(origin_color)
                                        .child(origin),
                                )
                                .child(
                                    div()
                                        .max_w(px(180.0))
                                        .truncate()
                                        .text_xs()
                                        .font_medium()
                                        .text_color(cx.theme().foreground)
                                        .child(surface.title.clone()),
                                ),
                        )
                        .child(
                            Button::new(format!("pinned-ui-unpin:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .icon(IconName::Close)
                                .tooltip(locale::text("Unpin", "取消置顶", "取消釘選"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_ui_surface_pin(unpin_surface.clone(), false, cx);
                                })),
                        )
                }))
                .into_any_element(),
        )
    }

    fn copy_ui_surface_html_source(&mut self, surface: UiSurfacePayload, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.copy_ui_surface_html_source_for(session_id, surface, false, cx);
    }

    pub(super) fn copy_ui_surface_html_source_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        for_bot: bool,
        cx: &mut Context<Self>,
    ) {
        let is_dark = cx.theme().is_dark();
        let cache_key = format!(
            "{}:{}:{}",
            surface.surface_id,
            surface.revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            cx.write_to_clipboard(ClipboardItem::new_string(html));
            if for_bot {
                self.bot_shell.copy_notice = Some(
                    locale::text(
                        "Copied HTML source",
                        "已复制 HTML 源码",
                        "已複製 HTML 原始碼",
                    )
                    .to_string(),
                );
                cx.notify();
            }
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(surface.revision),
            dark_mode: Some(is_dark),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| match outcome {
                    Ok(Ok(response)) => {
                        this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                        cx.write_to_clipboard(ClipboardItem::new_string(response.html));
                        if for_bot {
                            this.bot_shell.copy_notice = Some(
                                locale::text(
                                    "Copied HTML source",
                                    "已复制 HTML 源码",
                                    "已複製 HTML 原始碼",
                                )
                                .to_string(),
                            );
                            cx.notify();
                        }
                    }
                    Ok(Err(error)) => {
                        this.record_ui_surface_error(
                            for_bot,
                            format!("{}: {}", error.code, error.message),
                        );
                        cx.notify();
                    }
                    Err(error) => {
                        this.record_ui_surface_error(for_bot, error.to_string());
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }

    fn write_and_reveal_ui_surface_png(
        &mut self,
        surface_id: &str,
        revision: u32,
        png_bytes: &[u8],
        for_bot: bool,
        cx: &mut Context<Self>,
    ) {
        let exports_dir = self.ui_surface_preview_dir().join("exports");
        if let Err(error) = std::fs::create_dir_all(&exports_dir) {
            self.record_ui_surface_error(
                for_bot,
                format!("failed to create export directory: {error}"),
            );
            cx.notify();
            return;
        }
        let filename = format!(
            "{}-r{}.png",
            Self::ui_surface_safe_filename(surface_id),
            revision
        );
        let export_path = exports_dir.join(filename);
        if let Err(error) = std::fs::write(&export_path, png_bytes) {
            self.record_ui_surface_error(
                for_bot,
                format!("failed to export PNG snapshot: {error}"),
            );
            cx.notify();
            return;
        }
        let _ = crate::platform::reveal_path_in_file_manager(&export_path);
        if for_bot {
            self.bot_shell.export_notice = Some(
                locale::text(
                    "Exported PNG snapshot",
                    "已导出 PNG 快照",
                    "已匯出 PNG 快照",
                )
                .to_string(),
            );
            cx.notify();
        }
    }

    fn export_ui_surface_png(&mut self, surface: UiSurfacePayload, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.export_ui_surface_png_for(session_id, surface, false, cx);
    }

    pub(super) fn export_ui_surface_png_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        for_bot: bool,
        cx: &mut Context<Self>,
    ) {
        let cache_key = format!("{}:{}", surface.surface_id, surface.revision);
        if let Some(UiSurfaceSnapshotEntry::Ready { png_bytes, .. }) =
            self.ui_surface_snapshots.get(&cache_key).cloned()
        {
            self.write_and_reveal_ui_surface_png(
                surface.surface_id.as_str(),
                surface.revision,
                &png_bytes,
                for_bot,
                cx,
            );
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let surface_id_str = surface.surface_id.to_string();
        let revision = surface.revision;
        let request = ReadUiSurfaceSnapshotRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(revision),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_snapshot(request).await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| match outcome {
                    Ok(Ok(response)) => {
                        if let Ok(png_bytes) =
                            BASE64_STANDARD.decode(response.png_base64.as_bytes())
                            && !png_bytes.is_empty()
                        {
                            this.write_and_reveal_ui_surface_png(
                                &surface_id_str,
                                revision,
                                &png_bytes,
                                for_bot,
                                cx,
                            );
                        } else {
                            this.record_ui_surface_error(
                                for_bot,
                                "failed to decode UI surface PNG snapshot".to_string(),
                            );
                            cx.notify();
                        }
                    }
                    Ok(Err(error)) => {
                        this.record_ui_surface_error(
                            for_bot,
                            format!("{}: {}", error.code, error.message),
                        );
                        cx.notify();
                    }
                    Err(error) => {
                        this.record_ui_surface_error(for_bot, error.to_string());
                        cx.notify();
                    }
                });
            },
        )
        .detach();
    }

    fn open_ui_surface_external(&mut self, surface: UiSurfacePayload, cx: &mut Context<Self>) {
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        self.open_ui_surface_external_for(session_id, surface, false, cx);
    }

    pub(super) fn open_ui_surface_external_for(
        &mut self,
        session_id: vibex_core::VibexSessionId,
        surface: UiSurfacePayload,
        for_bot: bool,
        cx: &mut Context<Self>,
    ) {
        let is_dark = cx.theme().is_dark();
        let cache_key = format!(
            "{}:{}:{}",
            surface.surface_id,
            surface.revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            match self.write_ui_surface_preview_html(surface.surface_id.as_str(), &html) {
                Ok(path) => {
                    if let Err(error) = crate::platform::open_path_with_default_app(&path) {
                        self.record_ui_surface_error(
                            for_bot,
                            format!("{}: {}", error.code, error.message),
                        );
                        cx.notify();
                    }
                }
                Err(error) => {
                    self.record_ui_surface_error(for_bot, error);
                    cx.notify();
                }
            }
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let surface_id_str = surface.surface_id.to_string();
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(surface.revision),
            dark_mode: Some(is_dark),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        cx.spawn(
            async move |entity: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let outcome = runner.await;
                let _ = entity.update(cx, |this, cx| {
                    match outcome {
                        Ok(Ok(response)) => {
                            this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                            match this
                                .write_ui_surface_preview_html(&surface_id_str, &response.html)
                            {
                                Ok(path) => {
                                    if let Err(error) =
                                        crate::platform::open_path_with_default_app(&path)
                                    {
                                        this.record_ui_surface_error(
                                            for_bot,
                                            format!("{}: {}", error.code, error.message),
                                        );
                                    }
                                }
                                Err(error) => {
                                    this.record_ui_surface_error(for_bot, error);
                                }
                            }
                        }
                        Ok(Err(error)) => {
                            this.record_ui_surface_error(
                                for_bot,
                                format!("{}: {}", error.code, error.message),
                            );
                        }
                        Err(error) => {
                            this.record_ui_surface_error(for_bot, error.to_string());
                        }
                    }
                    cx.notify();
                });
            },
        )
        .detach();
    }

    fn ensure_inline_ui_surface_loaded(
        &mut self,
        surface: &UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_dark = cx.theme().is_dark();
        let surface_id_str = surface.surface_id.to_string();
        let workbench = self.code_workbench.read(cx);
        if workbench.inline_ui_surface_browser_matches(
            &surface_id_str,
            surface.revision,
            is_dark,
            cx,
        ) || !workbench.can_host_inline_ui_surface_browser(&surface_id_str)
        {
            return;
        }
        if self.code_workbench.update(cx, |workbench, cx| {
            workbench.resume_inline_ui_surface_browser_if_matching(
                &surface_id_str,
                surface.revision,
                is_dark,
                cx,
            )
        }) {
            return;
        }
        let Some(session_id) = self.selected_session_id.clone() else {
            return;
        };
        let preview_meta = UiSurfacePreviewMeta {
            session_id: session_id.clone(),
            workspace_id: self.resolve_ui_surface_workspace_id(&session_id, None),
            surface_id: surface.surface_id.clone(),
            revision: surface.revision,
            mode: surface.mode,
            title: surface.title.clone(),
            origin_label: surface.origin_label.clone(),
            fallback_markdown: surface.fallback_markdown.clone(),
        };
        let cache_key = format!(
            "{}:{}:{}",
            surface_id_str,
            surface.revision,
            if is_dark { "dark" } else { "light" }
        );
        if let Some(html) = self.ui_surface_html_cache.get(&cache_key).cloned() {
            match self.write_ui_surface_preview_html(&surface_id_str, &html) {
                Ok(path) => {
                    let revision = surface.revision;
                    self.code_workbench.update(cx, |workbench, cx| {
                        workbench.ensure_inline_ui_surface_browser(
                            path,
                            preview_meta,
                            revision,
                            is_dark,
                            window,
                            cx,
                        );
                    });
                }
                Err(_) => {
                    self.code_workbench.update(cx, |workbench, cx| {
                        workbench.mark_inline_ui_surface_browser_failed(surface_id_str, cx);
                    });
                }
            }
            return;
        }
        if self.ui_surface_inline_loading.contains(&cache_key) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.ui_surface_inline_loading.insert(cache_key.clone());
        let revision = surface.revision;
        let request = ReadUiSurfaceHtmlRequest {
            session_id,
            surface_id: surface.surface_id.clone(),
            revision: Some(revision),
            dark_mode: Some(is_dark),
        };
        let generation = self.session_generation;
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.agent().read_ui_surface_html(request).await
        });
        cx.spawn_in(window, async move |entity, cx| {
            let outcome = runner.await;
            let _ = entity.update_in(cx, |this, window, cx| {
                this.ui_surface_inline_loading.remove(&cache_key);
                if this.session_generation != generation {
                    return;
                }
                if let Ok(Ok(response)) = outcome {
                    this.insert_ui_surface_html_cache(cache_key, response.html.clone());
                    if let Ok(path) =
                        this.write_ui_surface_preview_html(&surface_id_str, &response.html)
                    {
                        this.code_workbench.update(cx, |workbench, cx| {
                            workbench.ensure_inline_ui_surface_browser(
                                path,
                                preview_meta,
                                revision,
                                is_dark,
                                window,
                                cx,
                            );
                        });
                        return;
                    }
                }
                this.code_workbench.update(cx, |workbench, cx| {
                    workbench.mark_inline_ui_surface_browser_failed(surface_id_str, cx);
                });
            });
        })
        .detach();
    }

    fn activate_inline_ui_surface(
        &mut self,
        surface: UiSurfacePayload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface_id = surface.surface_id.to_string();
        let inserted = self.ui_surface_inline_activated.insert(surface_id.clone());
        self.ensure_inline_ui_surface_loaded(&surface, window, cx);
        if inserted {
            self.invalidate_ui_surface_turn_measurement(&surface_id);
        }
        cx.notify();
    }

    fn render_html_ui_surface_card(
        &mut self,
        row: &TimelineRow,
        surface: UiSurfacePayload,
        latest_timestamp_ms: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let surface_id = surface.surface_id.to_string();
        let inline_browser_capable = self
            .code_workbench
            .read(cx)
            .can_host_inline_ui_surface_browser(&surface_id);
        let auto_key = format!("{surface_id}:{}", surface.revision);
        if should_auto_activate_inline_ui_surface(
            latest_timestamp_ms,
            self.app_started_at_ms,
            inline_browser_capable,
            self.ui_surface_auto_activated.contains(&auto_key),
        ) {
            self.ui_surface_auto_activated.insert(auto_key);
            self.ui_surface_inline_activated.insert(surface_id.clone());
        }

        let already_hosted = self
            .code_workbench
            .read(cx)
            .inline_ui_surface_browser(&surface_id)
            .is_some();
        let inline_activated =
            already_hosted || self.ui_surface_inline_activated.contains(&surface_id);
        if inline_activated && inline_browser_capable {
            self.ensure_inline_ui_surface_loaded(&surface, window, cx);
        }

        let inline_browser = self
            .code_workbench
            .read(cx)
            .inline_ui_surface_browser(&surface_id);
        let has_inline_browser = inline_browser.is_some();
        let expect_inline_canvas =
            has_inline_browser || (inline_activated && inline_browser_capable);
        if !expect_inline_canvas {
            self.ensure_ui_surface_snapshot_loaded(&surface, cx);
        }

        let cache_key = format!("{surface_id}:{}", surface.revision);
        let snapshot_state = self.ui_surface_snapshots.get(&cache_key).cloned();
        let has_ready_png = matches!(snapshot_state, Some(UiSurfaceSnapshotEntry::Ready { .. }));
        let can_export_png = has_ready_png
            || surface
                .html_meta
                .as_ref()
                .and_then(|meta| meta.snapshot_artifact_id.as_ref())
                .is_some();
        let canvas_height = self.inline_html_canvas_height(&surface);

        let is_mcp_app = surface.mode == UiSurfaceMode::McpApp;
        let origin_label = if surface.origin_label.trim().is_empty() {
            if is_mcp_app {
                locale::text("MCP App", "MCP 应用", "MCP 應用").to_string()
            } else {
                locale::text("Agent Canvas", "Agent 画布", "Agent 畫布").to_string()
            }
        } else {
            surface.origin_label.clone()
        };
        let origin_color = if is_mcp_app {
            cx.theme().primary
        } else {
            cx.theme().info
        };

        let activate_surface = surface.clone();
        let preview_surface = surface.clone();
        let thumb_surface = surface.clone();
        let pin_surface = surface.clone();
        let quote_surface = surface.clone();
        let copy_html_surface = surface.clone();
        let export_png_surface = surface.clone();
        let external_surface = surface.clone();
        let is_pinned = surface.pinned;
        let show_activate_button = !expect_inline_canvas && inline_browser_capable;

        let summary_excerpt: String = surface
            .fallback_markdown
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(4)
            .collect::<Vec<_>>()
            .join("\n");

        let preview_button = {
            let side_preview_mode = expect_inline_canvas || show_activate_button;
            let button = Button::new(format!("ui-html-open-preview:{surface_id}"))
                .xsmall()
                .icon(IconName::ExternalLink)
                .label(if side_preview_mode {
                    locale::text("Side Preview", "右侧预览", "右側預覽")
                } else {
                    locale::text("Open in Preview", "在预览中打开", "在預覽中開啟")
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_ui_surface_in_preview(preview_surface.clone(), window, cx);
                }));
            if side_preview_mode {
                button.ghost()
            } else {
                button.primary()
            }
        };

        let header = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap(px(2.0))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(origin_color.opacity(0.14))
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(origin_color)
                                    .child(origin_label),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(surface.title.clone()),
                            )
                            .when(surface.revision > 1, |this| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("v{}", surface.revision)),
                                )
                            }),
                    )
                    .when_some(surface.subtitle.clone(), |this, subtitle| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(subtitle),
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(format!("ui-html-pin:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .icon(if is_pinned {
                                IconName::StarFill
                            } else {
                                IconName::Star
                            })
                            .tooltip(if is_pinned {
                                locale::text("Unpin view", "取消置顶视图", "取消釘選檢視")
                            } else {
                                locale::text("Pin to top", "置顶到会话顶部", "釘選到會話頂部")
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_ui_surface_pin(pin_surface.clone(), !is_pinned, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("ui-html-quote:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .label(locale::text("Quote", "引用", "引用"))
                            .tooltip(locale::text(
                                "Quote in follow-up message",
                                "引用并追问",
                                "引用並追問",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.quote_ui_surface(&quote_surface, window, cx);
                            })),
                    )
                    .when(show_activate_button, |this| {
                        this.child(
                            Button::new(format!("ui-html-activate-inline:{surface_id}"))
                                .xsmall()
                                .primary()
                                .icon(IconName::Play)
                                .label(locale::text("Interactive", "加载交互", "載入互動"))
                                .tooltip(locale::text(
                                    "Load interactive live canvas",
                                    "加载可交互实时画布",
                                    "載入可互動即時畫布",
                                ))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.activate_inline_ui_surface(
                                        activate_surface.clone(),
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    })
                    .child(preview_button),
            );

        let canvas_block: Option<AnyElement> = if let Some(browser) = inline_browser {
            Some(
                div()
                    .id(format!("ui-html-live-canvas:{surface_id}"))
                    .w_full()
                    .h(px(canvas_height))
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .child(browser)
                    .into_any_element(),
            )
        } else if expect_inline_canvas {
            Some(
                v_flex()
                    .id(format!("ui-html-live-canvas-loading:{surface_id}"))
                    .w_full()
                    .h(px(canvas_height))
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(locale::text(
                        "Loading live canvas…",
                        "正在加载交互画布…",
                        "正在載入互動畫布…",
                    ))
                    .into_any_element(),
            )
        } else {
            match snapshot_state {
                Some(UiSurfaceSnapshotEntry::Ready { image, .. }) => Some(
                    div()
                        .id(format!("ui-html-thumb:{surface_id}"))
                        .w_full()
                        .max_h(px(260.0))
                        .overflow_hidden()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if inline_browser_capable {
                                this.activate_inline_ui_surface(thumb_surface.clone(), window, cx);
                            } else {
                                this.open_ui_surface_in_preview(thumb_surface.clone(), window, cx);
                            }
                        }))
                        .child(
                            img(image)
                                .w_full()
                                .max_h(px(260.0))
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element(),
                ),
                Some(UiSurfaceSnapshotEntry::Loading) => Some(
                    div()
                        .w_full()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary.opacity(0.45))
                        .px_3()
                        .py_4()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(locale::text(
                            "Loading preview…",
                            "正在加载预览…",
                            "正在載入預覽…",
                        ))
                        .into_any_element(),
                ),
                _ => None,
            }
        };

        let footer = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(cx.theme().border.opacity(0.6))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if is_mcp_app {
                        locale::text(
                            "MCP App · Sandboxed Bridge",
                            "MCP App · 沙箱桥接",
                            "MCP App · 沙箱橋接",
                        )
                    } else {
                        locale::text(
                            "Sandboxed HTML · Offline CSP",
                            "沙箱 HTML · 离线安全策略",
                            "沙箱 HTML · 離線安全策略",
                        )
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(format!("ui-html-copy-src:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Copy)
                            .label(locale::text("Copy HTML", "复制源码", "複製原始碼"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_ui_surface_html_source(copy_html_surface.clone(), cx);
                            })),
                    )
                    .when(can_export_png, |this| {
                        this.child(
                            Button::new(format!("ui-html-export-png:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .icon(IconName::File)
                                .label(locale::text("Export PNG", "导出 PNG", "匯出 PNG"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.export_ui_surface_png(export_png_surface.clone(), cx);
                                })),
                        )
                    })
                    .child(
                        Button::new(format!("ui-html-open-ext:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Globe)
                            .label(locale::text("Open External", "外部打开", "外部開啟"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_ui_surface_external(external_surface.clone(), cx);
                            })),
                    ),
            );

        v_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary.opacity(0.32))
            .px_3()
            .py_2p5()
            .gap_2p5()
            .child(header)
            .when_some(canvas_block, |this, block| this.child(block))
            .when(
                !expect_inline_canvas && !summary_excerpt.is_empty(),
                |this| {
                    this.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .overflow_hidden()
                            .text_xs()
                            .line_height(relative(1.45))
                            .text_color(cx.theme().muted_foreground)
                            .child(summary_excerpt),
                    )
                },
            )
            .child(footer)
            .into_any_element()
    }

    pub(super) fn render_ui_surface_card(
        &mut self,
        row: &TimelineRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(resolved) = self.ui_surface_for_row(row) else {
            return self.render_fallback_process_row(row, cx);
        };
        let surface = resolved.payload.clone();
        if matches!(surface.mode, UiSurfaceMode::Html | UiSurfaceMode::McpApp) {
            let latest_timestamp_ms = self.ui_surface_latest_timestamp_ms(&resolved);
            return self.render_html_ui_surface_card(row, surface, latest_timestamp_ms, window, cx);
        }
        let surface_id = surface.surface_id.to_string();
        let is_waiting = resolved.is_waiting();
        let is_settled = resolved.collapsed_by_default();

        if is_waiting {
            self.ensure_ui_surface_form(&surface, window, cx);
        }

        let expanded_after_settled = self
            .ui_surface_forms
            .get(&surface_id)
            .is_some_and(|form| form.expanded_after_settled);
        let show_raw_json = self
            .ui_surface_forms
            .get(&surface_id)
            .is_some_and(|form| form.show_raw_json);
        let submit_error = self
            .ui_surface_forms
            .get(&surface_id)
            .and_then(|form| form.submit_error.clone());

        if is_settled && !expanded_after_settled {
            return self.render_collapsed_ui_surface_row(row, &resolved, cx);
        }

        let border_color = if is_waiting {
            cx.theme().info.opacity(0.55)
        } else {
            cx.theme().border
        };
        let card_bg = if is_waiting {
            cx.theme()
                .info
                .opacity(if cx.theme().is_dark() { 0.06 } else { 0.035 })
        } else {
            cx.theme().secondary.opacity(0.35)
        };

        let status_color = match resolved.effective_status {
            UiSurfaceStatus::Waiting => cx.theme().info,
            UiSurfaceStatus::Settled => cx.theme().success,
            UiSurfaceStatus::Error => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let origin_label = if surface.origin_label.trim().is_empty() {
            locale::text("Agent UI", "Agent 界面", "Agent 介面").to_string()
        } else {
            surface.origin_label.clone()
        };

        let copy_markdown = surface.fallback_markdown.clone();
        let toggle_json_id = surface_id.clone();
        let collapse_id = surface_id.clone();
        let pin_surface = surface.clone();
        let quote_surface = surface.clone();
        let is_pinned = surface.pinned;

        let header = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .rounded_full()
                            .px_2()
                            .py(px(1.0))
                            .text_xs()
                            .font_medium()
                            .bg(cx.theme().info.opacity(0.16))
                            .text_color(cx.theme().info)
                            .child(origin_label),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_semibold()
                            .text_color(cx.theme().foreground)
                            .child(surface.title.clone()),
                    )
                    .when(
                        is_waiting
                            || is_settled
                            || resolved.effective_status == UiSurfaceStatus::Streaming,
                        |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .rounded_full()
                                    .px_2()
                                    .py(px(1.0))
                                    .text_xs()
                                    .font_medium()
                                    .bg(status_color.opacity(0.14))
                                    .text_color(status_color)
                                    .child(resolved.status_badge()),
                            )
                        },
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new(format!("ui-surface-pin:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .icon(if is_pinned {
                                IconName::StarFill
                            } else {
                                IconName::Star
                            })
                            .tooltip(if is_pinned {
                                locale::text("Unpin view", "取消置顶视图", "取消釘選檢視")
                            } else {
                                locale::text("Pin to top", "置顶到会话顶部", "釘選到會話頂部")
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_ui_surface_pin(pin_surface.clone(), !is_pinned, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("ui-surface-quote:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .label(locale::text("Quote", "引用", "引用"))
                            .tooltip(locale::text(
                                "Quote in follow-up message",
                                "引用并追问",
                                "引用並追問",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.quote_ui_surface(&quote_surface, window, cx);
                            })),
                    )
                    .child(
                        Button::new(format!("ui-surface-copy-md:{surface_id}"))
                            .xsmall()
                            .ghost()
                            .icon(IconName::Copy)
                            .tooltip(locale::text(
                                "Copy Markdown",
                                "复制 Markdown",
                                "複製 Markdown",
                            ))
                            .on_click(cx.listener(move |_this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_markdown.clone(),
                                ));
                            })),
                    )
                    .when(surface.spec.is_some(), |this| {
                        this.child(
                            Button::new(format!("ui-surface-toggle-json:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .label(if show_raw_json {
                                    locale::text("Card", "卡片", "卡片")
                                } else {
                                    "JSON"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let entry = this
                                        .ui_surface_forms
                                        .entry(toggle_json_id.clone())
                                        .or_default();
                                    entry.show_raw_json = !entry.show_raw_json;
                                    this.invalidate_ui_surface_turn_measurement(&toggle_json_id);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(is_settled, |this| {
                        this.child(
                            Button::new(format!("ui-surface-collapse:{surface_id}"))
                                .xsmall()
                                .ghost()
                                .icon(IconName::ChevronUp)
                                .tooltip(locale::text("Collapse", "收起", "收起"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let entry = this
                                        .ui_surface_forms
                                        .entry(collapse_id.clone())
                                        .or_default();
                                    entry.expanded_after_settled = false;
                                    this.invalidate_ui_surface_turn_measurement(&collapse_id);
                                    cx.notify();
                                })),
                        )
                    }),
            );

        let body: AnyElement = if show_raw_json {
            let pretty = surface
                .spec
                .as_ref()
                .and_then(|spec| serde_json::to_string_pretty(spec).ok())
                .unwrap_or_else(|| surface.fallback_markdown.clone());
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .p_2()
                .text_xs()
                .font_family(cx.theme().mono_font_family.clone())
                .text_color(cx.theme().foreground)
                .child(pretty)
                .into_any_element()
        } else if let Some(spec) = &surface.spec {
            self.render_ui_node(
                &surface,
                &spec.root,
                is_waiting,
                resolved.action.as_ref(),
                window,
                cx,
            )
        } else {
            div()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .overflow_hidden()
                .text_sm()
                .line_height(relative(1.5))
                .text_color(cx.theme().foreground)
                .child(surface.fallback_markdown.clone())
                .into_any_element()
        };

        let has_explicit_submit = surface
            .spec
            .as_ref()
            .is_some_and(|spec| !spec.buttons().is_empty());
        let has_inputs = surface
            .spec
            .as_ref()
            .is_some_and(|spec| spec.input_field_count() > 0);
        let needs_default_submit = is_waiting && has_inputs && !has_explicit_submit;

        let dismiss_surface = surface.clone();
        let default_submit_surface = surface.clone();
        let footer = is_waiting.then(|| {
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .pt_2()
                .border_t_1()
                .border_color(cx.theme().border.opacity(0.6))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .whitespace_normal()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if surface.interaction == UiInteractionMode::Blocking {
                            locale::text(
                                "Agent is waiting for your input",
                                "Agent 正在等待你的输入",
                                "Agent 正在等待你的輸入",
                            )
                        } else {
                            locale::text("Interactive card", "交互卡片", "互動卡片")
                        }),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new(format!("ui-surface-dismiss:{surface_id}"))
                                .small()
                                .ghost()
                                .icon(IconName::Close)
                                .label(locale::text("Dismiss", "关闭", "關閉"))
                                .disabled(self.agent_action_pending)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dismiss_ui_surface(
                                        dismiss_surface.clone(),
                                        Some("user_dismissed".to_string()),
                                        cx,
                                    );
                                })),
                        )
                        .when(needs_default_submit, |this| {
                            this.child(
                                Button::new(format!("ui-surface-default-submit:{surface_id}"))
                                    .small()
                                    .primary()
                                    .icon(IconName::Check)
                                    .label(locale::text("Submit", "提交", "提交"))
                                    .disabled(self.agent_action_pending)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.submit_ui_surface(
                                            default_submit_surface.clone(),
                                            Some("submit".to_string()),
                                            Some("Submit".to_string()),
                                            cx,
                                        );
                                    })),
                            )
                        }),
                )
        });

        v_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .gap_3()
            .rounded_lg()
            .border_1()
            .border_color(border_color)
            .bg(card_bg)
            .p_3()
            .child(header)
            .when_some(surface.subtitle.clone(), |this, subtitle| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .overflow_hidden()
                        .text_xs()
                        .line_height(relative(1.45))
                        .text_color(cx.theme().muted_foreground)
                        .child(subtitle),
                )
            })
            .child(body)
            .when_some(submit_error, |this, err| {
                this.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .overflow_hidden()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().danger.opacity(0.45))
                        .bg(cx.theme().danger.opacity(0.08))
                        .px_2p5()
                        .py_1p5()
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(err),
                )
            })
            .when_some(footer, |this, footer| this.child(footer))
            .into_any_element()
    }

    fn render_collapsed_ui_surface_row(
        &mut self,
        row: &TimelineRow,
        resolved: &ResolvedUiSurface,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let surface_id = resolved.payload.surface_id.to_string();
        let status_color = match resolved.effective_status {
            UiSurfaceStatus::Settled => cx.theme().success,
            UiSurfaceStatus::Error => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let status_icon = match resolved.effective_status {
            UiSurfaceStatus::Settled => IconName::CircleCheck,
            UiSurfaceStatus::Error => IconName::CircleX,
            _ => IconName::Dash,
        };
        let summary = resolved.summary_line();
        let expand_id = surface_id.clone();

        h_flex()
            .id(row.id.clone())
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border.opacity(0.75))
            .bg(cx.theme().secondary.opacity(0.32))
            .px_2p5()
            .py_1p5()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                let entry = this.ui_surface_forms.entry(expand_id.clone()).or_default();
                entry.expanded_after_settled = true;
                this.invalidate_ui_surface_turn_measurement(&expand_id);
                cx.notify();
            }))
            .child(
                Icon::new(status_icon)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(status_color),
            )
            .child(
                div()
                    .flex_none()
                    .rounded_full()
                    .px_1p5()
                    .py(px(1.0))
                    .text_xs()
                    .bg(cx.theme().info.opacity(0.14))
                    .text_color(cx.theme().info)
                    .child(resolved.payload.origin_label.clone()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .text_color(cx.theme().foreground)
                    .child(resolved.payload.title.clone()),
            )
            .when(!summary.is_empty(), |this| {
                this.child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("· {summary}")),
                )
            })
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .font_medium()
                    .text_color(status_color)
                    .child(resolved.status_badge()),
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(14.0))
                    .flex_none()
                    .text_color(cx.theme().muted_foreground),
            )
            .into_any_element()
    }

    #[allow(clippy::only_used_in_recursion)]
    fn render_ui_node(
        &mut self,
        surface: &UiSurfacePayload,
        node: &UiNode,
        interactive: bool,
        settled_action: Option<&UiSurfaceActionPayload>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let surface_id = surface.surface_id.as_str();
        match &node.kind {
            UiNodeKind::Stack {
                direction,
                gap,
                children,
            } => {
                let rendered: Vec<AnyElement> = children
                    .iter()
                    .map(|child| {
                        self.render_ui_node(surface, child, interactive, settled_action, window, cx)
                    })
                    .collect();
                let spacing = ui_gap_px(*gap);
                match direction {
                    UiStackDirection::Vertical => v_flex()
                        .w_full()
                        .min_w_0()
                        .gap(px(spacing))
                        .children(rendered)
                        .into_any_element(),
                    UiStackDirection::Horizontal => h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_wrap()
                        .items_center()
                        .gap(px(spacing))
                        .children(rendered)
                        .into_any_element(),
                }
            }
            UiNodeKind::Grid {
                columns,
                gap,
                children,
            } => {
                let seen_width = f32::from(self.timeline_list_seen_width);
                let available_width = (seen_width > 0.0).then(|| (seen_width - 64.0).max(0.0));
                let cols = effective_grid_columns(*columns, available_width);
                let spacing = ui_gap_px(*gap);
                let mut rows = Vec::new();
                for chunk in children.chunks(cols) {
                    let row_items: Vec<AnyElement> = chunk
                        .iter()
                        .map(|child| {
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .overflow_hidden()
                                .child(self.render_ui_node(
                                    surface,
                                    child,
                                    interactive,
                                    settled_action,
                                    window,
                                    cx,
                                ))
                                .into_any_element()
                        })
                        .collect();
                    rows.push(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_stretch()
                            .gap(px(spacing))
                            .children(row_items)
                            .into_any_element(),
                    );
                }
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(spacing))
                    .children(rows)
                    .into_any_element()
            }
            UiNodeKind::Section {
                title,
                subtitle,
                children,
            } => {
                let rendered: Vec<AnyElement> = children
                    .iter()
                    .map(|child| {
                        self.render_ui_node(surface, child, interactive, settled_action, window, cx)
                    })
                    .collect();
                v_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.7))
                    .bg(cx.theme().background.opacity(0.55))
                    .p_2p5()
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(title.clone()),
                            )
                            .when_some(subtitle.clone(), |this, sub| {
                                this.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(sub),
                                )
                            }),
                    )
                    .children(rendered)
                    .into_any_element()
            }
            UiNodeKind::Divider => div()
                .w_full()
                .h(px(1.0))
                .bg(cx.theme().border.opacity(0.8))
                .into_any_element(),
            UiNodeKind::Text {
                text,
                tone,
                emphasis,
                monospace,
            } => {
                let color = ui_tone_color(*tone, cx);
                let mut el = div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .overflow_hidden()
                    .text_sm()
                    .line_height(relative(1.5))
                    .text_color(color);
                if *emphasis {
                    el = el.font_semibold();
                }
                if *monospace {
                    el = el
                        .font_family(cx.theme().mono_font_family.clone())
                        .rounded_md()
                        .bg(cx.theme().secondary)
                        .px_2()
                        .py_1()
                        .text_xs();
                }
                el.child(text.clone()).into_any_element()
            }
            UiNodeKind::Metric {
                label,
                value,
                delta,
                tone,
            } => {
                let tone_color = ui_tone_color(*tone, cx);
                render_metric_card(label, value, delta.as_deref(), tone_color, cx)
                    .into_any_element()
            }
            UiNodeKind::Badge { label, tone } => {
                let tone_color = ui_tone_color(*tone, cx);
                div()
                    .flex_none()
                    .max_w_full()
                    .min_w_0()
                    .truncate()
                    .rounded_full()
                    .px_2()
                    .py(px(2.0))
                    .text_xs()
                    .font_medium()
                    .bg(tone_color.opacity(0.14))
                    .text_color(tone_color)
                    .child(label.clone())
                    .into_any_element()
            }
            UiNodeKind::Kv { items } => v_flex()
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border.opacity(0.7))
                .bg(cx.theme().background.opacity(0.5))
                .children(items.iter().enumerate().map(|(idx, item)| {
                    let value_color = item
                        .tone
                        .map(|tone| ui_tone_color(tone, cx))
                        .unwrap_or_else(|| cx.theme().foreground);
                    let align_left =
                        display_text_width(&item.value) > 40 || item.value.contains('\n');
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_start()
                        .justify_between()
                        .gap_3()
                        .px_2p5()
                        .py_1p5()
                        .when(idx > 0, |this| {
                            this.border_t_1()
                                .border_color(cx.theme().border.opacity(0.5))
                        })
                        .child(
                            div()
                                .min_w_0()
                                .max_w(relative(0.42))
                                .whitespace_normal()
                                .overflow_hidden()
                                .text_xs()
                                .line_height(relative(1.45))
                                .text_color(cx.theme().muted_foreground)
                                .child(item.key.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .whitespace_normal()
                                .overflow_hidden()
                                .when(!align_left, |this| this.text_right())
                                .text_xs()
                                .line_height(relative(1.45))
                                .font_medium()
                                .text_color(value_color)
                                .child(item.value.clone()),
                        )
                }))
                .into_any_element(),
            UiNodeKind::Table { columns, rows } => {
                let surface_id_str = surface.surface_id.to_string();
                let table_node_id = node.id.clone();
                let selected_row_idx = self
                    .ui_surface_forms
                    .get(&surface_id_str)
                    .and_then(|form| form.selected_table_row(&table_node_id));
                let col_weights = compute_table_column_weights(columns, rows);
                v_flex()
                    .w_full()
                    .min_w_0()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_start()
                            .bg(cx.theme().secondary.opacity(0.75))
                            .px_2p5()
                            .py_1p5()
                            .gap_2()
                            .children(columns.iter().enumerate().map(|(col_idx, col)| {
                                let weight = col_weights.get(col_idx).copied().unwrap_or(1.0);
                                flex_column_cell(weight)
                                    .whitespace_normal()
                                    .overflow_hidden()
                                    .text_xs()
                                    .line_height(relative(1.4))
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(col.label.clone())
                            }))
                            .child(div().w(px(16.0)).flex_none()),
                    )
                    .children(rows.iter().enumerate().map(|(row_idx, row_cells)| {
                        let is_selected = selected_row_idx == Some(row_idx);
                        let sid = surface_id_str.clone();
                        let tid = table_node_id.clone();
                        let quote_ref =
                            build_table_row_quote_reference(surface, columns, row_idx, row_cells);
                        let copy_text = format_table_row_copy_text(columns, row_cells);
                        let collapse_sid = surface_id_str.clone();
                        let collapse_tid = table_node_id.clone();
                        let row_detail_title = row_cells
                            .iter()
                            .find(|cell| !cell.trim().is_empty())
                            .cloned()
                            .unwrap_or_default();

                        v_flex()
                            .w_full()
                            .min_w_0()
                            .border_t_1()
                            .border_color(cx.theme().border.opacity(0.55))
                            .child(
                                h_flex()
                                    .id(format!(
                                        "ui-table-row:{surface_id_str}:{table_node_id}:{row_idx}"
                                    ))
                                    .w_full()
                                    .min_w_0()
                                    .items_start()
                                    .px_2p5()
                                    .py_2()
                                    .gap_2()
                                    .cursor_pointer()
                                    .when(is_selected, |this| {
                                        this.bg(cx.theme().primary.opacity(0.12))
                                    })
                                    .when(!is_selected, |this| {
                                        this.hover(|style| {
                                            style.bg(cx.theme().secondary.opacity(0.42))
                                        })
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let form =
                                            this.ui_surface_forms.entry(sid.clone()).or_default();
                                        form.toggle_table_row(tid.clone(), row_idx);
                                        this.invalidate_ui_surface_turn_measurement(&sid);
                                        cx.notify();
                                    }))
                                    .children(columns.iter().enumerate().map(|(col_idx, _)| {
                                        let weight =
                                            col_weights.get(col_idx).copied().unwrap_or(1.0);
                                        let cell =
                                            row_cells.get(col_idx).cloned().unwrap_or_default();
                                        flex_column_cell(weight)
                                            .whitespace_normal()
                                            .overflow_hidden()
                                            .text_xs()
                                            .line_height(relative(1.45))
                                            .text_color(cx.theme().foreground)
                                            .child(cell)
                                    }))
                                    .child(
                                        div()
                                            .w(px(16.0))
                                            .flex_none()
                                            .pt(px(2.0))
                                            .flex()
                                            .justify_end()
                                            .child(
                                                Icon::new(if is_selected {
                                                    IconName::ChevronDown
                                                } else {
                                                    IconName::ChevronRight
                                                })
                                                .size(px(12.0))
                                                .text_color(if is_selected {
                                                    cx.theme().primary
                                                } else {
                                                    cx.theme().muted_foreground.opacity(0.7)
                                                }),
                                            ),
                                    ),
                            )
                            .when(is_selected, |this| {
                                this.child(
                                    v_flex()
                                        .id(format!(
                                            "ui-table-row-detail:{surface_id_str}:{table_node_id}:{row_idx}"
                                        ))
                                        .w_full()
                                        .min_w_0()
                                        .gap_2()
                                        .border_t_1()
                                        .border_color(cx.theme().primary.opacity(0.25))
                                        .bg(cx.theme().background.opacity(0.85))
                                        .px_3()
                                        .py_2p5()
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .min_w_0()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    h_flex()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .child(
                                                            div()
                                                                .flex_none()
                                                                .rounded(px(4.0))
                                                                .bg(cx.theme().primary.opacity(0.14))
                                                                .px_1p5()
                                                                .py(px(1.0))
                                                                .text_xs()
                                                                .font_semibold()
                                                                .text_color(cx.theme().primary)
                                                                .child(format!(
                                                                    "{} #{}",
                                                                    locale::text(
                                                                        "Details",
                                                                        "详情",
                                                                        "詳情",
                                                                    ),
                                                                    row_idx + 1
                                                                )),
                                                        )
                                                        .when(
                                                            !row_detail_title.is_empty(),
                                                            |this| {
                                                                this.child(
                                                                    div()
                                                                        .min_w_0()
                                                                        .flex_1()
                                                                        .truncate()
                                                                        .text_xs()
                                                                        .font_medium()
                                                                        .text_color(
                                                                            cx.theme()
                                                                                .muted_foreground,
                                                                        )
                                                                        .child(row_detail_title),
                                                                )
                                                            },
                                                        ),
                                                )
                                                .child(
                                                    h_flex()
                                                        .flex_none()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(
                                                            Button::new(format!(
                                                                "ui-table-row-quote:{surface_id_str}:{table_node_id}:{row_idx}"
                                                            ))
                                                            .xsmall()
                                                            .ghost()
                                                            .label(locale::text(
                                                                "Quote row",
                                                                "引用此行",
                                                                "引用此行",
                                                            ))
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.quote_ui_surface_reference(
                                                                        quote_ref.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                        )
                                                        .child(
                                                            Button::new(format!(
                                                                "ui-table-row-copy:{surface_id_str}:{table_node_id}:{row_idx}"
                                                            ))
                                                            .xsmall()
                                                            .ghost()
                                                            .icon(IconName::Copy)
                                                            .label(locale::text(
                                                                "Copy",
                                                                "复制",
                                                                "複製",
                                                            ))
                                                            .on_click(cx.listener(
                                                                move |_, _, _, cx| {
                                                                    cx.write_to_clipboard(
                                                                        ClipboardItem::new_string(
                                                                            copy_text.clone(),
                                                                        ),
                                                                    );
                                                                },
                                                            )),
                                                        )
                                                        .child(
                                                            Button::new(format!(
                                                                "ui-table-row-close:{surface_id_str}:{table_node_id}:{row_idx}"
                                                            ))
                                                            .xsmall()
                                                            .ghost()
                                                            .label(locale::text(
                                                                "Collapse",
                                                                "收起",
                                                                "收起",
                                                            ))
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let form = this
                                                                        .ui_surface_forms
                                                                        .entry(collapse_sid.clone())
                                                                        .or_default();
                                                                    form.toggle_table_row(
                                                                        collapse_tid.clone(),
                                                                        row_idx,
                                                                    );
                                                                    this.invalidate_ui_surface_turn_measurement(
                                                                        &collapse_sid,
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            v_flex()
                                                .w_full()
                                                .min_w_0()
                                                .gap_2()
                                                .children(columns.iter().enumerate().map(
                                                    |(col_idx, col)| {
                                                        let value = row_cells
                                                            .get(col_idx)
                                                            .map(|s| s.trim())
                                                            .filter(|s| !s.is_empty())
                                                            .unwrap_or("—")
                                                            .to_string();
                                                        v_flex()
                                                            .w_full()
                                                            .min_w_0()
                                                            .gap_0p5()
                                                            .when(col_idx > 0, |this| {
                                                                this.pt_1p5()
                                                                    .border_t_1()
                                                                    .border_color(
                                                                        cx.theme()
                                                                            .border
                                                                            .opacity(0.45),
                                                                    )
                                                            })
                                                            .child(
                                                                div()
                                                                    .w_full()
                                                                    .min_w_0()
                                                                    .whitespace_normal()
                                                                    .text_xs()
                                                                    .font_semibold()
                                                                    .text_color(
                                                                        cx.theme().muted_foreground,
                                                                    )
                                                                    .child(col.label.clone()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .w_full()
                                                                    .min_w_0()
                                                                    .whitespace_normal()
                                                                    .overflow_hidden()
                                                                    .text_xs()
                                                                    .line_height(relative(1.55))
                                                                    .text_color(
                                                                        cx.theme().foreground,
                                                                    )
                                                                    .child(value),
                                                            )
                                                    },
                                                )),
                                        ),
                                )
                            })
                    }))
                    .into_any_element()
            }
            UiNodeKind::Callout { title, text, tone } => {
                let tone_color = ui_tone_color(*tone, cx);
                v_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_1()
                    .rounded_md()
                    .border_1()
                    .border_color(tone_color.opacity(0.35))
                    .border_l_2()
                    .bg(tone_color.opacity(0.08))
                    .px_3()
                    .py_2()
                    .when_some(title.clone(), |this, heading| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .font_semibold()
                                .text_color(tone_color)
                                .child(heading),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .overflow_hidden()
                            .text_sm()
                            .line_height(relative(1.45))
                            .text_color(cx.theme().foreground)
                            .child(text.clone()),
                    )
                    .into_any_element()
            }
            UiNodeKind::FileLink {
                path,
                line,
                end_line,
                label,
            } => {
                let display = label.clone().unwrap_or_else(|| match (line, end_line) {
                    (Some(start), Some(end)) if end > start => format!("{path}:{start}-{end}"),
                    (Some(start), _) => format!("{path}:{start}"),
                    _ => path.clone(),
                });
                let open_path = path.clone();
                Button::new(format!("ui-surface-file:{surface_id}:{}", node.id))
                    .xsmall()
                    .secondary()
                    .max_w_full()
                    .icon(IconName::File)
                    .label(display)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_code_file(open_path.clone(), window, cx);
                    }))
                    .into_any_element()
            }
            UiNodeKind::TextInput {
                state_key,
                label,
                description,
                required,
                ..
            } => {
                let key = Self::ui_surface_input_key(surface_id, state_key);
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let recorded_value = settled_action
                    .and_then(|a| a.values.get(state_key))
                    .map(format_json_value)
                    .or_else(|| {
                        self.ui_surface_forms
                            .get(surface_id)
                            .map(|f| f.string_value(state_key))
                    })
                    .unwrap_or_default();

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(render_field_label(label, *required, cx))
                    .when_some(description.clone(), |this, desc| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(desc),
                        )
                    })
                    .child(if interactive {
                        if let Some(input_entity) = self.ui_surface_inputs.get(&key) {
                            match input_entity {
                                UiSurfaceInputEntity::Single(entity) => {
                                    Input::new(entity).small().into_any_element()
                                }
                                UiSurfaceInputEntity::Multi(entity) => Textarea::new(entity)
                                    .small()
                                    .w_full()
                                    .h(px(72.0))
                                    .into_any_element(),
                            }
                        } else {
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(recorded_value)
                                .into_any_element()
                        }
                    } else {
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .overflow_hidden()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border.opacity(0.6))
                            .bg(cx.theme().secondary.opacity(0.4))
                            .px_2p5()
                            .py_1p5()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(if recorded_value.is_empty() {
                                "—".to_string()
                            } else {
                                recorded_value
                            })
                            .into_any_element()
                    })
                    .when_some(field_error, |this, err| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(err),
                        )
                    })
                    .into_any_element()
            }
            UiNodeKind::Select {
                state_key,
                label,
                description,
                options,
                required,
                ..
            } => {
                let selected_val = if interactive {
                    self.ui_surface_forms
                        .get(surface_id)
                        .map(|f| f.string_value(state_key))
                        .unwrap_or_default()
                } else {
                    settled_action
                        .and_then(|a| a.values.get(state_key))
                        .map(format_json_value)
                        .unwrap_or_default()
                };
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let surface_id_owned = surface_id.to_string();
                let key_owned = state_key.clone();

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .child(render_field_label(label, *required, cx))
                    .when_some(description.clone(), |this, desc| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(desc),
                        )
                    })
                    .child(h_flex().w_full().min_w_0().flex_wrap().gap_1p5().children(
                        options.iter().enumerate().map(|(idx, opt)| {
                            let is_selected = selected_val == opt.value;
                            let sid = surface_id_owned.clone();
                            let sk = key_owned.clone();
                            let val = opt.value.clone();
                            let btn = Button::new(format!(
                                "ui-surface-select:{surface_id}:{state_key}:{idx}"
                            ))
                            .small()
                            .max_w_full()
                            .disabled(!interactive || self.agent_action_pending)
                            .label(opt.label.clone());
                            let btn = if is_selected {
                                btn.primary().icon(IconName::Check)
                            } else {
                                btn.secondary()
                            };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                let form = this.ui_surface_forms.entry(sid.clone()).or_default();
                                form.set_string(sk.clone(), val.clone());
                                cx.notify();
                            }))
                        }),
                    ))
                    .when_some(field_error, |this, err| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(err),
                        )
                    })
                    .into_any_element()
            }
            UiNodeKind::CheckboxGroup {
                state_key,
                label,
                description,
                options,
                required,
                ..
            } => {
                let checked_values: Vec<String> = if interactive {
                    self.ui_surface_forms
                        .get(surface_id)
                        .map(|f| f.selected_array(state_key))
                        .unwrap_or_default()
                } else {
                    settled_action
                        .and_then(|a| a.values.get(state_key))
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let surface_id_owned = surface_id.to_string();
                let key_owned = state_key.clone();

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .child(render_field_label(label, *required, cx))
                    .when_some(description.clone(), |this, desc| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(desc),
                        )
                    })
                    .child(h_flex().w_full().min_w_0().flex_wrap().gap_1p5().children(
                        options.iter().enumerate().map(|(idx, opt)| {
                            let is_checked = checked_values.iter().any(|v| v == &opt.value);
                            let sid = surface_id_owned.clone();
                            let sk = key_owned.clone();
                            let val = opt.value.clone();
                            let btn = Button::new(format!(
                                "ui-surface-check:{surface_id}:{state_key}:{idx}"
                            ))
                            .small()
                            .max_w_full()
                            .disabled(!interactive || self.agent_action_pending)
                            .label(opt.label.clone());
                            let btn = if is_checked {
                                btn.primary().icon(IconName::Check)
                            } else {
                                btn.secondary()
                            };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                let form = this.ui_surface_forms.entry(sid.clone()).or_default();
                                form.toggle_checkbox(&sk, &val);
                                cx.notify();
                            }))
                        }),
                    ))
                    .when_some(field_error, |this, err| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(err),
                        )
                    })
                    .into_any_element()
            }
            UiNodeKind::Button {
                action_id,
                label,
                kind,
                ..
            } => {
                let surface_clone = surface.clone();
                let aid = action_id.clone();
                let lbl = label.clone();
                let btn = Button::new(format!(
                    "ui-surface-btn:{surface_id}:{}:{action_id}",
                    node.id
                ))
                .small()
                .max_w_full()
                .label(label.clone())
                .disabled(!interactive || self.agent_action_pending);
                let btn = match kind {
                    UiButtonKind::Primary => btn.primary(),
                    UiButtonKind::Secondary => btn.secondary(),
                    UiButtonKind::Danger => btn.danger(),
                    UiButtonKind::Ghost => btn.ghost(),
                };
                btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.submit_ui_surface(
                        surface_clone.clone(),
                        Some(aid.clone()),
                        Some(lbl.clone()),
                        cx,
                    );
                }))
                .into_any_element()
            }
            UiNodeKind::Tabs { default_tab, tabs } => {
                let active_id = self
                    .ui_surface_forms
                    .get(surface_id)
                    .map(|form| {
                        form.active_tab(&node.id, default_tab.as_deref(), tabs)
                            .to_string()
                    })
                    .unwrap_or_else(|| {
                        default_tab
                            .clone()
                            .or_else(|| tabs.first().map(|t| t.id.clone()))
                            .unwrap_or_default()
                    });
                let active_idx = tabs.iter().position(|tab| tab.id == active_id).unwrap_or(0);
                let sid = surface_id.to_string();
                let nid = node.id.clone();
                let tab_ids: Vec<String> = tabs.iter().map(|tab| tab.id.clone()).collect();
                let tab_bar = (!tabs.is_empty()).then(|| {
                    TabBar::new(format!("ui-surface-tabs:{surface_id}:{}", node.id))
                        .segmented()
                        .small()
                        .selected_index(active_idx)
                        .on_click(cx.listener(move |this, index: &usize, _, cx| {
                            let Some(tid) = tab_ids.get(*index).cloned() else {
                                return;
                            };
                            let form = this.ui_surface_forms.entry(sid.clone()).or_default();
                            form.set_active_tab(nid.clone(), tid);
                            this.invalidate_ui_surface_turn_measurement(&sid);
                            cx.notify();
                        }))
                        .children(tabs.iter().enumerate().map(|(idx, tab)| {
                            let debug_id = format!("ui-surface-tab:{surface_id}:{}:{idx}", node.id);
                            Tab::new()
                                .label(tab.label.clone())
                                .debug_selector(move || debug_id.clone())
                        }))
                });
                let active_children: Vec<AnyElement> = tabs
                    .iter()
                    .find(|tab| tab.id == active_id)
                    .or_else(|| tabs.first())
                    .map(|tab| {
                        tab.children
                            .iter()
                            .map(|child| {
                                self.render_ui_node(
                                    surface,
                                    child,
                                    interactive,
                                    settled_action,
                                    window,
                                    cx,
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .when_some(tab_bar, |this, tab_bar| {
                        this.child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .pb_1()
                                .border_b_1()
                                .border_color(cx.theme().border.opacity(0.65))
                                .child(tab_bar),
                        )
                    })
                    .children(active_children)
                    .into_any_element()
            }
            UiNodeKind::Chart {
                kind,
                title,
                labels,
                series,
                unit,
            } => {
                let kind_badge = match kind {
                    UiChartKind::Bar => locale::text("Bar", "柱状图", "長條圖"),
                    UiChartKind::Line => locale::text("Line", "折线图", "折線圖"),
                    UiChartKind::Area => locale::text("Area", "面积图", "區域圖"),
                    UiChartKind::Pie => locale::text("Pie", "饼图", "圓餅圖"),
                };
                let unit_suffix = unit.as_deref().unwrap_or("");
                let mut container = v_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .gap_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .bg(cx.theme().background.opacity(0.55))
                    .p_2p5();
                container = container.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().foreground)
                                .child(title.clone().unwrap_or_else(|| {
                                    locale::text_filled(
                                        "{kind} Chart",
                                        "{kind}",
                                        "{kind}",
                                        &[("kind", kind_badge.to_string())],
                                    )
                                })),
                        )
                        .child(
                            div()
                                .flex_none()
                                .rounded_full()
                                .px_1p5()
                                .py(px(1.0))
                                .text_xs()
                                .bg(cx.theme().secondary)
                                .text_color(cx.theme().muted_foreground)
                                .child(kind_badge),
                        ),
                );
                if labels.is_empty() || series.is_empty() {
                    return container
                        .child(
                            div()
                                .w_full()
                                .py_3()
                                .text_center()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(locale::text(
                                    "No chart data",
                                    "暂无图表数据",
                                    "暫無圖表資料",
                                )),
                        )
                        .into_any_element();
                }

                if series.len() > 1 || matches!(kind, UiChartKind::Line | UiChartKind::Area) {
                    container =
                        container.child(h_flex().w_full().min_w_0().flex_wrap().gap_3().children(
                            series.iter().map(|s| {
                                let color = ui_chart_color(s.color_slot, cx);
                                h_flex()
                                    .min_w_0()
                                    .max_w_full()
                                    .items_center()
                                    .gap_1()
                                    .child(div().flex_none().size(px(8.0)).rounded_full().bg(color))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .whitespace_normal()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(s.name.clone()),
                                    )
                            }),
                        ));
                }

                match kind {
                    UiChartKind::Bar => {
                        let mut max_abs = 0.0_f64;
                        let mut has_negative = false;
                        for s in series {
                            for v in &s.values {
                                let x = v.get();
                                if x < 0.0 {
                                    has_negative = true;
                                }
                                max_abs = max_abs.max(x.abs());
                            }
                        }
                        let scale = if max_abs <= f64::EPSILON {
                            1.0
                        } else {
                            max_abs
                        };
                        container =
                            container.children(labels.iter().enumerate().map(|(idx, lbl)| {
                                let bars = series.iter().map(|s| {
                                    let val = s
                                        .values
                                        .get(idx)
                                        .copied()
                                        .unwrap_or_else(|| UiNumber::new(0.0).unwrap());
                                    let frac = (val.get().abs() / scale).clamp(0.0, 1.0) as f32;
                                    let color = ui_chart_color(s.color_slot, cx);
                                    let track = if has_negative {
                                        let neg_frac = if val.get() < 0.0 { frac } else { 0.0 };
                                        let pos_frac = if val.get() > 0.0 { frac } else { 0.0 };
                                        h_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(10.0))
                                            .rounded_sm()
                                            .bg(cx.theme().secondary.opacity(0.65))
                                            .overflow_hidden()
                                            .child(
                                                h_flex()
                                                    .w(relative(0.5))
                                                    .h_full()
                                                    .justify_end()
                                                    .border_r_1()
                                                    .border_color(cx.theme().border)
                                                    .child(
                                                        div()
                                                            .w(relative(neg_frac))
                                                            .h_full()
                                                            .bg(color.opacity(0.85)),
                                                    ),
                                            )
                                            .child(
                                                h_flex()
                                                    .w(relative(0.5))
                                                    .h_full()
                                                    .justify_start()
                                                    .child(
                                                        div()
                                                            .w(relative(pos_frac))
                                                            .h_full()
                                                            .bg(color),
                                                    ),
                                            )
                                            .into_any_element()
                                    } else {
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .h(px(10.0))
                                            .rounded_sm()
                                            .bg(cx.theme().secondary.opacity(0.65))
                                            .overflow_hidden()
                                            .child(div().w(relative(frac)).h_full().bg(color))
                                            .into_any_element()
                                    };
                                    h_flex()
                                        .w_full()
                                        .min_w_0()
                                        .items_center()
                                        .gap_2()
                                        .child(track)
                                        .child(
                                            div()
                                                .flex_none()
                                                .w(px(72.0))
                                                .truncate()
                                                .text_right()
                                                .text_xs()
                                                .font_family(cx.theme().mono_font_family.clone())
                                                .text_color(cx.theme().foreground)
                                                .child(format!("{val}{unit_suffix}")),
                                        )
                                });
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .whitespace_normal()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(lbl.clone()),
                                    )
                                    .children(bars)
                            }));
                    }
                    UiChartKind::Line | UiChartKind::Area => {
                        let mut min_v = f64::INFINITY;
                        let mut max_v = f64::NEG_INFINITY;
                        for s in series {
                            for v in &s.values {
                                min_v = min_v.min(v.get());
                                max_v = max_v.max(v.get());
                            }
                        }
                        if !min_v.is_finite() || !max_v.is_finite() {
                            min_v = 0.0;
                            max_v = 1.0;
                        }
                        let span = if (max_v - min_v).abs() <= f64::EPSILON {
                            1.0
                        } else {
                            max_v - min_v
                        };
                        let is_area = matches!(kind, UiChartKind::Area);
                        let primary = &series[0];
                        let primary_color = ui_chart_color(primary.color_slot, cx);
                        let plot_h = 84.0_f32;
                        let columns = labels.iter().enumerate().map(|(idx, lbl)| {
                            let val = primary
                                .values
                                .get(idx)
                                .copied()
                                .unwrap_or_else(|| UiNumber::new(min_v).unwrap());
                            let norm = ((val.get() - min_v) / span).clamp(0.0, 1.0) as f32;
                            let bar_h = (norm * (plot_h - 10.0)).max(2.0);
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(plot_h))
                                        .flex()
                                        .flex_col()
                                        .justify_end()
                                        .items_center()
                                        .border_b_1()
                                        .border_color(cx.theme().border.opacity(0.6))
                                        .child(div().size(px(6.0)).rounded_full().bg(primary_color))
                                        .child(
                                            div()
                                                .w(if is_area {
                                                    relative(0.75)
                                                } else {
                                                    relative(0.16)
                                                })
                                                .h(px(bar_h))
                                                .bg(if is_area {
                                                    primary_color.opacity(0.28)
                                                } else {
                                                    primary_color.opacity(0.55)
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .truncate()
                                        .text_center()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(lbl.clone()),
                                )
                        });
                        container = container
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .flex_wrap()
                                    .justify_between()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(locale::text_filled(
                                        "Min: {value}",
                                        "最小值：{value}",
                                        "最小值：{value}",
                                        &[(
                                            "value",
                                            format!(
                                                "{}{unit_suffix}",
                                                UiNumber::new(min_v).unwrap()
                                            ),
                                        )],
                                    ))
                                    .child(locale::text_filled(
                                        "Max: {value}",
                                        "最大值：{value}",
                                        "最大值：{value}",
                                        &[(
                                            "value",
                                            format!(
                                                "{}{unit_suffix}",
                                                UiNumber::new(max_v).unwrap()
                                            ),
                                        )],
                                    )),
                            )
                            .child(h_flex().w_full().min_w_0().gap_1().children(columns));
                    }
                    UiChartKind::Pie => {
                        let primary = &series[0];
                        let total: f64 = labels
                            .iter()
                            .enumerate()
                            .map(|(idx, _)| {
                                primary
                                    .values
                                    .get(idx)
                                    .map(|v| v.get().max(0.0))
                                    .unwrap_or(0.0)
                            })
                            .sum();
                        let safe_total = if total <= f64::EPSILON { 1.0 } else { total };
                        container = container.child(
                            h_flex()
                                .w_full()
                                .h(px(12.0))
                                .rounded_full()
                                .bg(cx.theme().secondary)
                                .overflow_hidden()
                                .children(labels.iter().enumerate().map(|(idx, _)| {
                                    let v = primary
                                        .values
                                        .get(idx)
                                        .map(|n| n.get().max(0.0))
                                        .unwrap_or(0.0);
                                    let frac = (v / safe_total).clamp(0.0, 1.0) as f32;
                                    let color = ui_chart_color(((idx % 6) + 1) as u8, cx);
                                    div().w(relative(frac)).h_full().bg(color)
                                })),
                        );
                        container =
                            container.children(labels.iter().enumerate().map(|(idx, lbl)| {
                                let val = primary
                                    .values
                                    .get(idx)
                                    .copied()
                                    .unwrap_or_else(|| UiNumber::new(0.0).unwrap());
                                let pct = if total <= f64::EPSILON {
                                    0.0
                                } else {
                                    (val.get().max(0.0) / total) * 100.0
                                };
                                let color = ui_chart_color(((idx % 6) + 1) as u8, cx);
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .min_w_0()
                                            .flex_1()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .size(px(8.0))
                                                    .rounded_full()
                                                    .bg(color),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .whitespace_normal()
                                                    .text_xs()
                                                    .text_color(cx.theme().foreground)
                                                    .child(lbl.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!("{val}{unit_suffix} ({pct:.1}%)")),
                                    )
                            }));
                    }
                }
                container.into_any_element()
            }
            UiNodeKind::Progress {
                label,
                value,
                max,
                display_value,
                tone,
            } => {
                let frac = (value.get() / max.get()).clamp(0.0, 1.0) as f32;
                let pct = (frac * 100.0).round() as u32;
                let readout = display_value.clone().unwrap_or_else(|| format!("{pct}%"));
                let fill_color = ui_tone_color(*tone, cx);
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .whitespace_normal()
                                    .text_xs()
                                    .font_medium()
                                    .text_color(cx.theme().foreground)
                                    .child(label.clone().unwrap_or_else(|| {
                                        locale::text("Progress", "进度", "進度").to_string()
                                    })),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_color(cx.theme().muted_foreground)
                                    .child(readout),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(8.0))
                            .rounded_full()
                            .bg(cx.theme().secondary)
                            .overflow_hidden()
                            .child(div().w(relative(frac)).h_full().bg(fill_color)),
                    )
                    .into_any_element()
            }
            UiNodeKind::DiffSnippet {
                path, title, diff, ..
            } => {
                let header_text = title.clone().or_else(|| path.clone());
                let open_path = path.clone();
                let mut container = v_flex()
                    .w_full()
                    .min_w_0()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.75))
                    .bg(cx.theme().background.opacity(0.7))
                    .overflow_hidden();
                if let Some(header) = header_text {
                    let mut bar = h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_2p5()
                        .py_1()
                        .bg(cx.theme().secondary.opacity(0.75))
                        .border_b_1()
                        .border_color(cx.theme().border.opacity(0.6))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_xs()
                                .font_family(cx.theme().mono_font_family.clone())
                                .font_medium()
                                .text_color(cx.theme().foreground)
                                .child(header),
                        );
                    if let Some(target_path) = open_path {
                        bar = bar.child(
                            Button::new(format!("ui-surface-diff-open:{surface_id}:{}", node.id))
                                .xsmall()
                                .ghost()
                                .icon(IconName::File)
                                .label(locale::text("Open", "打开", "開啟"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_code_file(target_path.clone(), window, cx);
                                })),
                        );
                    }
                    container = container.child(bar);
                }
                let lines = diff.lines().take(120).map(|line| {
                    let (bg, fg) = if line.starts_with('+') && !line.starts_with("+++") {
                        (cx.theme().success.opacity(0.14), cx.theme().success)
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        (cx.theme().danger.opacity(0.14), cx.theme().danger)
                    } else if line.starts_with("@@") {
                        (cx.theme().info.opacity(0.12), cx.theme().info)
                    } else {
                        (gpui::transparent_black(), cx.theme().foreground)
                    };
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .px_2p5()
                        .py(px(1.0))
                        .bg(bg)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_xs()
                        .text_color(fg)
                        .child(line.to_string())
                });
                container.children(lines).into_any_element()
            }
            UiNodeKind::Slider {
                state_key,
                label,
                description,
                min,
                max,
                step,
                default,
                unit,
            } => {
                let current = if interactive {
                    self.ui_surface_forms
                        .get(surface_id)
                        .map(|f| f.number_value(state_key, default.get()))
                        .unwrap_or(default.get())
                } else {
                    settled_action
                        .and_then(|a| a.values.get(state_key))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(default.get())
                }
                .clamp(min.get(), max.get());
                let frac = ((current - min.get()) / (max.get() - min.get())).clamp(0.0, 1.0) as f32;
                let suffix = unit.as_deref().unwrap_or("");
                let current_display = UiNumber::new(current)
                    .map(|n| format!("{n}{suffix}"))
                    .unwrap_or_else(|| format!("{current}{suffix}"));
                let min_v = min.get();
                let max_v = max.get();
                let step_v = step.get();
                let sid_dec = surface_id.to_string();
                let sk_dec = state_key.clone();
                let sid_inc = surface_id.to_string();
                let sk_inc = state_key.clone();
                let dec_val = (current - step_v).clamp(min_v, max_v);
                let inc_val = (current + step_v).clamp(min_v, max_v);
                let presets = [0.0_f64, 0.25, 0.5, 0.75, 1.0];
                let sid_preset = surface_id.to_string();
                let sk_preset = state_key.clone();

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(render_field_label(label, false, cx)),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .font_semibold()
                                    .text_color(cx.theme().info)
                                    .child(current_display),
                            ),
                    )
                    .when_some(description.clone(), |this, desc| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(desc),
                        )
                    })
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new(format!(
                                    "ui-surface-slider-dec:{surface_id}:{state_key}"
                                ))
                                .xsmall()
                                .secondary()
                                .label("-")
                                .disabled(
                                    !interactive || self.agent_action_pending || current <= min_v,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let form = this
                                            .ui_surface_forms
                                            .entry(sid_dec.clone())
                                            .or_default();
                                        form.set_number(sk_dec.clone(), dec_val);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(8.0))
                                    .rounded_full()
                                    .bg(cx.theme().secondary)
                                    .overflow_hidden()
                                    .child(div().w(relative(frac)).h_full().bg(cx.theme().info)),
                            )
                            .child(
                                Button::new(format!(
                                    "ui-surface-slider-inc:{surface_id}:{state_key}"
                                ))
                                .xsmall()
                                .secondary()
                                .label("+")
                                .disabled(
                                    !interactive || self.agent_action_pending || current >= max_v,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let form = this
                                            .ui_surface_forms
                                            .entry(sid_inc.clone())
                                            .or_default();
                                        form.set_number(sk_inc.clone(), inc_val);
                                        cx.notify();
                                    },
                                )),
                            ),
                    )
                    .when(interactive, |this| {
                        this.child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .flex_wrap()
                                .justify_between()
                                .gap_1()
                                .children(presets.iter().enumerate().map(|(idx, ratio)| {
                                    let raw = min_v + (max_v - min_v) * ratio;
                                    let snapped = (min_v
                                        + ((raw - min_v) / step_v).round() * step_v)
                                        .clamp(min_v, max_v);
                                    let lbl = UiNumber::new(snapped)
                                        .map(|n| format!("{n}{suffix}"))
                                        .unwrap_or_default();
                                    let sid = sid_preset.clone();
                                    let sk = sk_preset.clone();
                                    Button::new(format!(
                                        "ui-surface-slider-tick:{surface_id}:{state_key}:{idx}"
                                    ))
                                    .xsmall()
                                    .ghost()
                                    .disabled(self.agent_action_pending)
                                    .label(lbl)
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            let form = this
                                                .ui_surface_forms
                                                .entry(sid.clone())
                                                .or_default();
                                            form.set_number(sk.clone(), snapped);
                                            cx.notify();
                                        },
                                    ))
                                })),
                        )
                    })
                    .into_any_element()
            }
            UiNodeKind::Switch {
                state_key,
                label,
                description,
                default,
            } => {
                let checked = if interactive {
                    self.ui_surface_forms
                        .get(surface_id)
                        .map(|f| f.bool_value(state_key, *default))
                        .unwrap_or(*default)
                } else {
                    settled_action
                        .and_then(|a| a.values.get(state_key))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(*default)
                };
                let sid = surface_id.to_string();
                let sk = state_key.clone();
                let next_val = !checked;
                let btn = Button::new(format!("ui-surface-switch:{surface_id}:{state_key}"))
                    .small()
                    .disabled(!interactive || self.agent_action_pending)
                    .label(if checked {
                        locale::text("On", "开", "開")
                    } else {
                        locale::text("Off", "关", "關")
                    });
                let btn = if checked {
                    btn.primary().icon(IconName::Check)
                } else {
                    btn.secondary()
                };

                h_flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border.opacity(0.65))
                    .bg(cx.theme().background.opacity(0.45))
                    .px_2p5()
                    .py_1p5()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .gap_0p5()
                            .child(render_field_label(label, false, cx))
                            .when_some(description.clone(), |this, desc| {
                                this.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(desc),
                                )
                            }),
                    )
                    .child(btn.on_click(cx.listener(move |this, _, _, cx| {
                        let form = this.ui_surface_forms.entry(sid.clone()).or_default();
                        form.set_bool(sk.clone(), next_val);
                        cx.notify();
                    })))
                    .into_any_element()
            }
            UiNodeKind::NumberInput {
                state_key,
                label,
                description,
                min,
                max,
                step,
                unit,
                required,
                ..
            } => {
                let key = Self::ui_surface_input_key(surface_id, state_key);
                let field_error = self
                    .ui_surface_forms
                    .get(surface_id)
                    .and_then(|form| form.field_errors.get(state_key).cloned());
                let recorded_value = settled_action
                    .and_then(|a| a.values.get(state_key))
                    .map(format_json_value)
                    .or_else(|| {
                        self.ui_surface_forms
                            .get(surface_id)
                            .map(|f| f.string_value(state_key))
                    })
                    .unwrap_or_default();
                let step_v = step.map(UiNumber::get).unwrap_or(1.0);
                let min_v = min.map(UiNumber::get);
                let max_v = max.map(UiNumber::get);
                let current_num = self
                    .ui_surface_forms
                    .get(surface_id)
                    .map(|f| f.number_value(state_key, min_v.unwrap_or(0.0)))
                    .unwrap_or(min_v.unwrap_or(0.0));
                let suffix = unit.clone();
                let sid_dec = surface_id.to_string();
                let sk_dec = state_key.clone();
                let key_dec = key.clone();
                let sid_inc = surface_id.to_string();
                let sk_inc = state_key.clone();
                let key_inc = key.clone();

                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(render_field_label(label, *required, cx))
                    .when_some(description.clone(), |this, desc| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(desc),
                        )
                    })
                    .child(if interactive {
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Button::new(format!("ui-surface-num-dec:{surface_id}:{state_key}"))
                                    .small()
                                    .secondary()
                                    .label("-")
                                    .disabled(self.agent_action_pending)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let mut next = current_num - step_v;
                                        if let Some(lo) = min_v {
                                            next = next.max(lo);
                                        }
                                        if let Some(hi) = max_v {
                                            next = next.min(hi);
                                        }
                                        let formatted = UiNumber::new(next)
                                            .map(|n| n.to_string())
                                            .unwrap_or_default();
                                        let form = this
                                            .ui_surface_forms
                                            .entry(sid_dec.clone())
                                            .or_default();
                                        form.set_number(sk_dec.clone(), next);
                                        if let Some(UiSurfaceInputEntity::Single(entity)) =
                                            this.ui_surface_inputs.get(&key_dec)
                                        {
                                            entity.update(cx, |state, cx| {
                                                state.set_value(formatted, window, cx);
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                if let Some(UiSurfaceInputEntity::Single(entity)) =
                                    self.ui_surface_inputs.get(&key)
                                {
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .child(Input::new(entity).small())
                                        .into_any_element()
                                } else {
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .whitespace_normal()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(recorded_value.clone())
                                        .into_any_element()
                                },
                            )
                            .child(
                                Button::new(format!("ui-surface-num-inc:{surface_id}:{state_key}"))
                                    .small()
                                    .secondary()
                                    .label("+")
                                    .disabled(self.agent_action_pending)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let mut next = current_num + step_v;
                                        if let Some(lo) = min_v {
                                            next = next.max(lo);
                                        }
                                        if let Some(hi) = max_v {
                                            next = next.min(hi);
                                        }
                                        let formatted = UiNumber::new(next)
                                            .map(|n| n.to_string())
                                            .unwrap_or_default();
                                        let form = this
                                            .ui_surface_forms
                                            .entry(sid_inc.clone())
                                            .or_default();
                                        form.set_number(sk_inc.clone(), next);
                                        if let Some(UiSurfaceInputEntity::Single(entity)) =
                                            this.ui_surface_inputs.get(&key_inc)
                                        {
                                            entity.update(cx, |state, cx| {
                                                state.set_value(formatted, window, cx);
                                            });
                                        }
                                        cx.notify();
                                    })),
                            )
                            .when_some(suffix, |this, unit_lbl| {
                                this.child(
                                    div()
                                        .flex_none()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(unit_lbl),
                                )
                            })
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .overflow_hidden()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().border.opacity(0.6))
                            .bg(cx.theme().secondary.opacity(0.4))
                            .px_2p5()
                            .py_1p5()
                            .text_xs()
                            .text_color(cx.theme().foreground)
                            .child(if recorded_value.is_empty() {
                                "—".to_string()
                            } else if let Some(unit_lbl) = suffix {
                                format!("{recorded_value} {unit_lbl}")
                            } else {
                                recorded_value
                            })
                            .into_any_element()
                    })
                    .when_some(field_error, |this, err| {
                        this.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(err),
                        )
                    })
                    .into_any_element()
            }
        }
    }
}

fn effective_grid_columns(requested: u8, available_width_px: Option<f32>) -> usize {
    let requested = usize::from(requested.clamp(1, 4));
    let Some(width) = available_width_px.filter(|w| w.is_finite() && *w > 0.0) else {
        return requested;
    };
    let max_fit = ((width / 180.0).floor() as usize).clamp(1, 4);
    requested.min(max_fit)
}

fn render_metric_card(
    label: &str,
    value: &str,
    delta: Option<&str>,
    tone_color: gpui::Hsla,
    cx: &gpui::App,
) -> gpui::Div {
    render_metric_card_with_debug_prefix(label, value, delta, tone_color, None, cx)
}

fn render_metric_card_with_debug_prefix(
    label: &str,
    value: &str,
    delta: Option<&str>,
    tone_color: gpui::Hsla,
    debug_prefix: Option<&str>,
    cx: &gpui::App,
) -> gpui::Div {
    let label_el = {
        let el = div()
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .text_xs()
            .line_height(relative(1.4))
            .text_color(cx.theme().muted_foreground)
            .child(SharedString::from(label.to_string()));
        if let Some(prefix) = debug_prefix {
            let selector = format!("{prefix}-label");
            el.debug_selector(move || selector.clone())
        } else {
            el
        }
    };
    let value_el = {
        let el = div()
            .min_w_0()
            .max_w_full()
            .whitespace_normal()
            .text_lg()
            .line_height(relative(1.25))
            .font_semibold()
            .text_color(cx.theme().foreground)
            .child(SharedString::from(value.to_string()));
        if let Some(prefix) = debug_prefix {
            let selector = format!("{prefix}-value");
            el.debug_selector(move || selector.clone())
        } else {
            el
        }
    };
    let card = v_flex()
        .w_full()
        .h_full()
        .min_w_0()
        .overflow_hidden()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border.opacity(0.75))
        .bg(cx.theme().background.opacity(0.65))
        .px_3()
        .py_2()
        .child(label_el)
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_baseline()
                .gap_x_2()
                .gap_y_0p5()
                .child(value_el)
                .when_some(delta, |this, delta_text| {
                    let delta_el = div()
                        .min_w_0()
                        .max_w_full()
                        .whitespace_normal()
                        .text_xs()
                        .line_height(relative(1.4))
                        .font_medium()
                        .text_color(tone_color)
                        .child(SharedString::from(delta_text.to_string()));
                    let delta_el = if let Some(prefix) = debug_prefix {
                        let selector = format!("{prefix}-delta");
                        delta_el.debug_selector(move || selector.clone())
                    } else {
                        delta_el
                    };
                    this.child(delta_el)
                }),
        );
    if let Some(prefix) = debug_prefix {
        let selector = format!("{prefix}-card");
        card.debug_selector(move || selector.clone())
    } else {
        card
    }
}

fn collect_text_inputs(node: &UiNode, out: &mut Vec<(String, Option<String>, bool)>) {
    match &node.kind {
        UiNodeKind::Stack { children, .. }
        | UiNodeKind::Grid { children, .. }
        | UiNodeKind::Section { children, .. } => {
            for child in children {
                collect_text_inputs(child, out);
            }
        }
        UiNodeKind::Tabs { tabs, .. } => {
            for tab in tabs {
                for child in &tab.children {
                    collect_text_inputs(child, out);
                }
            }
        }
        UiNodeKind::TextInput {
            state_key,
            placeholder,
            multiline,
            ..
        } => {
            out.push((state_key.clone(), placeholder.clone(), *multiline));
        }
        UiNodeKind::NumberInput {
            state_key,
            placeholder,
            ..
        } => {
            out.push((state_key.clone(), placeholder.clone(), false));
        }
        _ => {}
    }
}

fn ui_gap_px(gap: UiGap) -> f32 {
    match gap {
        UiGap::Xs => 4.0,
        UiGap::Sm => 8.0,
        UiGap::Md => 12.0,
        UiGap::Lg => 16.0,
    }
}

fn ui_chart_color(slot: u8, cx: &Context<VibexWorkbench>) -> gpui::Hsla {
    match slot {
        1 => cx.theme().chart_1,
        2 => cx.theme().chart_2,
        3 => cx.theme().chart_3,
        4 => cx.theme().chart_4,
        5 => cx.theme().chart_5,
        _ => cx.theme().info,
    }
}

fn ui_tone_color(tone: UiSemanticTone, cx: &Context<VibexWorkbench>) -> gpui::Hsla {
    match tone {
        UiSemanticTone::Neutral => cx.theme().foreground,
        UiSemanticTone::Accent => cx.theme().info,
        UiSemanticTone::Success => cx.theme().success,
        UiSemanticTone::Warning => cx.theme().warning,
        UiSemanticTone::Danger => cx.theme().danger,
    }
}

fn render_field_label(label: &str, required: bool, cx: &Context<VibexWorkbench>) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(
            div()
                .min_w_0()
                .whitespace_normal()
                .text_xs()
                .font_medium()
                .text_color(cx.theme().foreground)
                .child(SharedString::from(label.to_string())),
        )
        .when(required, |this| {
            this.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child("*"),
            )
        })
        .into_any_element()
}

fn format_json_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(format_json_value)
            .collect::<Vec<_>>()
            .join(", "),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn display_text_width(text: &str) -> usize {
    vibex_ui::ui_surface::display_text_width(text)
}

fn compute_table_column_weights(columns: &[UiTableColumn], rows: &[Vec<String>]) -> Vec<f32> {
    vibex_ui::ui_surface::compute_table_column_weights(columns, rows)
}

fn flex_column_cell(weight: f32) -> gpui::Div {
    let mut cell = div().min_w_0();
    cell.style().flex_grow = Some(weight.max(0.25));
    cell.style().flex_shrink = Some(1.0);
    cell.style().flex_basis = Some(px(0.0).into());
    cell
}

fn build_table_row_quote_reference(
    surface: &UiSurfacePayload,
    columns: &[UiTableColumn],
    row_idx: usize,
    row_cells: &[String],
) -> UiSurfaceQuoteReference {
    let mut parts = Vec::new();
    let mut selected_values = BTreeMap::new();
    for (col_idx, col) in columns.iter().enumerate() {
        let cell = row_cells.get(col_idx).map(String::as_str).unwrap_or("");
        if !cell.is_empty() {
            parts.push(format!("{}={cell}", col.label));
        }
        selected_values.insert(col.key.clone(), serde_json::Value::String(cell.to_string()));
    }
    let selected_summary = if parts.is_empty() {
        locale::text_filled(
            "Row #{n}",
            "第 {n} 行",
            "第 {n} 列",
            &[("n", (row_idx + 1).to_string())],
        )
    } else {
        locale::text_filled(
            "Row #{n}: {values}",
            "第 {n} 行：{values}",
            "第 {n} 列：{values}",
            &[
                ("n", (row_idx + 1).to_string()),
                ("values", parts.join(", ")),
            ],
        )
    };
    UiSurfaceQuoteReference {
        surface_id: surface.surface_id.clone(),
        revision: surface.revision,
        title: surface.title.clone(),
        origin_label: surface.origin_label.clone(),
        selected_summary: Some(selected_summary),
        selected_values,
    }
}

fn format_table_row_copy_text(columns: &[UiTableColumn], row_cells: &[String]) -> String {
    vibex_ui::ui_surface::format_table_row_copy_text(columns, row_cells)
}

/// Upgrades legacy sandboxed HTML documents saved before the zero-specificity
/// theme reset fix. Previously the injected `<style id="vibex-theme-tokens">`
/// block applied `padding: 16px` to both `html` and `body` with element
/// specificity, which beat `* { padding: 0 }` and caused `min-height: 100vh`
/// pages to inflate by +64px on every viewport resize.
fn normalize_legacy_sandbox_html(html: &str) -> std::borrow::Cow<'_, str> {
    const LEGACY_RULE: &str = "html, body {\n  margin: 0;\n  padding: 16px;";
    const NORMALIZED_RULE: &str = ":where(html) {\n  margin: 0;\n  padding: 0;\n  background: var(--background);\n}\n:where(body) {\n  margin: 0;\n  padding: 16px;";
    if html.contains("id=\"vibex-theme-tokens\"") && html.contains(LEGACY_RULE) {
        std::borrow::Cow::Owned(html.replacen(LEGACY_RULE, NORMALIZED_RULE, 1))
    } else {
        std::borrow::Cow::Borrowed(html)
    }
}

#[allow(dead_code)]
fn _unused_map_guard(_: &BTreeMap<String, serde_json::Value>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_column_weights_give_long_prose_more_room_than_short_tags() {
        let columns = vec![
            UiTableColumn {
                key: "priority".to_string(),
                label: "优先级".to_string(),
            },
            UiTableColumn {
                key: "topic".to_string(),
                label: "优化点".to_string(),
            },
            UiTableColumn {
                key: "pain".to_string(),
                label: "现状痛点".to_string(),
            },
            UiTableColumn {
                key: "plan".to_string(),
                label: "建议方案".to_string(),
            },
        ];
        let rows = vec![
            vec![
                "P0".to_string(),
                "Bot 侧栏融入原生 Right Rail".to_string(),
                "打开 Bot 检查器直接替换整个右侧栏，无法同时查看文件和记忆上下文。".to_string(),
                "把 Bot 任务、记忆和工作区作为原生 Right Rail 标签页并存，点击即切。".to_string(),
            ],
            vec![
                "P1".to_string(),
                "记忆全宽编辑".to_string(),
                "Memory 偏只读列表，缺乏沉浸式编辑与历史对比能力。".to_string(),
                "右侧保持轻速查，点击某条记忆展开全宽编辑器并支持版本回溯。".to_string(),
            ],
        ];
        let weights = compute_table_column_weights(&columns, &rows);
        assert_eq!(weights.len(), 4);
        assert!(
            weights[0] < weights[1],
            "short priority column should stay narrower than topic column: {weights:?}"
        );
        assert!(
            weights[2] > weights[0] * 3.0 && weights[3] > weights[0] * 3.0,
            "long prose columns should receive substantially wider share than P0 tag: {weights:?}"
        );
    }

    #[test]
    fn format_table_row_copy_text_preserves_full_values_and_empty_dash() {
        let columns = vec![
            UiTableColumn {
                key: "priority".to_string(),
                label: "优先级".to_string(),
            },
            UiTableColumn {
                key: "plan".to_string(),
                label: "建议方案".to_string(),
            },
            UiTableColumn {
                key: "owner".to_string(),
                label: "负责人".to_string(),
            },
        ];
        let row = vec![
            "P0".to_string(),
            "完整展示每一行的所有文字，不再用省略号截断，支持点击查看详情并一键复制或引用。"
                .to_string(),
            String::new(),
        ];
        let text = format_table_row_copy_text(&columns, &row);
        assert_eq!(
            text,
            "优先级: P0\n建议方案: 完整展示每一行的所有文字，不再用省略号截断，支持点击查看详情并一键复制或引用。\n负责人: —"
        );
    }

    #[test]
    fn normalize_legacy_sandbox_html_rewrites_only_legacy_theme_tokens() {
        let legacy = "<head><style id=\"vibex-theme-tokens\">\n*, *::before, *::after { box-sizing: border-box; }\nhtml, body {\n  margin: 0;\n  padding: 16px;\n  background: var(--background);\n}\n</style></head>";
        let normalized = normalize_legacy_sandbox_html(legacy);
        assert!(matches!(normalized, std::borrow::Cow::Owned(_)));
        assert!(normalized.contains(":where(html) {\n  margin: 0;\n  padding: 0;"));
        assert!(normalized.contains(":where(body) {\n  margin: 0;\n  padding: 16px;"));
        assert!(!normalized.contains("html, body {\n  margin: 0;\n  padding: 16px;"));

        let modern = "<head><style id=\"vibex-theme-tokens\">\n:where(html) { margin: 0; padding: 0; }\n</style></head>";
        assert!(matches!(
            normalize_legacy_sandbox_html(modern),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    #[test]
    fn historical_html_surfaces_do_not_auto_activate_inline_browser() {
        let app_started_at = 1_700_000_000_000;
        assert!(!should_auto_activate_inline_ui_surface(
            Some(app_started_at - 1),
            app_started_at,
            true,
            false,
        ));
        assert!(!should_auto_activate_inline_ui_surface(
            None,
            app_started_at,
            true,
            false,
        ));
    }

    #[test]
    fn live_html_surfaces_auto_activate_once_when_capable() {
        let app_started_at = 1_700_000_000_000;
        assert!(should_auto_activate_inline_ui_surface(
            Some(app_started_at),
            app_started_at,
            true,
            false,
        ));
        assert!(should_auto_activate_inline_ui_surface(
            Some(app_started_at + 5_000),
            app_started_at,
            true,
            false,
        ));
        // Once auto-activated (and potentially reclaimed later), do not silently respawn Chrome.
        assert!(!should_auto_activate_inline_ui_surface(
            Some(app_started_at + 5_000),
            app_started_at,
            true,
            true,
        ));
        // Non-capable host never auto-activates.
        assert!(!should_auto_activate_inline_ui_surface(
            Some(app_started_at + 5_000),
            app_started_at,
            false,
            false,
        ));
    }

    #[test]
    fn effective_grid_columns_adapts_to_narrow_viewports() {
        assert_eq!(effective_grid_columns(4, None), 4);
        assert_eq!(effective_grid_columns(4, Some(0.0)), 4);
        assert_eq!(effective_grid_columns(4, Some(820.0)), 4);
        assert_eq!(effective_grid_columns(4, Some(600.0)), 3);
        assert_eq!(effective_grid_columns(4, Some(420.0)), 2);
        assert_eq!(effective_grid_columns(4, Some(300.0)), 1);
        assert_eq!(effective_grid_columns(2, Some(820.0)), 2);
        assert_eq!(effective_grid_columns(0, Some(820.0)), 1);
        assert_eq!(effective_grid_columns(9, Some(1200.0)), 4);
    }

    #[gpui::test]
    fn metric_grid_cards_keep_long_values_and_deltas_within_card_bounds(
        cx: &mut gpui::TestAppContext,
    ) {
        struct MetricGridHost;

        impl gpui::Render for MetricGridHost {
            fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let metrics = [
                    (
                        "m0",
                        "REQ-05 资料完整性检查",
                        "降级可用",
                        Some("字段非空 + 生效合同"),
                    ),
                    (
                        "m1",
                        "REQ-06 资料上传提醒",
                        "降级可用",
                        Some("双模式网关已建，子Agent未挂载"),
                    ),
                    (
                        "m2",
                        "内置校验规则数",
                        "9 条通用规则",
                        Some("7必填 + 2选填（未细分维度）"),
                    ),
                    (
                        "m3",
                        "REQ-06 通知开关",
                        "notice.enabled=false",
                        Some("默认 CHAT_FALLBACK"),
                    ),
                ];
                let tone_color = cx.theme().warning;
                v_flex()
                    .w(px(800.0))
                    .gap_3()
                    .p_3()
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_stretch()
                            .gap_2()
                            .children(metrics.into_iter().map(|(prefix, label, value, delta)| {
                                v_flex().min_w_0().flex_1().overflow_hidden().child(
                                    render_metric_card_with_debug_prefix(
                                        label,
                                        value,
                                        delta,
                                        tone_color,
                                        Some(prefix),
                                        cx,
                                    ),
                                )
                            })),
                    )
                    .child(render_metric_card_with_debug_prefix(
                        "Latency",
                        "42ms",
                        Some("+3%"),
                        cx.theme().success,
                        Some("standalone"),
                        cx,
                    ))
            }
        }

        cx.update(gpui_component::init);
        let (_, cx) = cx.add_window_view(|_, _| MetricGridHost);
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.refresh();
            let _ = window.draw(cx);
        });

        let mut prev_right = None;
        let mut first_card_height = None;
        for (card_sel, label_sel, value_sel, delta_sel) in [
            ("m0-card", "m0-label", "m0-value", "m0-delta"),
            ("m1-card", "m1-label", "m1-value", "m1-delta"),
            ("m2-card", "m2-label", "m2-value", "m2-delta"),
            ("m3-card", "m3-label", "m3-value", "m3-delta"),
        ] {
            let card = cx
                .debug_bounds(card_sel)
                .unwrap_or_else(|| panic!("missing bounds for {card_sel}"));
            assert!(card.size.width > px(0.0) && card.size.height > px(0.0));
            if let Some(prev) = prev_right {
                assert!(
                    card.left() >= prev - px(0.5),
                    "{card_sel} overlapped previous card: prev_right={prev:?}, left={:?}",
                    card.left()
                );
            }
            prev_right = Some(card.right());
            if let Some(expected_h) = first_card_height {
                assert!(
                    (card.size.height - expected_h).abs() <= px(1.0),
                    "grid row cards should stretch to equal height: expected={expected_h:?}, got={:?}",
                    card.size.height
                );
            } else {
                first_card_height = Some(card.size.height);
            }

            for part_sel in [label_sel, value_sel, delta_sel] {
                let bounds = cx
                    .debug_bounds(part_sel)
                    .unwrap_or_else(|| panic!("missing bounds for {part_sel}"));
                assert!(
                    bounds.left() >= card.left() - px(0.5)
                        && bounds.right() <= card.right() + px(0.5)
                        && bounds.bottom() <= card.bottom() + px(0.5),
                    "{part_sel} overflowed {card_sel}: part={bounds:?}, card={card:?}"
                );
            }
        }

        let standalone_card = cx
            .debug_bounds("standalone-card")
            .expect("missing bounds for standalone-card");
        assert!(
            standalone_card.size.height > px(20.0),
            "standalone metric card should keep natural height, got {standalone_card:?}"
        );
        let standalone_val = cx
            .debug_bounds("standalone-value")
            .expect("missing bounds for standalone-value");
        let standalone_delta = cx
            .debug_bounds("standalone-delta")
            .expect("missing bounds for standalone-delta");
        assert!(
            standalone_delta.left() >= standalone_val.right() - px(0.5),
            "short value + delta should stay on the same row: val={standalone_val:?}, delta={standalone_delta:?}"
        );
    }
}
