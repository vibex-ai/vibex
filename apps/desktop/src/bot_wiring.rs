//! Desktop shell state and controller wiring for Vibex Bots.
//!
//! Included as a private submodule of `crate::app` so `VibexWorkbench` stays
//! concise and conflict-free while owning full Bot lifecycle, sidebar
//! projection, chat header, `/btw` ephemeral overlay, idempotent offer cards,
//! 3-tab right inspector (`Today`, filterable `Items` + detail drawer,
//! `Up next`, overnight `Tidy-up` undo, bundle export), and New Bot modal.

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use base64::Engine as _;
use gpui::{AnyElement, Context, Task, Window};
use vibex_bot::BotOfferSpec;
use vibex_core::{
    BotBtwForkRequest, BotBtwRequest, BotBtwResponse, BotDreamReport, BotId, BotItem,
    BotItemFilter, BotItemId, BotItemStatus, BotMemorySnapshot, BotNeedsYouEntry, BotOfferCard,
    BotRecord, BotRoomRecord, BotSoulDriftResolution, BotStatusSnapshot, BotSuggestionStatus,
    BotTodayDigest, BotUpNextSuggestion, BotWait, BotWaitId, CreateBotRoomRequest, HandOverTarget,
    HandOverWorkspaceRequest, ProjectId, ProjectRecord, SendBotMessageRequest, UpdateBotRequest,
    VibexSessionId, WorkspaceId,
};
use vibex_desktop_model::{BotSidebarProjection, should_hide_bot_worktree};

use crate::bot_chat::{BotChatActions, BotChatExtras, render_bot_chat_chrome};
use crate::bot_create_dialog::{BotCreateDialogActions, BotCreateDraft, render_bot_create_dialog};
use crate::bot_right_panel::{
    BotInspectorActions, BotInspectorExtras, BotInspectorTab, render_bot_right_panel,
};
use crate::bot_sidebar::{BotSidebarActions, render_bot_sidebar_section};
use crate::bot_today::current_local_snooze_presets;
use crate::locale::{text, text_filled};

use super::{VibexWorkbench, unix_timestamp_ms};

