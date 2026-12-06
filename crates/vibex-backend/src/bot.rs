//! Platform-neutral Bot backend trait consumed by desktop, mobile, and TUI
//! clients.

use vibex_core::{
    AgentSession, BotEvent, BotId, BotInboxMark, BotInboxMarkState, BotItem, BotItemId,
    BotMemoryJournalEntry, BotMemorySnapshot, BotNeedsYouEntry, BotRecord, BotSessionLink,
    BotSoulDriftResolution, BotStatusSnapshot, BotWait, BotWaitId, CreateBotRequest,
    ForgetBotMemoryRequest, HandOverWorkspaceRequest, HandOverWorkspaceResult, ProjectId,
    SaveBotMemoryRequest, SendBotMessageRequest, TimelineItem, UpdateBotRequest,
};

use crate::{BackendBound, BackendFuture, BackendResult};

/// Live Bot event stream subscription (expression changes, Needs You updates,
/// First Look check updates, and Bot CRUD).
pub trait BotEventSubscription: BackendBound {
    fn next(&mut self) -> BackendFuture<'_, Option<BotEvent>>;
}

pub trait BotBackend: BackendBound {
    fn subscribe_bot_events(&self) -> BackendResult<Box<dyn BotEventSubscription>>;

    fn list_bots(&self, include_archived: bool) -> BackendFuture<'_, Vec<BotRecord>>;

    fn get_bot(&self, bot_id: BotId) -> BackendFuture<'_, BotRecord>;

    fn create_bot(&self, request: CreateBotRequest) -> BackendFuture<'_, BotRecord>;

    fn update_bot(&self, bot_id: BotId, request: UpdateBotRequest) -> BackendFuture<'_, BotRecord>;

    fn delete_bot(&self, bot_id: BotId) -> BackendFuture<'_, bool>;

    fn pause_bot(&self, bot_id: BotId) -> BackendFuture<'_, BotRecord>;

    fn resume_bot(&self, bot_id: BotId) -> BackendFuture<'_, BotRecord>;

    fn pause_all_bots(&self) -> BackendFuture<'_, usize>;

    fn start_fresh_home_chat(&self, bot_id: BotId) -> BackendFuture<'_, AgentSession>;

    fn create_bot_thread(
        &self,
        bot_id: BotId,
        title: Option<String>,
    ) -> BackendFuture<'_, AgentSession>;

    fn list_bot_sessions(&self, bot_id: BotId) -> BackendFuture<'_, Vec<BotSessionLink>>;

    fn send_bot_message(
        &self,
        request: SendBotMessageRequest,
    ) -> BackendFuture<'_, Vec<TimelineItem>>;

    fn get_bot_status(&self, bot_id: BotId) -> BackendFuture<'_, BotStatusSnapshot>;

    fn list_bot_statuses(&self) -> BackendFuture<'_, Vec<BotStatusSnapshot>>;

    fn list_needs_you(&self, bot_id: Option<BotId>) -> BackendFuture<'_, Vec<BotNeedsYouEntry>>;

    fn mark_inbox_state(
        &self,
        bot_id: BotId,
        item_key: String,
        state: BotInboxMarkState,
    ) -> BackendFuture<'_, BotInboxMark>;

    fn memory_snapshot(&self, bot_id: BotId) -> BackendFuture<'_, BotMemorySnapshot>;

    fn save_memory(
        &self,
        request: SaveBotMemoryRequest,
    ) -> BackendFuture<'_, BotMemoryJournalEntry>;

    fn forget_memory(
        &self,
        request: ForgetBotMemoryRequest,
    ) -> BackendFuture<'_, Option<BotMemoryJournalEntry>>;

    fn undo_memory(
        &self,
        bot_id: BotId,
        entry_id: String,
    ) -> BackendFuture<'_, BotMemoryJournalEntry>;

    fn resolve_soul_drift(
        &self,
        bot_id: BotId,
        resolution: BotSoulDriftResolution,
    ) -> BackendFuture<'_, BotRecord>;

    fn list_items(&self, bot_id: BotId, include_closed: bool) -> BackendFuture<'_, Vec<BotItem>>;

    fn snooze_item(&self, item_id: BotItemId, until_ms: i64) -> BackendFuture<'_, BotItem>;

    fn dismiss_item(&self, item_id: BotItemId) -> BackendFuture<'_, BotItem>;

    fn accept_offer(
        &self,
        bot_id: BotId,
        offer_key: String,
        grant_project_id: Option<ProjectId>,
    ) -> BackendFuture<'_, BotRecord>;

    fn list_waits(&self, bot_id: BotId) -> BackendFuture<'_, Vec<BotWait>>;

    fn cancel_wait(&self, wait_id: BotWaitId) -> BackendFuture<'_, bool>;

    fn hand_over_workspace(
        &self,
        request: HandOverWorkspaceRequest,
    ) -> BackendFuture<'_, HandOverWorkspaceResult>;
}
