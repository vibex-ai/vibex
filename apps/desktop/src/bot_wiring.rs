//! Desktop shell state and controller wiring for Vibex Bots.
//!
//! Included as a private submodule of `crate::app` so `VibexWorkbench` stays
//! concise and conflict-free while owning full Bot lifecycle, sidebar
//! projection, idle Bot cleanup, chat header & locked composer, `/btw`
//! ephemeral overlay, idempotent offer cards, 4-tab native Right Rail
//! inspector (`Activity`, `Memory`, `Workspace`, `Automation`), full-width
//! Memory Document editor, and main-stage New Bot page.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use base64::Engine as _;
use gpui::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{InputEvent, InputState, TextareaState},
    v_flex,
};
use vibex_bot::BotOfferSpec;
use vibex_core::{
    BotAvatar, BotAvatarKind, BotBtwForkRequest, BotBtwRequest, BotBtwResponse, BotDreamReport,
    BotExecutionPolicy, BotId, BotItem, BotItemFilter, BotItemId, BotItemStatus, BotMascotSpecies,
    BotMemoryScope, BotMemorySnapshot, BotNeedsYouEntry, BotOfferCard, BotRecord, BotRoomMessage,
    BotRoomRecord, BotRoomSenderKind, BotSessionLink, BotSoulDriftResolution, BotStatusSnapshot,
    BotSuggestionStatus, BotTodayDigest, BotUpNextSuggestion, BotWait, BotWaitId,
    CreateBotRoomRequest, CreateBotRoutineRequest, HandOverTarget, HandOverWorkspaceRequest,
    MessageAttachment, ProjectId, ProjectRecord, SaveBotMemoryRequest, ScheduledTask,
    ScheduledTaskBotRoutineMode, ScheduledTaskId, ScheduledTaskPrecheckKind,
    SendBotMessageRequest, SessionRuntimeSelection, TimelinePayload, UpdateBotRequest,
    UpdateBotRoomRequest, VibexSessionId, WorkspaceId,
};
use vibex_desktop_model::{BotSidebarProjection, should_hide_bot_worktree};
use vibex_remote_client::RemoteConnectionState;

use crate::bot_chat::{
    BotChatActions, BotChatExtras, evaluate_bot_composer_lock, render_bot_chat_chrome,
    render_bot_locked_composer,
};
use crate::bot_create_dialog::{BotCreateDialogActions, BotCreateDraft, render_bot_create_page};
use crate::bot_memory_doc::{
    BotMemoryDocActions, BotMemoryDocDraft, BotMemoryDocTarget, render_bot_memory_doc_page,
    resolve_bot_memory_doc_path, write_bot_memory_doc_file,
};
use crate::bot_right_panel::{
    BotInspectorActions, BotInspectorExtras, BotInspectorTab, BotWorkspaceFileEntry,
    BotWorkspacePreview, read_bot_workspace_preview, render_bot_right_panel,
    scan_bot_workspace_files,
};
use crate::bot_sidebar::{
    BotSidebarActions, IdleBotEntry, IdleBotsReviewActions, IdleBotsReviewState, collect_idle_bots,
    render_bot_sidebar_section, render_idle_bots_review_dialog,
};
use crate::bot_space_chat::{
    BotNewGroupActions, BotNewGroupDraft, BotSpaceDirectChatActions, BotSpaceDirectChatProps,
    BotSpaceRoomChatActions, BotSpaceRoomChatProps, render_bot_new_group_composer,
    render_bot_space_direct_chat, render_bot_space_room_chat,
};
use crate::bot_space_inspector::{
    BotProfileEditDraft, BotRoutineSchedulePreset, BotSpaceDirectInspectorActions,
    BotSpaceDirectInspectorProps, BotSpaceInspectorTab, BotSpaceRoomInspectorActions,
    BotSpaceRoomInspectorProps, BotSpaceRoomInspectorTab, is_delegate_policy,
    render_bot_space_direct_inspector, render_bot_space_room_inspector,
};
use crate::bot_space_sidebar::{
    BotSpaceSidebarActions, BotSpaceSidebarProps, BotSpaceTarget, render_bot_space_sidebar,
};
use crate::bot_today::current_local_snooze_presets;
use crate::locale::{text, text_filled};

use super::{TITLE_BAR_HEIGHT, VibexWorkbench, unix_timestamp_ms};

/// All Bot-layer UI state owned by [`VibexWorkbench`].
#[derive(Default)]
pub(super) struct BotShellState {
    /// Whether the desktop workbench is currently in the dedicated IM-first
    /// Bot Space (`true`) or the standard Code / Projects workbench (`false`).
    pub bot_mode: bool,
    pub space_target: Option<BotSpaceTarget>,
    pub pinned_keys: HashSet<String>,
    /// Inspector is open by default in Bot mode; flipped when the user clicks Close.
    pub space_inspector_hidden: bool,
    pub space_inspector_tab: BotSpaceInspectorTab,
    pub space_room_tab: BotSpaceRoomInspectorTab,
    pub bots: Vec<BotRecord>,
    pub statuses: Vec<BotStatusSnapshot>,
    pub needs_you: Vec<BotNeedsYouEntry>,
    pub bot_rooms: Vec<BotRoomRecord>,
    pub selected_bot_id: Option<BotId>,
    pub selected_memory: Option<BotMemorySnapshot>,
    pub selected_dream_report: Option<BotDreamReport>,
    pub selected_items: Vec<BotItem>,
    pub selected_waits: Vec<BotWait>,
    pub selected_today: Option<BotTodayDigest>,
    pub selected_routines: Vec<ScheduledTask>,
    pub selected_room_messages: Vec<BotRoomMessage>,
    pub bot_previews: HashMap<BotId, String>,
    pub room_previews: HashMap<String, String>,
    pub session_to_bot: HashMap<VibexSessionId, BotId>,
    pub linked_sessions: Vec<BotSessionLink>,
    pub today_collapsed: bool,
    pub items_filter: BotItemFilter,
    pub show_stale_items: bool,
    pub selected_item_detail_id: Option<BotItemId>,
    pub selected_suggestions: Vec<BotUpNextSuggestion>,
    pub active_btw: Option<BotBtwResponse>,
    pub export_notice: Option<String>,
    pub copy_notice: Option<String>,
    pub action_error: Option<String>,
    pub is_sending: bool,
    #[allow(dead_code)]
    pub sidebar_collapsed: bool,
    pub inspector_open: bool,
    pub inspector_tab: BotInspectorTab,
    pub create_draft: Option<BotCreateDraft>,
    pub memory_doc: Option<BotMemoryDocDraft>,
    pub new_group_draft: Option<BotNewGroupDraft>,
    pub search_input: Option<Entity<InputState>>,
    pub direct_composer_input: Option<Entity<TextareaState>>,
    pub room_composer_input: Option<Entity<TextareaState>>,
    pub composer_subscriptions: Vec<Subscription>,
    pub routine_form_open: bool,
    pub routine_title_input: Option<Entity<InputState>>,
    pub routine_prompt_input: Option<Entity<TextareaState>>,
    pub routine_schedule_preset: BotRoutineSchedulePreset,
    pub profile_draft: Option<BotProfileEditDraft>,
    pub room_title_input: Option<Entity<InputState>>,
    pub room_title_input_room_id: Option<String>,
    pub delete_confirm_bot_id: Option<BotId>,
    pub delete_confirm_room_id: Option<String>,
    pub workspace_files: Vec<BotWorkspaceFileEntry>,
    pub workspace_preview: Option<BotWorkspacePreview>,
    pub dismissed_idle_bot_ids: HashSet<BotId>,
    pub idle_review_open: bool,
    pub idle_review_unchecked: HashSet<BotId>,
    pub idle_review_busy: bool,
    pub bot_owned_workspace_ids: HashSet<WorkspaceId>,
    pub bot_home_workspace_ids: HashSet<WorkspaceId>,
    pub sync_task: Option<Task<()>>,
    pub events_task: Option<Task<()>>,
    pub detail_task: Option<Task<()>>,
    pub room_detail_task: Option<Task<()>>,
    pub routine_task: Option<Task<()>>,
    pub send_task: Option<Task<()>>,
    pub mutation_task: Option<Task<()>>,
    pub action_task: Option<Task<()>>,
}

impl VibexWorkbench {
    /// Starts or restarts Bot data sync and live event streaming whenever a
    /// local or remote [`BackendFacade`] attaches to the workbench.
    pub(super) fn sync_bots_from_backend(&mut self, cx: &mut Context<Self>) {
        self.refresh_bots_snapshot(cx);
        self.start_bot_event_stream(cx);
    }