/// All Bot-layer UI state owned by [`VibexWorkbench`].
#[derive(Default)]
pub(super) struct BotShellState {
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
    pub today_collapsed: bool,
    pub items_filter: BotItemFilter,
    pub show_stale_items: bool,
    pub selected_item_detail_id: Option<BotItemId>,
    pub selected_suggestions: Vec<BotUpNextSuggestion>,
    pub active_btw: Option<BotBtwResponse>,
    pub export_notice: Option<String>,
    pub sidebar_collapsed: bool,
    pub inspector_open: bool,
    pub inspector_tab: BotInspectorTab,
    pub create_draft: Option<BotCreateDraft>,
    pub bot_owned_workspace_ids: HashSet<WorkspaceId>,
    pub bot_home_workspace_ids: HashSet<WorkspaceId>,
    pub sync_task: Option<Task<()>>,
    pub events_task: Option<Task<()>>,
    pub detail_task: Option<Task<()>>,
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
        self.sync_selected_bot_from_active_session(cx);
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
        self.bot_shell
            .bots
            .iter()
            .find(|bot| bot.home_session_id.as_ref() == Some(session_id))
    }

    fn active_bot_status(&self) -> Option<&BotStatusSnapshot> {
        let active_session_id = self.view_session_id.as_ref()?;
        let bot = self.bot_for_session(active_session_id)?;
        self.bot_shell
            .statuses
            .iter()
            .find(|status| status.bot.id == bot.id)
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
            if let Some(bot_id) = matched {
                self.refresh_bot_detail(bot_id, cx);
            } else {
                self.bot_shell.selected_memory = None;
                self.bot_shell.selected_items.clear();
                self.bot_shell.selected_waits.clear();
                self.bot_shell.selected_today = None;
                self.bot_shell.selected_suggestions.clear();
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
                .list_suggestions(bot_id)
                .await
                .unwrap_or_default();
            (memory, items, waits, today, suggestions)
        });
        self.bot_shell.detail_task = Some(cx.spawn(async move |this, cx| {
            let Ok((memory, items, waits, today, suggestions)) = runner.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.bot_shell.selected_bot_id.as_ref() == Some(&requested_id) {
                    this.bot_shell.selected_memory = memory;
                    this.bot_shell.selected_items = items;
                    this.bot_shell.selected_waits = waits;
                    this.bot_shell.selected_today = today;
                    this.bot_shell.selected_suggestions = suggestions;
                    cx.notify();
                }
            });
        }));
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
            self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
                let result = runner.await;
                let _ = this.update(cx, |this, cx| match result {
                    Ok(Ok(response)) => {
                        this.bot_shell.active_btw = Some(response);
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
            return true;
        }

        let request = SendBotMessageRequest {
            bot_id: bot_id.clone(),
            session_id: Some(session_id.clone()),
            text: text.to_string(),
            attachments: Vec::new(),
            sender_label: Some("Owner (Desktop)".to_string()),
            desired_runtime: None,
        };
        let runner =
            gpui_tokio::Tokio::spawn(
                cx,
                async move { backend.bot().send_bot_message(request).await },
            );
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(_)) => {
                    this.refresh_bots_snapshot(cx);
                    this.refresh_bot_detail(bot_id, cx);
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
        true
    }

    /// Opens the collapsible `Bots` section rendered above `Projects`.
    pub(super) fn render_bot_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let projection = BotSidebarProjection::build(
            &self.bot_shell.bots,
            &self.bot_shell.statuses,
            self.bot_shell.selected_bot_id.as_ref(),
        );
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
        let w_needs_you = weak;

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
                        this.bot_shell.inspector_open = true;
                        this.bot_shell.inspector_tab = BotInspectorTab::Activity;
                        cx.notify();
                    }
                });
            }),
        };

        render_bot_sidebar_section(&projection, collapsed, hide_worktrees, actions, cx)
    }

    /// Renders the Bot chat header, `First Look` checklist, active worker
    /// strip, `Needs you` cards (with smart Snooze presets), idempotent inline
    /// offer cards, and ephemeral `/btw` floating overlay.
    pub(super) fn render_active_bot_chat_chrome(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let status = self.active_bot_status()?.clone();
        let inspector_open = self.bot_shell.inspector_open;
        let snooze_presets = current_local_snooze_presets(unix_timestamp_ms());
        let offers = self.build_inline_offer_cards(&status.bot);

        let weak = cx.weak_entity();
        let w_fresh = weak.clone();
        let w_pause = weak.clone();
        let w_insp = weak.clone();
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
                    this.bot_shell.inspector_open = !this.bot_shell.inspector_open;
                    if this.bot_shell.inspector_open
                        && let Some(bot_id) = this.bot_shell.selected_bot_id.clone()
                    {
                        this.refresh_bot_detail(bot_id, cx);
                    }
                    cx.notify();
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
                        let _ = this.try_dispatch_bot_composer_message(&session_id, &text, cx);
                    }
                });
            }),
        };

        let extras = BotChatExtras {
            snooze_presets: &snooze_presets,
            offers: &offers,
            active_btw: self.bot_shell.active_btw.as_ref(),
            suggested_reply: None,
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

    /// Renders the 3-tab Bot Inspector in the right rail when a Bot session is
    /// open and the inspector toggle is enabled.
    pub(super) fn render_active_bot_right_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.bot_shell.inspector_open {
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
                    this.bot_shell.inspector_tab = tab;
                    if let Some(bot_id) = this.bot_shell.selected_bot_id.clone() {
                        this.refresh_bot_detail(bot_id, cx);
                    }
                    cx.notify();
                });
            }),
            on_close_inspector: Rc::new(move |_, cx| {
                let _ = w_close.update(cx, |this, cx| {
                    this.bot_shell.inspector_open = false;
                    cx.notify();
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

    /// Renders the modal New Bot dialog overlay when open.
    pub(super) fn render_bot_create_dialog_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let draft = self.bot_shell.create_draft.as_ref()?;
        let mut projects: Vec<ProjectRecord> = Vec::new();
        for (project, _) in &self.workspaces {
            if !projects.iter().any(|p| p.id == project.id) {
                projects.push(project.clone());
            }
        }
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

        Some(render_bot_create_dialog(draft, &projects, actions, cx))
    }

    pub(super) fn open_bot_create_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let default_project_id: Option<ProjectId> = self
            .workspaces
            .first()
            .map(|(project, _)| project.id.clone());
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
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let result = runner.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(bot)) => {
                    this.bot_shell.create_draft = None;
                    this.bot_shell.selected_bot_id = Some(bot.id.clone());
                    this.bot_shell.inspector_open = true;
                    this.refresh_bots_snapshot(cx);
                    this.load_agent_overview(cx);
                    if let Some(session_id) = bot.home_session_id.clone() {
                        this.select_session(session_id, cx);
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

    fn select_bot_by_id(&mut self, bot_id: BotId, cx: &mut Context<Self>) {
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
        let runner =
            gpui_tokio::Tokio::spawn(cx, async move { backend.bot().pause_all_bots().await });
        self.bot_shell.action_task = Some(cx.spawn(async move |this, cx| {
            let _ = runner.await;
            let _ = this.update(cx, |this, cx| this.refresh_bots_snapshot(cx));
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