    pub(super) fn refresh_bots_snapshot(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let bots = backend.bot().list_bots(false).await?;
            let statuses = backend.bot().list_bot_statuses().await?;
            let needs_you = backend.bot().list_needs_you(None).await?;
            let rooms = backend.bot().list_bot_rooms().await.unwrap_or_default();
            Ok::<_, vibex_backend::BackendError>((bots, statuses, needs_you, rooms))
        });
        self.bot_shell.sync_task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok((bots, statuses, needs_you, rooms))) = runner.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.apply_bots_snapshot(bots, statuses, needs_you, rooms, cx);
            });
        }));
    }

    fn apply_bots_snapshot(
        &mut self,
        bots: Vec<BotRecord>,
        statuses: Vec<BotStatusSnapshot>,
        needs_you: Vec<BotNeedsYouEntry>,
        rooms: Vec<BotRoomRecord>,
        cx: &mut Context<Self>,
    ) {
        let mut owned_workspaces = HashSet::new();
        let mut home_workspaces = HashSet::new();
        for bot in &bots {
            owned_workspaces.insert(bot.home_workspace_id.clone());
            home_workspaces.insert(bot.home_workspace_id.clone());
            if let Some(sid) = &bot.home_session_id {
                self.bot_shell
                    .session_to_bot
                    .insert(sid.clone(), bot.id.clone());
            }
        }
        for status in &statuses {
            for worker in &status.active_workers {
                if let Some(wid) = &worker.workspace_id {
                    owned_workspaces.insert(wid.clone());
                }
            }
        }
        self.bot_shell.bots = bots;
        self.bot_shell.statuses = statuses;
        self.bot_shell.needs_you = needs_you;
        self.bot_shell.bot_rooms = rooms;
        self.bot_shell.bot_owned_workspace_ids = owned_workspaces;
        self.bot_shell.bot_home_workspace_ids = home_workspaces;

        // If we are in Bot mode and have no valid active target yet, select the first Bot.
        if self.bot_shell.bot_mode {
            let valid = match &self.bot_shell.space_target {
                Some(BotSpaceTarget::Bot(id)) => {
                    self.bot_shell.statuses.iter().any(|s| &s.bot.id == id)
                }
                Some(BotSpaceTarget::Room(id)) => {
                    self.bot_shell.bot_rooms.iter().any(|r| &r.id == id)
                }
                Some(BotSpaceTarget::NewGroup) => true,
                None => false,
            };
            if !valid {
                if let Some(first) = self.bot_shell.statuses.first().map(|s| s.bot.id.clone()) {
                    self.select_bot_space_bot(first, cx);
                } else {
                    self.bot_shell.space_target = None;
                }
            }
        } else {
            self.sync_selected_bot_from_active_session(cx);
        }
        cx.notify();
    }

    fn start_bot_event_stream(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            self.bot_shell.events_task = None;
            return;
        };
        let Ok(mut subscription) = backend.bot().subscribe_bot_events() else {
            return;
        };
        self.bot_shell.events_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let next = gpui_tokio::Tokio::spawn(cx, async move {
                    let event = subscription.next().await;
                    (subscription, event)
                });
                let Ok((sub, event)) = next.await else {
                    break;
                };
                subscription = sub;
                let Ok(Some(_event)) = event else {
                    break;
                };
                let alive = this.update(cx, |this, cx| {
                    this.refresh_bots_snapshot(cx);
                    if let Some(bot_id) = this.bot_shell.selected_bot_id.clone() {
                        this.refresh_bot_detail(bot_id, cx);
                    }
                    if let Some(BotSpaceTarget::Room(room_id)) =
                        this.bot_shell.space_target.clone()
                    {
                        this.refresh_bot_room_messages(room_id, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Returns the Bot owning `session_id` if it is a Bot home/thread/routine
    /// session.
    pub(super) fn bot_for_session(&self, session_id: &VibexSessionId) -> Option<&BotRecord> {
        if let Some(bot) = self
            .bot_shell
            .bots
            .iter()
            .find(|bot| bot.home_session_id.as_ref() == Some(session_id))
        {
            return Some(bot);
        }
        if let Some(cached_bot_id) = self.bot_shell.session_to_bot.get(session_id)
            && let Some(bot) = self
                .bot_shell
                .bots
                .iter()
                .find(|bot| &bot.id == cached_bot_id)
        {
            return Some(bot);
        }
        let linked_bot_id = self
            .bot_shell
            .linked_sessions
            .iter()
            .find(|link| &link.session_id == session_id)
            .map(|link| &link.bot_id)?;
        self.bot_shell
            .bots
            .iter()
            .find(|bot| &bot.id == linked_bot_id)
    }

    pub(super) fn active_bot_status(&self) -> Option<&BotStatusSnapshot> {
        let active_session_id = self.view_session_id.as_ref()?;
        let bot = self.bot_for_session(active_session_id)?;
        self.bot_shell
            .statuses
            .iter()
            .find(|status| status.bot.id == bot.id)
    }

    /// Whether the Bot Inspector panel is currently the active panel inside the
    /// desktop Right Rail.
    pub(super) fn bot_inspector_panel_active(&self) -> bool {
        self.bot_shell.inspector_open && self.active_bot_status().is_some()
    }

    /// Opens the Bot Inspector on `tab` as a native Right Rail panel, yielding
    /// cleanly from Files/Git/ChildAgents while preserving Right Rail docking.
    pub(super) fn open_bot_inspector_tab(&mut self, tab: BotInspectorTab, cx: &mut Context<Self>) {
        if self.active_bot_status().is_none() {
            return;
        }
        self.child_agent_panel_active = false;
        self.bot_shell.inspector_open = true;
        self.bot_shell.inspector_tab = tab;
        let visibility_changed = !self.ui_state.workbench.right_rail_visible;
        self.ui_state.workbench.right_rail_visible = true;
        if !self.right_rail_docks_when_open(cx) {
            self.right_rail_overlay_open = true;
            self.preview_overlay_open = false;
        } else {
            self.right_rail_overlay_open = false;
        }
        if visibility_changed {
            self.queue_ui_state();
        }
        if let Some(bot_id) = self.bot_shell.selected_bot_id.clone() {
            self.refresh_bot_detail(bot_id, cx);
        }
        if tab == BotInspectorTab::Workspace {
            self.refresh_bot_workspace_files();
        }
        cx.notify();
    }

    /// Toggles a specific Bot Inspector tab from the Right Rail activity bar or
    /// Bot chat header.
    pub(super) fn toggle_bot_inspector_tab(
        &mut self,
        tab: BotInspectorTab,
        cx: &mut Context<Self>,
    ) {
        if self.right_rail_panel_open()
            && self.bot_inspector_panel_active()
            && self.bot_shell.inspector_tab == tab
        {
            self.close_right_rail(cx);
        } else {
            self.open_bot_inspector_tab(tab, cx);
        }
    }

    /// Toggles the Bot Inspector inside the native Right Rail.
    pub(super) fn toggle_bot_right_rail(&mut self, cx: &mut Context<Self>) {
        if self.right_rail_panel_open() && self.bot_inspector_panel_active() {
            self.close_right_rail(cx);
        } else {
            self.open_bot_inspector_tab(self.bot_shell.inspector_tab, cx);
        }
    }

    fn bot_host_is_offline(&self) -> bool {
        self.remote_client.as_ref().is_some_and(|client| {
            matches!(
                client.backend.connection_state().state,
                RemoteConnectionState::Offline
                    | RemoteConnectionState::Revoked
                    | RemoteConnectionState::Incompatible
            )
        })
    }

    pub(super) fn sync_selected_bot_from_active_session(&mut self, cx: &mut Context<Self>) {
        let matched = self
            .view_session_id
            .as_ref()
            .and_then(|sid| self.bot_for_session(sid))
            .map(|bot| bot.id.clone());
        if matched != self.bot_shell.selected_bot_id {
            self.bot_shell.selected_bot_id = matched.clone();
            self.bot_shell.selected_item_detail_id = None;
            self.bot_shell.selected_dream_report = None;
            self.bot_shell.active_btw = None;
            self.bot_shell.export_notice = None;
            self.bot_shell.copy_notice = None;
            self.bot_shell.workspace_files.clear();
            self.bot_shell.workspace_preview = None;
            if self
                .bot_shell
                .memory_doc
                .as_ref()
                .is_some_and(|doc| Some(&doc.bot_id) != matched.as_ref())
            {
                self.bot_shell.memory_doc = None;
            }
            if let Some(bot_id) = matched {
                self.refresh_bot_detail(bot_id, cx);
            } else {
                self.bot_shell.selected_memory = None;
                self.bot_shell.selected_items.clear();
                self.bot_shell.selected_waits.clear();
                self.bot_shell.selected_today = None;
                self.bot_shell.selected_suggestions.clear();
                self.bot_shell.selected_routines.clear();
                self.bot_shell.linked_sessions.clear();
                self.bot_shell.inspector_open = false;
            }
        }
    }

    pub(super) fn refresh_bot_detail(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let requested_id = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            let memory = backend.bot().memory_snapshot(bot_id.clone()).await.ok();
            let items = backend
                .bot()
                .list_items(bot_id.clone(), true)
                .await
                .unwrap_or_default();
            let waits = backend
                .bot()
                .list_waits(bot_id.clone())
                .await
                .unwrap_or_default();
            let today = backend
                .bot()
                .get_today_digest(Some(bot_id.clone()), Some(24))
                .await
                .ok();
            let suggestions = backend
                .bot()
                .list_suggestions(bot_id.clone())
                .await
                .unwrap_or_default();
            let sessions = backend
                .bot()
                .list_bot_sessions(bot_id.clone())
                .await
                .unwrap_or_default();
            let routines = backend
                .bot()
                .list_bot_routines(bot_id)
                .await
                .unwrap_or_default();
            (memory, items, waits, today, suggestions, sessions, routines)
        });
        self.bot_shell.detail_task = Some(cx.spawn(async move |this, cx| {
            let Ok((memory, items, waits, today, suggestions, sessions, routines)) = runner.await
            else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                for link in &sessions {
                    this.bot_shell
                        .session_to_bot
                        .insert(link.session_id.clone(), link.bot_id.clone());
                }
                if this.bot_shell.selected_bot_id.as_ref() == Some(&requested_id) {
                    this.bot_shell.selected_memory = memory;
                    this.bot_shell.selected_items = items;
                    this.bot_shell.selected_waits = waits;
                    this.bot_shell.selected_today = today;
                    this.bot_shell.selected_suggestions = suggestions;
                    this.bot_shell.linked_sessions = sessions;
                    this.bot_shell.selected_routines = routines;
                    this.refresh_bot_workspace_files();
                    cx.notify();
                }
            });
        }));
    }

    fn refresh_bot_workspace_files(&mut self) {
        let Some(home_dir) = self
            .bot_shell
            .selected_memory
            .as_ref()
            .map(|m| m.home_dir.as_str())
        else {
            self.bot_shell.workspace_files.clear();
            self.bot_shell.workspace_preview = None;
            return;
        };
        let files = scan_bot_workspace_files(home_dir);
        let selected_rel = self
            .bot_shell
            .workspace_preview
            .as_ref()
            .map(|p| p.relative_path.clone());
        self.bot_shell.workspace_preview = selected_rel.and_then(|rel| {
            if files.iter().any(|entry| entry.relative_path == rel) {
                read_bot_workspace_preview(home_dir, &rel)
            } else {
                None
            }
        });
        self.bot_shell.workspace_files = files;
    }

    fn select_bot_workspace_file(&mut self, relative_path: Option<String>, cx: &mut Context<Self>) {
        let Some(relative_path) = relative_path else {
            self.bot_shell.workspace_preview = None;
            cx.notify();
            return;
        };
        if let Some(home_dir) = self
            .bot_shell
            .selected_memory
            .as_ref()
            .map(|m| m.home_dir.as_str())
        {
            self.bot_shell.workspace_preview = read_bot_workspace_preview(home_dir, &relative_path);
        } else {
            self.bot_shell.workspace_preview = None;
        }
        cx.notify();
    }

    /// Whether a sidebar workspace should be hidden because it is a Bot home
    /// workspace or a Bot-created worktree while `hide_bot_created_worktrees`
    /// is enabled.
    pub(super) fn should_hide_sidebar_workspace(&self, workspace_id: &WorkspaceId) -> bool {
        if self.bot_shell.bot_home_workspace_ids.contains(workspace_id) {
            return true;
        }
        let hide_worktrees = self
            .ui_state
            .sidebar
            .organization
            .hides_bot_created_worktrees();
        should_hide_bot_worktree(
            workspace_id,
            &self.bot_shell.bot_owned_workspace_ids,
            hide_worktrees,
        )
    }

    /// Routes composer messages for Bot sessions through `BotBackend::send_bot_message`,
    /// or intercepts `/btw <question>` into the ephemeral side-question overlay
    /// without mutating the main session timeline (`P2-T09`).
    /// Returns `true` when handled.
    pub(super) fn try_dispatch_bot_composer_message(
        &mut self,
        session_id: &VibexSessionId,
        text: &str,
        attachments: &[MessageAttachment],
        desired_runtime: Option<SessionRuntimeSelection>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(bot_id) = self.bot_for_session(session_id).map(|b| b.id.clone()) else {
            return false;
        };
        let Some(backend) = self.backend.clone() else {
            return false;
        };

        let trimmed = text.trim();
        if let Some(question) = parse_btw_question(trimmed) {
            let request = BotBtwRequest {
                bot_id,
                session_id: session_id.clone(),
                anchor_sequence: None,
                question: question.to_string(),
            };
            let runner =
                gpui_tokio::Tokio::spawn(cx, async move { backend.bot().ask_btw(request).await });
            self.bot_shell.send_task = Some(cx.spawn(async move |this, cx| {
                let result = runner.await;
                let _ = this.update(cx, |this, cx| match result {
                    Ok(Ok(response)) => {
                        this.bot_shell.active_btw = Some(response);
                        cx.notify();
                    }
                    Ok(Err(err)) => {
                        this.agent_error = Some(err.message.clone());
                        this.bot_shell.action_error = Some(err.message);
                        cx.notify();
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        this.agent_error = Some(msg.clone());
                        this.bot_shell.action_error = Some(msg);
                        cx.notify();
                    }
                });
            }));
            return true;
        }

        let request = SendBotMessageRequest {
            bot_id: bot_id.clone(),
            session_id: Some(session_id.clone()),
            text: text.to_string(),
            attachments: attachments.to_vec(),
            sender_label: Some("Owner (Desktop)".to_string()),
            desired_runtime,
        };
        self.bot_shell.is_sending = true;
        self.bot_shell.action_error = None;
        cx.notify();
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().send_bot_message(request).await },
            );
        self.bot_shell.send_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.is_sending = false;
                match result {
                    Ok(Ok(_)) => {
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bot_id, cx);
                    }
                    Ok(Err(err)) => {
                        this.agent_error = Some(err.message.clone());
                        this.bot_shell.action_error = Some(err.message);
                        cx.notify();
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        this.agent_error = Some(msg.clone());
                        this.bot_shell.action_error = Some(msg);
                        cx.notify();
                    }
                }
            });
        }));
        true
    }

    /// Returns a dimmed read-only locked composer bar when the active Bot is
    /// paused, quota-paused, or offline and no turn or permission prompt is in
    /// flight.
    pub(super) fn render_locked_bot_composer(
        &self,
        session_running: bool,
        pending_permission: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let status = self.active_bot_status()?;
        let lock = evaluate_bot_composer_lock(
            status,
            self.bot_host_is_offline(),
            session_running,
            pending_permission,
        )?;
        let weak = cx.weak_entity();
        Some(render_bot_locked_composer(
            &lock,
            Rc::new(move |bot_id, _, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.set_bot_paused_from_ui(bot_id, false, cx);
                });
            }),
            cx,
        ))
    }

    fn collect_active_idle_bots(&self) -> Vec<IdleBotEntry> {
        collect_idle_bots(
            &self.bot_shell.bots,
            &self.bot_shell.statuses,
            &self.bot_shell.dismissed_idle_bot_ids,
            unix_timestamp_ms(),
        )
    }

    /// Renders the collapsible `Bots` section above `Projects` in the sidebar.
    #[allow(dead_code)]
    pub(super) fn render_bot_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let projection = BotSidebarProjection::build(
            &self.bot_shell.bots,
            &self.bot_shell.statuses,
            self.bot_shell.selected_bot_id.as_ref(),
        );
        let idle_bots = self.collect_active_idle_bots();
        let collapsed = self.bot_shell.sidebar_collapsed;
        let hide_worktrees = self
            .ui_state
            .sidebar
            .organization
            .hides_bot_created_worktrees();

        let weak = cx.weak_entity();
        let w_collapse = weak.clone();
        let w_create = weak.clone();
        let w_select = weak.clone();
        let w_pause = weak.clone();
        let w_filter = weak.clone();
        let w_needs_you = weak.clone();
        let w_idle_review = weak.clone();
        let w_idle_dismiss = weak;

        let actions = BotSidebarActions {
            on_toggle_collapsed: Rc::new(move |_, cx| {
                let _ = w_collapse.update(cx, |this, cx| {
                    this.bot_shell.sidebar_collapsed = !this.bot_shell.sidebar_collapsed;
                    cx.notify();
                });
            }),
            on_open_create_dialog: Rc::new(move |window, cx| {
                let _ = w_create.update(cx, |this, cx| {
                    this.open_bot_create_dialog(window, cx);
                });
            }),
            on_select_bot: Rc::new(move |bot_id, _, cx| {
                let _ = w_select.update(cx, |this, cx| {
                    this.select_bot_by_id(bot_id, cx);
                });
            }),
            on_toggle_pause_all: Rc::new(move |_, cx| {
                let _ = w_pause.update(cx, |this, cx| {
                    this.pause_all_bots_from_ui(cx);
                });
            }),
            on_toggle_hide_bot_worktrees: Rc::new(move |_, cx| {
                let _ = w_filter.update(cx, |this, cx| {
                    let current = this
                        .ui_state
                        .sidebar
                        .organization
                        .hides_bot_created_worktrees();
                    this.ui_state
                        .sidebar
                        .organization
                        .set_hide_bot_created_worktrees(!current);
                    this.queue_ui_state();
                    cx.notify();
                });
            }),
            on_open_needs_you: Rc::new(move |_, cx| {
                let _ = w_needs_you.update(cx, |this, cx| {
                    if let Some(first) = this.bot_shell.needs_you.first().cloned() {
                        this.select_bot_by_id(first.bot_id, cx);
                        this.open_bot_inspector_tab(BotInspectorTab::Activity, cx);
                    }
                });
            }),
            on_open_idle_review: Rc::new(move |_, cx| {
                let _ = w_idle_review.update(cx, |this, cx| {
                    this.bot_shell.idle_review_unchecked.clear();
                    this.bot_shell.idle_review_open = true;
                    cx.notify();
                });
            }),
            on_dismiss_idle_bots: Rc::new(move |_, cx| {
                let _ = w_idle_dismiss.update(cx, |this, cx| {
                    for entry in this.collect_active_idle_bots() {
                        this.bot_shell.dismissed_idle_bot_ids.insert(entry.bot_id);
                    }
                    cx.notify();
                });
            }),
        };

        render_bot_sidebar_section(
            &projection,
            &idle_bots,
            collapsed,
            hide_worktrees,
            actions,
            cx,
        )
    }

    /// Renders the streamlined single-row Bot chat header, conditional state
    /// banner, optional multi-chat strip, `First Look` checklist, active worker
    /// strip, `Needs you` cards, idempotent inline offer cards, and `/btw`.
    pub(super) fn render_active_bot_chat_chrome(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let status = self.active_bot_status()?.clone();
        let inspector_open = self.right_rail_panel_open() && self.bot_inspector_panel_active();
        let snooze_presets = current_local_snooze_presets(unix_timestamp_ms());
        let offers = self.build_inline_offer_cards(&status.bot);
        let has_soul_drift = self
            .bot_shell
            .selected_memory
            .as_ref()
            .is_some_and(|m| m.soul_drift.is_some());

        let weak = cx.weak_entity();
        let w_fresh = weak.clone();
        let w_pause = weak.clone();
        let w_insp = weak.clone();
        let w_tab = weak.clone();
        let w_session = weak.clone();
        let w_worker = weak.clone();
        let w_dismiss = weak.clone();
        let w_snooze = weak.clone();
        let w_offer = weak.clone();
        let w_btw_close = weak.clone();
        let w_btw_fork = weak.clone();
        let w_suggest = weak;

        let actions = BotChatActions {
            on_start_fresh: Rc::new(move |bot_id, _, cx| {
                let _ = w_fresh.update(cx, |this, cx| {
                    this.start_fresh_bot_chat_from_ui(bot_id, cx);
                });
            }),
            on_toggle_pause: Rc::new(move |bot_id, paused, _, cx| {
                let _ = w_pause.update(cx, |this, cx| {
                    this.set_bot_paused_from_ui(bot_id, paused, cx);
                });
            }),
            on_toggle_inspector: Rc::new(move |_, cx| {
                let _ = w_insp.update(cx, |this, cx| {
                    this.toggle_bot_right_rail(cx);
                });
            }),
            on_open_inspector_tab: Rc::new(move |tab, _, cx| {
                let _ = w_tab.update(cx, |this, cx| {
                    this.toggle_bot_inspector_tab(tab, cx);
                });
            }),
            on_select_session: Rc::new(move |session_id, _, cx| {
                let _ = w_session.update(cx, |this, cx| {
                    this.bot_shell.memory_doc = None;
                    this.bot_shell.create_draft = None;
                    this.select_session(session_id, cx);
                });
            }),
            on_open_worker_session: Rc::new(move |session_id, _workspace_id, _, cx| {
                let _ = w_worker.update(cx, |this, cx| {
                    this.select_session(session_id, cx);
                });
            }),
            on_dismiss_item: Rc::new(move |bot_id, item_id, _, cx| {
                let _ = w_dismiss.update(cx, |this, cx| {
                    this.dismiss_bot_item_from_ui(bot_id, item_id, cx);
                });
            }),
            on_snooze_item: Rc::new(move |bot_id, item_id, until_ms, _, cx| {
                let _ = w_snooze.update(cx, |this, cx| {
                    this.snooze_bot_item_from_ui(bot_id, item_id, until_ms, cx);
                });
            }),
            on_accept_offer: Rc::new(move |bot_id, offer_key, grant_project_id, _, cx| {
                let _ = w_offer.update(cx, |this, cx| {
                    this.accept_bot_offer_from_ui(bot_id, offer_key, grant_project_id, cx);
                });
            }),
            on_close_btw: Rc::new(move |_, cx| {
                let _ = w_btw_close.update(cx, |this, cx| {
                    this.bot_shell.active_btw = None;
                    cx.notify();
                });
            }),
            on_fork_btw: Rc::new(move |btw, _, cx| {
                let _ = w_btw_fork.update(cx, |this, cx| {
                    this.fork_bot_btw_from_ui(btw, cx);
                });
            }),
            on_apply_suggested_reply: Rc::new(move |text, _, cx| {
                let _ = w_suggest.update(cx, |this, cx| {
                    if let Some(session_id) = this.view_session_id.clone() {
                        let _ =
                            this.try_dispatch_bot_composer_message(&session_id, &text, &[], None, cx);
                    }
                });
            }),
        };

        let extras = BotChatExtras {
            snooze_presets: &snooze_presets,
            offers: &offers,
            active_btw: self.bot_shell.active_btw.as_ref(),
            suggested_reply: None,
            active_inspector_tab: if inspector_open {
                Some(self.bot_shell.inspector_tab)
            } else {
                None
            },
            has_soul_drift,
            linked_sessions: &self.bot_shell.linked_sessions,
            active_session_id: self.view_session_id.as_ref(),
            host_offline: self.bot_host_is_offline(),
        };

        Some(render_bot_chat_chrome(
            &status,
            inspector_open,
            extras,
            actions,
            cx,
        ))
    }

    fn build_inline_offer_cards(&self, bot: &BotRecord) -> Vec<BotOfferCard> {
        let mut cards = Vec::new();
        if bot.allowed_project_ids.is_empty() {
            for (project, workspace) in &self.workspaces {
                if self
                    .bot_shell
                    .bot_home_workspace_ids
                    .contains(&workspace.id)
                {
                    continue;
                }
                let spec = BotOfferSpec::AuthorizeProject {
                    project_id: project.id.clone(),
                    project_name: project.name.clone(),
                };
                let card = spec.to_card(&bot.accepted_offers);
                if !card.accepted {
                    cards.push(card);
                    break;
                }
            }
        }
        cards
    }

    /// Renders the 4-tab Bot Inspector in the native Right Rail when a Bot
    /// session is active and the Bot inspector is selected.
    pub(super) fn render_active_bot_right_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.bot_inspector_panel_active() {
            return None;
        }
        let status = self.active_bot_status()?.clone();
        let snooze_presets = current_local_snooze_presets(unix_timestamp_ms());
        let weak = cx.weak_entity();
        let w_tab = weak.clone();
        let w_close = weak.clone();
        let w_worker = weak.clone();
        let w_dismiss = weak.clone();
        let w_wait = weak.clone();
        let w_undo = weak.clone();
        let w_soul = weak.clone();
        let w_look = weak.clone();
        let w_refresh = weak.clone();
        let w_mem_global = weak.clone();
        let w_mem_topic = weak.clone();
        let w_mem_new = weak.clone();
        let w_ws_refresh = weak.clone();
        let w_ws_select = weak.clone();
        let w_ws_copy = weak.clone();
        let w_today = weak.clone();
        let w_filter = weak.clone();
        let w_stale = weak.clone();
        let w_detail = weak.clone();
        let w_status = weak.clone();
        let w_snooze = weak.clone();
        let w_sug = weak.clone();
        let w_export = weak.clone();
        let w_dream = weak.clone();
        let w_room = weak;

        let actions = BotInspectorActions {
            on_select_tab: Rc::new(move |tab, _, cx| {
                let _ = w_tab.update(cx, |this, cx| {
                    this.open_bot_inspector_tab(tab, cx);
                });
            }),
            on_close_inspector: Rc::new(move |_, cx| {
                let _ = w_close.update(cx, |this, cx| {
                    this.close_right_rail(cx);
                });
            }),
            on_open_worker_session: Rc::new(move |session_id, _workspace_id, _, cx| {
                let _ = w_worker.update(cx, |this, cx| {
                    this.select_session(session_id, cx);
                });
            }),
            on_dismiss_item: Rc::new(move |bot_id, item_id, _, cx| {
                let _ = w_dismiss.update(cx, |this, cx| {
                    this.dismiss_bot_item_from_ui(bot_id, item_id, cx);
                });
            }),
            on_cancel_wait: Rc::new(move |bot_id, wait_id, _, cx| {
                let _ = w_wait.update(cx, |this, cx| {
                    this.cancel_bot_wait_from_ui(bot_id, wait_id, cx);
                });
            }),
            on_undo_memory: Rc::new(move |bot_id, entry_id, _, cx| {
                let _ = w_undo.update(cx, |this, cx| {
                    this.undo_bot_memory_from_ui(bot_id, entry_id, cx);
                });
            }),
            on_resolve_soul_drift: Rc::new(move |bot_id, resolution, _, cx| {
                let _ = w_soul.update(cx, |this, cx| {
                    this.resolve_bot_soul_drift_from_ui(bot_id, resolution, cx);
                });
            }),
            on_toggle_look_around: Rc::new(move |bot_id, enabled, _, cx| {
                let _ = w_look.update(cx, |this, cx| {
                    this.toggle_bot_look_around_from_ui(bot_id, enabled, cx);
                });
            }),
            on_refresh_memory: Rc::new(move |bot_id, _, cx| {
                let _ = w_refresh.update(cx, |this, cx| {
                    this.refresh_bot_detail(bot_id, cx);
                });
            }),
            on_open_global_memory_doc: Rc::new(move |bot_id, window, cx| {
                let _ = w_mem_global.update(cx, |this, cx| {
                    this.open_bot_global_memory_doc(bot_id, window, cx);
                });
            }),
            on_open_topic_memory_doc: Rc::new(move |bot_id, slug, title, window, cx| {
                let _ = w_mem_topic.update(cx, |this, cx| {
                    this.open_bot_topic_memory_doc(bot_id, slug, title, window, cx);
                });
            }),
            on_new_memory_note: Rc::new(move |bot_id, window, cx| {
                let _ = w_mem_new.update(cx, |this, cx| {
                    this.open_bot_new_memory_note(bot_id, window, cx);
                });
            }),
            on_refresh_workspace: Rc::new(move |bot_id, _, cx| {
                let _ = w_ws_refresh.update(cx, |this, cx| {
                    this.refresh_bot_detail(bot_id, cx);
                    this.refresh_bot_workspace_files();
                    cx.notify();
                });
            }),
            on_select_workspace_file: Rc::new(move |relative_path, _, cx| {
                let _ = w_ws_select.update(cx, |this, cx| {
                    this.select_bot_workspace_file(relative_path, cx);
                });
            }),
            on_copy_workspace_path: Rc::new(move |path, _, cx| {
                let _ = w_ws_copy.update(cx, |this, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path));
                    this.bot_shell.export_notice = Some(
                        text(
                            "Copied workspace path.",
                            "已复制工作区路径。",
                            "已複製工作區路徑。",
                        )
                        .to_string(),
                    );
                    cx.notify();
                });
            }),
            on_toggle_today: Rc::new(move |_, cx| {
                let _ = w_today.update(cx, |this, cx| {
                    this.bot_shell.today_collapsed = !this.bot_shell.today_collapsed;
                    cx.notify();
                });
            }),
            on_select_items_filter: Rc::new(move |filter, _, cx| {
                let _ = w_filter.update(cx, |this, cx| {
                    this.bot_shell.items_filter = filter;
                    cx.notify();
                });
            }),
            on_toggle_stale_items: Rc::new(move |_, cx| {
                let _ = w_stale.update(cx, |this, cx| {
                    this.bot_shell.show_stale_items = !this.bot_shell.show_stale_items;
                    cx.notify();
                });
            }),
            on_select_item_detail: Rc::new(move |item_id, _, cx| {
                let _ = w_detail.update(cx, |this, cx| {
                    this.bot_shell.selected_item_detail_id = item_id;
                    cx.notify();
                });
            }),
            on_update_item_status: Rc::new(move |bot_id, item_id, new_status, _, cx| {
                let _ = w_status.update(cx, |this, cx| {
                    this.update_bot_item_status_from_ui(bot_id, item_id, new_status, cx);
                });
            }),
            on_snooze_item_until: Rc::new(move |bot_id, item_id, until_ms, _, cx| {
                let _ = w_snooze.update(cx, |this, cx| {
                    this.snooze_bot_item_from_ui(bot_id, item_id, until_ms, cx);
                });
            }),
            on_update_suggestion: Rc::new(move |bot_id, suggestion_id, new_status, _, cx| {
                let _ = w_sug.update(cx, |this, cx| {
                    this.update_bot_suggestion_from_ui(bot_id, suggestion_id, new_status, cx);
                });
            }),
            on_export_bundle: Rc::new(move |bot_id, _, cx| {
                let _ = w_export.update(cx, |this, cx| {
                    this.export_bot_bundle_from_ui(bot_id, cx);
                });
            }),
            on_run_dream: Rc::new(move |bot_id, apply_immediately, _, cx| {
                let _ = w_dream.update(cx, |this, cx| {
                    this.run_bot_dream_from_ui(bot_id, apply_immediately, cx);
                });
            }),
            on_create_room: Rc::new(move |_, cx| {
                let _ = w_room.update(cx, |this, cx| {
                    this.create_default_bot_room_from_ui(cx);
                });
            }),
        };

        let extras = BotInspectorExtras {
            today_digest: self.bot_shell.selected_today.as_ref(),
            today_collapsed: self.bot_shell.today_collapsed,
            items_filter: self.bot_shell.items_filter,
            show_stale_items: self.bot_shell.show_stale_items,
            selected_item_detail_id: self.bot_shell.selected_item_detail_id.as_ref(),
            suggestions: &self.bot_shell.selected_suggestions,
            snooze_presets: &snooze_presets,
            export_notice: self.bot_shell.export_notice.as_deref(),
            rooms: &self.bot_shell.bot_rooms,
            dream_report: self.bot_shell.selected_dream_report.as_ref(),
            workspace_files: &self.bot_shell.workspace_files,
            workspace_preview: self.bot_shell.workspace_preview.as_ref(),
        };

        Some(render_bot_right_panel(
            &status,
            self.bot_shell.selected_memory.as_ref(),
            &self.bot_shell.selected_items,
            &self.bot_shell.selected_waits,
            self.bot_shell.inspector_tab,
            extras,
            actions,
            cx,
        ))
    }

    /// Renders the dedicated full-stage New Bot creation page in `center_content`.
    pub(super) fn render_bot_create_stage(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.bot_shell.create_draft.as_ref()?;
        let projects = self.projects_for_bot_ui();
        let weak = cx.weak_entity();
        let w_tpl = weak.clone();
        let w_sp = weak.clone();
        let w_out = weak.clone();
        let w_col = weak.clone();
        let w_sty = weak.clone();
        let w_aut = weak.clone();
        let w_pol = weak.clone();
        let w_proj = weak.clone();
        let w_sub = weak.clone();
        let w_can = weak;

        let actions = BotCreateDialogActions {
            on_select_template: Rc::new(move |tpl, window, cx| {
                let _ = w_tpl.update(cx, |this, cx| {
                    if let Some(draft) = this.bot_shell.create_draft.as_mut() {
                        draft.apply_template(tpl, window, cx);
                        cx.notify();
                    }
                });
            }),
            on_select_species: Rc::new(move |species, _, cx| {
                let _ = w_sp.update(cx, |this, cx| {
                    if let Some(draft) = this.bot_shell.create_draft.as_mut() {
                        draft.species = species;
                        cx.notify();
                    }
                });
            }),
            on_select_outfit: Rc::new(move |outfit, _, cx| {
                let _ = w_out.update(cx, |this, cx| {
                    if let Some(draft) = this.bot_shell.create_draft.as_mut() {
                        draft.outfit = outfit;
                        cx.notify();
                    }
                });
            }),
            on_select_color: Rc::new(move |color, _, cx| {
                let _ = w_col.update(cx, |this, cx| {
                    if let Some(draft) = this.bot_shell.create_draft.as_mut() {
                        draft.tile_color = color;
                        cx.notify();
                    }
                });
            }),
            on_select_reply_style: Rc::new(move |style, _, cx| {
                let _ = w_sty.update(cx, |this, cx| {
                    if let Some(draft) = this.bot_shell.create_draft.as_mut() {
                        draft.reply_style = style;
                        cx.notify();
                    }
                });
            }),
            on_select_autonomy: Rc::new(move |autonomy, _, cx| {
                let _ = w_aut.update(cx, |this, cx| {
                    if let Some(draft) = this.bot_shell.create_draft.as_mut() {
                        draft.autonomy_preset = autonomy;
                        cx.notify();
                    }
                });
            }),
            on_set_delegate_code_work: Rc::new(move |delegate, _, cx| {
                let _ = w_pol.update(cx, |this, cx| {
                    if let Some(draft) = this.bot_shell.create_draft.as_mut() {
                        draft.delegate_code_work = delegate;
                        cx.notify();
                    }
                });
            }),
            on_toggle_project: Rc::new(move |project_id, _, cx| {
                let _ = w_proj.update(cx, |this, cx| {
                    if let Some(draft) = this.bot_shell.create_draft.as_mut() {
                        if let Some(pos) = draft
                            .allowed_project_ids
                            .iter()
                            .position(|id| id == &project_id)
                        {
                            draft.allowed_project_ids.remove(pos);
                        } else {
                            draft.allowed_project_ids.push(project_id);
                        }
                        cx.notify();
                    }
                });
            }),
            on_submit: Rc::new(move |_, cx| {
                let _ = w_sub.update(cx, |this, cx| {
                    this.submit_bot_create_dialog(cx);
                });
            }),
            on_cancel: Rc::new(move |_, cx| {
                let _ = w_can.update(cx, |this, cx| {
                    this.bot_shell.create_draft = None;
                    cx.notify();
                });
            }),
        };

        Some(render_bot_create_page(draft, &projects, actions, cx))
    }

    /// Renders the full-width Bot Memory Document editor page in `center_content`.
    pub(super) fn render_bot_memory_doc_stage(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.bot_shell.memory_doc.as_ref()?;
        let status = self
            .bot_shell
            .statuses
            .iter()
            .find(|s| s.bot.id == draft.bot_id)
            .or_else(|| self.active_bot_status())?;

        let weak = cx.weak_entity();
        let w_back = weak.clone();
        let w_revert = weak.clone();
        let w_save = weak;

        let actions = BotMemoryDocActions {
            on_back: Rc::new(move |_, cx| {
                let _ = w_back.update(cx, |this, cx| {
                    this.bot_shell.memory_doc = None;
                    cx.notify();
                });
            }),
            on_revert: Rc::new(move |window, cx| {
                let _ = w_revert.update(cx, |this, cx| {
                    this.revert_bot_memory_doc(window, cx);
                });
            }),
            on_save: Rc::new(move |window, cx| {
                let _ = w_save.update(cx, |this, cx| {
                    this.save_bot_memory_doc(window, cx);
                });
            }),
        };

        Some(render_bot_memory_doc_page(status, draft, actions, cx))
    }

    /// Renders the batch Idle Bots review modal overlay when opened from the
    /// sidebar's `Idle Bots` cleanup card.
    pub(super) fn render_bot_idle_review_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.bot_shell.idle_review_open {
            return None;
        }
        let entries = self.collect_active_idle_bots();
        if entries.is_empty() {
            return None;
        }
        let weak = cx.weak_entity();
        let w_toggle = weak.clone();
        let w_keep = weak.clone();
        let w_delete = weak.clone();
        let w_close = weak;

        let actions = IdleBotsReviewActions {
            on_toggle_select: Rc::new(move |bot_id, _, cx| {
                let _ = w_toggle.update(cx, |this, cx| {
                    if !this.bot_shell.idle_review_unchecked.remove(&bot_id) {
                        this.bot_shell.idle_review_unchecked.insert(bot_id);
                    }
                    cx.notify();
                });
            }),
            on_keep_all: Rc::new(move |_, cx| {
                let _ = w_keep.update(cx, |this, cx| {
                    for entry in this.collect_active_idle_bots() {
                        this.bot_shell.dismissed_idle_bot_ids.insert(entry.bot_id);
                    }
                    this.bot_shell.idle_review_open = false;
                    this.bot_shell.idle_review_unchecked.clear();
                    cx.notify();
                });
            }),
            on_delete_selected: Rc::new(move |bot_ids, _, cx| {
                let _ = w_delete.update(cx, |this, cx| {
                    this.delete_idle_bots_from_ui(bot_ids, cx);
                });
            }),
            on_close: Rc::new(move |_, cx| {
                let _ = w_close.update(cx, |this, cx| {
                    this.bot_shell.idle_review_open = false;
                    cx.notify();
                });
            }),
        };

        let state = IdleBotsReviewState {
            entries: &entries,
            unchecked_ids: &self.bot_shell.idle_review_unchecked,
            busy: self.bot_shell.idle_review_busy,
        };
        Some(render_idle_bots_review_dialog(state, actions, cx))
    }

    fn open_bot_global_memory_doc(
        &mut self,
        bot_id: BotId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.bot_shell.selected_memory.clone() else {
            return;
        };
        self.bot_shell.create_draft = None;
        self.bot_shell.memory_doc = Some(BotMemoryDocDraft::open_global(
            bot_id, &snapshot, window, cx,
        ));
        cx.notify();
    }

    fn open_bot_topic_memory_doc(
        &mut self,
        bot_id: BotId,
        slug: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snapshot) = self.bot_shell.selected_memory.clone() else {
            return;
        };
        let target = BotMemoryDocTarget::Topic {
            slug: slug.clone(),
            title: title.clone(),
        };
        let initial = resolve_bot_memory_doc_path(&snapshot.home_dir, &target)
            .and_then(|path| std::fs::read_to_string(path).ok())
            .unwrap_or_default();
        self.bot_shell.create_draft = None;
        self.bot_shell.memory_doc = Some(BotMemoryDocDraft::open_topic(
            bot_id, &snapshot, slug, title, initial, window, cx,
        ));
        cx.notify();
    }

    fn open_bot_new_memory_note(
        &mut self,
        bot_id: BotId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let snapshot = self.bot_shell.selected_memory.clone();
        self.bot_shell.create_draft = None;
        self.bot_shell.memory_doc = Some(BotMemoryDocDraft::open_new_note(
            bot_id,
            snapshot.as_ref(),
            window,
            cx,
        ));
        cx.notify();
    }

    fn revert_bot_memory_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.bot_shell.memory_doc.as_mut() else {
            return;
        };
        let original = draft.original_content.clone();
        draft.content_input.update(cx, |input, cx| {
            input.set_value(original, window, cx);
        });
        draft.error = None;
        draft.notice = None;
        cx.notify();
    }

    fn save_bot_memory_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.bot_shell.memory_doc.as_mut() else {
            return;
        };
        let raw_content = draft.content_input.read(cx).value().to_string();
        let bot_id = draft.bot_id.clone();

        match draft.target.clone() {
            BotMemoryDocTarget::Soul => {
                let Some(backend) = self.backend.clone() else {
                    draft.error = Some(
                        text(
                            "Runtime backend is not ready.",
                            "运行时后端尚未就绪。",
                            "執行階段後端尚未就緒。",
                        )
                        .to_string(),
                    );
                    cx.notify();
                    return;
                };
                draft.saving = true;
                draft.error = None;
                draft.notice = None;
                cx.notify();
                let soul_text = raw_content.clone();
                let bid = bot_id.clone();
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    backend
                        .bot()
                        .update_bot(
                            bot_id.clone(),
                            UpdateBotRequest {
                                bot_id,
                                name: None,
                                description: None,
                                avatar: None,
                                reply_style: None,
                                soul: Some(soul_text),
                                default_runtime: None,
                                autonomy_preset: None,
                                execution_policy: None,
                                allowed_project_ids: None,
                                skill_project_ids: None,
                                memory_config: None,
                                look_around: None,
                            },
                        )
                        .await
                });
                self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
                    let result = runner.await;
                    let _ = this.update(cx, |this, cx| match result {
                        Ok(Ok(_)) => {
                            if let Some(d) = this.bot_shell.memory_doc.as_mut() {
                                d.saving = false;
                                d.original_content = raw_content.clone();
                                d.error = None;
                                d.notice = Some(text("Saved.", "已保存。", "已儲存。").to_string());
                            }
                            this.refresh_bots_snapshot(cx);
                            this.refresh_bot_detail(bid, cx);
                            cx.notify();
                        }
                        Ok(Err(err)) => {
                            if let Some(d) = this.bot_shell.memory_doc.as_mut() {
                                d.saving = false;
                                d.error = Some(err.message);
                            }
                            cx.notify();
                        }
                        Err(err) => {
                            if let Some(d) = this.bot_shell.memory_doc.as_mut() {
                                d.saving = false;
                                d.error = Some(err.to_string());
                            }
                            cx.notify();
                        }
                    });
                }));
            }
            BotMemoryDocTarget::GlobalMemory | BotMemoryDocTarget::Topic { .. } => {
                let Some(path) = resolve_bot_memory_doc_path(&draft.home_dir, &draft.target) else {
                    draft.error = Some(
                        text(
                            "Unable to resolve local memory file path.",
                            "无法解析本地记忆文件路径。",
                            "無法解析本機記憶檔案路徑。",
                        )
                        .to_string(),
                    );
                    cx.notify();
                    return;
                };
                match write_bot_memory_doc_file(&path, &raw_content) {
                    Ok(redacted_count) => {
                        let written = std::fs::read_to_string(&path).unwrap_or(raw_content);
                        draft.original_content = written.clone();
                        draft.content_input.update(cx, |input, cx| {
                            input.set_value(written, window, cx);
                        });
                        draft.error = None;
                        draft.notice = Some(if redacted_count > 0 {
                            text_filled(
                                "Saved ({count} secret(s) scrubbed).",
                                "已保存（已脱敏 {count} 处密钥）。",
                                "已儲存（已脫敏 {count} 處金鑰）。",
                                &[("count", redacted_count.to_string())],
                            )
                        } else {
                            text("Saved.", "已保存。", "已儲存。").to_string()
                        });
                        self.refresh_bot_detail(bot_id, cx);
                        self.refresh_bot_workspace_files();
                        cx.notify();
                    }
                    Err(err) => {
                        draft.error = Some(err);
                        cx.notify();
                    }
                }
            }
            BotMemoryDocTarget::NewNote => {
                let trimmed = raw_content.trim().to_string();
                if trimmed.is_empty() {
                    draft.error = Some(
                        text(
                            "Memory note cannot be empty.",
                            "记忆内容不能为空。",
                            "記憶內容不能為空。",
                        )
                        .to_string(),
                    );
                    cx.notify();
                    return;
                }
                let topic = draft
                    .topic_input
                    .as_ref()
                    .map(|input| input.read(cx).value().trim().to_string())
                    .filter(|s| !s.is_empty());
                let scope = if topic.is_some() {
                    BotMemoryScope::Topic
                } else {
                    BotMemoryScope::Global
                };
                let Some(backend) = self.backend.clone() else {
                    draft.error = Some(
                        text(
                            "Runtime backend is not ready.",
                            "运行时后端尚未就绪。",
                            "執行階段後端尚未就緒。",
                        )
                        .to_string(),
                    );
                    cx.notify();
                    return;
                };
                draft.saving = true;
                draft.error = None;
                draft.notice = None;
                cx.notify();

                let request = SaveBotMemoryRequest {
                    bot_id: bot_id.clone(),
                    scope,
                    topic,
                    note: trimmed,
                };
                let runner = gpui_tokio::Tokio::spawn(cx, async move {
                    backend.bot().save_memory(request).await
                });
                self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
                    let result = runner.await;
                    let _ = this.update(cx, |this, cx| match result {
                        Ok(Ok(_)) => {
                            this.bot_shell.memory_doc = None;
                            this.refresh_bot_detail(bot_id, cx);
                            cx.notify();
                        }
                        Ok(Err(err)) => {
                            if let Some(d) = this.bot_shell.memory_doc.as_mut() {
                                d.saving = false;
                                d.error = Some(err.message);
                            }
                            cx.notify();
                        }
                        Err(err) => {
                            if let Some(d) = this.bot_shell.memory_doc.as_mut() {
                                d.saving = false;
                                d.error = Some(err.to_string());
                            }
                            cx.notify();
                        }
                    });
                }));
            }
        }
    }

    fn delete_idle_bots_from_ui(&mut self, bot_ids: Vec<BotId>, cx: &mut Context<Self>) {
        if bot_ids.is_empty() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.idle_review_busy = true;
        cx.notify();

        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            for bot_id in bot_ids {
                let _ = backend.bot().delete_bot(bot_id).await;
            }
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.idle_review_busy = false;
                this.bot_shell.idle_review_open = false;
                this.bot_shell.idle_review_unchecked.clear();
                this.refresh_bots_snapshot(cx);
                this.load_agent_overview(cx);
                cx.notify();
            });
        }));
    }

    pub(super) fn open_bot_create_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_project_id: Option<ProjectId> = self
            .projects_for_bot_ui()
            .first()
            .map(|project| project.id.clone());
        self.bot_shell.memory_doc = None;
        self.bot_shell.new_group_draft = None;
        self.new_session_open = false;
        self.new_session_error = None;
        if !self.bot_shell.bot_mode && self.ui_state.workbench.active_tab != "agent" {
            self.ui_state.workbench.active_tab = "agent".to_string();
        }
        self.bot_shell.create_draft = Some(BotCreateDraft::new(default_project_id, window, cx));
        cx.notify();
    }

    fn submit_bot_create_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.bot_shell.create_draft.as_mut() else {
            return;
        };
        let request = match draft.to_request(cx) {
            Ok(req) => req,
            Err(err) => {
                draft.error = Some(err);
                cx.notify();
                return;
            }
        };
        let Some(backend) = self.backend.clone() else {
            draft.error = Some(
                text(
                    "Runtime backend is not ready.",
                    "运行时后端尚未就绪。",
                    "執行階段後端尚未就緒。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        };
        draft.submitting = true;
        draft.error = None;
        cx.notify();

        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().create_bot(request).await });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(bot)) => {
                    this.bot_shell.create_draft = None;
                    this.bot_shell.memory_doc = None;
                    this.bot_shell.selected_bot_id = Some(bot.id.clone());
                    if this.bot_shell.bot_mode {
                        this.bot_shell.space_target = Some(BotSpaceTarget::Bot(bot.id.clone()));
                    }
                    this.refresh_bots_snapshot(cx);
                    this.load_agent_overview(cx);
                    if let Some(session_id) = bot.home_session_id.clone() {
                        this.select_session(session_id, cx);
                    }
                    if !this.bot_shell.bot_mode {
                        this.open_bot_inspector_tab(BotInspectorTab::Activity, cx);
                    }
                    this.refresh_bot_detail(bot.id, cx);
                    cx.notify();
                }
                Ok(Err(err)) => {
                    if let Some(draft) = this.bot_shell.create_draft.as_mut() {
                        draft.submitting = false;
                        draft.error = Some(err.message);
                    }
                    cx.notify();
                }
                Err(err) => {
                    if let Some(draft) = this.bot_shell.create_draft.as_mut() {
                        draft.submitting = false;
                        draft.error = Some(err.to_string());
                    }
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn select_bot_by_id(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        self.bot_shell.create_draft = None;
        self.bot_shell.memory_doc = None;
        self.bot_shell.selected_bot_id = Some(bot_id.clone());
        self.refresh_bot_detail(bot_id.clone(), cx);
        if let Some(session_id) = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .and_then(|b| b.home_session_id.clone())
        {
            self.select_session(session_id, cx);
        }
        cx.notify();
    }

    fn pause_all_bots_from_ui(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let all_paused = !self.bot_shell.bots.is_empty()
            && self
                .bot_shell
                .bots
                .iter()
                .filter(|b| b.archived_at_ms.is_none())
                .all(|b| b.paused);
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if all_paused {
                backend.bot().resume_all_bots().await
            } else {
                backend.bot().pause_all_bots().await
            }
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
            });
        }));
    }

    fn start_fresh_bot_chat_from_ui(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().start_fresh_home_chat(bot_id).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(session)) = runner.await {
                let _ = this.update(cx, |this, cx| {
                    this.refresh_bots_snapshot(cx);
                    this.load_agent_overview(cx);
                    this.select_session(session.id, cx);
                });
            }
        }));
    }

    fn set_bot_paused_from_ui(&mut self, bot_id: BotId, paused: bool, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            if paused {
                backend.bot().pause_bot(bot_id).await
            } else {
                backend.bot().resume_bot(bot_id).await
            }
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| this.refresh_bots_snapshot(cx));
        }));
    }

    fn dismiss_bot_item_from_ui(
        &mut self,
        bot_id: BotId,
        item_id: BotItemId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().dismiss_item(item_id).await });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bot_id, cx);
            });
        }));
    }

    fn update_bot_item_status_from_ui(
        &mut self,
        bot_id: BotId,
        item_id: BotItemId,
        status: BotItemStatus,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .update_item_status(item_id, status, None)
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bot_id, cx);
            });
        }));
    }

    fn snooze_bot_item_from_ui(
        &mut self,
        bot_id: BotId,
        item_id: BotItemId,
        until_ms: i64,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().snooze_item(item_id, until_ms).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bot_id, cx);
            });
        }));
    }

    fn accept_bot_offer_from_ui(
        &mut self,
        bot_id: BotId,
        offer_key: String,
        grant_project_id: Option<ProjectId>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .accept_offer(bot_id, offer_key, grant_project_id)
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn update_bot_suggestion_from_ui(
        &mut self,
        bot_id: BotId,
        suggestion_id: String,
        status: BotSuggestionStatus,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .update_suggestion(bot_id, suggestion_id, status)
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn fork_bot_btw_from_ui(&mut self, btw: BotBtwResponse, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request = BotBtwForkRequest {
            bot_id: btw.bot_id,
            source_session_id: btw.session_id,
            question: btw.question,
            answer: btw.answer,
            title: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().fork_btw_to_thread(request).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(session)) = runner.await {
                let _ = this.update(cx, |this, cx| {
                    this.bot_shell.active_btw = None;
                    this.refresh_bots_snapshot(cx);
                    this.load_agent_overview(cx);
                    this.select_session(session.id, cx);
                    cx.notify();
                });
            }
        }));
    }

    fn export_bot_bundle_from_ui(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().export_bundle(bot_id, true).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(exported)) => {
                    let bytes =
                        base64::engine::general_purpose::STANDARD.decode(&exported.archive_base64);
                    match bytes {
                        Ok(raw) => {
                            let dest = default_bundle_export_path(&exported.file_name);
                            if let Some(parent) = dest.parent() {
                                let _ = std::fs::create_dir_all(parent);
                            }
                            match std::fs::write(&dest, raw) {
                                Ok(()) => {
                                    this.bot_shell.export_notice = Some(text_filled(
                                        "Exported to {path} ({count} secret(s) scrubbed).",
                                        "已导出至 {path}（已脱敏 {count} 处密钥）。",
                                        "已匯出至 {path}（已脫敏 {count} 處金鑰）。",
                                        &[
                                            ("path", dest.display().to_string()),
                                            ("count", exported.redacted_secret_count.to_string()),
                                        ],
                                    ));
                                }
                                Err(err) => {
                                    this.bot_shell.export_notice = Some(text_filled(
                                        "Export write failed: {err}",
                                        "导出写入失败：{err}",
                                        "匯出寫入失敗：{err}",
                                        &[("err", err.to_string())],
                                    ));
                                }
                            }
                        }
                        Err(err) => {
                            this.bot_shell.export_notice = Some(text_filled(
                                "Bundle decode failed: {err}",
                                "迁移包解码失败：{err}",
                                "遷移包解碼失敗：{err}",
                                &[("err", err.to_string())],
                            ));
                        }
                    }
                    cx.notify();
                }
                Ok(Err(err)) => {
                    this.bot_shell.export_notice = Some(err.message);
                    cx.notify();
                }
                Err(err) => {
                    this.bot_shell.export_notice = Some(err.to_string());
                    cx.notify();
                }
            });
        }));
    }

    fn cancel_bot_wait_from_ui(
        &mut self,
        bot_id: BotId,
        wait_id: BotWaitId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().cancel_wait(wait_id).await });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bot_id, cx);
            });
        }));
    }

    fn undo_bot_memory_from_ui(&mut self, bot_id: BotId, entry_id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().undo_memory(bot_id, entry_id).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| this.refresh_bot_detail(bid, cx));
        }));
    }

    fn resolve_bot_soul_drift_from_ui(
        &mut self,
        bot_id: BotId,
        resolution: BotSoulDriftResolution,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().resolve_soul_drift(bot_id, resolution).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn toggle_bot_look_around_from_ui(
        &mut self,
        bot_id: BotId,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let mut config = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .map(|b| b.look_around.clone())
            .unwrap_or_default();
        config.enabled = enabled;
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .update_bot(
                    bot_id.clone(),
                    UpdateBotRequest {
                        bot_id,
                        name: None,
                        description: None,
                        avatar: None,
                        reply_style: None,
                        soul: None,
                        default_runtime: None,
                        autonomy_preset: None,
                        execution_policy: None,
                        allowed_project_ids: None,
                        skill_project_ids: None,
                        memory_config: None,
                        look_around: Some(config),
                    },
                )
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    /// Hands a user-owned workspace over to the selected (or first) Bot.
    #[allow(dead_code)]
    pub(super) fn hand_over_workspace_to_bot_from_ui(
        &mut self,
        bot_id: BotId,
        workspace_id: WorkspaceId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request = HandOverWorkspaceRequest {
            workspace_id,
            target: HandOverTarget::ExistingBot {
                bot_id: bot_id.clone(),
            },
            goal: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().hand_over_workspace(request).await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(_)) = runner.await {
                let _ = this.update(cx, |this, cx| {
                    this.refresh_bots_snapshot(cx);
                    this.refresh_bot_detail(bot_id, cx);
                });
            }
        }));
    }

    fn run_bot_dream_from_ui(
        &mut self,
        bot_id: BotId,
        apply_immediately: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .run_dream_distillation(bot_id, apply_immediately)
                .await
        });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(report)) => {
                    this.bot_shell.selected_dream_report = Some(report);
                    if apply_immediately {
                        this.refresh_bot_detail(bid, cx);
                    }
                    cx.notify();
                }
                Ok(Err(err)) => {
                    this.agent_error = Some(err.message);
                    cx.notify();
                }
                Err(err) => {
                    this.agent_error = Some(err.to_string());
                    cx.notify();
                }
            });
        }));
    }

    fn create_default_bot_room_from_ui(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let active_bot_ids: Vec<BotId> = self
            .bot_shell
            .bots
            .iter()
            .filter(|bot| bot.archived_at_ms.is_none())
            .map(|bot| bot.id.clone())
            .collect();
        if active_bot_ids.len() < 2 {
            self.agent_error = Some(
                text(
                    "Create at least two active Bots before starting a multi-Bot room.",
                    "请先创建至少两个活跃 Bot，再开启多 Bot 协作房间。",
                    "請先建立至少兩個活躍 Bot，再開啟多 Bot 協作房間。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let lead_bot_id = self
            .bot_shell
            .selected_bot_id
            .clone()
            .filter(|id| active_bot_ids.contains(id))
            .unwrap_or_else(|| active_bot_ids[0].clone());
        let room_index = self.bot_shell.bot_rooms.len() + 1;
        let request = CreateBotRoomRequest {
            title: text_filled(
                "Bot Room #{index}",
                "Bot 房间 #{index}",
                "Bot 房間 #{index}",
                &[("index", room_index.to_string())],
            ),
            member_bot_ids: active_bot_ids,
            lead_bot_id: Some(lead_bot_id),
            group_id: None,
        };
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().create_bot_room(request).await },
            );
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(_room)) => {
                    this.refresh_bots_snapshot(cx);
                }
                Ok(Err(err)) => {
                    this.agent_error = Some(err.message);
                    cx.notify();
                }
                Err(err) => {
                    this.agent_error = Some(err.to_string());
                    cx.notify();
                }
            });
        }));
    }

    // -------------------------------------------------------------------------
    // Dedicated IM-first Bot Space (Option A)
    // -------------------------------------------------------------------------

    /// Projects eligible for Bot authorization (excludes every Bot's isolated
    /// Home workspace).
    fn projects_for_bot_ui(&self) -> Vec<ProjectRecord> {
        let mut projects: Vec<ProjectRecord> = Vec::new();
        for (project, workspace) in &self.workspaces {
            if self
                .bot_shell
                .bot_home_workspace_ids
                .contains(&workspace.id)
            {
                continue;
            }
            if !projects.iter().any(|p| p.id == project.id) {
                projects.push(project.clone());
            }
        }
        projects
    }

    fn bot_host_label(&self) -> String {
        if let Some(label) = self
            .bot_shell
            .statuses
            .first()
            .map(|s| s.authority_host_label.trim())
            .filter(|s| !s.is_empty())
        {
            return label.to_string();
        }
        std::env::var("HOSTNAME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| text("This computer", "本机", "本機").to_string())
    }

    /// Switches into the dedicated IM-first Bot Space.
    pub(super) fn enter_bot_mode(&mut self, cx: &mut Context<Self>) {
        self.bot_shell.bot_mode = true;
        self.settings_open = false;
        self.new_session_open = false;
        self.bot_shell.action_error = None;
        self.bot_shell.delete_confirm_bot_id = None;
        self.bot_shell.delete_confirm_room_id = None;
        self.refresh_bots_snapshot(cx);

        if self.bot_shell.space_target.is_none() {
            if let Some(bot_id) = self
                .bot_shell
                .selected_bot_id
                .clone()
                .filter(|id| self.bot_shell.statuses.iter().any(|s| &s.bot.id == id))
                .or_else(|| self.bot_shell.statuses.first().map(|s| s.bot.id.clone()))
            {
                self.select_bot_space_bot(bot_id, cx);
            }
        } else if let Some(BotSpaceTarget::Bot(bot_id)) = self.bot_shell.space_target.clone() {
            self.select_bot_space_bot(bot_id, cx);
        } else if let Some(BotSpaceTarget::Room(room_id)) = self.bot_shell.space_target.clone() {
            self.select_bot_space_room(room_id, cx);
        }
        cx.notify();
    }

    /// Returns to the standard Code / Projects workbench.
    pub(super) fn exit_bot_mode(&mut self, cx: &mut Context<Self>) {
        self.bot_shell.bot_mode = false;
        self.bot_shell.create_draft = None;
        self.bot_shell.memory_doc = None;
        self.bot_shell.new_group_draft = None;
        self.bot_shell.delete_confirm_bot_id = None;
        self.bot_shell.delete_confirm_room_id = None;
        cx.notify();
    }

    fn select_bot_space_bot(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        self.bot_shell.create_draft = None;
        self.bot_shell.memory_doc = None;
        self.bot_shell.new_group_draft = None;
        self.bot_shell.delete_confirm_bot_id = None;
        self.bot_shell.delete_confirm_room_id = None;
        self.bot_shell.routine_form_open = false;
        self.bot_shell.action_error = None;
        self.bot_shell.copy_notice = None;
        self.bot_shell.export_notice = None;
        self.bot_shell.space_target = Some(BotSpaceTarget::Bot(bot_id.clone()));
        self.bot_shell.selected_bot_id = Some(bot_id.clone());
        self.refresh_bot_detail(bot_id.clone(), cx);
        if let Some(session_id) = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .and_then(|b| b.home_session_id.clone())
        {
            self.select_session(session_id, cx);
        }
        cx.notify();
    }

    fn select_bot_space_room(&mut self, room_id: String, cx: &mut Context<Self>) {
        self.bot_shell.create_draft = None;
        self.bot_shell.memory_doc = None;
        self.bot_shell.new_group_draft = None;
        self.bot_shell.delete_confirm_bot_id = None;
        self.bot_shell.delete_confirm_room_id = None;
        self.bot_shell.action_error = None;
        self.bot_shell.space_target = Some(BotSpaceTarget::Room(room_id.clone()));
        self.refresh_bot_room_messages(room_id, cx);
        cx.notify();
    }

    fn open_new_group_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bot_shell.create_draft = None;
        self.bot_shell.memory_doc = None;
        self.bot_shell.action_error = None;
        let search_placeholder = text("Filter bots by name", "按名称筛选 Bot", "依名稱篩選 Bot");
        let title_placeholder = text(
            "Group name (optional)",
            "群组名称（可选）",
            "群組名稱（可選）",
        );
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(search_placeholder));
        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder(title_placeholder));
        self.bot_shell.new_group_draft = Some(BotNewGroupDraft {
            selected_bot_ids: Vec::new(),
            search_input,
            title_input,
            creating: false,
            error: None,
        });
        self.bot_shell.space_target = Some(BotSpaceTarget::NewGroup);
        cx.notify();
    }

    fn toggle_bot_space_pin(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.bot_shell.pinned_keys.remove(&key) {
            self.bot_shell.pinned_keys.insert(key);
        }
        cx.notify();
    }

    fn refresh_bot_room_messages(&mut self, room_id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let requested_id = room_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().list_bot_room_messages(room_id, Some(200)).await
        });
        self.bot_shell.room_detail_task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(messages)) = runner.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(last) = messages.last() {
                    let preview = if last.sender_kind == BotRoomSenderKind::Bot {
                        format!("{}: {}", last.sender_label, last.text)
                    } else {
                        last.text.clone()
                    };
                    this.bot_shell
                        .room_previews
                        .insert(requested_id.clone(), preview);
                }
                if this.bot_shell.space_target.as_ref()
                    == Some(&BotSpaceTarget::Room(requested_id))
                {
                    this.bot_shell.selected_room_messages = messages;
                    cx.notify();
                }
            });
        }));
    }

    fn ensure_bot_space_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bot_shell.search_input.is_none() {
            let placeholder = text("Search bots and groups", "搜索 Bot 与群组", "搜尋 Bot 與群組");
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            let sub = cx.subscribe_in(&input, window, |_this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.bot_shell.composer_subscriptions.push(sub);
            self.bot_shell.search_input = Some(input);
        }

        if self.bot_shell.direct_composer_input.is_none() {
            let placeholder = text(
                "Message bot (Enter to send, Shift+Enter for new line)",
                "发送消息（Enter 发送，Shift+Enter 换行）",
                "傳送訊息（Enter 傳送，Shift+Enter 換行）",
            );
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 6)
                    .placeholder(placeholder)
            });
            let sub = cx.subscribe_in(
                &input,
                window,
                |this, entity, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => {
                        let text = entity.read(cx).value().trim().to_string();
                        if !text.is_empty() {
                            this.send_direct_bot_space_message(text, window, cx);
                        }
                    }
                    InputEvent::Change => {
                        cx.notify();
                    }
                    _ => {}
                },
            );
            self.bot_shell.composer_subscriptions.push(sub);
            self.bot_shell.direct_composer_input = Some(input);
        }

        if self.bot_shell.room_composer_input.is_none() {
            let placeholder = text(
                "Message group (@Bot or @everyone, Enter to send)",
                "在群组中发消息（@Bot 或 @everyone，Enter 发送）",
                "在群組中發訊息（@Bot 或 @everyone，Enter 傳送）",
            );
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(1, 6)
                    .placeholder(placeholder)
            });
            let sub = cx.subscribe_in(
                &input,
                window,
                |this, entity, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => {
                        let text = entity.read(cx).value().trim().to_string();
                        if !text.is_empty()
                            && let Some(BotSpaceTarget::Room(room_id)) =
                                this.bot_shell.space_target.clone()
                        {
                            this.send_room_bot_space_message(room_id, text, window, cx);
                        }
                    }
                    InputEvent::Change => {
                        cx.notify();
                    }
                    _ => {}
                },
            );
            self.bot_shell.composer_subscriptions.push(sub);
            self.bot_shell.room_composer_input = Some(input);
        }

        if self.bot_shell.routine_title_input.is_none() {
            let placeholder = text("Routine title", "例行任务标题", "例行任務標題");
            self.bot_shell.routine_title_input =
                Some(cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)));
        }

        if self.bot_shell.routine_prompt_input.is_none() {
            let placeholder = text(
                "What should this Bot do on each run?",
                "每次运行时让 Bot 执行什么？",
                "每次執行時讓 Bot 執行什麼？",
            );
            self.bot_shell.routine_prompt_input = Some(cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 5)
                    .placeholder(placeholder)
            }));
        }
    }

    fn ensure_bot_profile_draft(
        &mut self,
        status: &BotStatusSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .bot_shell
            .profile_draft
            .as_ref()
            .is_some_and(|d| d.bot_id == status.bot.id)
        {
            return;
        }
        let name = status.bot.name.clone();
        let desc = status.bot.description.clone();
        let name_input = cx.new(|cx| {
            let mut input =
                InputState::new(window, cx).placeholder(text("Bot name", "Bot 名称", "Bot 名稱"));
            input.set_value(name, window, cx);
            input
        });
        let description_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(text(
                "Short role description",
                "简短角色说明",
                "簡短角色說明",
            ));
            input.set_value(desc, window, cx);
            input
        });
        let species = match &status.bot.avatar.kind {
            BotAvatarKind::Mascot { species } => *species,
            _ => BotMascotSpecies::Owl,
        };
        self.bot_shell.profile_draft = Some(BotProfileEditDraft {
            bot_id: status.bot.id.clone(),
            name_input,
            description_input,
            tile_color: status.bot.avatar.tile_color,
            species,
            reply_style: status.bot.reply_style,
            autonomy_preset: status.bot.autonomy_preset,
            delegate_code_work: is_delegate_policy(&status.bot.execution_policy),
            saving: false,
        });
    }

    fn ensure_room_title_input(
        &mut self,
        room: &BotRoomRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.bot_shell.room_title_input_room_id.as_deref() == Some(room.id.as_str())
            && self.bot_shell.room_title_input.is_some()
        {
            return;
        }
        let title = room.title.clone();
        let input = cx.new(|cx| {
            let mut i =
                InputState::new(window, cx).placeholder(text("Group name", "群组名称", "群組名稱"));
            i.set_value(title, window, cx);
            i
        });
        self.bot_shell.room_title_input = Some(input);
        self.bot_shell.room_title_input_room_id = Some(room.id.clone());
    }

    fn send_direct_bot_space_message(
        &mut self,
        text_msg: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = text_msg.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let Some(BotSpaceTarget::Bot(bot_id)) = self.bot_shell.space_target.clone() else {
            return;
        };
        if let Some(input) = self.bot_shell.direct_composer_input.clone() {
            input.update(cx, |state, cx| {
                state.set_value("", window, cx);
            });
        }
        self.bot_shell
            .bot_previews
            .insert(bot_id.clone(), trimmed.clone());

        let home_session_id = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .and_then(|b| b.home_session_id.clone());

        if let Some(sid) = home_session_id.as_ref()
            && self.try_dispatch_bot_composer_message(sid, &trimmed, &[], None, cx)
        {
            return;
        }

        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.is_sending = true;
        self.bot_shell.action_error = None;
        cx.notify();

        let request = SendBotMessageRequest {
            bot_id: bot_id.clone(),
            session_id: home_session_id,
            text: trimmed,
            attachments: Vec::new(),
            sender_label: Some("Owner (Desktop)".to_string()),
            desired_runtime: None,
        };
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().send_bot_message(request).await });
        self.bot_shell.send_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.is_sending = false;
                match result {
                    Ok(Ok(items)) => {
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bot_id, cx);
                        if let Some(sid) = items.first().map(|item| item.session_id.clone()) {
                            if this.view_session_id.as_ref() != Some(&sid) {
                                this.select_session(sid, cx);
                            }
                        }
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn send_room_bot_space_message(
        &mut self,
        room_id: String,
        text_msg: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = text_msg.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if let Some(input) = self.bot_shell.room_composer_input.clone() {
            input.update(cx, |state, cx| {
                state.set_value("", window, cx);
            });
        }
        self.bot_shell.is_sending = true;
        self.bot_shell.action_error = None;
        self.bot_shell
            .room_previews
            .insert(room_id.clone(), trimmed.clone());
        cx.notify();

        let rid = room_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend
                .bot()
                .route_bot_room_message(
                    room_id,
                    "Owner (Desktop)".to_string(),
                    trimmed,
                    Vec::new(),
                )
                .await
        });
        self.bot_shell.send_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                this.bot_shell.is_sending = false;
                match result {
                    Ok(Ok(_)) => {
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_room_messages(rid, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn create_bot_room_from_new_group_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = self.bot_shell.new_group_draft.as_mut() else {
            return;
        };
        if draft.selected_bot_ids.is_empty() {
            draft.error = Some(
                text(
                    "Select at least one Bot.",
                    "请至少选择一个 Bot。",
                    "請至少選擇一個 Bot。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let raw_title = draft.title_input.read(cx).value().trim().to_string();
        let member_bot_ids = draft.selected_bot_ids.clone();
        let lead_bot_id = member_bot_ids.first().cloned();
        let title = if raw_title.is_empty() {
            let names: Vec<String> = member_bot_ids
                .iter()
                .filter_map(|id| {
                    self.bot_shell
                        .statuses
                        .iter()
                        .find(|s| &s.bot.id == id)
                        .map(|s| s.bot.name.clone())
                })
                .take(3)
                .collect();
            if names.is_empty() {
                text("Bot Group", "Bot 群组", "Bot 群組").to_string()
            } else {
                names.join(", ")
            }
        } else {
            raw_title
        };
        draft.creating = true;
        draft.error = None;
        cx.notify();

        let request = CreateBotRoomRequest {
            title,
            member_bot_ids,
            lead_bot_id,
            group_id: None,
        };
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().create_bot_room(request).await });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(room)) => {
                    this.bot_shell.new_group_draft = None;
                    this.refresh_bots_snapshot(cx);
                    this.select_bot_space_room(room.id, cx);
                }
                Ok(Err(err)) => {
                    if let Some(d) = this.bot_shell.new_group_draft.as_mut() {
                        d.creating = false;
                        d.error = Some(err.message);
                    }
                    cx.notify();
                }
                Err(err) => {
                    if let Some(d) = this.bot_shell.new_group_draft.as_mut() {
                        d.creating = false;
                        d.error = Some(err.to_string());
                    }
                    cx.notify();
                }
            });
        }));
    }

    fn create_bot_routine_from_ui(
        &mut self,
        bot_id: BotId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let title = self
            .bot_shell
            .routine_title_input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_string())
            .unwrap_or_default();
        let prompt = self
            .bot_shell
            .routine_prompt_input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_string())
            .unwrap_or_default();
        if title.is_empty() || prompt.is_empty() {
            self.bot_shell.action_error = Some(
                text(
                    "Enter both a routine title and instructions.",
                    "请填写例行任务标题与执行说明。",
                    "請填寫例行任務標題與執行說明。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let schedule = self
            .bot_shell
            .routine_schedule_preset
            .to_schedule(unix_timestamp_ms());
        let request = CreateBotRoutineRequest {
            bot_id: bot_id.clone(),
            title,
            prompt,
            schedule,
            mode: ScheduledTaskBotRoutineMode::HomeSession,
            precheck: ScheduledTaskPrecheckKind::None,
        };
        if let Some(input) = self.bot_shell.routine_title_input.clone() {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        if let Some(input) = self.bot_shell.routine_prompt_input.clone() {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.bot_shell.routine_form_open = false;
        self.bot_shell.action_error = None;
        cx.notify();

        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().create_bot_routine(request).await
        });
        self.bot_shell.routine_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bot_detail(bid, cx);
                cx.notify();
            });
        }));
    }

    fn set_bot_routine_paused_from_ui(
        &mut self,
        bot_id: BotId,
        task_id: ScheduledTaskId,
        paused: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().set_bot_routine_paused(task_id, paused).await
        });
        self.bot_shell.routine_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bot_detail(bid, cx);
                cx.notify();
            });
        }));
    }

    fn delete_bot_routine_from_ui(
        &mut self,
        bot_id: BotId,
        task_id: ScheduledTaskId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let bid = bot_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().delete_bot_routine(task_id).await
        });
        self.bot_shell.routine_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bot_detail(bid, cx);
                cx.notify();
            });
        }));
    }

    fn save_bot_profile_from_ui(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let fallback_project_id = self.projects_for_bot_ui().first().map(|p| p.id.clone());
        let Some(draft) = self.bot_shell.profile_draft.as_mut() else {
            return;
        };
        if draft.bot_id != bot_id {
            return;
        }
        let name = draft.name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.bot_shell.action_error = Some(
                text(
                    "Bot name cannot be empty.",
                    "Bot 名称不能为空。",
                    "Bot 名稱不能為空。",
                )
                .to_string(),
            );
            cx.notify();
            return;
        }
        let description = draft.description_input.read(cx).value().trim().to_string();
        let current_bot = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .cloned();
        let outfit = current_bot.as_ref().and_then(|b| b.avatar.outfit);
        let revision = current_bot
            .as_ref()
            .map(|b| b.avatar.revision.saturating_add(1))
            .unwrap_or(1);
        let avatar = BotAvatar {
            kind: BotAvatarKind::Mascot {
                species: draft.species,
            },
            outfit,
            tile_color: draft.tile_color,
            revision,
        };
        let execution_policy = if draft.delegate_code_work {
            Some(BotExecutionPolicy::DelegateCodeWork)
        } else {
            current_bot
                .as_ref()
                .and_then(|b| b.allowed_project_ids.first().cloned())
                .or(fallback_project_id)
                .map(|project_id| BotExecutionPolicy::DirectInWorkspace { project_id })
        };
        let reply_style = draft.reply_style;
        let autonomy_preset = draft.autonomy_preset;
        draft.saving = true;
        cx.notify();

        let bid = bot_id.clone();
        let request = UpdateBotRequest {
            bot_id: bot_id.clone(),
            name: Some(name),
            description: Some(description),
            avatar: Some(avatar),
            reply_style: Some(reply_style),
            soul: None,
            default_runtime: None,
            autonomy_preset: Some(autonomy_preset),
            execution_policy,
            allowed_project_ids: None,
            skill_project_ids: None,
            memory_config: None,
            look_around: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().update_bot(bot_id, request).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.bot_shell.profile_draft.as_mut() {
                    d.saving = false;
                }
                match result {
                    Ok(Ok(_)) => {
                        this.bot_shell.copy_notice =
                            Some(text("Profile saved.", "已保存设置。", "已儲存設定。").to_string());
                        this.refresh_bots_snapshot(cx);
                        this.refresh_bot_detail(bid, cx);
                    }
                    Ok(Err(err)) => {
                        this.bot_shell.action_error = Some(err.message);
                    }
                    Err(err) => {
                        this.bot_shell.action_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        }));
    }

    fn toggle_bot_project_access_from_ui(
        &mut self,
        bot_id: BotId,
        project_id: ProjectId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(bot) = self.bot_shell.bots.iter().find(|b| b.id == bot_id) else {
            return;
        };
        let mut allowed = bot.allowed_project_ids.clone();
        if let Some(pos) = allowed.iter().position(|p| p == &project_id) {
            allowed.remove(pos);
        } else {
            allowed.push(project_id);
        }
        let bid = bot_id.clone();
        let request = UpdateBotRequest {
            bot_id: bot_id.clone(),
            name: None,
            description: None,
            avatar: None,
            reply_style: None,
            soul: None,
            default_runtime: None,
            autonomy_preset: None,
            execution_policy: None,
            allowed_project_ids: Some(allowed),
            skill_project_ids: None,
            memory_config: None,
            look_around: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().update_bot(bot_id, request).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
                this.refresh_bot_detail(bid, cx);
            });
        }));
    }

    fn open_bot_soul_doc(&mut self, bot_id: BotId, window: &mut Window, cx: &mut Context<Self>) {
        let home_dir = self
            .bot_shell
            .selected_memory
            .as_ref()
            .map(|m| m.home_dir.clone())
            .unwrap_or_default();
        let initial_soul = self
            .bot_shell
            .bots
            .iter()
            .find(|b| b.id == bot_id)
            .map(|b| b.soul.clone())
            .unwrap_or_default();
        self.bot_shell.create_draft = None;
        self.bot_shell.memory_doc = Some(BotMemoryDocDraft::open_soul(
            bot_id,
            home_dir,
            initial_soul,
            window,
            cx,
        ));
        cx.notify();
    }

    fn delete_single_bot_from_ui(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.delete_confirm_bot_id = None;
        let deleted_id = bot_id.clone();
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().delete_bot(bot_id).await });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                } else {
                    if this.bot_shell.space_target.as_ref()
                        == Some(&BotSpaceTarget::Bot(deleted_id.clone()))
                    {
                        this.bot_shell.space_target = None;
                    }
                    if this.bot_shell.selected_bot_id.as_ref() == Some(&deleted_id) {
                        this.bot_shell.selected_bot_id = None;
                    }
                    this.bot_shell.profile_draft = None;
                    this.refresh_bots_snapshot(cx);
                    this.load_agent_overview(cx);
                }
                cx.notify();
            });
        }));
    }

    fn save_bot_room_title_from_ui(&mut self, room_id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let title = self
            .bot_shell
            .room_title_input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_string())
            .unwrap_or_default();
        if title.is_empty() {
            return;
        }
        let request = UpdateBotRoomRequest {
            room_id,
            title: Some(title),
            member_bot_ids: None,
            lead_bot_id: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().update_bot_room(request).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
            });
        }));
    }

    fn set_bot_room_lead_from_ui(
        &mut self,
        room_id: String,
        lead_bot_id: BotId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let request = UpdateBotRoomRequest {
            room_id,
            title: None,
            member_bot_ids: None,
            lead_bot_id: Some(lead_bot_id),
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().update_bot_room(request).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
            });
        }));
    }

    fn add_bot_room_member_from_ui(
        &mut self,
        room_id: String,
        bot_id: BotId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(room) = self.bot_shell.bot_rooms.iter().find(|r| r.id == room_id) else {
            return;
        };
        let mut members = room.member_bot_ids.clone();
        if members.contains(&bot_id) {
            return;
        }
        members.push(bot_id);
        let request = UpdateBotRoomRequest {
            room_id,
            title: None,
            member_bot_ids: Some(members),
            lead_bot_id: None,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().update_bot_room(request).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
            });
        }));
    }

    fn remove_bot_room_member_from_ui(
        &mut self,
        room_id: String,
        bot_id: BotId,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(room) = self.bot_shell.bot_rooms.iter().find(|r| r.id == room_id) else {
            return;
        };
        if room.member_bot_ids.len() <= 1 {
            return;
        }
        let members: Vec<BotId> = room
            .member_bot_ids
            .iter()
            .filter(|id| *id != &bot_id)
            .cloned()
            .collect();
        let lead_bot_id = if room.lead_bot_id == bot_id {
            members.first().cloned()
        } else {
            None
        };
        let request = UpdateBotRoomRequest {
            room_id,
            title: None,
            member_bot_ids: Some(members),
            lead_bot_id,
        };
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().update_bot_room(request).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                }
                this.refresh_bots_snapshot(cx);
            });
        }));
    }

    fn delete_bot_room_from_ui(&mut self, room_id: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.bot_shell.delete_confirm_room_id = None;
        let deleted_id = room_id.clone();
        let runner = gpui_tokio::Tokio::spawn(cx, async move {
            backend.bot().delete_bot_room(room_id).await
        });
        self.bot_shell.mutation_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Err(err)) = result {
                    this.bot_shell.action_error = Some(err.message);
                } else {
                    if this.bot_shell.space_target.as_ref()
                        == Some(&BotSpaceTarget::Room(deleted_id))
                    {
                        this.bot_shell.space_target = None;
                        this.bot_shell.selected_room_messages.clear();
                    }
                    this.refresh_bots_snapshot(cx);
                }
                cx.notify();
            });
        }));
    }

    /// Renders the compact `Code | Bots` segmented mode switcher in the desktop
    /// title bar.
    pub(super) fn render_bot_mode_switch_pill(&self, cx: &mut Context<Self>) -> AnyElement {
        let in_bot_mode = self.bot_shell.bot_mode;
        let unread_count = self.bot_shell.needs_you.len();
        let bg = cx.theme().secondary;
        let active_bg = cx.theme().background;
        let border = cx.theme().border;
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let primary = cx.theme().primary;

        h_flex()
            .id("title-bar-mode-switch")
            .items_center()
            .p(px(2.0))
            .rounded(px(8.0))
            .bg(bg)
            .border_1()
            .border_color(border.opacity(0.65))
            .gap(px(2.0))
            .child(
                h_flex()
                    .id("mode-switch-code")
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_xs()
                    .when(!in_bot_mode, |s| {
                        s.bg(active_bg).text_color(fg).font_medium()
                    })
                    .when(in_bot_mode, |s| {
                        s.text_color(muted).hover(|h| h.text_color(fg))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.exit_bot_mode(cx);
                    }))
                    .child(text("Code", "项目", "專案")),
            )
            .child(
                h_flex()
                    .id("mode-switch-bots")
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .text_xs()
                    .when(in_bot_mode, |s| {
                        s.bg(active_bg).text_color(fg).font_medium()
                    })
                    .when(!in_bot_mode, |s| {
                        s.text_color(muted).hover(|h| h.text_color(fg))
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.enter_bot_mode(cx);
                    }))
                    .child(Icon::new(IconName::Bot).size(px(13.0)))
                    .child("Bots")
                    .when(unread_count > 0, |this| {
                        this.child(div().size(px(6.0)).rounded_full().bg(primary))
                    }),
            )
            .into_any_element()
    }

    /// Renders a clean single-row `Bots` navigation item in the Code sidebar,
    /// keeping the `Projects` sidebar uncluttered.
    pub(super) fn render_sidebar_bots_nav_item(&self, cx: &mut Context<Self>) -> AnyElement {
        let bot_count = self.bot_shell.statuses.len();
        let unread_count = self.bot_shell.needs_you.len();
        let muted = cx.theme().sidebar_foreground.opacity(0.55);
        let primary = cx.theme().primary;

        div()
            .px_2()
            .pt_2()
            .child(
                Button::new("sidebar-open-bot-space")
                    .ghost()
                    .compact()
                    .w_full()
                    .h(px(32.0))
                    .px_2()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(Icon::new(IconName::Bot).size(px(15.0)))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_medium()
                                            .child("Bots"),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .when(unread_count > 0, |this| {
                                        this.child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded_full()
                                                .bg(primary)
                                                .text_size(px(10.0))
                                                .font_semibold()
                                                .text_color(cx.theme().primary_foreground)
                                                .child(unread_count.to_string()),
                                        )
                                    })
                                    .when(unread_count == 0 && bot_count > 0, |this| {
                                        this.child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(bot_count.to_string()),
                                        )
                                    }),
                            ),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.enter_bot_mode(cx);
                    })),
            )
            .into_any_element()
    }

    /// Renders the completely independent 3-column IM-first Bot Space shell.
    pub(super) fn render_bot_space_shell(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.ensure_bot_space_inputs(window, cx);

        // Keep the latest Direct Bot preview in sync with the active session timeline.
        if let Some(BotSpaceTarget::Bot(bot_id)) = self.bot_shell.space_target.clone() {
            let home_sid = self
                .bot_shell
                .bots
                .iter()
                .find(|b| b.id == bot_id)
                .and_then(|b| b.home_session_id.as_ref());
            if home_sid.is_some() && self.view_session_id.as_ref() == home_sid {
                for item in self.timeline.items.iter().rev() {
                    match &item.payload {
                        TimelinePayload::AgentMessage(msg) if !msg.text.trim().is_empty() => {
                            self.bot_shell
                                .bot_previews
                                .insert(bot_id.clone(), msg.text.trim().to_string());
                            break;
                        }
                        TimelinePayload::UserMessage(msg) if !msg.text.trim().is_empty() => {
                            self.bot_shell
                                .bot_previews
                                .insert(bot_id.clone(), msg.text.trim().to_string());
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }

        // Synchronize inspector editable inputs for the currently selected Bot / Room.
        match self.bot_shell.space_target.clone() {
            Some(BotSpaceTarget::Bot(bot_id)) => {
                if let Some(status) = self
                    .bot_shell
                    .statuses
                    .iter()
                    .find(|s| s.bot.id == bot_id)
                    .cloned()
                {
                    self.ensure_bot_profile_draft(&status, window, cx);
                }
            }
            Some(BotSpaceTarget::Room(room_id)) => {
                if let Some(room) = self
                    .bot_shell
                    .bot_rooms
                    .iter()
                    .find(|r| r.id == room_id)
                    .cloned()
                {
                    self.ensure_room_title_input(&room, window, cx);
                }
            }
            _ => {}
        }

        let host_label = self.bot_host_label();
        let all_paused = !self.bot_shell.bots.is_empty()
            && self
                .bot_shell
                .bots
                .iter()
                .filter(|b| b.archived_at_ms.is_none())
                .all(|b| b.paused);
        let idle_bot_count = self.collect_active_idle_bots().len();

        let weak = cx.weak_entity();
        let sidebar_actions = BotSpaceSidebarActions {
            on_select_bot: {
                let w = weak.clone();
                Rc::new(move |bot_id, _, cx| {
                    let _ = w.update(cx, |this, cx| this.select_bot_space_bot(bot_id, cx));
                })
            },
            on_select_room: {
                let w = weak.clone();
                Rc::new(move |room_id, _, cx| {
                    let _ = w.update(cx, |this, cx| this.select_bot_space_room(room_id, cx));
                })
            },
            on_toggle_pin: {
                let w = weak.clone();
                Rc::new(move |key, _, cx| {
                    let _ = w.update(cx, |this, cx| this.toggle_bot_space_pin(key, cx));
                })
            },
            on_new_group: {
                let w = weak.clone();
                Rc::new(move |window, cx| {
                    let _ = w.update(cx, |this, cx| this.open_new_group_composer(window, cx));
                })
            },
            on_new_bot: {
                let w = weak.clone();
                Rc::new(move |window, cx| {
                    let _ = w.update(cx, |this, cx| this.open_bot_create_dialog(window, cx));
                })
            },
            on_toggle_pause_all: {
                let w = weak.clone();
                Rc::new(move |_, cx| {
                    let _ = w.update(cx, |this, cx| this.pause_all_bots_from_ui(cx));
                })
            },
            on_open_idle_review: {
                let w = weak.clone();
                Rc::new(move |_, cx| {
                    let _ = w.update(cx, |this, cx| {
                        this.bot_shell.idle_review_unchecked.clear();
                        this.bot_shell.idle_review_open = true;
                        cx.notify();
                    });
                })
            },
        };

        let search_input = self
            .bot_shell
            .search_input
            .as_ref()
            .expect("search_input initialized");
        let sidebar = render_bot_space_sidebar(
            BotSpaceSidebarProps {
                title_bar_height: TITLE_BAR_HEIGHT,
                statuses: &self.bot_shell.statuses,
                rooms: &self.bot_shell.bot_rooms,
                bot_previews: &self.bot_shell.bot_previews,
                room_previews: &self.bot_shell.room_previews,
                pinned_keys: &self.bot_shell.pinned_keys,
                active_target: self.bot_shell.space_target.as_ref(),
                search_input,
                host_label: &host_label,
                all_paused,
                idle_bot_count,
            },
            sidebar_actions,
            cx,
        );

        let inspector_open = !self.bot_shell.space_inspector_hidden;
        let center_and_inspector = if let Some(create_stage) = self.render_bot_create_stage(cx) {
            (
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pt(px(TITLE_BAR_HEIGHT))
                    .bg(cx.theme().background)
                    .child(create_stage)
                    .into_any_element(),
                None,
            )
        } else if let Some(doc_stage) = self.render_bot_memory_doc_stage(cx) {
            (
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pt(px(TITLE_BAR_HEIGHT))
                    .bg(cx.theme().background)
                    .child(doc_stage)
                    .into_any_element(),
                None,
            )
        } else {
            match self.bot_shell.space_target.clone() {
                Some(BotSpaceTarget::NewGroup) => {
                    let stage = if let Some(draft) = self.bot_shell.new_group_draft.as_ref() {
                        let actions = BotNewGroupActions {
                            on_close: {
                                let w = weak.clone();
                                Rc::new(move |_, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.bot_shell.new_group_draft = None;
                                        this.bot_shell.space_target = this
                                            .bot_shell
                                            .statuses
                                            .first()
                                            .map(|s| BotSpaceTarget::Bot(s.bot.id.clone()));
                                        cx.notify();
                                    });
                                })
                            },
                            on_toggle_bot: {
                                let w = weak.clone();
                                Rc::new(move |bot_id, _, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        if let Some(d) = this.bot_shell.new_group_draft.as_mut() {
                                            if let Some(pos) = d
                                                .selected_bot_ids
                                                .iter()
                                                .position(|id| id == &bot_id)
                                            {
                                                d.selected_bot_ids.remove(pos);
                                            } else {
                                                d.selected_bot_ids.push(bot_id);
                                            }
                                            cx.notify();
                                        }
                                    });
                                })
                            },
                            on_create_group: {
                                let w = weak.clone();
                                Rc::new(move |_, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.create_bot_room_from_new_group_draft(cx);
                                    });
                                })
                            },
                        };
                        render_bot_new_group_composer(
                            TITLE_BAR_HEIGHT,
                            draft,
                            &self.bot_shell.statuses,
                            actions,
                            cx,
                        )
                    } else {
                        self.render_bot_space_empty_stage(cx)
                    };
                    (stage, None)
                }
                Some(BotSpaceTarget::Bot(bot_id)) => {
                    if let Some(status) = self
                        .bot_shell
                        .statuses
                        .iter()
                        .find(|s| s.bot.id == bot_id)
                        .cloned()
                    {
                        let pin_key = format!("bot:{}", bot_id.as_str());
                        let is_pinned = self.bot_shell.pinned_keys.contains(&pin_key);
                        let offers = self.build_inline_offer_cards(&status.bot);
                        let bot_needs_you: Vec<BotNeedsYouEntry> = self
                            .bot_shell
                            .needs_you
                            .iter()
                            .filter(|n| n.bot_id == bot_id)
                            .cloned()
                            .collect();
                        let show_timeline = status.bot.home_session_id.is_some()
                            && self.view_session_id.as_ref()
                                == status.bot.home_session_id.as_ref();
                        let timeline_items = if show_timeline {
                            self.timeline.items.as_slice()
                        } else {
                            &[]
                        };
                        let composer_input = self
                            .bot_shell
                            .direct_composer_input
                            .as_ref()
                            .expect("direct_composer_input initialized");

                        let chat_actions = BotSpaceDirectChatActions {
                            on_toggle_pin: {
                                let w = weak.clone();
                                let k = pin_key.clone();
                                Rc::new(move |_, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.toggle_bot_space_pin(k.clone(), cx);
                                    });
                                })
                            },
                            on_toggle_inspector: {
                                let w = weak.clone();
                                Rc::new(move |_, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.bot_shell.space_inspector_hidden =
                                            !this.bot_shell.space_inspector_hidden;
                                        cx.notify();
                                    });
                                })
                            },
                            on_send_message: {
                                let w = weak.clone();
                                Rc::new(move |msg, window, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.send_direct_bot_space_message(msg, window, cx);
                                    });
                                })
                            },
                            on_fresh_chat: {
                                let w = weak.clone();
                                let bid = bot_id.clone();
                                Rc::new(move |_, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.start_fresh_bot_chat_from_ui(bid.clone(), cx);
                                    });
                                })
                            },
                            on_resume_bot: {
                                let w = weak.clone();
                                let bid = bot_id.clone();
                                Rc::new(move |_, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.set_bot_paused_from_ui(bid.clone(), false, cx);
                                    });
                                })
                            },
                            on_resolve_soul_drift: {
                                let w = weak.clone();
                                let bid = bot_id.clone();
                                Rc::new(move |res, _, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.resolve_bot_soul_drift_from_ui(bid.clone(), res, cx);
                                    });
                                })
                            },
                            on_select_bot: {
                                let w = weak.clone();
                                Rc::new(move |target_id, _, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.select_bot_space_bot(target_id, cx);
                                    });
                                })
                            },
                            on_open_details: {
                                let w = weak.clone();
                                Rc::new(move |_, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.bot_shell.space_inspector_hidden = false;
                                        this.bot_shell.space_inspector_tab =
                                            BotSpaceInspectorTab::Details;
                                        cx.notify();
                                    });
                                })
                            },
                            on_open_worker_session: {
                                let w = weak.clone();
                                Rc::new(move |session_id, _, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.exit_bot_mode(cx);
                                        if this.ui_state.workbench.active_tab != "agent" {
                                            this.ui_state.workbench.active_tab =
                                                "agent".to_string();
                                        }
                                        this.select_session(session_id, cx);
                                    });
                                })
                            },
                            on_accept_offer: {
                                let w = weak.clone();
                                let bid = bot_id.clone();
                                Rc::new(move |offer_key, grant_pid, _, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.accept_bot_offer_from_ui(
                                            bid.clone(),
                                            offer_key,
                                            grant_pid,
                                            cx,
                                        );
                                    });
                                })
                            },
                            on_dismiss_item: {
                                let w = weak.clone();
                                let bid = bot_id.clone();
                                Rc::new(move |item_id, _, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.dismiss_bot_item_from_ui(bid.clone(), item_id, cx);
                                    });
                                })
                            },
                            on_copy_text: {
                                let w = weak.clone();
                                Rc::new(move |text_to_copy, _, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            text_to_copy,
                                        ));
                                        this.bot_shell.copy_notice =
                                            Some(text("Copied.", "已复制。", "已複製。").to_string());
                                        cx.notify();
                                    });
                                })
                            },
                        };

                        let chat_stage = render_bot_space_direct_chat(
                            BotSpaceDirectChatProps {
                                title_bar_height: TITLE_BAR_HEIGHT,
                                status: &status,
                                all_statuses: &self.bot_shell.statuses,
                                timeline_items,
                                needs_you: &bot_needs_you,
                                offers: &offers,
                                composer_input,
                                is_pinned,
                                inspector_open,
                                is_sending: self.bot_shell.is_sending,
                                has_soul_drift: self
                                    .bot_shell
                                    .selected_memory
                                    .as_ref()
                                    .is_some_and(|m| m.bot_id == bot_id && m.soul_drift.is_some()),
                                error_notice: self.bot_shell.action_error.as_deref(),
                            },
                            chat_actions,
                            cx,
                        );

                        let inspector = if inspector_open {
                            let projects = self.projects_for_bot_ui();
                            let routine_title_input = self
                                .bot_shell
                                .routine_title_input
                                .as_ref()
                                .expect("routine_title_input initialized");
                            let routine_prompt_input = self
                                .bot_shell
                                .routine_prompt_input
                                .as_ref()
                                .expect("routine_prompt_input initialized");
                            let insp_actions = BotSpaceDirectInspectorActions {
                                on_select_tab: {
                                    let w = weak.clone();
                                    Rc::new(move |tab, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.space_inspector_tab = tab;
                                            if tab == BotSpaceInspectorTab::Computer {
                                                this.refresh_bot_workspace_files();
                                            }
                                            cx.notify();
                                        });
                                    })
                                },
                                on_close: {
                                    let w = weak.clone();
                                    Rc::new(move |_, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.space_inspector_hidden = true;
                                            cx.notify();
                                        });
                                    })
                                },
                                on_export_bundle: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.export_bot_bundle_from_ui(bid, cx);
                                        });
                                    })
                                },
                                on_open_worker_session: {
                                    let w = weak.clone();
                                    Rc::new(move |sid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.exit_bot_mode(cx);
                                            if this.ui_state.workbench.active_tab != "agent" {
                                                this.ui_state.workbench.active_tab =
                                                    "agent".to_string();
                                            }
                                            this.select_session(sid, cx);
                                        });
                                    })
                                },
                                on_toggle_routine_form: {
                                    let w = weak.clone();
                                    Rc::new(move |_, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.routine_form_open =
                                                !this.bot_shell.routine_form_open;
                                            cx.notify();
                                        });
                                    })
                                },
                                on_select_routine_preset: {
                                    let w = weak.clone();
                                    Rc::new(move |preset, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.routine_schedule_preset = preset;
                                            cx.notify();
                                        });
                                    })
                                },
                                on_create_routine: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, window, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.create_bot_routine_from_ui(bid, window, cx);
                                        });
                                    })
                                },
                                on_toggle_routine_paused: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, tid, paused, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.set_bot_routine_paused_from_ui(
                                                bid, tid, paused, cx,
                                            );
                                        });
                                    })
                                },
                                on_delete_routine: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, tid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.delete_bot_routine_from_ui(bid, tid, cx);
                                        });
                                    })
                                },
                                on_toggle_look_around: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, enabled, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.toggle_bot_look_around_from_ui(bid, enabled, cx);
                                        });
                                    })
                                },
                                on_select_profile_color: {
                                    let w = weak.clone();
                                    Rc::new(move |color, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            if let Some(d) = this.bot_shell.profile_draft.as_mut() {
                                                d.tile_color = color;
                                                cx.notify();
                                            }
                                        });
                                    })
                                },
                                on_select_profile_species: {
                                    let w = weak.clone();
                                    Rc::new(move |species, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            if let Some(d) = this.bot_shell.profile_draft.as_mut() {
                                                d.species = species;
                                                cx.notify();
                                            }
                                        });
                                    })
                                },
                                on_select_profile_style: {
                                    let w = weak.clone();
                                    Rc::new(move |style, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            if let Some(d) = this.bot_shell.profile_draft.as_mut() {
                                                d.reply_style = style;
                                                cx.notify();
                                            }
                                        });
                                    })
                                },
                                on_select_profile_autonomy: {
                                    let w = weak.clone();
                                    Rc::new(move |autonomy, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            if let Some(d) = this.bot_shell.profile_draft.as_mut() {
                                                d.autonomy_preset = autonomy;
                                                cx.notify();
                                            }
                                        });
                                    })
                                },
                                on_set_profile_delegate: {
                                    let w = weak.clone();
                                    Rc::new(move |delegate, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            if let Some(d) = this.bot_shell.profile_draft.as_mut() {
                                                d.delegate_code_work = delegate;
                                                cx.notify();
                                            }
                                        });
                                    })
                                },
                                on_save_profile: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.save_bot_profile_from_ui(bid, cx);
                                        });
                                    })
                                },
                                on_edit_soul_doc: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, window, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.open_bot_soul_doc(bid, window, cx);
                                        });
                                    })
                                },
                                on_toggle_pause: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, paused, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.set_bot_paused_from_ui(bid, paused, cx);
                                        });
                                    })
                                },
                                on_request_delete: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.delete_confirm_bot_id = Some(bid);
                                            cx.notify();
                                        });
                                    })
                                },
                                on_cancel_delete: {
                                    let w = weak.clone();
                                    Rc::new(move |_, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.delete_confirm_bot_id = None;
                                            cx.notify();
                                        });
                                    })
                                },
                                on_confirm_delete: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.delete_single_bot_from_ui(bid, cx);
                                        });
                                    })
                                },
                                on_open_global_memory: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, window, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.open_bot_global_memory_doc(bid, window, cx);
                                        });
                                    })
                                },
                                on_open_topic_memory: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, slug, title, window, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.open_bot_topic_memory_doc(
                                                bid, slug, title, window, cx,
                                            );
                                        });
                                    })
                                },
                                on_new_memory_note: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, window, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.open_bot_new_memory_note(bid, window, cx);
                                        });
                                    })
                                },
                                on_run_dream: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, apply, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.run_bot_dream_from_ui(bid, apply, cx);
                                        });
                                    })
                                },
                                on_refresh_workspace: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.refresh_bot_detail(bid, cx);
                                            this.refresh_bot_workspace_files();
                                            cx.notify();
                                        });
                                    })
                                },
                                on_select_workspace_file: {
                                    let w = weak.clone();
                                    Rc::new(move |rel, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.select_bot_workspace_file(rel, cx);
                                        });
                                    })
                                },
                                on_copy_home_path: {
                                    let w = weak.clone();
                                    Rc::new(move |path, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(path));
                                            this.bot_shell.copy_notice = Some(
                                                text("Copied path.", "已复制路径。", "已複製路徑。")
                                                    .to_string(),
                                            );
                                            cx.notify();
                                        });
                                    })
                                },
                                on_toggle_project_access: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, pid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.toggle_bot_project_access_from_ui(bid, pid, cx);
                                        });
                                    })
                                },
                            };
                            Some(render_bot_space_direct_inspector(
                                BotSpaceDirectInspectorProps {
                                    title_bar_height: TITLE_BAR_HEIGHT,
                                    status: &status,
                                    tab: self.bot_shell.space_inspector_tab,
                                    memory: self.bot_shell.selected_memory.as_ref(),
                                    dream_report: self.bot_shell.selected_dream_report.as_ref(),
                                    routines: &self.bot_shell.selected_routines,
                                    routine_form_open: self.bot_shell.routine_form_open,
                                    routine_title_input,
                                    routine_prompt_input,
                                    routine_schedule_preset: self.bot_shell.routine_schedule_preset,
                                    profile_draft: self.bot_shell.profile_draft.as_ref(),
                                    workspace_files: &self.bot_shell.workspace_files,
                                    workspace_preview: self.bot_shell.workspace_preview.as_ref(),
                                    projects: &projects,
                                    host_label: &host_label,
                                    host_offline: self.bot_host_is_offline(),
                                    export_notice: self.bot_shell.export_notice.as_deref(),
                                    copy_notice: self.bot_shell.copy_notice.as_deref(),
                                    delete_confirm_active: self
                                        .bot_shell
                                        .delete_confirm_bot_id
                                        .as_ref()
                                        == Some(&bot_id),
                                },
                                insp_actions,
                                cx,
                            ))
                        } else {
                            None
                        };

                        (chat_stage, inspector)
                    } else {
                        (self.render_bot_space_empty_stage(cx), None)
                    }
                }
                Some(BotSpaceTarget::Room(room_id)) => {
                    if let Some(room) = self
                        .bot_shell
                        .bot_rooms
                        .iter()
                        .find(|r| r.id == room_id)
                        .cloned()
                    {
                        let pin_key = format!("room:{room_id}");
                        let is_pinned = self.bot_shell.pinned_keys.contains(&pin_key);
                        let composer_input = self
                            .bot_shell
                            .room_composer_input
                            .as_ref()
                            .expect("room_composer_input initialized");

                        let room_chat_actions = BotSpaceRoomChatActions {
                            on_toggle_pin: {
                                let w = weak.clone();
                                let k = pin_key.clone();
                                Rc::new(move |_, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.toggle_bot_space_pin(k.clone(), cx);
                                    });
                                })
                            },
                            on_toggle_inspector: {
                                let w = weak.clone();
                                Rc::new(move |_, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.bot_shell.space_inspector_hidden =
                                            !this.bot_shell.space_inspector_hidden;
                                        cx.notify();
                                    });
                                })
                            },
                            on_send_message: {
                                let w = weak.clone();
                                let rid = room_id.clone();
                                Rc::new(move |msg, window, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.send_room_bot_space_message(
                                            rid.clone(),
                                            msg,
                                            window,
                                            cx,
                                        );
                                    });
                                })
                            },
                            on_insert_mention: {
                                let w = weak.clone();
                                Rc::new(move |mention, window, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        if let Some(input) =
                                            this.bot_shell.room_composer_input.clone()
                                        {
                                            let existing = input.read(cx).value().to_string();
                                            let next = if existing.is_empty()
                                                || existing.ends_with(' ')
                                                || existing.ends_with('\n')
                                            {
                                                format!("{existing}{mention} ")
                                            } else {
                                                format!("{existing} {mention} ")
                                            };
                                            input.update(cx, |s, cx| {
                                                s.set_value(next, window, cx);
                                            });
                                        }
                                    });
                                })
                            },
                            on_select_bot: {
                                let w = weak.clone();
                                Rc::new(move |bid, _, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        this.select_bot_space_bot(bid, cx);
                                    });
                                })
                            },
                            on_copy_text: {
                                let w = weak.clone();
                                Rc::new(move |text_to_copy, _, cx| {
                                    let _ = w.update(cx, |this, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            text_to_copy,
                                        ));
                                        this.bot_shell.copy_notice =
                                            Some(text("Copied.", "已复制。", "已複製。").to_string());
                                        cx.notify();
                                    });
                                })
                            },
                        };

                        let room_stage = render_bot_space_room_chat(
                            BotSpaceRoomChatProps {
                                title_bar_height: TITLE_BAR_HEIGHT,
                                room: &room,
                                messages: &self.bot_shell.selected_room_messages,
                                all_statuses: &self.bot_shell.statuses,
                                composer_input,
                                is_pinned,
                                inspector_open,
                                is_sending: self.bot_shell.is_sending,
                                error_notice: self.bot_shell.action_error.as_deref(),
                            },
                            room_chat_actions,
                            cx,
                        );

                        let inspector = if inspector_open {
                            let title_input = self
                                .bot_shell
                                .room_title_input
                                .as_ref()
                                .expect("room_title_input initialized");
                            let room_insp_actions = BotSpaceRoomInspectorActions {
                                on_select_tab: {
                                    let w = weak.clone();
                                    Rc::new(move |tab, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.space_room_tab = tab;
                                            cx.notify();
                                        });
                                    })
                                },
                                on_close: {
                                    let w = weak.clone();
                                    Rc::new(move |_, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.space_inspector_hidden = true;
                                            cx.notify();
                                        });
                                    })
                                },
                                on_save_title: {
                                    let w = weak.clone();
                                    Rc::new(move |rid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.save_bot_room_title_from_ui(rid, cx);
                                        });
                                    })
                                },
                                on_toggle_pin: {
                                    let w = weak.clone();
                                    Rc::new(move |rid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.toggle_bot_space_pin(format!("room:{rid}"), cx);
                                        });
                                    })
                                },
                                on_set_lead_bot: {
                                    let w = weak.clone();
                                    Rc::new(move |rid, bid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.set_bot_room_lead_from_ui(rid, bid, cx);
                                        });
                                    })
                                },
                                on_add_member: {
                                    let w = weak.clone();
                                    Rc::new(move |rid, bid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.add_bot_room_member_from_ui(rid, bid, cx);
                                        });
                                    })
                                },
                                on_remove_member: {
                                    let w = weak.clone();
                                    Rc::new(move |rid, bid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.remove_bot_room_member_from_ui(rid, bid, cx);
                                        });
                                    })
                                },
                                on_open_bot_library: {
                                    let w = weak.clone();
                                    Rc::new(move |bid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.space_inspector_hidden = false;
                                            this.bot_shell.space_inspector_tab =
                                                BotSpaceInspectorTab::Library;
                                            this.select_bot_space_bot(bid, cx);
                                        });
                                    })
                                },
                                on_request_delete: {
                                    let w = weak.clone();
                                    Rc::new(move |rid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.delete_confirm_room_id = Some(rid);
                                            cx.notify();
                                        });
                                    })
                                },
                                on_cancel_delete: {
                                    let w = weak.clone();
                                    Rc::new(move |_, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.bot_shell.delete_confirm_room_id = None;
                                            cx.notify();
                                        });
                                    })
                                },
                                on_confirm_delete: {
                                    let w = weak.clone();
                                    Rc::new(move |rid, _, cx| {
                                        let _ = w.update(cx, |this, cx| {
                                            this.delete_bot_room_from_ui(rid, cx);
                                        });
                                    })
                                },
                            };
                            Some(render_bot_space_room_inspector(
                                BotSpaceRoomInspectorProps {
                                    title_bar_height: TITLE_BAR_HEIGHT,
                                    room: &room,
                                    all_statuses: &self.bot_shell.statuses,
                                    tab: self.bot_shell.space_room_tab,
                                    title_input,
                                    is_pinned,
                                    delete_confirm_active: self
                                        .bot_shell
                                        .delete_confirm_room_id
                                        .as_deref()
                                        == Some(room_id.as_str()),
                                },
                                room_insp_actions,
                                cx,
                            ))
                        } else {
                            None
                        };

                        (room_stage, inspector)
                    } else {
                        (self.render_bot_space_empty_stage(cx), None)
                    }
                }
                None => (self.render_bot_space_empty_stage(cx), None),
            }
        };

        let (center_stage, inspector_opt) = center_and_inspector;
        let idle_overlay = self.render_bot_idle_review_overlay(cx);

        div()
            .id("bot-space-shell")
            .relative()
            .flex()
            .flex_row()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(cx.theme().background)
            .child(sidebar)
            .child(center_stage)
            .when_some(inspector_opt, |this, panel| this.child(panel))
            .when_some(idle_overlay, |this, overlay| this.child(overlay))
            .into_any_element()
    }

    fn render_bot_space_empty_stage(&self, cx: &mut Context<Self>) -> AnyElement {
        let fg = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;
        let primary = cx.theme().primary;

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(TITLE_BAR_HEIGHT))
            .items_center()
            .justify_center()
            .gap_3()
            .px_6()
            .child(
                h_flex()
                    .size(px(56.0))
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(primary.opacity(0.12))
                    .child(Icon::new(IconName::Bot).size(px(28.0)).text_color(primary)),
            )
            .child(
                div()
                    .text_lg()
                    .font_semibold()
                    .text_color(fg)
                    .child(text(
                        "Welcome to Vibex Bots",
                        "欢迎来到 Vibex Bots",
                        "歡迎來到 Vibex Bots",
                    )),
            )
            .child(
                div()
                    .max_w(px(380.0))
                    .text_center()
                    .text_sm()
                    .text_color(muted)
                    .child(text(
                        "Create your first persistent Bot to chat, schedule routines, collaborate in multi-Bot groups, and delegate coding tasks.",
                        "创建你的第一个常驻 Bot，随时对话、安排例行任务、组建多 Bot 协作群组，并派发编码工作。",
                        "建立你的第一個常駐 Bot，隨時對話、安排例行任務、組建多 Bot 協作群組，並派發編碼工作。",
                    )),
            )
            .child(
                Button::new("bot-space-empty-create")
                    .primary()
                    .small()
                    .icon(IconName::Plus)
                    .label(text("Create Bot", "创建 Bot", "建立 Bot"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_bot_create_dialog(window, cx);
                    })),
            )
            .into_any_element()
    }
}

fn parse_btw_question(trimmed: &str) -> Option<&str> {
    let rest = trimmed
        .strip_prefix("/btw")
        .or_else(|| trimmed.strip_prefix("/BTW"))?;
    let first = rest.chars().next()?;
    if !first.is_whitespace() {
        return None;
    }
    let question = rest.trim();
    if question.is_empty() {
        None
    } else {
        Some(question)
    }
}

fn default_bundle_export_path(file_name: &str) -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        let downloads = PathBuf::from(&home).join("Downloads");
        if downloads.is_dir() {
            return downloads.join(file_name);
        }
        return PathBuf::from(home).join("tmp").join(file_name);
    }
    PathBuf::from(file_name)
}
