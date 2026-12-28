use super::*;

/// How many whole conversational turn boundaries `page` already covers when its
/// leading end sits on a turn boundary.
pub(in crate::app) fn timeline_page_turn_boundaries(page: &vibex_core::TimelinePage) -> usize {
    if !page.starts_at_turn_start {
        return 0;
    }
    page.items
        .iter()
        .filter(|item| item.kind == vibex_core::TimelineItemKind::UserMessage)
        .count()
        .max(1)
}

/// Reaches a replaced window back to the oldest sequence a reader still holds.
///
/// A replacement reads the newest page, which is not where a reader who has
/// scrolled up is: their rows sit in pages below it, and the preserved anchor
/// can only be restored onto a row the new window holds. Dropping the anchored
/// turn therefore does not merely lose the pixel offset — it leaves an offset
/// from a longer window behind, and the list clamps that to the newest row,
/// which reads as the scroll being undone.
///
/// The read walks down one page at a time and stops at whichever comes first: a
/// page that reaches `cover_sequence`, the end of the history, or the item
/// budget in [`AGENT_TIMELINE_ANCHOR_RECOVERY_MAX_ITEMS`].
///
/// Best effort by design: a page that fails, or that answers a cursor it does
/// not understand, leaves the window exactly as it arrived. Losing the reader's
/// place is the bug this prevents; losing the refetch that repairs the stream
/// as well would be worse.
pub(in crate::app) async fn extend_timeline_window_back_to<F, Fut>(
    mut page: vibex_core::TimelinePage,
    cover_sequence: Option<i64>,
    mut fetch_before: F,
) -> vibex_core::TimelinePage
where
    F: FnMut(i64) -> Fut,
    Fut: std::future::Future<Output = vibex_core::VibexResult<vibex_core::TimelinePage>>,
{
    let Some(cover_sequence) = cover_sequence else {
        return page;
    };
    let initial_items = page.items.len();
    while let Some(start_sequence) = page.start_sequence {
        let added_items = page.items.len().saturating_sub(initial_items);
        if start_sequence <= cover_sequence
            || !page.has_older
            || added_items >= AGENT_TIMELINE_ANCHOR_RECOVERY_MAX_ITEMS
        {
            break;
        }
        let older = match fetch_before(start_sequence).await {
            Ok(older) => older,
            Err(_) => {
                // A page read can fail transiently — a saturated machine, a
                // busy store — and giving up on the first hiccup abandons the
                // turn the reader is reading, which is the jump this walk
                // exists to prevent. One retry stays within the best-effort
                // contract: a read that fails twice leaves the window exactly
                // as it arrived.
                match fetch_before(start_sequence).await {
                    Ok(older) => older,
                    Err(_) => break,
                }
            }
        };
        if !prepend_older_timeline_page(&mut page, older) {
            break;
        }
    }
    page
}

/// Puts a page below the window it was read for.
///
/// Returns whether the page really sat there: a page that belongs to another
/// session, that is empty, or that runs into the rows already held describes
/// some other cursor, and prepending it would duplicate or reorder the window
/// instead of extending it.
pub(in crate::app) fn prepend_older_timeline_page(
    page: &mut vibex_core::TimelinePage,
    older: vibex_core::TimelinePage,
) -> bool {
    let Some(newer_start) = page.start_sequence else {
        return false;
    };
    if older.session_id != page.session_id
        || older.items.is_empty()
        || older.omitted.as_ref().is_some_and(|gap| !gap.is_empty())
        || older.items.iter().any(|item| item.sequence >= newer_start)
    {
        return false;
    }
    let mut items = older.items;
    items.append(&mut page.items);
    page.start_sequence = items.first().map(|item| item.sequence);
    page.items = items;
    // The page now opens where the older one did, so its leading end is what
    // describes the merged window. `omitted` stays with the newest page: a hole
    // it reported is in the middle of the span this read did not fill.
    page.has_older = older.has_older;
    page.starts_at_turn_start = older.starts_at_turn_start;
    page.leading_turn_start = older.leading_turn_start;
    true
}

/// Everything above `after_sequence`, for a refreshed cached window.
///
/// A restored view already holds a contiguous prefix, so only the tail above
/// it is missing. That tail can span several pages after a session streamed
/// while the reader was elsewhere, so this one loops.
pub(in crate::app) fn timeline_tail_first_item_matches(
    first: Option<&vibex_core::TimelineItem>,
    verify_first: Option<&(i64, vibex_core::TimelineItemId)>,
) -> bool {
    let Some((expected_sequence, expected_id)) = verify_first else {
        return true;
    };
    first.is_some_and(|item| item.sequence == *expected_sequence && item.id == *expected_id)
}

pub(in crate::app) async fn fetch_timeline_tail(
    runtime: Arc<DesktopRuntime>,
    session_id: VibexSessionId,
    after_sequence: i64,
    max_items: usize,
    verify_first: Option<(i64, vibex_core::TimelineItemId)>,
) -> vibex_core::VibexResult<Option<Vec<vibex_core::TimelineItem>>> {
    let mut items = Vec::new();
    let mut cursor = after_sequence.max(0);
    let mut first_page = true;
    loop {
        let page = runtime
            .agent()
            .fetch_timeline(FetchTimelineRequest {
                session_id: session_id.clone(),
                after_sequence: Some(cursor),
                before_sequence: None,
                limit: AGENT_TIMELINE_FETCH_PAGE_LIMIT,
                max_turns: None,
                max_bytes: None,
            })
            .await?;
        if page.session_id != session_id
            || page
                .items
                .iter()
                .any(|item| item.session_id != session_id || item.sequence <= cursor)
        {
            return Err(vibex_core::VibexError::storage(
                "timeline_tail_page_invalid",
                "the Agent timeline tail page is not above the cursor",
            ));
        }
        items.extend(page.items);
        if first_page {
            first_page = false;
            if !timeline_tail_first_item_matches(items.first(), verify_first.as_ref()) {
                return Ok(None);
            }
        }
        if items.len() > max_items {
            // The prefix is too far behind to patch; the caller re-opens the
            // newest window instead of walking history nobody is reading.
            return Ok(None);
        }
        if !page.has_newer {
            return Ok(Some(items));
        }
        let Some(next) = page.end_sequence.filter(|next| *next > cursor) else {
            return Err(vibex_core::VibexError::storage(
                "timeline_tail_stalled",
                "the Agent timeline tail cursor did not advance",
            ));
        };
        cursor = next;
    }
}

/// Authority-agnostic twin of [`fetch_timeline_tail`].
pub(in crate::app) async fn fetch_timeline_tail_via_backend(
    backend: BackendFacade,
    session_id: VibexSessionId,
    after_sequence: i64,
    max_items: usize,
    verify_first: Option<(i64, vibex_core::TimelineItemId)>,
) -> vibex_core::VibexResult<Option<Vec<vibex_core::TimelineItem>>> {
    let mut items = Vec::new();
    let mut cursor = after_sequence.max(0);
    let mut first_page = true;
    loop {
        let page = backend
            .agent()
            .fetch_timeline(FetchTimelineRequest {
                session_id: session_id.clone(),
                after_sequence: Some(cursor),
                before_sequence: None,
                limit: AGENT_TIMELINE_FETCH_PAGE_LIMIT,
                max_turns: None,
                max_bytes: None,
            })
            .await
            .map_err(remote_error_into_vibex)?;
        if page.session_id != session_id
            || page
                .items
                .iter()
                .any(|item| item.session_id != session_id || item.sequence <= cursor)
        {
            return Err(vibex_core::VibexError::storage(
                "timeline_tail_page_invalid",
                "the Agent timeline tail page is not above the cursor",
            ));
        }
        items.extend(page.items);
        if first_page {
            first_page = false;
            if !timeline_tail_first_item_matches(items.first(), verify_first.as_ref()) {
                return Ok(None);
            }
        }
        if items.len() > max_items {
            return Ok(None);
        }
        if !page.has_newer {
            return Ok(Some(items));
        }
        let Some(next) = page.end_sequence.filter(|next| *next > cursor) else {
            return Err(vibex_core::VibexError::storage(
                "timeline_tail_stalled",
                "the Agent timeline tail cursor did not advance",
            ));
        };
        cursor = next;
    }
}

/// One page of history below `before_sequence`.
///
/// `contiguous` asks for a page that cannot skip stored rows. A page read to
/// extend a replacement window has to be that one: it is prepended to rows the
/// view is going to install, and a banded page's hole would make the merged
/// window a projection of nothing. The ordinary older-history read keeps its
/// turn window, which is what keeps each page opening on a turn boundary.
pub(in crate::app) async fn fetch_timeline_page_before(
    runtime: Arc<DesktopRuntime>,
    session_id: VibexSessionId,
    before_sequence: i64,
    contiguous: bool,
) -> vibex_core::VibexResult<vibex_core::TimelinePage> {
    fetch_timeline_page_before_window(
        runtime,
        session_id,
        before_sequence,
        contiguous,
        AGENT_TIMELINE_TURN_WINDOW,
    )
    .await
}

/// One page of history below `before_sequence`, over `turns` conversational
/// turns.
///
/// The turn count is what a reader gesture may spend: a scroll extends the
/// window by a screenful, while a rail jump reaches over as much history as it
/// has to in one answer.
pub(in crate::app) async fn fetch_timeline_page_before_window(
    runtime: Arc<DesktopRuntime>,
    session_id: VibexSessionId,
    before_sequence: i64,
    contiguous: bool,
    turns: u32,
) -> vibex_core::VibexResult<vibex_core::TimelinePage> {
    runtime
        .agent()
        .fetch_timeline(FetchTimelineRequest {
            session_id,
            after_sequence: None,
            before_sequence: Some(before_sequence),
            limit: AGENT_TIMELINE_FETCH_PAGE_LIMIT,
            max_turns: (!contiguous).then_some(turns.max(1)),
            max_bytes: Some(AGENT_TIMELINE_WINDOW_BYTES),
        })
        .await
}

/// Authority-agnostic twin of [`fetch_timeline_page_before`].
pub(in crate::app) async fn fetch_timeline_page_before_via_backend(
    backend: BackendFacade,
    session_id: VibexSessionId,
    before_sequence: i64,
    contiguous: bool,
) -> vibex_core::VibexResult<vibex_core::TimelinePage> {
    fetch_timeline_page_before_via_backend_window(
        backend,
        session_id,
        before_sequence,
        contiguous,
        AGENT_TIMELINE_TURN_WINDOW,
    )
    .await
}

/// Authority-agnostic twin of [`fetch_timeline_page_before_window`].
pub(in crate::app) async fn fetch_timeline_page_before_via_backend_window(
    backend: BackendFacade,
    session_id: VibexSessionId,
    before_sequence: i64,
    contiguous: bool,
    turns: u32,
) -> vibex_core::VibexResult<vibex_core::TimelinePage> {
    backend
        .agent()
        .fetch_timeline(FetchTimelineRequest {
            session_id,
            after_sequence: None,
            before_sequence: Some(before_sequence),
            limit: AGENT_TIMELINE_FETCH_PAGE_LIMIT,
            max_turns: (!contiguous).then_some(turns.max(1)),
            max_bytes: Some(AGENT_TIMELINE_WINDOW_BYTES),
        })
        .await
        .map_err(remote_error_into_vibex)
}

/// How a session load may answer, and what it may resume from.
#[derive(Default)]
pub(in crate::app) struct TimelineWindowRead {
    /// The prefix the view already holds, when the read may patch it.
    pub(in crate::app) resume: Option<TimelineResume>,
    /// Ask for a window that cannot skip stored rows.
    ///
    /// The banded window is what makes a running session open onto its history,
    /// but it can leave the live turn's middle out and says so through
    /// `omitted`. The recovery path after such a page is refused sets this:
    /// asking again with the ordinary window cannot produce another one.
    pub(in crate::app) contiguous: bool,
    /// The oldest sequence the replacement window must still hold.
    ///
    /// Only a reader who is not following the bottom has one: it is the turn
    /// their preserved anchor names, so a window that reaches this sequence can
    /// put them back exactly where they were. `None` reads the newest window
    /// alone, which is every load that has nobody's place to keep.
    pub(in crate::app) cover_sequence: Option<i64>,
    /// This read is itself the one recovery re-read for a refused window that
    /// dropped the reader's anchor. Its answer installs regardless, so a place
    /// that cannot be kept costs a single extra read, never a loop.
    pub(in crate::app) anchor_recovery_spent: bool,
}

impl TimelineWindowRead {
    /// A read that patches `resume`, or falls back to the newest window.
    pub(in crate::app) fn resuming(resume: Option<TimelineResume>) -> Self {
        Self {
            resume,
            contiguous: false,
            cover_sequence: None,
            anchor_recovery_spent: false,
        }
    }

    /// A read that must not skip stored rows.
    pub(in crate::app) fn contiguous() -> Self {
        Self {
            resume: None,
            contiguous: true,
            cover_sequence: None,
            anchor_recovery_spent: false,
        }
    }

    /// Attaches a verified tail-resume plan while keeping the fallback mode
    /// (e.g. contiguous recovery) intact if the tail check rejects the prefix.
    pub(in crate::app) fn with_resume(mut self, resume: Option<TimelineResume>) -> Self {
        self.resume = resume;
        self
    }

    /// Asks a replacement to keep the turn the reader's anchor names.
    ///
    /// The window then reaches back far enough for [`Self::cover_sequence`] to
    /// be installed, which is what lets the anchor resolve against it instead of
    /// naming a turn the view no longer has.
    pub(in crate::app) fn covering(mut self, cover_sequence: Option<i64>) -> Self {
        self.cover_sequence = cover_sequence;
        self
    }

    /// Marks this read as the one recovery re-read a refused anchor-dropping
    /// window asked for. Its answer installs regardless of the anchor.
    pub(in crate::app) fn anchor_recovery_spent(mut self) -> Self {
        self.anchor_recovery_spent = true;
        self
    }
}

/// What a session load resumes from, when it is not a cold window.
pub(in crate::app) struct TimelineResume {
    /// The contiguous projection the view already holds.
    pub(in crate::app) prefix: Vec<vibex_core::TimelineItem>,
    pub(in crate::app) after_sequence: i64,
    /// Whether history exists below the prefix. A resumed load is above it, so
    /// the refreshed tail must not overwrite what the prefix knew.
    pub(in crate::app) timeline_has_older: bool,
    /// When resuming a parked/lagged view from its last turn boundary, the
    /// first row returned above `after_sequence` must still be that same turn's
    /// user message. A mismatch proves the session was rewound or edited at or
    /// before that turn, so the load falls back to a full authoritative window.
    pub(in crate::app) verify_first: Option<(i64, vibex_core::TimelineItemId)>,
    /// Upper bound on how many tail items this resume may fetch before falling
    /// back to a fresh window read.
    pub(in crate::app) max_items: usize,
}

pub(in crate::app) fn timeline_item_is_in_progress(item: &vibex_core::TimelineItem) -> bool {
    match &item.payload {
        TimelinePayload::ToolCall(tool) => matches!(
            tool.status,
            vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
        ),
        TimelinePayload::Command(command) => command.status == vibex_core::CommandStatus::Started,
        TimelinePayload::WebSearch(search) => matches!(
            search.status,
            vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
        ),
        TimelinePayload::Collaboration(collaboration) => matches!(
            collaboration.status,
            vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
        ),
        TimelinePayload::ImageGeneration(image) => matches!(
            image.status,
            vibex_core::ToolCallStatus::Started | vibex_core::ToolCallStatus::Progress
        ),
        TimelinePayload::PermissionRequest(request) => {
            request.status == vibex_core::PermissionRequestStatus::Pending
        }
        TimelinePayload::ElicitationRequest(request) => {
            request.status == vibex_core::ElicitationRequestStatus::Pending
        }
        TimelinePayload::UiSurface(surface) => {
            surface.status == vibex_core::UiSurfaceStatus::Waiting
        }
        _ => false,
    }
}

/// Earliest still-active item inside the trailing unfinished turn(s).
///
/// Once a turn ends with a final answer or error, provider correlation upserts
/// only touch rows after the next turn's user message, so an orphaned
/// `Started`/`Progress` item left behind in an earlier settled turn cannot
/// mutate anymore and must not pull the resume boundary back past settled
/// history.
pub(in crate::app) fn timeline_earliest_active_sequence(
    items: &[vibex_core::TimelineItem],
) -> Option<i64> {
    let mut earliest = None;
    for item in items.iter().rev() {
        if matches!(
            &item.payload,
            TimelinePayload::AgentMessage(message) if message.is_final
        ) || matches!(&item.payload, TimelinePayload::Error(_))
        {
            break;
        }
        if timeline_item_is_in_progress(item) {
            earliest = Some(item.sequence);
        }
    }
    earliest
}

pub(in crate::app) fn combine_timeline_cover_sequence(
    anchor_sequence: Option<i64>,
    loaded_sequence: Option<i64>,
) -> Option<i64> {
    match (anchor_sequence, loaded_sequence) {
        (Some(anchor), Some(loaded)) => Some(anchor.min(loaded)),
        (anchor, loaded) => anchor.or(loaded),
    }
}

pub(in crate::app) async fn fetch_child_agent_session_snapshot_via_backend(
    backend: BackendFacade,
    session_id: VibexSessionId,
) -> vibex_core::VibexResult<(AgentSession, Vec<vibex_core::TimelineItem>)> {
    let session = backend
        .agent()
        .open_session(session_id.clone())
        .await
        .map_err(remote_error_into_vibex)?;
    let items = fetch_authoritative_timeline_via_backend(backend, session_id).await?;
    Ok((session, items))
}

pub(in crate::app) fn normalize_empty_preview_visibility(state: &mut DesktopUiStateV1) {
    if state.preview.layout.tabs.is_empty() {
        state.workbench.preview_visible = false;
    }
}

pub(in crate::app) fn clear_remembered_workbench_layout(state: &mut DesktopUiStateV1) {
    let defaults = vibex_desktop_model::WorkbenchUiState::default();
    let editor_recovery = std::mem::take(&mut state.preview.editor_recovery);
    state.workbench.selected_file_path = None;
    state.workbench.selected_git_path = None;
    state.workbench.sidebar_visible = defaults.sidebar_visible;
    state.workbench.preview_visible = defaults.preview_visible;
    state.workbench.right_rail_visible = defaults.right_rail_visible;
    state.workbench.sidebar_width = defaults.sidebar_width;
    state.workbench.preview_width = defaults.preview_width;
    state.workbench.right_rail_width = defaults.right_rail_width;
    state.preview = vibex_desktop_model::PreviewUiState {
        editor_recovery,
        ..vibex_desktop_model::PreviewUiState::default()
    };
    state.workspace_layouts.clear();
    state.session_split.clear();
    state.terminal = vibex_desktop_model::TerminalUiState::default();
    state.right_rail = vibex_desktop_model::RightRailUiState::default();
    state.composer.terminal_ids.clear();
    state.terminal_tab_titles.clear();
    state.agent_tab_order.clear();
    state.agent_sort_strategy = AgentSortStrategy::default();
}

pub(in crate::app) fn apply_layout_memory_preference(state: &mut DesktopUiStateV1) {
    if !state.workbench.remember_layout {
        clear_remembered_workbench_layout(state);
    }
}

pub(in crate::app) fn running_terminal_sessions(
    terminals: Vec<TerminalSession>,
) -> Vec<TerminalSession> {
    terminals
        .into_iter()
        .filter(|terminal| terminal.status == TerminalStatus::Running)
        .collect()
}

#[cfg(test)]
pub(in crate::app) fn visible_agent_timeline_rows(rows: Vec<TimelineRow>) -> Vec<TimelineRow> {
    rows.into_iter()
        .filter(|row| row.kind != TimelineRowKind::SystemNotice)
        .collect()
}

pub(in crate::app) fn touch_session_view_lru(lru: &mut VecDeque<String>, key: &str) {
    lru.retain(|cached| cached != key);
    lru.push_back(key.to_string());
}

/// The bound one session-view store keeps: how many views, and how many bytes.
pub(in crate::app) struct SessionViewBudget {
    pub(in crate::app) limit: usize,
    pub(in crate::app) max_bytes: usize,
}

/// Stores a session view, evicting least-recently-used entries that are not
/// pinned.
///
/// The bound is a memory guard for sessions nobody is looking at. A pinned view
/// (the selected session, or any session a group workspace is showing) is never
/// evicted, because dropping it would blank a pane that is on screen.
pub(in crate::app) fn insert_bounded_session_view_with_pins<T>(
    cache: &mut BTreeMap<String, T>,
    lru: &mut VecDeque<String>,
    key: String,
    entry: T,
    budget: SessionViewBudget,
    weight: impl Fn(&T) -> usize,
    pinned: &BTreeSet<String>,
) -> Vec<T> {
    let mut evicted = Vec::new();
    let SessionViewBudget { limit, max_bytes } = budget;
    let entry_bytes = weight(&entry);
    if let Some(previous) = cache.remove(&key) {
        evicted.push(previous);
    }
    lru.retain(|cached| cached != &key);
    if limit == 0 || entry_bytes > max_bytes {
        evicted.push(entry);
        return evicted;
    }
    cache.insert(key.clone(), entry);
    touch_session_view_lru(lru, &key);
    let mut total_bytes = cache
        .values()
        .map(&weight)
        .fold(0_usize, usize::saturating_add);
    let mut index = 0;
    // The budget is a memory guard, not a directive to empty the store: a
    // reader alternating between a handful of conversations must not lose all
    // of them to one very long session. A caller that asks for a smaller limit
    // than the floor still gets its limit.
    let floor = AGENT_SESSION_VIEW_CACHE_MIN_VIEWS.min(limit);
    while index < lru.len() && (lru.len() > limit || total_bytes > max_bytes) {
        if lru.len() <= floor {
            break;
        }
        let candidate = lru[index].clone();
        if pinned.contains(&candidate) || candidate == key {
            index += 1;
            continue;
        }
        lru.remove(index);
        if let Some(entry) = cache.remove(&candidate) {
            total_bytes = total_bytes.saturating_sub(weight(&entry));
            evicted.push(entry);
        }
    }
    evicted
}

pub(in crate::app) fn insert_bounded_timeline_projection<T>(
    cache: &mut BTreeMap<String, (i64, T)>,
    key: String,
    sequence: i64,
    value: T,
    max_entries: usize,
    max_bytes: usize,
    weight: impl Fn(&T) -> usize,
) {
    if max_entries == 0 {
        cache.clear();
        return;
    }
    cache.insert(key.clone(), (sequence, value));
    loop {
        let total_bytes = cache
            .values()
            .map(|(_, value)| weight(value))
            .sum::<usize>();
        if cache.len() <= max_entries && total_bytes <= max_bytes {
            break;
        }
        let evicted = cache
            .iter()
            .filter(|(candidate, _)| candidate.as_str() != key)
            .max_by_key(|(_, (candidate_sequence, _))| candidate_sequence.abs_diff(sequence))
            .map(|(candidate, _)| candidate.clone());
        let Some(evicted) = evicted else {
            // One visible entry may itself exceed the byte budget. Retain it so
            // the active Markdown row does not allocate its source every frame.
            break;
        };
        cache.remove(&evicted);
    }
}

#[derive(Clone)]
pub(in crate::app) struct TimelineMarkdownSourceSnapshot {
    pub(in crate::app) source: Arc<str>,
    pub(in crate::app) refreshed_at: Instant,
}

/// One Markdown surface's retained gpui-component text view.
///
/// The text view parses and lays out; this holds the state that has to survive
/// a frame — the parse itself, the selection, and the find-bar highlights —
/// plus the source the state was last handed, so an unchanged streaming row
/// does not re-hand it (and re-compare it) every frame.
pub(in crate::app) struct MarkdownTextState {
    pub(in crate::app) state: Entity<TextViewState>,
    /// Keeps the parse observer alive; dropping it stops the highlight refresh.
    pub(in crate::app) _observed: Subscription,
    pub(in crate::app) source: Arc<str>,
    /// The prepared Markdown handed to `TextViewState` (shares `source` when no
    /// CJK emphasis rewrite was needed).
    pub(in crate::app) prepared_source: Arc<str>,
    /// Delimiter edits applied to produce `prepared_source`, used to map
    /// selection source ranges back to `source`.
    pub(in crate::app) prepared_edits: Vec<crate::markdown::MarkdownSourceEdit>,
    pub(in crate::app) streaming: bool,
    pub(in crate::app) query: Option<Arc<str>>,
    pub(in crate::app) active: bool,
    /// The rendered text the highlights were last searched against, so a parse
    /// notification that changed nothing does not search again.
    pub(in crate::app) searched: Option<RenderedText>,
    /// The timeline turn id that most recently painted this surface, so an
    /// asynchronous background parse completion can invalidate only that
    /// turn's retained fixed-height view.
    pub(in crate::app) owner_turn_id: Option<String>,
    /// The last document snapshot committed by `TextViewState`, used to detect
    /// asynchronous background parse completions (both large `set_text` and
    /// `push_str` appends) that can change a settled turn's intrinsic height.
    pub(in crate::app) last_committed: RenderedText,
    /// True while a background parse (`set_text` above the synchronous
    /// threshold or an append `push_str`) has not yet landed.
    pub(in crate::app) parse_pending: bool,
    /// Incremented whenever a new parsed document commits to `state`.
    pub(in crate::app) parse_generation: u64,
    /// When this surface was last painted, on [`VibexWorkbench::markdown_surface_clock`].
    ///
    /// The table evicts its least recently painted surface. Key order is not a
    /// recency order: it made the victim whichever surface happened to sort
    /// first, which can be one the frame is painting right now.
    pub(in crate::app) last_painted: u64,
}

/// One owner's retained surface, without creating an empty table for it.
pub(in crate::app) fn markdown_surface_entry<'a>(
    workbench: &'a mut VibexWorkbench,
    owner: &MarkdownSurfaceOwner,
    id: &str,
) -> Option<&'a mut MarkdownTextState> {
    match owner {
        MarkdownSurfaceOwner::BorrowedView => workbench.markdown_text_states.get_mut(id),
        MarkdownSurfaceOwner::ChildAgent(session_id) => workbench
            .child_agent_markdown_states
            .get_mut(session_id)
            .and_then(|table| table.get_mut(id)),
    }
}

/// Which session's timeline owns a Markdown surface.
///
/// One borrowed view paints more than its own conversation. The child Agent
/// rail renders whole child timelines through the timeline's own builders, so
/// its surfaces used to land in the parent's table and evict the parent's
/// assistant messages: a text view re-created every frame paints from scratch
/// every frame, and a document over the synchronous parse size paints empty
/// until its parse lands. The rail's surfaces now keep their own table per
/// child session, and the borrowed view keeps the conversation it owns.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::app) enum MarkdownSurfaceOwner {
    /// The conversation of the view currently borrowed for rendering.
    BorrowedView,
    /// The timeline of one child Agent, painted by the right rail.
    ChildAgent(String),
}

/// How many Markdown surfaces one session keeps a retained text view for.
///
/// The bound is per session ([`MarkdownSurfaceOwner`]): the timeline clears its
/// own table when the session changes, and this covers a long single session.
/// The victim is the least recently painted surface, so a table at the bound
/// drops conversation the reader has scrolled away from rather than a row the
/// frame is painting.
///
/// A session that paints more surfaces in one frame than the bound can hold is
/// the one case this cannot window away: the child Agent rail paints a whole
/// child timeline in one column, with no virtual list to window it, so a child
/// timeline longer than the bound has its oldest-painted rows re-created while
/// it is open. That costs those rows a reparse, not the conversation beside
/// them, because the rail's surfaces are not in the borrowed view's table.
pub(in crate::app) const MARKDOWN_TEXT_STATE_LIMIT: usize = 192;

#[derive(Clone)]
pub(in crate::app) struct AgentReasoningSummary {
    pub(in crate::app) plain: Arc<str>,
    pub(in crate::app) preview: Arc<str>,
    pub(in crate::app) has_more: bool,
}

// Collapsed reasoning rows sit inside an animated GPUI subtree. Keep their
// parsed projection outside the render closure so shimmer repaints do not
// reparse the streaming Markdown source.
#[derive(Clone)]
pub(in crate::app) struct TimelineReasoningSummarySnapshot {
    pub(in crate::app) source_len: usize,
    pub(in crate::app) source_ptr: usize,
    pub(in crate::app) refreshed_at: Instant,
    pub(in crate::app) summary: AgentReasoningSummary,
}

pub(in crate::app) fn timeline_reasoning_summary_cached_at(
    cache: &mut BTreeMap<String, (i64, TimelineReasoningSummarySnapshot)>,
    key: String,
    sequence: i64,
    source: &str,
    allow_throttle: bool,
    now: Instant,
) -> AgentReasoningSummary {
    let source_ptr = source.as_ptr() as usize;
    if let Some((cached_sequence, snapshot)) = cache.get(&key)
        && *cached_sequence == sequence
        && snapshot.source_len == source.len()
        && snapshot.source_ptr == source_ptr
    {
        return snapshot.summary.clone();
    }

    if allow_throttle
        && let Some((_, snapshot)) = cache.get(&key)
        && source.len() > snapshot.source_len
        && source_ptr == snapshot.source_ptr
        && now.saturating_duration_since(snapshot.refreshed_at)
            < TIMELINE_STREAMING_MARKDOWN_REFRESH_INTERVAL
        && source.len().saturating_sub(snapshot.source_len)
            < TIMELINE_STREAMING_MARKDOWN_REFRESH_BYTES
    {
        return snapshot.summary.clone();
    }

    let plain = markdown_plain_text(utf8_prefix(source, AGENT_TURN_PREVIEW_MARKDOWN_MAX_BYTES));
    let preview: Arc<str> = Arc::from(reasoning_preview_text(&plain));
    let summary = AgentReasoningSummary {
        has_more: plain.chars().count() > AGENT_THINKING_LABEL_MAX_CHARS,
        plain: Arc::from(plain),
        preview,
    };
    insert_bounded_timeline_projection(
        cache,
        key,
        sequence,
        TimelineReasoningSummarySnapshot {
            source_len: source.len(),
            source_ptr,
            refreshed_at: now,
            summary: summary.clone(),
        },
        TIMELINE_REASONING_SUMMARY_CACHE_LIMIT,
        TIMELINE_REASONING_SUMMARY_CACHE_BYTES,
        |snapshot| {
            snapshot
                .summary
                .plain
                .len()
                .saturating_add(snapshot.summary.preview.len())
        },
    );
    summary
}

/// Returns `true` when `key` has already been summarized on screen and the
/// updated reasoning text produces the exact same collapsed preview label and
/// `has_more` flag — allowing `TimelineSurfaceView` to skip a no-op repaint.
pub(in crate::app) fn timeline_reasoning_summary_preview_unchanged(
    cache: &mut BTreeMap<String, (i64, TimelineReasoningSummarySnapshot)>,
    key: &str,
    sequence: i64,
    source: &str,
    append_only: bool,
    now: Instant,
) -> bool {
    let source_ptr = source.as_ptr() as usize;
    let Some((cached_sequence, snapshot)) = cache.get_mut(key) else {
        return false;
    };
    if append_only
        && snapshot.source_len >= AGENT_TURN_PREVIEW_MARKDOWN_MAX_BYTES
        && source.len() >= snapshot.source_len
    {
        // Only the first `AGENT_TURN_PREVIEW_MARKDOWN_MAX_BYTES` UTF-8 bytes
        // feed `preview` and `has_more`, so an append-only delta past that
        // prefix cannot alter what a collapsed live reasoning row draws.
        *cached_sequence = sequence;
        snapshot.source_len = source.len();
        snapshot.source_ptr = source_ptr;
        return true;
    }
    let before_preview = snapshot.summary.preview.clone();
    let before_has_more = snapshot.summary.has_more;
    let plain = markdown_plain_text(utf8_prefix(source, AGENT_TURN_PREVIEW_MARKDOWN_MAX_BYTES));
    let preview: Arc<str> = Arc::from(reasoning_preview_text(&plain));
    let has_more = plain.chars().count() > AGENT_THINKING_LABEL_MAX_CHARS;
    let unchanged = preview == before_preview && has_more == before_has_more;
    let summary = AgentReasoningSummary {
        has_more,
        plain: Arc::from(plain),
        preview,
    };
    insert_bounded_timeline_projection(
        cache,
        key.to_string(),
        sequence,
        TimelineReasoningSummarySnapshot {
            source_len: source.len(),
            source_ptr,
            refreshed_at: now,
            summary,
        },
        TIMELINE_REASONING_SUMMARY_CACHE_LIMIT,
        TIMELINE_REASONING_SUMMARY_CACHE_BYTES,
        |snapshot| {
            snapshot
                .summary
                .plain
                .len()
                .saturating_add(snapshot.summary.preview.len())
        },
    );
    unchanged
}

#[cfg(test)]
pub(in crate::app) fn timeline_reasoning_summary_cached(
    cache: &mut BTreeMap<String, (i64, TimelineReasoningSummarySnapshot)>,
    key: String,
    sequence: i64,
    source: &str,
) -> AgentReasoningSummary {
    timeline_reasoning_summary_cached_at(cache, key, sequence, source, false, Instant::now())
}

/// Copy a streaming Markdown source at most once per time/byte window.
///
/// `sequence` is the caller's content revision. The returned sequence is the
/// revision that was actually snapshotted, so a throttled call keeps returning
/// the previous revision and the downstream `MarkdownView` does not reparse a
/// source it already holds. This is shared by timeline rows and the expanded
/// live reasoning body, which has no `TimelineRow` of its own.
pub(in crate::app) fn timeline_markdown_source_snapshot(
    cache: &mut BTreeMap<String, (i64, TimelineMarkdownSourceSnapshot)>,
    key: &str,
    source: &str,
    sequence: i64,
    streaming: bool,
    now: Instant,
    allow_throttle: bool,
) -> (Arc<str>, i64) {
    if let Some((cached_sequence, snapshot)) = cache.get(key) {
        // A revision match means the caller handed back the same content. Only
        // an append can keep that revision while growing the text, so length is
        // enough to tell the two apart; comparing the bodies here would put a
        // full memcmp of every visible row body into every frame.
        if *cached_sequence == sequence && snapshot.source.len() == source.len() {
            return (snapshot.source.clone(), *cached_sequence);
        }
        if streaming && allow_throttle {
            let pending_bytes = source.len().abs_diff(snapshot.source.len());
            if source.len() > snapshot.source.len()
                && now.saturating_duration_since(snapshot.refreshed_at)
                    < TIMELINE_STREAMING_MARKDOWN_REFRESH_INTERVAL
                && pending_bytes < TIMELINE_STREAMING_MARKDOWN_REFRESH_BYTES
            {
                return (snapshot.source.clone(), *cached_sequence);
            }
        }
    }

    let source: Arc<str> = Arc::from(source);
    insert_bounded_timeline_projection(
        cache,
        key.to_string(),
        sequence,
        TimelineMarkdownSourceSnapshot {
            source: source.clone(),
            refreshed_at: now,
        },
        TIMELINE_MARKDOWN_SOURCE_CACHE_LIMIT,
        TIMELINE_MARKDOWN_SOURCE_CACHE_BYTES,
        |snapshot| snapshot.source.len(),
    );
    (source, sequence)
}

/// Cadence the selected session's fallback poll drops to while the workbench
/// window is in the background.
pub(in crate::app) const AGENT_TIMELINE_INACTIVE_POLL_MS: u64 = 2_000;

pub(in crate::app) fn agent_timeline_poll_interval(base_ms: u64, idle_poll_count: u16) -> Duration {
    let base_ms = base_ms.max(1);
    let exponent = idle_poll_count
        .saturating_sub(AGENT_TIMELINE_IDLE_POLL_THRESHOLD)
        .min(8) as u32;
    let multiplier = 1_u64.checked_shl(exponent).unwrap_or(u64::MAX);
    Duration::from_millis(
        base_ms
            .saturating_mul(multiplier)
            .min(AGENT_TIMELINE_IDLE_POLL_MAX_MS.max(base_ms)),
    )
}

/// Whether an expanded process group's body windows its rows.
///
/// SPIKE knob, read once: `VIBEX_TIMELINE_GROUP_WINDOW=0` restores the inline
/// body, so one build can measure both sides of the change through the
/// developer FPS HUD's draw phases. The switch disappears with the spike — see
/// [`timeline_group_body`].
pub(in crate::app) fn timeline_group_body_windowing() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        !matches!(
            std::env::var("VIBEX_TIMELINE_GROUP_WINDOW").as_deref(),
            Ok("0") | Ok("false") | Ok("off")
        )
    })
}

/// How much slack the row window keeps above and below the viewport.
///
/// SPIKE knob: `VIBEX_TIMELINE_GROUP_OVERSCAN=<px>` sweeps the value in one
/// build, so the band can be measured against the work it saves. Zero is the
/// floor — a full-screen scroll between frames then shows an empty band — and
/// the unit run's own slack is the ceiling.
pub(in crate::app) fn timeline_group_row_overscan() -> Pixels {
    static OVERSCAN: std::sync::OnceLock<Pixels> = std::sync::OnceLock::new();
    *OVERSCAN.get_or_init(|| {
        std::env::var("VIBEX_TIMELINE_GROUP_OVERSCAN")
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite())
            .map(|value| px(value.clamp(0.0, TIMELINE_PROCESS_RUN_OVERSCAN_PX)))
            .unwrap_or(px(TIMELINE_GROUP_ROW_OVERSCAN_PX))
    })
}

pub(in crate::app) fn agent_turn_completion_is_active(
    current_generation: u64,
    turn_generation: u64,
    selected_session_id: Option<&VibexSessionId>,
    turn_session_id: &VibexSessionId,
) -> bool {
    current_generation == turn_generation && selected_session_id == Some(turn_session_id)
}

pub(in crate::app) fn composer_submission_status_is_actionable(
    status: MessageSubmissionStatus,
) -> bool {
    matches!(
        status,
        MessageSubmissionStatus::Failed | MessageSubmissionStatus::Cancelled
    )
}

/// A submission whose prompt already reached the provider and then failed in
/// the turn itself (retry exhaustion, terminal provider error, abnormal stop)
/// records `dispatched_at_ms`. That failure is owned by the timeline — error
/// items plus auto-continue — so it must not surface as a "message was not
/// sent" composer bar.
pub(in crate::app) fn composer_submission_failure_reached_provider(
    state: &MessageSubmissionState,
) -> bool {
    state.status == MessageSubmissionStatus::Failed && state.dispatched_at_ms.is_some()
}

/// Whether the composer row for `state` is a finished outcome the reader can
/// clear, rather than one still in flight.
///
/// The renderer keeps only actionable terminal rows, so this is `true` for
/// every row it receives. Gating the icon and the dismiss control on
/// `Cancelled` alone left the far more common outcome — a message the authority
/// refused to send — painted with a spinner that claimed the send was still
/// running, and with no way to close it.
pub(in crate::app) fn composer_submission_row_is_terminal(status: MessageSubmissionStatus) -> bool {
    status.is_terminal()
}

pub(in crate::app) fn ambiguous_message_submission_notice() -> &'static str {
    locale::text(
        "There was a problem sending your message. Please try again shortly.",
        "消息发送遇到异常，请稍后再试。",
        "訊息傳送遇到異常，請稍後再試。",
    )
}

impl VibexWorkbench {
    pub(in crate::app) fn present_persistence_note(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(note) = self.persistence_note.take() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            hint_layer::push(
                window,
                hint_notification(NotificationType::Info, locale::localize_ui_message(&note))
                    .id::<PersistenceNotification>()
                    .autohide(true),
                cx,
            );
        });
    }

    /// Queues a settings operation result for the notification layer.
    ///
    /// The settings page is a dialog, so a banner inside it competes with the
    /// controls it sits above; the result of an action is a light hint and rides
    /// the same top-centered layer as the workbench's other feedback.
    pub(in crate::app) fn queue_settings_operation_notice(
        &mut self,
        notice: SettingsOperationNotice,
        cx: &mut Context<Self>,
    ) {
        self.settings_operation_notice = Some(notice);
        cx.notify();
    }

    pub(in crate::app) fn present_settings_operation_notice(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(notice) = self.settings_operation_notice.take() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            let notification = match notice.tone {
                SettingsOperationTone::Success => {
                    hint_notification(NotificationType::Success, notice.message)
                }
                SettingsOperationTone::Error => {
                    hint_notification(NotificationType::Error, notice.message)
                }
                SettingsOperationTone::Info => {
                    hint_notification(NotificationType::Info, notice.message)
                }
            };
            hint_layer::push(
                window,
                notification
                    .id::<SettingsOperationNotification>()
                    .autohide(true),
                cx,
            );
        });
    }

    pub(in crate::app) fn present_archive_undo_notice(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(notice) = self.archive_undo_notice.take() else {
            return;
        };
        let message = archive_undo_notice_message(&notice.target);
        let target = notice.target;
        let workbench = cx.weak_entity();
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            let notification = hint_notification(NotificationType::Info, message)
                .id::<ArchiveUndoNotification>()
                .autohide(true)
                .action(locale::text("Undo", "撤销", "復原"), move |_, _, cx| {
                    let target = target.clone();
                    let _ = workbench.update(cx, |this, cx| this.undo_archive_target(target, cx));
                });
            hint_layer::push(window, notification, cx);
        });
    }

    /// Hands a failed runtime-registry write to the window's hint layer.
    ///
    /// Pairing, removing or switching a runtime is an action whose result is a
    /// light hint like any other, not a strip pinned inside the manager panel:
    /// the strip sat in the panel's own column until a later save happened to
    /// succeed, so it outlived the action and pushed the rows down while it
    /// waited. The pending failure is taken here because the write runs from
    /// handlers and tasks, and `window.defer` keeps the push out of the update
    /// that raised it.
    pub(in crate::app) fn present_runtime_registry_error(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(error) = self.runtime_registry_error.take() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            hint_layer::push(
                window,
                hint_notification(NotificationType::Error, locale::localize_ui_message(&error))
                    .id::<RuntimeRegistryNotification>()
                    .autohide(true),
                cx,
            );
        });
    }

    /// Hands the new-session dialog's failure to the window's hint layer.
    ///
    /// Creating a session is an action whose rejection is a light hint. The
    /// dialog's reasons are not tied to a field — no Agent is available, the
    /// backend is not ready, a durable create failed — so a danger box inside
    /// the dialog only restated, in its own column and without an auto-hide,
    /// what the notification layer already says above every dialog.
    pub(in crate::app) fn present_new_session_error(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(error) = self.new_session_error.take() else {
            return;
        };
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            hint_layer::push(
                window,
                hint_notification(
                    NotificationType::Error,
                    locale::localize_error_message(&error),
                )
                .id::<NewSessionErrorNotification>()
                .autohide(true),
                cx,
            );
        });
    }

    /// Hands a failed runtime action to the window's hint layer.
    ///
    /// The manager's own note line reports progress — connecting, restoring,
    /// upgrading — and stays inside the panel. A failure is the result of the
    /// action that raised it, so it rides the same top-centered layer as the
    /// workbench's other failures instead of sitting under the instance list in
    /// danger red, where it was only visible while the manager happened to be
    /// open. `window.defer` keeps the push out of the update that raised it.
    pub(in crate::app) fn present_runtime_note_error(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(error) = self.runtime_note_error.take() else {
            return;
        };
        // The progress line described the action that just failed. Leaving
        // "Connecting…" under the instance list after the failure would let a
        // stale state outlive the result the hint now reports.
        self.runtime_note = None;
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            hint_layer::push(
                window,
                hint_notification(NotificationType::Error, locale::localize_ui_message(&error))
                    .id::<RuntimeNoteErrorNotification>()
                    .autohide(true),
                cx,
            );
        });
    }

    /// Announces a repaired live-event gap on the window's hint layer.
    ///
    /// The gap is already answered by the authoritative re-read that raised
    /// this note, so the card is an explanation, not a request: it says how far
    /// the stream fell behind and that the state was reloaded, then hides
    /// itself. Riding the top-centered layer is what keeps it from outliving
    /// the moment — the manager's note line would hold it until some later
    /// action happened to overwrite it, which is exactly how a transient gap
    /// became a permanent strip under the instance list.
    pub(in crate::app) fn present_live_stream_lagged(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(lagged) = self.live_stream_lagged.take() else {
            return;
        };
        let message = live_stream_lagged_message(self.resolved_locale(), lagged.skipped);
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            hint_layer::push(
                window,
                hint_notification(NotificationType::Info, message)
                    .id::<LiveStreamLaggedNotification>()
                    .autohide(true),
                cx,
            );
        });
    }

    /// Hands the queued Agent failures to the window's hint layer.
    pub(in crate::app) fn present_agent_failure_hints(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_agent_failure_hints.is_empty() {
            return;
        }
        let hints = std::mem::take(&mut self.pending_agent_failure_hints);
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            for hint in hints {
                hint_layer::push(window, hint, cx);
            }
        });
    }

    /// Queues the explanation for a conversation mode the authority replaced.
    ///
    /// The picker offers modes from catalogue evidence, and a model-gated mode
    /// such as Claude's `auto` can still be narrowed by the model the session
    /// resolves to. The committed selection carries the mode the binding will
    /// actually run; reporting the difference is what keeps the control from
    /// appearing to flip back on its own.
    pub(in crate::app) fn collect_runtime_config_degradation_notices(
        &self,
        requested: &SessionRuntimeSelection,
        effective: &SessionRuntimeSelection,
    ) -> Vec<(String, String)> {
        let locale = locale::current_locale().shared();
        let mut notices = Vec::new();
        if let Some(requested_mode) = requested
            .mode_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            let effective_mode = effective
                .mode_id
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty());
            if effective_mode != Some(requested_mode) {
                let requested_label =
                    runtime_mode_label(self.runtime_catalog.as_deref(), requested, requested_mode);
                let effective_label = effective_mode.map(|mode| {
                    runtime_mode_label(self.runtime_catalog.as_deref(), effective, mode)
                });
                let option_label = locale.text("Mode", "模式", "模式");
                let text = vibex_ui::format_runtime_config_degradation_notice(
                    option_label,
                    &requested_label,
                    effective_label.as_deref(),
                    locale,
                );
                let key = format!(
                    "mode:{requested_mode}->{}",
                    effective_mode.unwrap_or("<default>")
                );
                notices.push((key, text));
            }
        }
        if let Some(requested_effort) = requested
            .reasoning_effort
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            let effective_effort = effective
                .reasoning_effort
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty());
            if effective_effort != Some(requested_effort) {
                let requested_label = runtime_reasoning_effort_label(
                    self.runtime_catalog.as_deref(),
                    requested,
                    requested_effort,
                );
                let effective_label = effective_effort.map(|effort| {
                    runtime_reasoning_effort_label(
                        self.runtime_catalog.as_deref(),
                        effective,
                        effort,
                    )
                });
                let option_label = locale.text("Reasoning effort", "思考深度", "思考深度");
                let text = vibex_ui::format_runtime_config_degradation_notice(
                    option_label,
                    &requested_label,
                    effective_label.as_deref(),
                    locale,
                );
                let key = format!(
                    "reasoning_effort:{requested_effort}->{}",
                    effective_effort.unwrap_or("<default>")
                );
                notices.push((key, text));
            }
        }
        notices
    }

    pub(in crate::app) fn queue_runtime_mode_notice(
        &mut self,
        requested: &SessionRuntimeSelection,
        persisted: &SessionRuntimeSelection,
    ) {
        for (_, notice) in self.collect_runtime_config_degradation_notices(requested, persisted) {
            self.pending_runtime_mode_notices.push(notice);
        }
    }

    pub(in crate::app) fn queue_runtime_config_degradation_notices_once(
        &mut self,
        scope: &str,
        requested: &SessionRuntimeSelection,
        effective: &SessionRuntimeSelection,
    ) {
        if requested.agent_id != effective.agent_id || requested.model != effective.model {
            return;
        }
        for (key, notice) in self.collect_runtime_config_degradation_notices(requested, effective) {
            let dedup_key = format!("{scope}:{key}");
            if self.notified_config_degradations.insert(dedup_key) {
                self.pending_runtime_mode_notices.push(notice);
            }
        }
    }

    /// Hands the queued mode notices to the window's hint layer.
    pub(in crate::app) fn present_runtime_mode_notices(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_runtime_mode_notices.is_empty() {
            return;
        }
        let notices = std::mem::take(&mut self.pending_runtime_mode_notices);
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            for notice in notices {
                hint_layer::push(
                    window,
                    hint_notification(NotificationType::Info, notice)
                        .id::<RuntimeModeNormalizedNotification>()
                        .autohide(true),
                    cx,
                );
            }
        });
    }

    /// Refuses a create-session attempt on an Agent that is still downloading.
    ///
    /// The chip for such an Agent is on the page — it is a real choice the
    /// reader made, and hiding it was what made a first run look like the
    /// default Agents had never been offered — so pressing it has to answer.
    /// The answer is this card rather than a disabled button: a disabled
    /// button explains nothing, while the card names the Agent and sends the
    /// reader to Config Center, where the download's progress is.
    ///
    /// Nothing is cleared here. The draft, the attachments and the schedule
    /// stay in the prompt, which is what lets the same button work the moment
    /// the download lands. `false` means no guard fired and the caller may
    /// create the session.
    pub(in crate::app) fn guard_new_session_agent_download(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(agent) = self
            .new_session_agent_id
            .as_ref()
            .and_then(|agent_id| self.agent_snapshot(agent_id))
            .filter(is_new_session_agent_downloading)
        else {
            return false;
        };
        let notice = new_session_agent_downloading_notice(&agent.label);
        window.defer(cx, move |window, cx| {
            if Theme::global(cx).notification.placement != Anchor::TopCenter {
                Theme::global_mut(cx).notification.placement = Anchor::TopCenter;
            }
            hint_layer::push(
                window,
                hint_notification(NotificationType::Warning, notice)
                    .id::<NewSessionAgentDownloadingNotification>()
                    .autohide(true),
                cx,
            );
        });
        true
    }
}

pub(in crate::app) fn runtime_status_banner_is_visible(
    status: SessionRuntimeSelectionStatus,
) -> bool {
    // Runtime preparation is deliberately presentation-transparent: the
    // composer keeps the desired selection visible while durable submission
    // waits in the background.
    //
    // A switch waiting for the current work is different. It can outlive the
    // work (a turn parked on a card, a terminal that never goes idle), and the
    // only way out of that state is the cancel affordance the banner carries.
    // Hiding the row left the reader with a session that showed one runtime in
    // the composer, ran another, and offered nothing to stop the mismatch.
    matches!(
        status,
        SessionRuntimeSelectionStatus::WaitingForCurrentWork
            | SessionRuntimeSelectionStatus::FailedUsingPrevious
    )
}

pub(in crate::app) fn composer_surface_background(is_dark: bool) -> Hsla {
    theme::semantic_color("composer-surface", is_dark)
}

/// The fill the Composer's own surface paints.
///
/// The authored plate sits just a few points above the page, which is right
/// for a card that a hairline and a shadow already separate. The Composer is
/// the one surface the reader types into, and on a dark page that faint a
/// step left the box reading as a hole with a caret in it. Lifting the plate
/// toward the foreground by a few points gives the box a body of its own
/// without turning it into a second card. A light appearance already fades
/// its raised plates over the wallpaper, and the authored white is already
/// the page, so it keeps the authored color and leans on the hairline.
pub(in crate::app) fn composer_surface_fill(is_dark: bool) -> Hsla {
    let surface = composer_surface_background(is_dark);
    if is_dark {
        motion::mix(surface, theme::semantic_color("foreground", is_dark), 0.055)
    } else {
        surface
    }
}

/// The ink a Composer instrument draws at `hover` progress (0..1).
///
/// One control, two inks: the caller's `rest` step while the pointer is
/// elsewhere, and the foreground's near-white under it. The fade between them
/// runs on the app's standard `HOVER_FADE` curve, which is what the wrapper in
/// [`composer_instrument_hover_target`] drives; the footer's pair rests darker
/// than the surface's own controls because they are rare actions a step below
/// the box.
pub(in crate::app) fn composer_instrument_ink(hover: f32, rest: f32, cx: &App) -> Hsla {
    motion::mix(
        cx.theme().muted_foreground.opacity(rest),
        cx.theme().foreground.opacity(COMPOSER_INSTRUMENT_HOVER_INK),
        hover,
    )
}

/// A glyph on one of the Composer's own controls.
///
/// The utility controls seat two quiet marks and one filled disc, so their
/// glyphs draw a couple of points under the button's own size and in muted ink
/// rather than the foreground: at a full 30px frame a 16px mark read as a third
/// action competing with the send disc. The kit's `.icon(...)` API sizes its
/// glyph at three quarters of the button and tints it with the button's own
/// foreground — which a ghost button keeps unchanged under the pointer — so the
/// mark is a child that carries the fade's ink itself.
pub(in crate::app) fn composer_instrument_glyph(icon: Icon, size: f32, ink: Hsla) -> AnyElement {
    icon.size(px(size)).text_color(ink).into_any_element()
}

/// Wraps one Composer instrument in the element that carries its hover fade.
///
/// The wrapper, not the button, listens for the pointer: every one of these
/// buttons carries a tooltip, and the kit's tooltip already owns that button's
/// single `on_hover` — a second one panics at paint. A plain div around the seat
/// has its own hitbox on the same bounds, so the fade starts and ends where the
/// button does. `key` is the control's fade key and the same string on both
/// densities; the caller reads the same key with [`motion::hover_t`] to pick the
/// ink for this frame.
pub(in crate::app) fn composer_instrument_hover_target<E>(
    key: &str,
    owner: EntityId,
    child: E,
) -> AnyElement
where
    E: IntoElement,
{
    div()
        .id(SharedString::from(format!("{key}:hover")))
        .flex_none()
        .on_hover(motion::hover_listener(owner, key.to_string()))
        .child(child)
        .into_any_element()
}

/// The hairline around the Composer's surface.
///
/// The theme's `border` is a ten-percent rule, which is the right weight
/// between two plates and too quiet for the one edge that has to say where the
/// box begins. The Composer draws its own edge a little stronger on a dark
/// page; a light page keeps the theme's line, which already has more contrast
/// against the white plate.
///
/// The edge also has to answer for the two different ways a composer holds the
/// keyboard. A focused *pane* takes the theme's ring outright: it is a statement
/// about which pane the keys reach, and it has to read from across the window.
/// A focused *input* — a caret sitting in the box, which in the single-session
/// column is the only focus there is — takes a blend of the resting hairline and
/// that ring instead. The box has to say it is the thing being typed into, but
/// at the full ring it shouted as loudly as a pane boundary for a state the
/// reader entered by clicking one line of text.
pub(in crate::app) fn composer_surface_border(
    is_dark: bool,
    pane_focused: bool,
    input_focused: bool,
    cx: &App,
) -> Hsla {
    if pane_focused {
        return cx.theme().ring;
    }
    let rest = if is_dark {
        cx.theme().foreground.opacity(0.14)
    } else {
        cx.theme().border
    };
    if input_focused {
        return motion::mix(rest, cx.theme().ring, COMPOSER_FOCUSED_INPUT_RING_MIX);
    }
    rest
}

/// How much room a composer gives itself.
///
/// The two densities are the same composer at two heights, not two widgets: the
/// input, the send gate and the submission path are shared, so a draft that
/// grows past one line keeps everything it had and only gains the rows it needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ComposerDensity {
    /// The room a draft that fits on one line needs.
    Slim,
    /// The full box: two rows of text, the trailing control column, and the row
    /// of runtime controls under the input.
    Full,
}

/// The density one composer frame draws.
///
/// `wrapped_rows` is how many rows the draft needs at the width the one-line
/// bar gives its input (see [`composer_draft_wrapped_rows`]) — a width that
/// does not depend on the density, so the answer cannot flip because of the
/// layout the answer itself chose. `draft_empty` keeps a blank draft slim
/// even before the map has been prepared. An expanded composer is always full:
/// it is a fullscreen editor.
///
/// Only what lives *inside* the surface decides the density. The notice rows
/// that ride above it — the continuation prompt, the generation status, the
/// plan, the goal, the collaboration bar, the queued messages — are siblings
/// of the box, not rows of it: a blank draft under an active plan is still a
/// one-line bar, and the rows above it keep their own height.
pub(in crate::app) fn composer_density(
    wrapped_rows: usize,
    draft_empty: bool,
    attachments_empty: bool,
    expanded: bool,
) -> ComposerDensity {
    let one_line = draft_empty || wrapped_rows <= 1;
    if !expanded && one_line && attachments_empty {
        ComposerDensity::Slim
    } else {
        ComposerDensity::Full
    }
}

/// The rows a draft occupies in its own input, for the surface's height.
///
/// The display map is refreshed by layout, so it is exact for every frame after
/// the first. Before the first layout it can report zero rows for non-empty
/// text; the newline count is the honest fallback there, and it errs toward the
/// full box rather than hiding a second line inside a one-bar composer.
pub(in crate::app) fn composer_wrapped_rows(input: &TextareaState, text: &str) -> usize {
    let wrapped = input.display_map().wrap_row_count();
    if wrapped > 0 {
        return wrapped;
    }
    text.lines().count().max(1)
}

/// The width the one-line bar gives its input.
///
/// The bar is one row, so its input is whatever the surface leaves after the
/// controls beside the text: attach, expand and the rephraser's wand are each
/// [`COMPOSER_SLIM_ROW_CONTROL_SIZE`], the send action is
/// [`COMPOSER_SLIM_PRIMARY_ACTION_SIZE`], the gaps are the row's own, and the
/// run-configuration control is the one variable width the caller measures.
///
/// Two sources answer, in this order:
///
/// 1. The width the bar's own input slot painted last frame — measured while
///    the surface WAS the bar, and paired with the surface width it was
///    measured at. This is the exact figure: it includes the chip's real
///    width and any device-pixel rounding. The fallback estimate was a few
///    pixels too wide, and at the wrap boundary that was enough for the probe
///    to call a draft one line while the real input wrapped it.
/// 2. The estimate for a composer that has not painted a bar yet. It assumes
///    every variable-width control at its widest, so it errs on the narrow
///    side: a draft the estimate wraps is wrapped on the real bar too, and
///    the box that follows is stable rather than a bounce.
pub(in crate::app) fn composer_slim_input_width(
    surface_width: f32,
    runtime_control_width: f32,
    measured: Option<(f32, f32)>,
) -> f32 {
    // A measurement taken at a different surface width belongs to a layout
    // that no longer exists (a resize, a content-width change). Ignoring it
    // keeps the probe from wrapping at a column the bar is not painting.
    if let Some((measured_surface_width, input_width)) = measured
        && input_width > 0.0
        && (measured_surface_width - surface_width).abs() <= 0.5
    {
        return input_width;
    }
    (surface_width
        - 2.0 * COMPOSER_SLIM_HORIZONTAL_PADDING
        - 2.0
        - 5.0 * 8.0
        - COMPOSER_SLIM_ROW_CONTROL_SIZE
        - COMPOSER_SLIM_ROW_CONTROL_SIZE
        - COMPOSER_SLIM_ROW_CONTROL_SIZE
        - COMPOSER_SLIM_PRIMARY_ACTION_SIZE
        - runtime_control_width)
        .max(120.0)
}

/// The width the full composer box gives its input slot, for wrapping long
/// placeholder suggestions into explicit lines.
pub(in crate::app) fn composer_full_input_width(
    surface_width: f32,
    measured: Option<(f32, f32)>,
) -> f32 {
    if let Some((measured_surface_width, input_width)) = measured
        && input_width > 0.0
        && (measured_surface_width - surface_width).abs() <= 0.5
    {
        return (input_width - 4.0).max(120.0);
    }
    // Full mode insets: px_3() on both sides (24px), 1px border on each side
    // (2px), gap_2() between textarea and trailing button column (8px), the
    // trailing attach/expand column (COMPOSER_SLIM_ROW_CONTROL_SIZE), plus a
    // small safety margin so wrapped placeholder glyphs never clip.
    (surface_width - 24.0 - 2.0 - 8.0 - COMPOSER_SLIM_ROW_CONTROL_SIZE - 4.0).max(120.0)
}

/// Wraps plain text at `wrap_width` into newline-delimited lines and reports
/// the total visual row count.
///
/// `gpui-base`'s `Textarea` splits placeholder strings only on explicit `\n`
/// characters rather than soft-wrapping them, so long predicted inputs wrap
/// through GPUI's `LineWrapper` here before reaching `set_placeholder`.
pub(in crate::app) fn composer_wrap_plain_text(
    text: &str,
    wrap_width: f32,
    font: &gpui::Font,
    font_size: f32,
    cx: &App,
) -> (String, usize) {
    let wrap_width = px(wrap_width.max(1.0));
    let mut line_wrapper = cx.text_system().line_wrapper(font.clone(), px(font_size));
    let mut lines: Vec<&str> = Vec::new();
    for raw_line in text.split('\n') {
        let line_str = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line_str.is_empty() {
            lines.push("");
            continue;
        }
        let fragments = [gpui::LineFragment::text(line_str)];
        let mut start = 0usize;
        for boundary in
            line_wrapper.wrap_line(&fragments, wrap_width, gpui::IndentAdjustment::NoIndent)
        {
            if boundary.ix > start
                && boundary.ix <= line_str.len()
                && line_str.is_char_boundary(boundary.ix)
            {
                let segment = if start > 0 {
                    line_str[start..boundary.ix].trim()
                } else {
                    line_str[start..boundary.ix].trim_end()
                };
                lines.push(segment);
                start = boundary.ix;
            }
        }
        if start < line_str.len() {
            let segment = if start > 0 {
                line_str[start..].trim_start()
            } else {
                line_str
            };
            lines.push(segment);
        } else if lines.is_empty() {
            lines.push(line_str);
        }
    }
    let row_count = lines.len().max(1);
    (lines.join("\n"), row_count)
}

pub(in crate::app) const PREDICTED_INPUT_TAB_ICON_PATH: &str = "icons/vibex/key-tab.svg";
pub(in crate::app) const PREDICTED_INPUT_TAB_ICON_SIZE: f32 = 14.0;
pub(in crate::app) const PREDICTED_INPUT_TAB_ICON_GAP: f32 = 6.0;

#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct PredictedPlaceholderLayout {
    pub(in crate::app) wrapped_text: String,
    pub(in crate::app) total_rows: usize,
    pub(in crate::app) icon_rel_x: f32,
    pub(in crate::app) icon_row: usize,
}

/// Wraps a predicted follow-up prompt to fit `inner_text_width` and computes
/// where the trailing `key-tab` hint icon should sit right after the last line.
///
/// The placeholder string itself stays plain text (no `[Tab]` suffix); the
/// desktop composer renders the `andrsrxn:key-tab` SVG icon at the computed
/// trailing position so it sits inline with the end of the prediction.
pub(in crate::app) fn layout_predicted_input_placeholder(
    text: &str,
    inner_text_width: f32,
    font: &gpui::Font,
    font_size: f32,
    window: &Window,
    cx: &App,
) -> PredictedPlaceholderLayout {
    let inner_text_width = inner_text_width.max(120.0);
    let (wrapped_text, rows) =
        composer_wrap_plain_text(text, inner_text_width, font, font_size, cx);
    let last_line = wrapped_text.rsplit('\n').next().unwrap_or("");
    let last_line_width = if last_line.is_empty() {
        0.0
    } else {
        let run = gpui::TextRun {
            len: last_line.len(),
            font: font.clone(),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        f32::from(
            window
                .text_system()
                .shape_line(last_line.to_string().into(), px(font_size), &[run], None)
                .width,
        )
    };
    let trailing_needed = PREDICTED_INPUT_TAB_ICON_GAP + PREDICTED_INPUT_TAB_ICON_SIZE;
    let (icon_rel_x, icon_row, total_rows) =
        if last_line_width + trailing_needed <= inner_text_width {
            (
                last_line_width + PREDICTED_INPUT_TAB_ICON_GAP,
                rows.saturating_sub(1),
                rows,
            )
        } else {
            (0.0, rows, rows + 1)
        };
    PredictedPlaceholderLayout {
        wrapped_text,
        total_rows,
        icon_rel_x,
        icon_row,
    }
}

/// The width the slim row's run-configuration control takes, for the estimate.
///
/// The cascade's trigger is the row's one variable-width control: a 32px chip
/// when the pane is compact, otherwise a chip capped at
/// [`COMPOSER_RUNTIME_CHIP_MAX_WIDTH`] including the ghost button's padding.
/// An imported session with no selection yet draws the "enable this Agent"
/// sentence instead, and that control does not truncate: the estimate gives it
/// a generous bound rather than pretending the row has no runtime control at
/// all.
pub(in crate::app) fn composer_slim_runtime_control_width(
    compact_runtime_controls: bool,
    has_runtime_selection: bool,
    session_uninitialized: bool,
) -> f32 {
    if has_runtime_selection {
        return if compact_runtime_controls {
            32.0
        } else {
            COMPOSER_SLIM_RUNTIME_TRIGGER_MAX_WIDTH
        };
    }
    if session_uninitialized && !compact_runtime_controls {
        return COMPOSER_SLIM_RUNTIME_ENABLE_WIDTH;
    }
    0.0
}

/// Cached wrap measurement for the composer's density decision.
///
/// Kept per session view so a group's panes never share one probe, and rebuilt
/// only when the draft, its inline tokens, the measuring width, or the font
/// moves.
pub(in crate::app) struct ComposerDensityProbe {
    pub(in crate::app) draft: String,
    /// `(range, label, is_agent)` for every inline token in `draft`.
    pub(in crate::app) tokens: Vec<(std::ops::Range<usize>, SharedString, bool)>,
    pub(in crate::app) input_width: f32,
    pub(in crate::app) font: gpui::Font,
    pub(in crate::app) font_size: f32,
    pub(in crate::app) wrapped_rows: usize,
}

/// Estimated rendered width of one inline composer token chip.
///
/// Matches the two chip renderers in the composer: stock [`InputToken`] wraps
/// the label in `border_1()` (2px) + `px_1()` (0.5rem), and collaborator chips
/// ([`render_composer_inline_token`]) prepend a 14px brand icon plus `gap_1()`
/// (0.25rem). Clamped to `wrap_width`, matching `TextElement::measure_tokens`.
pub(in crate::app) fn composer_inline_token_width(
    label: &str,
    _is_agent: bool,
    wrap_width: Pixels,
    font: &gpui::Font,
    font_size: f32,
    text_system: &gpui::WindowTextSystem,
) -> Pixels {
    let rem_size = (font_size / 0.875).max(1.0);
    // Every composer token renders with border_1() (2px), px_1() (0.5rem),
    // a 14px leading kind icon, and gap_1() (0.25rem).
    let chrome = 2.0 + 0.5 * rem_size + 14.0 + 0.25 * rem_size;
    let layout = text_system.layout_line(
        label,
        px(font_size),
        &[gpui::TextRun {
            len: label.len(),
            font: font.clone(),
            color: gpui::black(),
            ..Default::default()
        }],
        None,
    );
    (layout.width.ceil() + px(chrome))
        .min(wrap_width)
        .max(px(1.0))
}

/// Wraps a draft carrying inline tokens at `wrap_width` without reading the
/// live textarea's layout cache.
///
/// Mirrors `gpui-base`'s `TextWrapper`: each logical line splits into
/// `LineFragment::text` and `LineFragment::element` segments and counts wrap
/// boundaries through GPUI's `LineWrapper`.
pub(in crate::app) fn composer_wrapped_rows_with_tokens(
    draft: &str,
    tokens: &[(std::ops::Range<usize>, SharedString, bool)],
    wrap_width: Pixels,
    font: &gpui::Font,
    font_size: f32,
    cx: &App,
) -> usize {
    let text_system = gpui::WindowTextSystem::new(cx.text_system().clone());
    let mut metrics: Vec<(std::ops::Range<usize>, Pixels)> = tokens
        .iter()
        .map(|(range, label, is_agent)| {
            (
                range.clone(),
                composer_inline_token_width(
                    label.as_str(),
                    *is_agent,
                    wrap_width,
                    font,
                    font_size,
                    &text_system,
                ),
            )
        })
        .collect();
    metrics.sort_by_key(|(range, _)| range.start);

    let mut line_wrapper = cx.text_system().line_wrapper(font.clone(), px(font_size));
    let mut total_rows = 0usize;
    let mut line_start = 0usize;
    for raw_line in draft.split('\n') {
        let line_str = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let line_end = line_start + line_str.len();
        let mut fragments = Vec::new();
        let mut offset = 0usize;
        let first = metrics.partition_point(|(range, _)| range.end <= line_start);
        for (range, width) in &metrics[first..] {
            if range.start >= line_end {
                break;
            }
            if range.start < line_start || range.end > line_end {
                continue;
            }
            let rel_start = range.start - line_start;
            let rel_end = range.end - line_start;
            if !line_str.is_char_boundary(rel_start)
                || !line_str.is_char_boundary(rel_end)
                || rel_start < offset
            {
                continue;
            }
            if offset < rel_start {
                fragments.push(gpui::LineFragment::text(&line_str[offset..rel_start]));
            }
            fragments.push(gpui::LineFragment::element(*width, rel_end - rel_start));
            offset = rel_end;
        }
        if offset < line_str.len() {
            fragments.push(gpui::LineFragment::text(&line_str[offset..]));
        }
        let wraps = if fragments.is_empty() {
            0
        } else {
            line_wrapper
                .wrap_line(&fragments, wrap_width, gpui::IndentAdjustment::SameIndent)
                .count()
        };
        total_rows += 1 + wraps;
        line_start += raw_line.len() + 1;
    }
    total_rows.max(1)
}

/// How many rows the draft needs on the one-line bar's own input width.
///
/// The density decision must not read the live input's wrapped rows: the two
/// densities give the input different widths (the slim bar seats its controls
/// beside the text, the full box moves them out of the row), so a draft near
/// the wrap boundary reads two rows in one density and one in the other, and
/// the composer oscillates between them on every frame. This probe wraps the
/// draft at the width the SLIM row gives the input — measured from the bar's
/// own slot, or estimated from the pane for a composer that has not painted
/// one — so the decision is a fixed point: a draft that fits the bar keeps the
/// bar, and a draft that does not keeps the box, whose input is wider still.
///
/// Inline tokens (`@file`, `@agent`) must follow the same rule: falling back
/// to the live input's row count caused a token-bearing draft at the wrap
/// boundary to read two rows in the slim bar, unwrap to one row in the full
/// box, and bounce between densities on every frame. Instead, token chips are
/// measured directly against the slim width with GPUI's `LineWrapper` and
/// cached alongside plain-text results so a resting composer pays only a
/// comparison per frame.
pub(in crate::app) fn composer_draft_wrapped_rows(
    probe: &mut Option<ComposerDensityProbe>,
    input: &Entity<TextareaState>,
    draft: &str,
    input_width: f32,
    probe_font: (gpui::Font, f32),
    agents: &[(String, String)],
    cx: &mut App,
) -> usize {
    let (font, font_size) = probe_font;
    let token_spans = input.read(cx).tokens();
    let reusable = probe.as_ref().is_some_and(|cached| {
        cached.draft == draft
            && (cached.input_width - input_width).abs() <= 0.5
            && cached.font == font
            && (cached.font_size - font_size).abs() <= 0.01
            && cached.tokens.len() == token_spans.len()
            && cached.tokens.iter().zip(token_spans.iter()).all(
                |((range, label, is_agent), span)| {
                    *range == span.range()
                        && label == span.token().label()
                        && *is_agent
                            == composer_token_agent_identity(span.token(), agents).is_some()
                },
            )
    });
    if let Some(cached) = probe.as_ref().filter(|_| reusable) {
        return cached.wrapped_rows;
    }

    let tokens: Vec<(std::ops::Range<usize>, SharedString, bool)> = token_spans
        .iter()
        .map(|span| {
            (
                span.range(),
                span.token().label().clone(),
                composer_token_agent_identity(span.token(), agents).is_some(),
            )
        })
        .collect();
    let wrap_width = px((input_width - COMPOSER_INPUT_TEXT_INSET).max(1.0));
    let wrapped_rows = if tokens.is_empty() {
        let mut map = DisplayMap::new(font.clone(), px(font_size), Some(wrap_width));
        map.set_text(&Rope::from(draft), cx);
        map.wrap_row_count().max(1)
    } else {
        composer_wrapped_rows_with_tokens(draft, &tokens, wrap_width, &font, font_size, cx)
    };
    *probe = Some(ComposerDensityProbe {
        draft: draft.to_string(),
        tokens,
        input_width,
        font,
        font_size,
        wrapped_rows,
    });
    wrapped_rows
}

/// The height the composer surface asks for, before the morph glides to it.
///
/// A one-line draft is a single-row bar. Past one line the box is exactly what
/// the draft draws — one advance per wrapped row plus the input's own padding —
/// inside the row's insets, the control row and the surface's hairline. It
/// stops growing at the input's own row cap, where the textarea scrolls inside
/// a fixed surface. The trailing control column sets a taller floor
/// ([`COMPOSER_FULL_SURFACE_MIN_HEIGHT`]): the box must fit the stack it seats
/// in the corner, and until the draft is taller than that stack the column is
/// what keeps the box open. An expanded composer fills its parent instead and
/// asks for no height of its own.
pub(in crate::app) fn composer_surface_height(
    density: ComposerDensity,
    wrapped_rows: usize,
) -> f32 {
    match density {
        ComposerDensity::Slim => COMPOSER_SLIM_SURFACE_HEIGHT,
        ComposerDensity::Full => {
            let rows = wrapped_rows.clamp(2, COMPOSER_INPUT_MAX_ROWS);
            // The text the input has to draw, then the row's insets, the
            // control row and the surface's hairline. Deriving the height
            // from the text — rather than growing a fixed base — is what
            // keeps the band under the last line from being reserved twice.
            let text = rows as f32 * COMPOSER_INPUT_LINE_HEIGHT + COMPOSER_INPUT_VERTICAL_PADDING;
            let content = text.max(COMPOSER_TRAILING_STACK_HEIGHT);
            (content
                + COMPOSER_FULL_INPUT_ROW_VERTICAL_PADDING
                + COMPOSER_FULL_CONTROL_ROW_HEIGHT
                + COMPOSER_SURFACE_HAIRLINE)
                .max(COMPOSER_FULL_SURFACE_MIN_HEIGHT)
        }
    }
}

pub(in crate::app) fn composer_queue_surface_background(is_dark: bool) -> Hsla {
    theme::semantic_color("composer-queue", is_dark).opacity(COMPOSER_EXTENSION_SURFACE_OPACITY)
}

/// The height morph's key for one session's composer.
///
/// The renderer resolves the glide under this key, and the measurement the
/// surface parks under the same pane asks whether a glide is running before it
/// wakes anything. One spelling keeps the two halves talking about the same
/// entry; a second `format!` at the call site is how they drift apart.
pub(in crate::app) fn composer_surface_morph_key(session_id: Option<&str>) -> String {
    session_id.map_or_else(
        || "composer-surface@primary".to_string(),
        |id| format!("composer-surface@{id}"),
    )
}

/// Whether a parked Composer measurement has to ask for a repaint.
///
/// The bounds move on every frame of a height glide, so a surface that was
/// merely growing asked the workbench to repaint for each step as well. The
/// glide already drives the Composer's own frames, and that view reads the
/// parked measurement at the start of the render it makes — the extra request
/// only woke the sidebar, every pane and the transcript beside it, once per
/// step, for a change the frames in flight had already painted. The request is
/// held back while the glide runs and lands on the settled bounds.
pub(in crate::app) fn composer_measurement_wants_repaint(changed: bool, morph_key: &str) -> bool {
    changed && !motion::height_morph_in_flight(morph_key)
}

pub(in crate::app) fn composer_plan_progress_label(
    locale: locale::ResolvedLocale,
    current_step: usize,
    total_steps: usize,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!("Step {current_step} / {total_steps}"),
        locale::ResolvedLocale::ZhCn => format!("步骤 {current_step} / {total_steps}"),
        locale::ResolvedLocale::ZhTw => format!("步驟 {current_step} / {total_steps}"),
        _ => format!("Step {current_step} / {total_steps}"),
    }
}

pub(in crate::app) fn composer_plan_completed_steps_label(
    locale: locale::ResolvedLocale,
    completed_steps: usize,
    total_steps: usize,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!("{completed_steps} of {total_steps} completed"),
        locale::ResolvedLocale::ZhCn => format!("已完成 {completed_steps} / {total_steps}"),
        locale::ResolvedLocale::ZhTw => format!("已完成 {completed_steps} / {total_steps}"),
        _ => format!("{completed_steps} of {total_steps} completed"),
    }
}

pub(in crate::app) fn composer_plan_step_status_label(status: PlanStepStatus) -> &'static str {
    match status {
        PlanStepStatus::Pending => locale::text("Pending", "待处理", "待處理"),
        PlanStepStatus::Running => locale::text("Running", "进行中", "進行中"),
        PlanStepStatus::Completed => locale::text("Completed", "已完成", "已完成"),
        PlanStepStatus::Failed => locale::text("Failed", "失败", "失敗"),
    }
}

pub(in crate::app) fn composer_plan_identity(
    session_id: &VibexSessionId,
    plan: &AgentPlanProjection,
    items: &[TimelineItem],
) -> ComposerPlanIdentity {
    let plan_sequence = items
        .iter()
        .rev()
        .filter(|item| item.sequence > plan.turn_anchor_sequence && item.sequence <= plan.sequence)
        .find_map(|item| match &item.payload {
            TimelinePayload::Plan(plan) if !plan.steps.is_empty() => Some(item.sequence),
            _ => None,
        })
        .or_else(|| {
            items
                .iter()
                .filter(|item| {
                    item.sequence > plan.turn_anchor_sequence && item.sequence <= plan.sequence
                })
                .find_map(|item| match &item.payload {
                    TimelinePayload::TodoUpdate(todo) if !todo.items.is_empty() => {
                        Some(item.sequence)
                    }
                    _ => None,
                })
        })
        .unwrap_or(plan.sequence);

    ComposerPlanIdentity {
        session_id: session_id.as_str().to_string(),
        plan_sequence,
    }
}

pub(in crate::app) fn render_composer_plan_details(
    plan: &AgentPlanProjection,
    title: SharedString,
    completed_label: SharedString,
    surface_id: &'static str,
    width: Option<f32>,
    max_height: f32,
    cx: &App,
) -> AnyElement {
    // Clamp the scrolling element itself instead of a flex/percentage
    // viewport: inside this auto-height card those resolve to zero height or
    // full content height, while a max_h on the scroll container gives it a
    // real box to scroll within. Same idiom as the queued-message preview.
    let mut step_list = v_flex()
        .id(SharedString::from(format!(
            "composer-plan-steps-{surface_id}"
        )))
        .w_full()
        .max_h(px(max_height - 74.0))
        .overflow_y_scroll();
    for (index, step) in plan.steps.iter().enumerate() {
        let icon = match step.status {
            PlanStepStatus::Pending => div()
                .size(px(14.0))
                .rounded_full()
                .border_1()
                .border_color(cx.theme().muted_foreground.opacity(0.50))
                .into_any_element(),
            PlanStepStatus::Running => ProgressCircle::new(format!(
                "composer-plan-{surface_id}-running-{}-{index}",
                plan.turn_anchor_sequence
            ))
            .loading(true)
            .color(cx.theme().primary)
            .size(px(22.0))
            .into_any_element(),
            PlanStepStatus::Completed => Icon::new(IconName::CircleCheck)
                .size(px(17.0))
                .text_color(cx.theme().success)
                .into_any_element(),
            PlanStepStatus::Failed => Icon::new(IconName::CircleX)
                .size(px(17.0))
                .text_color(cx.theme().danger)
                .into_any_element(),
        };
        step_list = step_list.child(
            h_flex()
                .w_full()
                .min_w_0()
                .min_h(px(34.0))
                .items_start()
                .gap_2()
                .py_1()
                .child(
                    div()
                        .w(px(18.0))
                        .h(px(20.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .whitespace_normal()
                        .text_sm()
                        .line_height(gpui::relative(1.5))
                        .text_color(if step.status == PlanStepStatus::Pending {
                            cx.theme().muted_foreground
                        } else {
                            cx.theme().popover_foreground
                        })
                        .child(step.title.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .pt(px(2.0))
                        .text_xs()
                        .text_color(match step.status {
                            PlanStepStatus::Running => cx.theme().primary,
                            PlanStepStatus::Completed => cx.theme().success,
                            PlanStepStatus::Failed => cx.theme().danger,
                            PlanStepStatus::Pending => cx.theme().muted_foreground,
                        })
                        .child(composer_plan_step_status_label(step.status)),
                ),
        );
    }

    v_flex()
        .w_full()
        .when_some(width, |this, width| this.w(px(width)))
        .max_h(px(max_height))
        .gap_2()
        .p_2()
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(
                    Icon::default()
                        .path("icons/vibex/list-checks.svg")
                        .size(px(16.0))
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .font_medium()
                        .child(title),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(completed_label),
                ),
        )
        .child(div().w_full().h(px(1.0)).bg(cx.theme().border))
        .child(step_list)
        .into_any_element()
}

pub(in crate::app) fn partition_terminal_sessions(
    terminals: Vec<TerminalSession>,
    composer_terminal_ids: &[String],
) -> (Vec<TerminalSession>, Vec<TerminalSession>) {
    let composer_ids = composer_terminal_ids
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    terminals
        .into_iter()
        .partition(|terminal| composer_ids.contains(terminal.id.as_str()))
}

pub(in crate::app) fn terminal_tab_title(
    terminal: &TerminalSession,
    overrides: &BTreeMap<String, String>,
) -> String {
    overrides
        .get(terminal.id.as_str())
        .map(|title| title.trim())
        .filter(|title| !title.is_empty())
        .unwrap_or(&terminal.title)
        .to_string()
}

pub(in crate::app) fn order_terminal_sessions(
    mut terminals: Vec<TerminalSession>,
    order: &[String],
) -> Vec<TerminalSession> {
    let positions = order
        .iter()
        .enumerate()
        .map(|(index, terminal_id)| (terminal_id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    terminals.sort_by_key(|terminal| {
        positions
            .get(terminal.id.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });
    terminals
}

pub(in crate::app) fn terminal_shell_label(shell: &str) -> String {
    std::path::Path::new(shell)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(shell)
        .to_string()
}

pub(in crate::app) fn composer_terminal_shell_options(
    current_shell: Option<&str>,
) -> Vec<(String, String)> {
    let mut options = available_shells();
    if let Some(current_shell) = current_shell
        .map(str::trim)
        .filter(|shell| !shell.is_empty())
        && !options.iter().any(|(_, path)| path == current_shell)
    {
        options.insert(
            0,
            (
                terminal_shell_label(current_shell),
                current_shell.to_string(),
            ),
        );
    }
    options
}

pub(in crate::app) fn toggle_exclusive_overlay(
    target_open: bool,
    competing_open: bool,
) -> (bool, bool) {
    let target_open = !target_open;
    (target_open, competing_open && !target_open)
}

pub(in crate::app) fn resolved_right_rail_overlay_open(
    right_rail_docked: bool,
    right_rail_requested_open: bool,
    right_rail_suppressed: bool,
    preview_overlay_open: bool,
) -> bool {
    !right_rail_docked
        && right_rail_requested_open
        && !right_rail_suppressed
        && !preview_overlay_open
}

pub(in crate::app) fn resized_right_panel_width(
    start_width: f32,
    start_window_x: f32,
    window_x: f32,
    min_width: f32,
    max_width: f32,
) -> f32 {
    (start_width - (window_x - start_window_x))
        .round()
        .clamp(min_width, max_width)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct WorkbenchAutoCollapseState {
    pub(in crate::app) sidebar: bool,
}

pub(in crate::app) fn calculate_workbench_auto_collapse(
    viewport_width: u32,
    sidebar_open: bool,
    right_rail_open: bool,
    preview_side_open: bool,
    sidebar_width: f32,
    right_rail_width: f32,
) -> WorkbenchAutoCollapseState {
    let right_rail_required_width = if right_rail_open {
        right_rail_width
    } else {
        RIGHT_ACTIVITY_BAR_WIDTH
    };
    let preview_required_width = if preview_side_open {
        PREVIEW_PANEL_MIN_WIDTH
    } else {
        0.0
    };
    let minimum_center_width = if preview_side_open {
        WORKBENCH_PREVIEW_MIN_CENTER_WIDTH
    } else {
        WORKBENCH_MIN_CENTER_WIDTH
    };
    let occupied_width = if sidebar_open { sidebar_width } else { 0.0 }
        + right_rail_required_width
        + preview_required_width;
    let sidebar = sidebar_open && viewport_width as f32 - occupied_width < minimum_center_width;

    WorkbenchAutoCollapseState { sidebar }
}

/// The width the workbench column keeps beside the docked editor panel.
///
/// Full screen hands the panel the whole column on top of its own docked slot:
/// the panel keeps its host and its right edge, so its left seam travels across
/// the column instead — right-to-left on the way out, left-to-right on the way
/// back in. What the sweep stops short of is what stays put beside it: the
/// sidebar, the right rail, and the activity bar.
pub(in crate::app) fn workbench_column_width(
    viewport_width: u32,
    sidebar_width: Option<f32>,
    preview_width: Option<f32>,
    right_rail_width: Option<f32>,
    activity_bar: bool,
) -> f32 {
    let reserved = sidebar_width.unwrap_or(0.0)
        + preview_width.unwrap_or(0.0)
        + right_rail_width.unwrap_or(0.0)
        + if activity_bar {
            RIGHT_ACTIVITY_BAR_WIDTH
        } else {
            0.0
        };
    (viewport_width as f32 - reserved).max(0.0)
}

/// The workbench column drawn empty: the panel's slot owns it.
pub(in crate::app) fn empty_center_content() -> AnyElement {
    div().size_full().min_w_0().min_h_0().into_any_element()
}

pub(in crate::app) fn right_rail_mode_from_activity_id(activity_id: Option<&str>) -> RightRailMode {
    match activity_id {
        Some("rail_plugin_system_git") => RightRailMode::Git,
        _ => RightRailMode::Files,
    }
}

pub(in crate::app) fn right_rail_activity_id(mode: RightRailMode) -> &'static str {
    match mode {
        RightRailMode::Files => "rail_plugin_system_files",
        RightRailMode::Git => "rail_plugin_system_git",
    }
}

pub(in crate::app) fn route_right_rail_activity_id(value: &str) -> Option<String> {
    match value.trim() {
        "" => None,
        "files" => Some(right_rail_activity_id(RightRailMode::Files).to_string()),
        "git" => Some(right_rail_activity_id(RightRailMode::Git).to_string()),
        value => Some(value.to_string()),
    }
}

pub(in crate::app) fn right_rail_mode_icon(mode: RightRailMode) -> Icon {
    match mode {
        RightRailMode::Files => Icon::new(IconName::Folder),
        RightRailMode::Git => Icon::default().path("icons/vibex/git-branch.svg"),
    }
}

pub(in crate::app) fn right_rail_activity_button(id: impl Into<ElementId>, icon: Icon) -> Button {
    Button::new(id)
        .ghost()
        .size(px(RIGHT_ACTIVITY_BUTTON_SIZE))
        .icon(icon)
}

pub(in crate::app) fn right_rail_plugin_activity_button(
    id: impl Into<ElementId>,
    custom_icon: Option<crate::plugin_slots::PluginSlotIcon>,
) -> Button {
    match custom_icon {
        Some(crate::plugin_slots::PluginSlotIcon::MonochromeSvg(svg_bytes)) => {
            right_rail_activity_button(id, Icon::default().data(&svg_bytes))
        }
        Some(colored_icon) => Button::new(id)
            .ghost()
            .size(px(RIGHT_ACTIVITY_BUTTON_SIZE))
            .p_0()
            .child(crate::plugin_slots::render_colored_plugin_slot_icon(
                colored_icon,
                18.0,
                4.5,
            )),
        None => right_rail_activity_button(id, Icon::default().path("icons/vibex/puzzle.svg")),
    }
}

/// One button in the right rail's activity bar.
///
/// The ids are the keys of the persisted activity order, so they must stay
/// stable: a button that changes its id loses its place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::app) enum RightRailActivity {
    Editor,
    Files,
    Git,
    ChildAgents,
    SideChat,
    Computer,
    Phone,
}

impl RightRailActivity {
    /// Every button, in the order a fresh install shows them.
    ///
    /// The rail carries panel toggles only. The terminal and the embedded
    /// browser are preview surfaces, not rail panels, so they open from the
    /// editor panel's own tool menus instead of from here.
    pub(in crate::app) const ALL: [Self; 7] = [
        Self::Editor,
        Self::Files,
        Self::Git,
        Self::ChildAgents,
        Self::SideChat,
        Self::Computer,
        Self::Phone,
    ];

    pub(in crate::app) fn id(self) -> &'static str {
        match self {
            Self::Editor => "rail_activity_editor",
            Self::Files => right_rail_activity_id(RightRailMode::Files),
            Self::Git => right_rail_activity_id(RightRailMode::Git),
            Self::ChildAgents => "rail_activity_child_agents",
            Self::SideChat => "rail_activity_side_chat",
            Self::Computer => "rail_activity_computer",
            Self::Phone => "rail_activity_phone",
        }
    }

    pub(in crate::app) fn icon(self) -> Icon {
        match self {
            Self::Editor => Icon::default().path("icons/vibex/sidebar-right.svg"),
            Self::Files => right_rail_mode_icon(RightRailMode::Files),
            Self::Git => right_rail_mode_icon(RightRailMode::Git),
            Self::ChildAgents => Icon::new(IconName::Bot),
            Self::SideChat => Icon::default().path("icons/vibex/message-square.svg"),
            Self::Computer => Icon::default().path("icons/vibex/monitor.svg"),
            Self::Phone => Icon::default().path("icons/vibex/smartphone.svg"),
        }
    }
}

/// One draggable slot in the right-rail activity bar: either a built-in
/// workbench activity or an enabled `RightRail` plugin view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum RightRailBarItem {
    Builtin(RightRailActivity),
    Plugin(crate::plugin_slots::PluginSlotKey),
}

impl RightRailBarItem {
    pub(in crate::app) fn id(&self) -> String {
        match self {
            Self::Builtin(activity) => activity.id().to_string(),
            Self::Plugin(key) => key.persisted_id(),
        }
    }
}

/// Which side of the button under the pointer a dragged activity would land on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum RightRailActivityDropPosition {
    Before,
    After,
}

/// The place a dragged activity button would land.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct RightRailActivityDropTarget {
    pub(in crate::app) item: RightRailBarItem,
    pub(in crate::app) position: RightRailActivityDropPosition,
}

/// An activity button (built-in or installed plugin) being dragged along the bar.
#[derive(Clone)]
pub(in crate::app) struct RightRailActivityDrag {
    pub(in crate::app) item: RightRailBarItem,
    pub(in crate::app) plugin_icon: Option<crate::plugin_slots::PluginSlotIcon>,
}

impl Render for RightRailActivityDrag {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let icon_el: AnyElement = match &self.item {
            RightRailBarItem::Builtin(activity) => activity
                .icon()
                .size(px(RIGHT_ACTIVITY_BUTTON_SIZE * 0.75))
                .into_any_element(),
            RightRailBarItem::Plugin(_) => match self.plugin_icon.clone() {
                Some(crate::plugin_slots::PluginSlotIcon::MonochromeSvg(svg_bytes)) => {
                    Icon::default()
                        .data(&svg_bytes)
                        .size(px(RIGHT_ACTIVITY_BUTTON_SIZE * 0.75))
                        .into_any_element()
                }
                Some(colored_icon) => {
                    crate::plugin_slots::render_colored_plugin_slot_icon(colored_icon, 18.0, 4.5)
                }
                None => Icon::default()
                    .path("icons/vibex/puzzle.svg")
                    .size(px(RIGHT_ACTIVITY_BUTTON_SIZE * 0.75))
                    .into_any_element(),
            },
        };
        div()
            .size(px(RIGHT_ACTIVITY_BUTTON_SIZE))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .border_1()
            .border_color(cx.theme().drag_border)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .shadow_lg()
            .opacity(0.94)
            .child(icon_el)
    }
}

/// The insertion line a dragged activity draws against the button it would land
/// beside.
pub(in crate::app) fn right_rail_activity_drop_line(
    position: RightRailActivityDropPosition,
    cx: &App,
) -> AnyElement {
    div()
        .absolute()
        .left(px(4.0))
        .right(px(4.0))
        .h(px(2.0))
        .rounded_full()
        .bg(cx.theme().primary)
        .when(position == RightRailActivityDropPosition::Before, |this| {
            this.top(px(-2.0))
        })
        .when(position == RightRailActivityDropPosition::After, |this| {
            this.bottom(px(-2.0))
        })
        .into_any_element()
}

pub(in crate::app) fn resolved_right_rail_bar_order(
    persisted: &[String],
    plugin_keys: &[crate::plugin_slots::PluginSlotKey],
) -> Vec<RightRailBarItem> {
    let mut order = Vec::with_capacity(RightRailActivity::ALL.len() + plugin_keys.len());
    for id in persisted {
        if let Some(activity) = RightRailActivity::ALL
            .into_iter()
            .find(|activity| activity.id() == id)
        {
            let item = RightRailBarItem::Builtin(activity);
            if !order.contains(&item) {
                order.push(item);
            }
            continue;
        }
        if let Some(key) = plugin_keys.iter().find(|key| key.persisted_id() == *id) {
            let item = RightRailBarItem::Plugin(key.clone());
            if !order.contains(&item) {
                order.push(item);
            }
        }
    }
    for activity in RightRailActivity::ALL {
        let item = RightRailBarItem::Builtin(activity);
        if !order.contains(&item) {
            order.push(item);
        }
    }
    for key in plugin_keys {
        let item = RightRailBarItem::Plugin(key.clone());
        if !order.contains(&item) {
            order.push(item);
        }
    }
    order
}

/// Moves `dragged` beside `target` across the unified built-in + plugin order,
/// preserving persisted `plugin:*` positions for inactive or remote-authority
/// plugins while dropping retired built-in activity IDs.
pub(in crate::app) fn reordered_right_rail_bar_ids(
    persisted: &[String],
    current_items: &[RightRailBarItem],
    dragged: &RightRailBarItem,
    target: &RightRailBarItem,
    position: RightRailActivityDropPosition,
) -> Vec<String> {
    let active_ids: Vec<String> = current_items.iter().map(RightRailBarItem::id).collect();
    let mut ids: Vec<String> = Vec::with_capacity(active_ids.len() + persisted.len());
    for id in persisted {
        if (active_ids.contains(id) || id.starts_with("plugin:")) && !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    for id in active_ids {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let dragged_id = dragged.id();
    let target_id = target.id();
    if dragged_id == target_id {
        return ids;
    }
    let Some(from) = ids.iter().position(|id| *id == dragged_id) else {
        return ids;
    };
    let moved = ids.remove(from);
    let Some(target_idx) = ids.iter().position(|id| *id == target_id) else {
        ids.insert(from, moved);
        return ids;
    };
    let insert_at = match position {
        RightRailActivityDropPosition::Before => target_idx,
        RightRailActivityDropPosition::After => target_idx + 1,
    };
    ids.insert(insert_at, moved);
    ids
}

/// The activity bar buttons in the reader's order.
///
/// The persisted order leads; a button it does not name — a fresh install, or
/// one that predates the button — keeps its built-in place after the named
/// ones.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::app) fn resolved_right_rail_activity_order(
    persisted: &[String],
) -> Vec<RightRailActivity> {
    let mut order = Vec::with_capacity(RightRailActivity::ALL.len());
    for id in persisted {
        if let Some(activity) = RightRailActivity::ALL
            .into_iter()
            .find(|activity| activity.id() == id)
            && !order.contains(&activity)
        {
            order.push(activity);
        }
    }
    for activity in RightRailActivity::ALL {
        if !order.contains(&activity) {
            order.push(activity);
        }
    }
    order
}

/// Moves `dragged` beside `target`, returning the bar's new order.
#[cfg_attr(not(test), allow(dead_code))]
pub(in crate::app) fn reordered_right_rail_activities(
    order: &[RightRailActivity],
    dragged: RightRailActivity,
    target: RightRailActivity,
    position: RightRailActivityDropPosition,
) -> Vec<RightRailActivity> {
    let mut order = order.to_vec();
    if dragged == target {
        return order;
    }
    let Some(from) = order.iter().position(|activity| *activity == dragged) else {
        return order;
    };
    order.remove(from);
    let mut to = order
        .iter()
        .position(|activity| *activity == target)
        .unwrap_or(order.len());
    if position == RightRailActivityDropPosition::After {
        to += 1;
    }
    order.insert(to, dragged);
    order
}

pub(in crate::app) fn git_activity_badge(count: u32, cx: &Context<VibexWorkbench>) -> AnyElement {
    div()
        .absolute()
        .top(px(-4.0))
        .right(px(-4.0))
        .min_w(px(16.0))
        .h(px(16.0))
        .px_1()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(cx.theme().success.opacity(0.10))
        .text_color(cx.theme().success)
        .font_family(cx.theme().mono_font_family.clone())
        .text_xs()
        .font_semibold()
        .child(count.to_string())
        .into_any_element()
}

pub(in crate::app) fn toggled_sidebar_display(
    docked: bool,
    requested_open: bool,
    drawer_open: bool,
) -> SidebarDisplayState {
    if drawer_open {
        SidebarDisplayState {
            requested_open,
            drawer_open: false,
        }
    } else if docked {
        SidebarDisplayState {
            requested_open: !requested_open,
            drawer_open: false,
        }
    } else {
        SidebarDisplayState {
            requested_open: true,
            drawer_open: true,
        }
    }
}

pub(in crate::app) fn sidebar_display_after_navigation(
    requested_open: bool,
    hover_preview_open: bool,
) -> SidebarDisplayState {
    SidebarDisplayState {
        requested_open: requested_open && !hover_preview_open,
        drawer_open: false,
    }
}

pub(in crate::app) fn sidebar_floating_width(viewport_width: u32) -> f32 {
    (viewport_width as f32 * SIDEBAR_FLOATING_VIEWPORT_RATIO).min(SIDEBAR_FLOATING_MAX_WIDTH)
}

pub(in crate::app) fn session_content_max_width(mode: SessionContentWidthMode) -> Option<f32> {
    match mode {
        SessionContentWidthMode::Narrow => Some(AGENT_CONTENT_NARROW_MAX_WIDTH),
        SessionContentWidthMode::Standard => Some(AGENT_CONTENT_STANDARD_MAX_WIDTH),
        SessionContentWidthMode::Full => None,
    }
}

/// The horizontal insets one session surface keeps between its content columns
/// and the pane edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct SessionContentInsets {
    /// Inset from each pane edge. Both sides match, so the content column stays
    /// centered in its pane whichever cap the session sets, and the rail lives
    /// inside the left one.
    pub(in crate::app) horizontal: f32,
    /// Whether the turn preview rail fits inside the left inset and therefore
    /// stays visible instead of revealing itself on hover.
    pub(in crate::app) rail_pinned: bool,
}

/// Resolves the session content insets for a pane.
///
/// A rail-enabled session reserves the rail's lane in both insets: the rail
/// takes the left one, and the content column stays centered instead of drifting
/// right. Both insets are given back — the rail with them, which then reveals on
/// hover from the pane edge — as soon as the content column would fall under
/// [`AGENT_SESSION_CONTENT_MIN_WIDTH_PX`], and the base inset follows when even
/// that does not fit. A full-width session is inset exactly like a capped one,
/// which is what keeps every content width mode off the pane edge.
pub(in crate::app) fn session_content_insets(
    pane_width: Option<f32>,
    inset: f32,
    rail_enabled: bool,
) -> SessionContentInsets {
    let inset = if inset.is_finite() && inset > 0.0 {
        inset
    } else {
        AGENT_TIMELINE_LIST_PADDING_X_PX
    };
    let rail_inset =
        (AGENT_TURN_PREVIEW_RAIL_WIDTH + AGENT_TURN_PREVIEW_RAIL_CONTENT_GAP_PX).max(inset);
    let Some(pane_width) = pane_width.filter(|width| width.is_finite() && *width > 0.0) else {
        // Before the first layout reports the pane, assume the comfortable case:
        // the first paint then matches the one after it instead of flashing an
        // edge-to-edge column.
        return SessionContentInsets {
            horizontal: if rail_enabled { rail_inset } else { inset },
            rail_pinned: rail_enabled,
        };
    };
    if rail_enabled && pane_width >= rail_inset * 2.0 + AGENT_SESSION_CONTENT_MIN_WIDTH_PX {
        SessionContentInsets {
            horizontal: rail_inset,
            rail_pinned: true,
        }
    } else if pane_width >= inset * 2.0 + AGENT_SESSION_CONTENT_MIN_WIDTH_PX {
        SessionContentInsets {
            horizontal: inset,
            rail_pinned: false,
        }
    } else {
        SessionContentInsets {
            horizontal: 0.0,
            rail_pinned: false,
        }
    }
}

/// The row's content box after the list's rem-scaled inset and session cap.
/// Pane resizing above the cap changes centering, but cannot change wrapping.
pub(in crate::app) fn timeline_content_width(
    pane_width: Option<f32>,
    content_max_width: Option<f32>,
    list_inset: f32,
) -> f32 {
    pane_width
        .filter(|width| width.is_finite() && *width > 0.0)
        .map(|width| (width - list_inset * 2.0).max(1.0))
        .or(content_max_width)
        .unwrap_or(AGENT_CONTENT_STANDARD_MAX_WIDTH)
        .min(content_max_width.unwrap_or(f32::INFINITY))
}

/// The definite width a user message body may wrap at, in pixels.
///
/// The pill hugs its content, so taffy resolves its height from an intrinsic
/// pass that can wrap the body at a different width than the content box the
/// text finally paints in. When the intrinsic pass wraps wider, the pill ends
/// up a wrapped line short and the library's content surface clips that line.
/// Capping the body at the width the pill settles on keeps the measured height
/// and the painted wrap at one width, which is what the cap guarantees: the
/// body's width is `min(max-content, cap)` in every pass.
///
/// The row sits inside `inset` on each side, so the cap has to be taken from the
/// same content box the row is painted in — see
/// [`session_content_insets`].
///
/// `None` means the width is unknown — the timeline has not reported its first
/// layout yet, or the child-agent panel owns its own width — and the body stays
/// unconstrained, exactly as it was before the cap existed.
pub(in crate::app) fn user_message_body_max_width_for_inset(
    timeline_width: f32,
    content_max_width: Option<f32>,
    inset: f32,
    pill_horizontal_inset: f32,
) -> Option<f32> {
    if !timeline_width.is_finite() || timeline_width <= 0.0 {
        return None;
    }
    let row_width = (timeline_width - inset * 2.0).min(content_max_width.unwrap_or(f32::INFINITY));
    // One pixel of slack keeps the cap inside the content box once taffy
    // rounds the fractional percentage widths on the way down.
    let body_width = row_width * USER_MESSAGE_COLUMN_WIDTH_RATIO - pill_horizontal_inset - 1.0;
    (body_width >= USER_MESSAGE_BODY_MIN_MAX_WIDTH_PX).then_some(body_width)
}

pub(in crate::app) fn user_message_body_max_width(
    timeline_width: f32,
    content_max_width: Option<f32>,
    inset: f32,
) -> Option<f32> {
    user_message_body_max_width_for_inset(
        timeline_width,
        content_max_width,
        inset,
        USER_MESSAGE_PILL_HORIZONTAL_INSET_PX,
    )
}

pub(in crate::app) fn bot_delegated_user_message_body_max_width(
    timeline_width: f32,
    content_max_width: Option<f32>,
    inset: f32,
) -> Option<f32> {
    user_message_body_max_width_for_inset(
        timeline_width,
        content_max_width,
        inset,
        BOT_DELEGATED_USER_MESSAGE_PILL_HORIZONTAL_INSET_PX,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct FoldedUserMessageBody<'a> {
    pub(in crate::app) preview: &'a str,
    pub(in crate::app) hidden_lines: usize,
    pub(in crate::app) hidden_chars: usize,
}

/// Splits a long user message into its collapsed preview and hidden counts.
///
/// Short messages return `None` so ordinary prompts never render a fold toggle.
pub(in crate::app) fn folded_user_message_body(body: &str) -> Option<FoldedUserMessageBody<'_>> {
    let trimmed_end = body.trim_end();
    if trimmed_end.is_empty() {
        return None;
    }
    let total_lines = trimmed_end.lines().count();
    let total_chars = trimmed_end.chars().count();
    if total_lines <= USER_MESSAGE_FOLD_TRIGGER_LINES
        && total_chars <= USER_MESSAGE_FOLD_TRIGGER_CHARS
    {
        return None;
    }

    let mut line_breaks = 0usize;
    let mut char_count = 0usize;
    let mut cut_byte = trimmed_end.len();
    let mut stopped_by_chars = false;
    for (byte_idx, ch) in trimmed_end.char_indices() {
        if ch == '\n' {
            line_breaks += 1;
            if line_breaks >= USER_MESSAGE_FOLD_PREVIEW_LINES {
                cut_byte = byte_idx;
                break;
            }
        }
        char_count += 1;
        if char_count >= USER_MESSAGE_FOLD_PREVIEW_CHARS {
            cut_byte = byte_idx + ch.len_utf8();
            stopped_by_chars = true;
            break;
        }
    }

    if cut_byte >= trimmed_end.len() {
        return None;
    }

    if stopped_by_chars {
        let prefix = &trimmed_end[..cut_byte];
        let min_line_break_chars = USER_MESSAGE_FOLD_PREVIEW_CHARS / 2;
        if let Some(newline_idx) = prefix.rfind('\n')
            && prefix[..newline_idx].chars().count() >= min_line_break_chars
        {
            cut_byte = newline_idx;
        } else if let Some(ws_idx) = prefix.rfind(char::is_whitespace)
            && prefix[..ws_idx].chars().count() >= (USER_MESSAGE_FOLD_PREVIEW_CHARS * 3) / 4
        {
            cut_byte = ws_idx;
        }
    }

    let preview = trimmed_end[..cut_byte].trim_end();
    if preview.is_empty() {
        return None;
    }
    let tail = trimmed_end[cut_byte..].trim_start_matches(['\r', '\n']);
    let hidden_chars = tail.trim().chars().count();
    if hidden_chars == 0 {
        return None;
    }
    let hidden_lines = tail.lines().count();
    if hidden_lines < USER_MESSAGE_FOLD_MIN_HIDDEN_LINES
        && hidden_chars < USER_MESSAGE_FOLD_MIN_HIDDEN_CHARS
    {
        return None;
    }

    Some(FoldedUserMessageBody {
        preview,
        hidden_lines,
        hidden_chars,
    })
}

pub(in crate::app) fn user_message_fold_toggle_label(
    revealed: bool,
    hidden_lines: usize,
    hidden_chars: usize,
) -> SharedString {
    if revealed {
        return locale::text("Show less", "收起", "收起").into();
    }
    if hidden_lines >= 2 {
        match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("展开全部 · 还有 {hidden_lines} 行").into(),
            locale::ResolvedLocale::ZhTw => format!("展開全部 · 還有 {hidden_lines} 行").into(),
            _ => format!("Show more · {hidden_lines} more lines").into(),
        }
    } else {
        match locale::current_locale() {
            locale::ResolvedLocale::ZhCn => format!("展开全部 · 还有 {hidden_chars} 字").into(),
            locale::ResolvedLocale::ZhTw => format!("展開全部 · 還有 {hidden_chars} 字").into(),
            _ => format!("Show more · {hidden_chars} more chars").into(),
        }
    }
}

pub(in crate::app) fn sidebar_panel_max_width(viewport_width: u32) -> f32 {
    (viewport_width as f32 * SIDEBAR_PANEL_VIEWPORT_RATIO)
        .clamp(SIDEBAR_PANEL_MIN_WIDTH, SIDEBAR_PANEL_MAX_WIDTH)
}

pub(in crate::app) fn clamp_sidebar_panel_width(width: f32, viewport_width: u32) -> f32 {
    width.round().clamp(
        SIDEBAR_PANEL_MIN_WIDTH,
        sidebar_panel_max_width(viewport_width),
    )
}

pub(in crate::app) fn right_rail_panel_max_width(viewport_width: u32) -> f32 {
    (viewport_width as f32 * RIGHT_RAIL_PANEL_VIEWPORT_RATIO)
        .clamp(RIGHT_RAIL_PANEL_MIN_WIDTH, RIGHT_RAIL_PANEL_MAX_WIDTH)
}

pub(in crate::app) fn docked_right_rail_content_width(total_width: f32) -> f32 {
    (total_width - RIGHT_ACTIVITY_BAR_WIDTH).max(0.0)
}

/// The narrowest a docked preview panel may be drawn.
///
/// The shell reserves `preview_min_width` for the panel, and a Medium window
/// reserves less than the panel's own floor. Taking the smaller of the two puts
/// the seam's lower bound on the width the panel is actually drawn at, instead
/// of advertising a minimum the panel ignores.
pub(in crate::app) fn preview_panel_min_width(preview_min_width: f32) -> f32 {
    PREVIEW_PANEL_MIN_WIDTH.min(preview_min_width)
}

/// The width range the preview panel's left seam may drag within.
///
/// The panel's ceiling is what the session page leaves it: every drag keeps the
/// conversation at least `WORKBENCH_PREVIEW_MIN_CENTER_WIDTH` wide, so pulling
/// the seam across the window can never starve the timeline the panel sits
/// next to. There is no second ceiling — a fixed cap or a share of the
/// viewport would stop the editor short of the width the window can actually
/// give it.
pub(in crate::app) fn preview_panel_width_limits(
    viewport_width: f32,
    preview_min_width: f32,
    sidebar_width: f32,
    right_edge_width: f32,
) -> (f32, f32) {
    let minimum = preview_panel_min_width(preview_min_width);
    let maximum =
        (viewport_width - sidebar_width - right_edge_width - WORKBENCH_PREVIEW_MIN_CENTER_WIDTH)
            .floor()
            .max(minimum);
    (minimum, maximum)
}

/// The width a docked preview panel renders at for a stored preference.
pub(in crate::app) fn resolved_preview_panel_width(
    stored_width: f32,
    viewport_width: f32,
    preview_min_width: f32,
    sidebar_width: f32,
    right_edge_width: f32,
) -> f32 {
    let (minimum, maximum) = preview_panel_width_limits(
        viewport_width,
        preview_min_width,
        sidebar_width,
        right_edge_width,
    );
    stored_width.clamp(minimum, maximum)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct SidebarAnimationState {
    pub(in crate::app) from_value: f32,
    pub(in crate::app) target_value: f32,
    pub(in crate::app) from_opacity: f32,
    pub(in crate::app) target_opacity: f32,
    pub(in crate::app) render_child: bool,
    pub(in crate::app) hide_scheduled: bool,
    pub(in crate::app) hide_request: u64,
    /// The tween's own landing. The endpoints stay apart until a timer clears
    /// them, so `is_travelling` answers "is the pane still moving?" for a caller
    /// that has to draw something underneath the sweep.
    pub(in crate::app) settle_scheduled: bool,
    pub(in crate::app) settle_request: u64,
}

impl SidebarAnimationState {
    pub(in crate::app) fn new(visible_value: f32, hidden_value: f32, visible: bool) -> Self {
        let target_value = if visible { visible_value } else { hidden_value };
        let target_opacity = if visible { 1.0 } else { 0.0 };
        Self {
            from_value: target_value,
            target_value,
            from_opacity: target_opacity,
            target_opacity,
            render_child: visible,
            hide_scheduled: false,
            hide_request: 0,
            settle_scheduled: false,
            settle_request: 0,
        }
    }

    /// Whether the pane is between two widths, rather than resting on one.
    pub(in crate::app) fn is_travelling(&self) -> bool {
        self.from_value != self.target_value || self.from_opacity != self.target_opacity
    }

    pub(in crate::app) fn needs_update(
        &self,
        visible_value: f32,
        hidden_value: f32,
        visible: bool,
        animate: bool,
    ) -> bool {
        let target_value = if visible { visible_value } else { hidden_value };
        let child_state_changed = if visible {
            !self.render_child || self.hide_scheduled
        } else if animate {
            self.render_child && !self.hide_scheduled
        } else {
            self.render_child
        };
        self.target_value != target_value || child_state_changed
    }

    pub(in crate::app) fn update_target(
        &mut self,
        visible_value: f32,
        hidden_value: f32,
        visible: bool,
        animate: bool,
    ) -> Option<u64> {
        let target_value = if visible { visible_value } else { hidden_value };
        let target_opacity = if visible { 1.0 } else { 0.0 };

        if !animate {
            self.from_value = target_value;
            self.target_value = target_value;
            self.from_opacity = target_opacity;
            self.target_opacity = target_opacity;
            self.render_child = visible;
            if self.hide_scheduled {
                self.hide_request = self.hide_request.wrapping_add(1);
            }
            self.hide_scheduled = false;
            // Landing on the spot leaves nothing for a settle to clear.
            self.settle_scheduled = false;
            self.settle_request = self.settle_request.wrapping_add(1);
            return None;
        }

        if self.target_value != target_value || self.target_opacity != target_opacity {
            self.from_value = self.target_value;
            self.target_value = target_value;
            self.from_opacity = self.target_opacity;
            self.target_opacity = target_opacity;
            // A new tween travels on its own clock; the timer watching the old
            // one is answered by the bumped request.
            self.settle_scheduled = false;
            self.settle_request = self.settle_request.wrapping_add(1);
        }

        if visible {
            self.render_child = true;
            if self.hide_scheduled {
                self.hide_request = self.hide_request.wrapping_add(1);
            }
            self.hide_scheduled = false;
            None
        } else if self.render_child && !self.hide_scheduled {
            self.hide_scheduled = true;
            self.hide_request = self.hide_request.wrapping_add(1);
            Some(self.hide_request)
        } else {
            None
        }
    }

    pub(in crate::app) fn finish_hide(&mut self, request: u64) -> bool {
        if self.render_child
            && self.hide_scheduled
            && self.hide_request == request
            && self.target_opacity == 0.0
        {
            self.render_child = false;
            self.hide_scheduled = false;
            self.from_value = self.target_value;
            self.from_opacity = self.target_opacity;
            self.settle_scheduled = false;
            self.settle_request = self.settle_request.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Ask for the tween's landing once its duration has run.
    ///
    /// A closing pane is left to its hide timer, which already clears the
    /// endpoints when it unmounts the child.
    pub(in crate::app) fn schedule_settle(&mut self) -> Option<u64> {
        if self.settle_scheduled || self.hide_scheduled || !self.is_travelling() {
            return None;
        }
        self.settle_scheduled = true;
        self.settle_request = self.settle_request.wrapping_add(1);
        Some(self.settle_request)
    }

    pub(in crate::app) fn finish_settle(&mut self, request: u64) -> bool {
        if self.settle_scheduled && self.settle_request == request {
            self.settle_scheduled = false;
            self.from_value = self.target_value;
            self.from_opacity = self.target_opacity;
            true
        } else {
            false
        }
    }
}

/// Content fingerprint of the sidebar tree. Compact clients echo it back with
/// a drag so a layout that changed on the Desktop in the meantime rejects the
/// stale move instead of silently reordering something else.
///
/// The rule itself lives in [`SidebarOrganizationView::refresh_revision`], so
/// a shell that owns the runtime without a Desktop attached (the
/// character-grid client) fingerprints the same arrangement identically.
pub(in crate::app) fn sidebar_organization_revision(view: &mut SidebarOrganizationView) {
    view.refresh_revision();
}

pub(in crate::app) fn sidebar_mutation_error(
    rejection: SidebarMutationRejection,
) -> vibex_core::VibexError {
    vibex_core::VibexError::validation(rejection.stable_code(), rejection.message())
}

pub(in crate::app) fn remote_sidebar_item_ref(
    item: &SidebarOrganizationItem,
) -> vibex_core::RemoteSidebarItemRef {
    match item {
        SidebarOrganizationItem::Folder(id) => vibex_core::RemoteSidebarItemRef {
            kind: vibex_core::RemoteSidebarItemKind::Folder,
            id: id.clone(),
        },
        SidebarOrganizationItem::Project(id) => vibex_core::RemoteSidebarItemRef {
            kind: vibex_core::RemoteSidebarItemKind::Project,
            id: id.clone(),
        },
        SidebarOrganizationItem::Session(id) => vibex_core::RemoteSidebarItemRef {
            kind: vibex_core::RemoteSidebarItemKind::Session,
            id: id.clone(),
        },
        SidebarOrganizationItem::Group(id) => vibex_core::RemoteSidebarItemRef {
            kind: vibex_core::RemoteSidebarItemKind::Group,
            id: id.clone(),
        },
    }
}

pub(in crate::app) fn remote_sidebar_drop_position(
    position: SidebarOrganizationDropPosition,
) -> vibex_core::RemoteSidebarDropPosition {
    match position {
        SidebarOrganizationDropPosition::Before => vibex_core::RemoteSidebarDropPosition::Before,
        SidebarOrganizationDropPosition::After => vibex_core::RemoteSidebarDropPosition::After,
        SidebarOrganizationDropPosition::Into => vibex_core::RemoteSidebarDropPosition::Into,
    }
}

pub(in crate::app) fn remote_sidebar_mutation_allows_parked_authority(
    mutation: &vibex_core::RemoteSidebarOrganizationMutation,
) -> bool {
    matches!(
        mutation,
        vibex_core::RemoteSidebarOrganizationMutation::MoveItems { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::MoveWorkspaces { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::CreateFolder { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::RenameFolder { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::DeleteFolder { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetFolderCollapsed { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetFolderAutoArchive { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetProjectCollapsed { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetWorkspaceCollapsed { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetSessionPinned { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetBotPinned { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::CreateBotGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::RenameBotGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::DeleteBotGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetBotGroupCollapsed { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::MoveBotGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::AssignBotGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetBotTag { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::CreateGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::RenameGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::DeleteGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetGroupMembers { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetGroupCollapsed { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetGroupPinned { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetWorktreeTitle { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetProjectNewSessionLocation { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetHierarchyMode { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetSessionsUnread { .. }
    )
}

pub(in crate::app) fn remote_sidebar_mutation_requires_session_catalog(
    mutation: &vibex_core::RemoteSidebarOrganizationMutation,
) -> bool {
    matches!(
        mutation,
        vibex_core::RemoteSidebarOrganizationMutation::MoveItems { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::CreateGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetGroupMembers { .. }
    )
}

pub(in crate::app) fn merge_remote_sidebar_organization_state(
    local: &SidebarOrganizationState,
    remote: &SidebarOrganizationState,
) -> SidebarOrganizationState {
    let mut merged = remote.clone();
    merged.archived_folders = local.archived_folders.clone();
    merged.archived_groups = local.archived_groups.clone();
    merged.show_bot_created_worktrees = local.show_bot_created_worktrees;
    for (group_id, group) in &mut merged.groups {
        if let Some(existing) = local.groups.get(group_id)
            && existing.member_session_ids == group.member_session_ids
        {
            group.pane_layout = existing.pane_layout.clone();
            group.automatic_layout = existing.automatic_layout.clone();
        }
    }
    merged
}

pub(in crate::app) fn remap_remote_sidebar_folder_id(
    mutation: &mut vibex_core::RemoteSidebarOrganizationMutation,
    from: &str,
    to: &str,
) {
    match mutation {
        vibex_core::RemoteSidebarOrganizationMutation::MoveItems { items, anchor, .. } => {
            for item in items {
                if matches!(item.kind, vibex_core::RemoteSidebarItemKind::Folder) && item.id == from
                {
                    item.id = to.to_string();
                }
            }
            if let Some(anchor) = anchor
                && matches!(anchor.kind, vibex_core::RemoteSidebarItemKind::Folder)
                && anchor.id == from
            {
                anchor.id = to.to_string();
            }
        }
        vibex_core::RemoteSidebarOrganizationMutation::CreateFolder {
            parent_folder_id: Some(parent_id),
            ..
        }
        | vibex_core::RemoteSidebarOrganizationMutation::CreateGroup {
            parent_folder_id: Some(parent_id),
            ..
        } if parent_id == from => {
            *parent_id = to.to_string();
        }
        vibex_core::RemoteSidebarOrganizationMutation::RenameFolder { folder_id, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::DeleteFolder { folder_id }
        | vibex_core::RemoteSidebarOrganizationMutation::SetFolderCollapsed { folder_id, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::SetFolderAutoArchive {
            folder_id, ..
        } if folder_id == from => {
            *folder_id = to.to_string();
        }
        _ => {}
    }
}

pub(in crate::app) fn remap_remote_sidebar_group_id(
    mutation: &mut vibex_core::RemoteSidebarOrganizationMutation,
    from: &str,
    to: &str,
) {
    match mutation {
        vibex_core::RemoteSidebarOrganizationMutation::MoveItems { items, anchor, .. } => {
            for item in items {
                if matches!(item.kind, vibex_core::RemoteSidebarItemKind::Group) && item.id == from
                {
                    item.id = to.to_string();
                }
            }
            if let Some(anchor) = anchor
                && matches!(anchor.kind, vibex_core::RemoteSidebarItemKind::Group)
                && anchor.id == from
            {
                anchor.id = to.to_string();
            }
        }
        vibex_core::RemoteSidebarOrganizationMutation::RenameGroup { group_id, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::DeleteGroup { group_id }
        | vibex_core::RemoteSidebarOrganizationMutation::SetGroupMembers { group_id, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::SetGroupCollapsed { group_id, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::SetGroupPinned { group_id, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::SetGroupAutoContinue {
            group_id, ..
        } if group_id == from => {
            *group_id = to.to_string();
        }
        _ => {}
    }
}

pub(in crate::app) fn remap_remote_sidebar_queued_message_id(
    mutation: &mut vibex_core::RemoteSidebarOrganizationMutation,
    from: u64,
    to: u64,
) {
    match mutation {
        vibex_core::RemoteSidebarOrganizationMutation::SetQueuedSend { message_id, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::SetScheduledSend { message_id, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::RemoveQueuedSend { message_id, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::SendQueuedSendNow { message_id, .. }
            if *message_id == from =>
        {
            *message_id = to;
        }
        vibex_core::RemoteSidebarOrganizationMutation::MoveQueuedSend {
            message_id,
            before_message_id,
            ..
        } => {
            if *message_id == from {
                *message_id = to;
            }
            if *before_message_id == Some(from) {
                *before_message_id = Some(to);
            }
        }
        _ => {}
    }
}

pub(in crate::app) fn remote_sidebar_mutation_is_queue_mutation(
    mutation: &vibex_core::RemoteSidebarOrganizationMutation,
) -> bool {
    matches!(
        mutation,
        vibex_core::RemoteSidebarOrganizationMutation::EnqueueQueuedSend { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::EnqueueScheduledSend { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetQueuedSend { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetScheduledSend { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::RemoveQueuedSend { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::MoveQueuedSend { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetQueuePaused { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetQueueManual { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SendQueuedSendNow { .. }
    )
}

pub(in crate::app) fn remote_sidebar_mutation_is_bot_sidebar_mutation(
    mutation: &vibex_core::RemoteSidebarOrganizationMutation,
) -> bool {
    matches!(
        mutation,
        vibex_core::RemoteSidebarOrganizationMutation::SetBotPinned { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::CreateBotGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::RenameBotGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::DeleteBotGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetBotGroupCollapsed { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::MoveBotGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::AssignBotGroup { .. }
            | vibex_core::RemoteSidebarOrganizationMutation::SetBotTag { .. }
    )
}

pub(in crate::app) fn remap_remote_sidebar_bot_group_id(
    mutation: &mut vibex_core::RemoteSidebarOrganizationMutation,
    from: &str,
    to: &str,
) {
    match mutation {
        vibex_core::RemoteSidebarOrganizationMutation::RenameBotGroup { group_id, .. }
        | vibex_core::RemoteSidebarOrganizationMutation::DeleteBotGroup { group_id }
        | vibex_core::RemoteSidebarOrganizationMutation::SetBotGroupCollapsed {
            group_id, ..
        }
        | vibex_core::RemoteSidebarOrganizationMutation::MoveBotGroup { group_id, .. }
            if group_id == from =>
        {
            *group_id = to.to_string();
        }
        vibex_core::RemoteSidebarOrganizationMutation::AssignBotGroup {
            group_id: Some(group_id),
            ..
        } if group_id == from => {
            *group_id = to.to_string();
        }
        _ => {}
    }
}

pub(in crate::app) fn sidebar_animation_id(
    scope: &'static str,
    state: SidebarAnimationState,
) -> ElementId {
    ElementId::Name(
        format!(
            "{scope}-{}-{}-{}-{}",
            state.from_value.to_bits(),
            state.target_value.to_bits(),
            state.from_opacity.to_bits(),
            state.target_opacity.to_bits(),
        )
        .into(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SidebarFloatingPresentation {
    HoverPreview,
    Drawer,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct SidebarFloatingAnimationState {
    pub(in crate::app) animation: SidebarAnimationState,
    pub(in crate::app) presentation: SidebarFloatingPresentation,
}

impl SidebarFloatingAnimationState {
    pub(in crate::app) fn new(
        width: f32,
        presentation: Option<SidebarFloatingPresentation>,
    ) -> Self {
        Self {
            animation: SidebarAnimationState::new(0.0, -width, presentation.is_some()),
            presentation: presentation.unwrap_or(SidebarFloatingPresentation::HoverPreview),
        }
    }

    pub(in crate::app) fn needs_update(
        &self,
        width: f32,
        presentation: Option<SidebarFloatingPresentation>,
        animate: bool,
    ) -> bool {
        self.animation
            .needs_update(0.0, -width, presentation.is_some(), animate)
            || presentation
                .map(|presentation| presentation != self.presentation)
                .unwrap_or(false)
    }

    pub(in crate::app) fn update_target(
        &mut self,
        width: f32,
        presentation: Option<SidebarFloatingPresentation>,
        animate: bool,
    ) -> Option<u64> {
        if let Some(presentation) = presentation {
            self.presentation = presentation;
        }
        self.animation
            .update_target(0.0, -width, presentation.is_some(), animate)
    }

    pub(in crate::app) fn finish_hide(&mut self, request: u64) -> bool {
        self.animation.finish_hide(request)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct SidebarResizeDragState {
    pub(in crate::app) start_window_x: f32,
    pub(in crate::app) start_width: f32,
    pub(in crate::app) min_width: f32,
    pub(in crate::app) max_width: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct SidebarResizeDrag;

impl Render for SidebarResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct ComposerTerminalResizeDragState {
    pub(in crate::app) start_window_y: f32,
    pub(in crate::app) start_height: f32,
    pub(in crate::app) min_height: f32,
    pub(in crate::app) max_height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct ComposerTerminalResizeDrag;

impl Render for ComposerTerminalResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// Which surface draws the Composer terminal card.
///
/// The card itself — tab strip, shell picker, live surface — is the same in
/// both; only the shell around it and the two trailing toolbar buttons differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ComposerTerminalChrome {
    /// The card replaces the Composer, the way the input itself becomes a
    /// terminal.
    Composer,
    /// The card rides a full-width panel under the Composer.
    Panel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum RightPanelKind {
    Preview,
    RightRail,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct RightPanelResizeDragState {
    pub(in crate::app) panel: RightPanelKind,
    pub(in crate::app) start_window_x: f32,
    pub(in crate::app) start_width: f32,
    pub(in crate::app) min_width: f32,
    pub(in crate::app) max_width: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct RightPanelResizeDrag;

impl Render for RightPanelResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// Where the developer HUD sits relative to the middle of the window, in
/// logical pixels.
///
/// The middle is the HUD's home: every open puts it back there, a drag moves it
/// by an offset from that home, and zero is the window's exact centre. An
/// offset rather than a position keeps the HUD where it was dragged to when the
/// window is resized, and means the HUD does not have to be measured to be
/// placed — a collapsed HUD is as centred as an expanded one.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(in crate::app) struct FpsHudOffset {
    pub(in crate::app) x: f32,
    pub(in crate::app) y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct FpsHudDragState {
    /// Pointer position when the drag started, in window coordinates.
    pub(in crate::app) start_cursor: Point<Pixels>,
    /// The offset the HUD was drawn at when the drag started.
    pub(in crate::app) offset: FpsHudOffset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct FpsHudDrag;

impl Render for FpsHudDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The offset a HUD drag lands on: the HUD follows the pointer by the same
/// delta the pointer moved since the drag started.
pub(in crate::app) fn dragged_fps_hud_offset(
    start: FpsHudOffset,
    start_cursor: Point<Pixels>,
    cursor: Point<Pixels>,
    viewport: Size<Pixels>,
) -> FpsHudOffset {
    fps_hud_offset_within_window(
        FpsHudOffset {
            x: start.x + f32::from(cursor.x - start_cursor.x),
            y: start.y + f32::from(cursor.y - start_cursor.y),
        },
        viewport,
    )
}

/// Pulls an offset back to somewhere the window can still show the HUD.
///
/// The offset moves the HUD's centre, so keeping the centre inside the window —
/// and below the title bar, where it cannot cover the window controls — is what
/// guarantees a grabbable part of the HUD stays on screen however far it is
/// dragged. Clamping here rather than writing back means shrinking the window
/// brings the HUD back into view while growing it again returns the HUD to
/// where it was left.
pub(in crate::app) fn fps_hud_offset_within_window(
    offset: FpsHudOffset,
    viewport: Size<Pixels>,
) -> FpsHudOffset {
    let reach_x = (f32::from(viewport.width) / 2.0).max(0.0);
    let reach_y = (f32::from(viewport.height) / 2.0).max(0.0);
    // A window shorter than its own title bar leaves nowhere below the bar to
    // put the HUD; the offset then simply stays inside the window rather than
    // inverting the range, which would panic.
    let below_title_bar = (TITLE_BAR_HEIGHT - reach_y).min(reach_y);
    FpsHudOffset {
        x: offset.x.clamp(-reach_x, reach_x),
        y: offset.y.clamp(below_title_bar, reach_y),
    }
}

impl ReleaseChannel {
    pub(in crate::app) fn parse(
        value: &str,
        source: &'static str,
    ) -> vibex_core::VibexResult<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "preview" => Ok(Self::Preview),
            "rc" => Ok(Self::ReleaseCandidate),
            "stable" => Ok(Self::Stable),
            _ => Err(vibex_core::VibexError::validation(
                "release_channel_invalid",
                "release channel must be preview, rc, or stable",
            )
            .with_diagnostic("source", source)),
        }
    }
}

/// Bridges a backend failure into the runtime-error type the workbench's
/// optimistic-completion helpers consume. Code, message, hints, and redacted
/// diagnostics survive verbatim.
pub(crate) fn remote_error_into_vibex(error: BackendError) -> vibex_core::VibexError {
    vibex_core::VibexError {
        category: vibex_core::ErrorCategory::Remote,
        code: error.code,
        message: error.message,
        recovery_hint: error.recovery_hint,
        correlation_id: error.correlation_id,
        diagnostics: error.diagnostics,
    }
}

/// Whether a backend event is the sidebar invalidation only a remote client
/// receives.
///
/// A remote authority announces a session another client created this way and
/// through no other event: the snapshot it fans out reaches the clients that
/// share its event stream, and this projection invalidation is what the clients
/// that do not — like this shell when it drives a paired runtime — are told to
/// re-read for. A *gap* in the same projection needs no arm of its own: it
/// arrives as a lagged fan-out, and that is already answered by re-reading the
/// session list.
pub(in crate::app) fn backend_event_invalidates_sidebar(event: &BackendEvent) -> bool {
    matches!(
        event,
        BackendEvent::ProjectionInvalidated(BackendProjection::Sidebar)
    )
}

/// Whether a backend event should refresh a background runtime's L1 sidebar
/// mirror. Unlike [`backend_event_invalidates_sidebar`], a background mirror
/// does not run a full workbench event loop, so session lifecycle changes
/// (starting/finishing a turn, terminal activity, removals, interruptions,
/// lagged streams, and non-streaming timeline transitions) must also trigger
/// a debounced mirror snapshot.
pub(in crate::app) fn backend_event_invalidates_sidebar_mirror(event: &BackendEvent) -> bool {
    match event {
        BackendEvent::ProjectionInvalidated(BackendProjection::Sidebar)
        | BackendEvent::SessionUpdated(_)
        | BackendEvent::SessionsRemoved(_)
        | BackendEvent::SessionInterrupted(_)
        | BackendEvent::MessageSubmission(_)
        | BackendEvent::Notification(_)
        | BackendEvent::Lagged { .. } => true,
        BackendEvent::Timeline(live) => !timeline_live_event_is_streaming_only(live),
        _ => false,
    }
}

/// Whether a backend event says the authority's git state moved.
///
/// The authority publishes this after a git mutation from any client — a
/// commit, checkout or stage made from a phone — and asks for a resync of the
/// same domain when its stream lagged. Neither touches a session, so without
/// this the branch and dirty badges of a paired runtime's workspaces would
/// wait for a session to move in them.
pub(in crate::app) fn backend_event_invalidates_git(event: &BackendEvent) -> bool {
    match event {
        BackendEvent::ProjectionInvalidated(BackendProjection::Git) => true,
        BackendEvent::Lagged { refetch, .. } => refetch.projection == Some(BackendProjection::Git),
        _ => false,
    }
}

/// Maps a backend event onto its identical desktop twin. The payload types
/// are the same `vibex_core` contracts the native event bridge passes
/// through, so this is a lossless 1:1 conversion except for variants the
/// desktop has no live counterpart for.
pub(in crate::app) fn map_backend_event(event: BackendEvent) -> Option<DesktopEvent> {
    match event {
        BackendEvent::Timeline(event) => Some(DesktopEvent::Timeline(event)),
        BackendEvent::SessionUpdated(session) => Some(DesktopEvent::SessionUpdated(session)),
        BackendEvent::SessionsRemoved(session_ids) => {
            Some(DesktopEvent::SessionsRemoved(session_ids))
        }
        BackendEvent::SessionInterrupted(session_id) => {
            Some(DesktopEvent::SessionInterrupted(session_id))
        }
        BackendEvent::MessageSubmission(event) => Some(DesktopEvent::MessageSubmission(event)),
        BackendEvent::Runtime(event) => Some(DesktopEvent::Runtime(event)),
        BackendEvent::RuntimeSelection(event) => Some(DesktopEvent::RuntimeSelection(event)),
        BackendEvent::ModelGateway(event) => Some(DesktopEvent::ModelGateway(event)),
        BackendEvent::AgentQuotaUpdated(quota) => Some(DesktopEvent::AgentQuotaUpdated(quota)),
        BackendEvent::AgentQuotaLimitNotice(notice) => {
            Some(DesktopEvent::AgentQuotaLimitNotice(notice))
        }
        BackendEvent::ProjectionInvalidated(BackendProjection::Management) => {
            Some(DesktopEvent::ProviderConfigChanged(
                vibex_desktop_runtime::ProviderConfigChangedEvent {
                    provider_profile_ids: Vec::new(),
                    phase: ProviderConfigChangePhase::ProfilesChanged,
                },
            ))
        }
        BackendEvent::PluginsChanged(event) => Some(DesktopEvent::PluginsChanged(event)),
        BackendEvent::ProjectionInvalidated(BackendProjection::Usage) => {
            Some(DesktopEvent::UsageInvalidated)
        }
        BackendEvent::RuntimeRenamed(_) | BackendEvent::DeviceRenamed(_) => {
            // Identity changes are applied by the remote event pump, which owns
            // the runtime registry, rather than by a desktop event.
            None
        }
        BackendEvent::ProjectionInvalidated(_) | BackendEvent::Notification(_) => None,
        BackendEvent::Lagged {
            stream,
            skipped,
            refetch,
            ..
        } => Some(DesktopEvent::Lagged {
            stream: match stream {
                BackendEventStream::Timeline => DesktopEventStream::Timeline,
                BackendEventStream::Runtime => DesktopEventStream::Runtime,
                BackendEventStream::RuntimeSelection => DesktopEventStream::RuntimeSelection,
                BackendEventStream::Usage => DesktopEventStream::Usage,
                BackendEventStream::Fanout => DesktopEventStream::Fanout,
            },
            skipped,
            refetch: AuthoritativeRefetch {
                session_id: refetch.session_id,
                timeline: refetch.timeline,
                runtime: refetch.runtime,
                runtime_selection: refetch.runtime_selection,
                usage: refetch.projection == Some(BackendProjection::Usage),
            },
        }),
        BackendEvent::Disconnected => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) enum RuntimeUiSignal {
    Event(Box<DesktopEvent>),
    /// The remote transport dropped its connection. Unlike a runtime shutdown
    /// the transport keeps retrying, so the drain loop stays alive and the UI
    /// only shows a reconnect note.
    RemoteReconnecting,
    /// The remote event stream resumed delivering live events after a drop.
    RemoteReconnected,
    /// The runtime this shell drives published a new name.
    RuntimeRenamed(String),
    /// The authority invalidated the sidebar projection a remote client draws.
    ///
    /// A remote authority announces a session another client created this way
    /// and through no other event — the ownership tree it pushes carries no
    /// creation — so the list this shell is drawing is re-read when this
    /// arrives. Its arrangement is the shell's own and is not what the
    /// authority is speaking about.
    SidebarInvalidated,
    /// The authority's git state moved without a session behind it, so every
    /// workspace context it holds may show a stale branch or dirty state.
    GitInvalidated,
    Shutdown,
}

#[derive(Debug)]
pub(in crate::app) enum AgentPollSignal {
    Timeline(TimelinePage),
    Session(AgentSession),
    RuntimeSelection(Box<AgentSessionRuntimeSelectionState>),
    RuntimeUsage {
        session_id: VibexSessionId,
        usage: Option<AgentTokenUsage>,
    },
    Terminals(Vec<TerminalSession>),
}

pub(in crate::app) fn agent_projection_should_repaint(active_tab: &str, changed: bool) -> bool {
    changed && active_tab == "agent"
}

pub(in crate::app) fn should_defer_timeline_streaming_work(
    active_tab: &str,
    new_session_open: bool,
) -> bool {
    active_tab != "agent" || new_session_open
}

/// Whether a brand-new session's authoritative acknowledgment may move the
/// workbench onto that session's conversation.
///
/// Submitting opens the conversation before the authority answers, so the
/// acknowledgment exists to reconcile the page the reader is already on — not
/// to choose it a second time. A reader who moved on in the meantime (to the
/// New Session home, to another tab, to another session) has already said what
/// they want to look at, and a creation landing in the background is not a
/// reason to pull them back. The home is what "moved on" looks like when the
/// selection still names the session being created, because opening the home
/// leaves that selection alone.
pub(in crate::app) fn new_session_acknowledgment_may_navigate(
    generation_is_current: bool,
    selected_session_id: Option<&VibexSessionId>,
    created_session_id: &VibexSessionId,
    new_session_open: bool,
    active_tab: &str,
) -> bool {
    generation_is_current
        && selected_session_id == Some(created_session_id)
        && !new_session_open
        && active_tab == "agent"
}

pub(in crate::app) fn timeline_live_event_is_streaming_only(event: &TimelineLiveEvent) -> bool {
    if !timeline_live_event_is_well_formed(event) {
        return false;
    }
    match &event.item.payload {
        TimelinePayload::AgentMessageDelta(_) => true,
        TimelinePayload::Reasoning(reasoning) => !reasoning.is_final,
        _ => false,
    }
}

/// How long the event pump waits before applying a batch that starts with
/// `signal`.
///
/// A batch that begins with a streaming-only timeline event is repainted on the
/// animation budget instead of the display cadence. If a non-streaming event
/// arrives during the wait it is folded into the same batch, so the only cost
/// is up to one extra frame of latency for that event.
pub(in crate::app) fn runtime_ui_coalesce_delay(signal: Option<&RuntimeUiSignal>) -> Duration {
    if let Some(RuntimeUiSignal::Event(event)) = signal
        && let DesktopEvent::Timeline(timeline) = &**event
        && timeline_live_event_is_streaming_only(timeline)
    {
        return RUNTIME_UI_STREAMING_COALESCE_DELAY;
    }
    RUNTIME_UI_SIGNAL_COALESCE_DELAY
}

pub(in crate::app) fn timeline_batch_requires_auto_continue_refresh(
    events: &[TimelineLiveEvent],
) -> bool {
    events.iter().any(|event| {
        if !timeline_live_event_is_well_formed(event) {
            return false;
        }
        match &event.item.payload {
            // Non-final reasoning arrives while the provider is still running.
            // The authoritative idle/error snapshot refreshes the completion
            // status once the turn settles, without scanning the history for
            // every thought chunk. Agent-message deltas remain refreshable
            // because a trailing answer delta can change the latest outcome.
            TimelinePayload::AgentMessageDelta(_) => true,
            TimelinePayload::Reasoning(reasoning) => reasoning.is_final,
            _ => true,
        }
    })
}

/// The turn verdict a freshly loaded timeline may pin to its session revision.
///
/// A page cut to a turn window can end mid-turn — the row that would prove the
/// turn ended may simply not be in the window that was read — so only a final
/// answer is evidence the turn completed. Anything else leaves the revision to
/// the authority's completion probe instead of caching an "abnormal stop" no
/// later event can revise, which is the reading that keeps a queued auto-send
/// from ever leaving.
pub(in crate::app) fn authoritative_loaded_turn_status(items: &[TimelineItem]) -> Option<bool> {
    (latest_timeline_turn_ended_normally(items) == Some(true)).then_some(true)
}

/// When a terminal session's Agent last finished a turn.
///
/// An ACP session's completion is a timeline item, which is compared by
/// sequence and already invalidates the sidebar. A terminal session has no
/// transcript: its completion is the observation itself, stamped when the
/// activity left `Working`. That stamp is what the unread mark is raised from,
/// so it is also what the cached sidebar projection has to notice.
///
/// `0` for every session that is not terminal, and for a terminal one that has
/// not finished a turn yet, so an ordinary timestamp update stays the
/// non-event it was.
pub(in crate::app) fn session_completion_at_ms(session: &AgentSession) -> i64 {
    if !session.is_terminal() {
        return 0;
    }
    session
        .terminal
        .as_deref()
        .and_then(|facts| facts.completed_at_ms)
        .unwrap_or_default()
}

/// Session snapshots also carry the latest timeline timestamp. That timestamp
/// changes for every streamed item, but it does not change the sidebar shape.
/// Keep the comparison focused on fields that can affect the sidebar so a
/// hidden workbench does not repaint for every reasoning chunk.
///
/// A terminal session's observation is a sidebar-shape field: its activity is
/// what the row's mark and the workspace aggregate report, and the sidebar draws
/// from a cached projection. Comparing only the lifecycle state meant the cache
/// kept the reading the row was first built with, so a native terminal never
/// stopped looking idle however the Agent inside it moved.
///
/// A finished terminal turn is shape for a second reason: it is the clock the
/// unread mark is raised from.
pub(in crate::app) fn session_snapshot_sidebar_changed(
    previous: Option<&AgentSession>,
    next: &AgentSession,
) -> bool {
    let Some(previous) = previous else {
        return true;
    };
    previous.id != next.id
        || previous.title != next.title
        || previous.project_id != next.project_id
        || previous.workspace_id != next.workspace_id
        || previous.workspace_root != next.workspace_root
        || previous.workspace_mode != next.workspace_mode
        || previous.agent_id != next.agent_id
        || previous.state != next.state
        || previous.display_state() != next.display_state()
        // A terminal session's completion clock is what raises the unread
        // mark, and it lives on the observation rather than on the session.
        || session_completion_at_ms(previous) != session_completion_at_ms(next)
        || previous.created_at_ms != next.created_at_ms
        || previous.archived_at_ms != next.archived_at_ms
        || previous.deleted_at_ms != next.deleted_at_ms
}

/// Whether a session belongs on the navigation sidebar.
///
/// A session is a row while it is neither deleted nor archived. The archived
/// half is not cosmetic: the authoritative root list the sidebar is drawn from
/// filters `archived_at_ms IS NULL` in SQL, so an archived session is absent
/// from it by construction. A live snapshot is the one other way a row can
/// enter the list, and it has to answer the same question, or a session another
/// client archived for the reader stays on this sidebar wearing an "Archived"
/// badge instead of leaving the way a local archive takes it off.
pub(in crate::app) fn session_belongs_on_sidebar(session: &AgentSession) -> bool {
    session.deleted_at_ms.is_none() && session.archived_at_ms.is_none()
}

/// How a mutation took a session row off the sidebar before the runtime
/// answered.
///
/// The two are not interchangeable. A deletion is terminal: the row stays
/// hidden, and every authoritative read keeps ignoring it, until the deletion
/// is reconciled. An archive is reversible, so the row is only hidden while the
/// archive itself is in flight — once it settles the ordinary session list
/// omits archived rows by itself, and a restore has to be free to put the row
/// back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SidebarSessionRemoval {
    Delete,
    Archive,
}

pub(in crate::app) fn session_update_should_repaint(
    active_tab: &str,
    new_session_open: bool,
    snapshot_changed: bool,
    sidebar_changed: bool,
) -> bool {
    sidebar_changed
        || (!should_defer_timeline_streaming_work(active_tab, new_session_open) && snapshot_changed)
}

pub(in crate::app) fn timeline_batch_should_repaint(
    active_tab: &str,
    unread_changed: bool,
    timeline_changed: bool,
    needs_refetch: bool,
) -> bool {
    unread_changed || agent_projection_should_repaint(active_tab, timeline_changed || needs_refetch)
}

/// What a batch of runtime UI signals asks the frame to draw again.
///
/// A retained frame only rebuilds the views it is told changed, so a batch that
/// touched nothing but a session's own timeline should notify that surface
/// instead of the whole workbench. Everything else keeps the conservative
/// shell repaint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) struct RuntimeUiRepaint {
    /// Whether any surface has to be drawn again.
    pub(in crate::app) dirty: bool,
    /// The whole workbench, its observers and the surfaces it parents.
    pub(in crate::app) shell: bool,
    /// A session's timeline outer frame and transcript surface.
    pub(in crate::app) timeline: bool,
    /// Only the active session's cached transcript surface (`TimelineSurfaceView`),
    /// used for pure streaming deltas that do not change outer chrome, turn
    /// counts, composer phase, or bottom-control visibility.
    pub(in crate::app) timeline_surface_only: bool,
    /// The sidebar.
    pub(in crate::app) sidebar: bool,
    /// The child Agent rail.
    pub(in crate::app) child_rail: bool,
}

impl RuntimeUiRepaint {
    pub(in crate::app) fn none() -> Self {
        Self::default()
    }

    /// The whole workbench, its observers and the surfaces it parents.
    pub(in crate::app) fn shell() -> Self {
        Self {
            dirty: true,
            shell: true,
            ..Self::none()
        }
    }

    /// A session's timeline surface alone.
    pub(in crate::app) fn timeline() -> Self {
        Self {
            dirty: true,
            timeline: true,
            ..Self::none()
        }
    }

    /// Only the active cached transcript surface without rebuilding the outer
    /// `TimelineView` / `SessionGroupPaneView` / `ComposerView` layout.
    #[cfg(test)]
    pub(in crate::app) fn timeline_surface_only() -> Self {
        Self {
            dirty: true,
            timeline_surface_only: true,
            ..Self::none()
        }
    }

    /// The sidebar alone.
    pub(in crate::app) fn sidebar() -> Self {
        Self {
            dirty: true,
            sidebar: true,
            ..Self::none()
        }
    }

    /// The child Agent rail alone.
    pub(in crate::app) fn child_rail() -> Self {
        Self {
            dirty: true,
            child_rail: true,
            ..Self::none()
        }
    }

    pub(in crate::app) fn from_bool(dirty: bool) -> Self {
        if dirty { Self::shell() } else { Self::none() }
    }

    /// Folds one source's answer into the batch. A shell source covers the
    /// narrower surfaces; the narrower flags are kept while no source asked for
    /// the shell.
    pub(in crate::app) fn merge(&mut self, other: Self) {
        if !other.dirty {
            return;
        }
        self.dirty = true;
        self.shell |= other.shell;
        self.timeline |= other.timeline;
        self.timeline_surface_only =
            !self.timeline && (self.timeline_surface_only || other.timeline_surface_only);
        self.sidebar |= other.sidebar;
        self.child_rail |= other.child_rail;
    }
}

/// Classifies a live timeline batch into the surfaces it actually touched.
pub(in crate::app) fn timeline_batch_repaint(
    active_tab: &str,
    unread_changed: bool,
    sidebar_changed: bool,
    child_timeline_changed: bool,
    timeline_changed: bool,
    needs_refetch: bool,
) -> RuntimeUiRepaint {
    // An unread badge is not something a narrower surface carries today.
    if unread_changed {
        return RuntimeUiRepaint::shell();
    }
    let mut repaint = RuntimeUiRepaint::none();
    if child_timeline_changed {
        repaint.merge(RuntimeUiRepaint::child_rail());
    }
    if timeline_batch_should_repaint(active_tab, sidebar_changed, timeline_changed, needs_refetch) {
        let timeline_repaint =
            agent_projection_should_repaint(active_tab, timeline_changed || needs_refetch);
        if timeline_repaint {
            repaint.merge(RuntimeUiRepaint::timeline());
        }
        if sidebar_changed {
            repaint.merge(RuntimeUiRepaint::sidebar());
        }
    }
    repaint
}

/// Narrows a timeline batch repaint to [`RuntimeUiRepaint::timeline_surface_only`]
/// when every visible session change in the batch is a pure streaming delta that
/// leaves outer chrome (turn count, phase, permissions, bottom control) intact.
pub(in crate::app) fn timeline_batch_repaint_narrowed(
    active_tab: &str,
    unread_changed: bool,
    sidebar_changed: bool,
    child_timeline_changed: bool,
    timeline_changed: bool,
    needs_refetch: bool,
    timeline_surface_only: bool,
) -> RuntimeUiRepaint {
    let mut repaint = timeline_batch_repaint(
        active_tab,
        unread_changed,
        sidebar_changed,
        child_timeline_changed,
        timeline_changed,
        needs_refetch,
    );
    if timeline_surface_only && repaint.timeline && !repaint.shell && !needs_refetch {
        repaint.timeline = false;
        repaint.timeline_surface_only = true;
    }
    repaint
}

pub(in crate::app) fn timeline_virtual_rows_need_rebuild(
    turn_count: usize,
    row_size_count: usize,
) -> bool {
    turn_count != row_size_count
}

/// The timeline item recorded at `sequence`.
///
/// Rows name at most the first and last item they folded, and both the
/// borrowed view and a child Agent's timeline keep their items ordered by
/// sequence, so a row resolves its payload with a binary search instead of a
/// scan. Callers that need the item to really be one the row names still have
/// to check the id.
pub(in crate::app) fn timeline_item_at_sequence(
    items: &[vibex_core::TimelineItem],
    sequence: i64,
) -> Option<&vibex_core::TimelineItem> {
    let index = items.partition_point(|item| item.sequence < sequence);
    items.get(index).filter(|item| item.sequence == sequence)
}

/// Position lookup for `TimelineModel::items` keyed by item id.
///
/// Row/turn renderers resolve payloads from item ids on every frame; a linear
/// scan over the whole timeline turns that into quadratic work once a session
/// accumulates thousands of items, which is exactly when scrolling must stay
/// smooth. The index is rebuilt lazily whenever the timeline identity changes.
#[derive(Default)]
pub(in crate::app) struct TimelineItemIndex {
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) revision: u64,
    pub(in crate::app) item_count: usize,
    pub(in crate::app) end_sequence: Option<i64>,
    pub(in crate::app) positions: HashMap<String, usize>,
}

pub(in crate::app) struct ChildAgentTimelineState {
    pub(in crate::app) session: Option<AgentSession>,
    pub(in crate::app) timeline: TimelineModel,
    pub(in crate::app) loaded: bool,
    pub(in crate::app) loading: bool,
    pub(in crate::app) error: Option<String>,
    pub(in crate::app) load_generation: u64,
    pub(in crate::app) projection: ChildAgentProjection,
}

/// The child Agent projections the rail last handed out.
///
/// Projecting a child's timeline folds every item it holds — tens of thousands
/// of them for a long subagent run — and both the rail and a delegation card's
/// preview used to redo that fold on every frame, including the frames that
/// changed nothing at all. Each half is kept with the content it was built
/// from, so a repaint that did not move the timeline reuses it, and a caller
/// that reads only one half never pays for the other.
#[derive(Default)]
pub(in crate::app) struct ChildAgentProjection {
    pub(in crate::app) rows: Option<(
        ChildAgentProjectionKey,
        Rc<Vec<ChildAgentTimelineRowProjection>>,
    )>,
    pub(in crate::app) turns: Option<(ChildAgentTurnsKey, Rc<Vec<Rc<TimelineConversationTurn>>>)>,
}

/// The timeline content a projection was built from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct ChildAgentProjectionKey {
    pub(in crate::app) revision: u64,
    pub(in crate::app) item_count: usize,
    pub(in crate::app) end_sequence: Option<i64>,
}

/// What a turn projection additionally depends on: the session state decides
/// which turn still streams, and the display mode decides which rows survive.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::app) struct ChildAgentTurnsKey {
    pub(in crate::app) content: ChildAgentProjectionKey,
    pub(in crate::app) session_state: Option<AgentSessionState>,
    pub(in crate::app) pending_turn_active: bool,
    pub(in crate::app) reasoning_display_mode: ReasoningDisplayMode,
}

/// Which half of a child Agent's projection a caller reads.
///
/// The rail renders turns and only falls back to rows when there is no turn to
/// show; a delegation card's preview renders the newest rows and never looks at
/// turns.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum ChildAgentSnapshotParts {
    Rows,
    Turns,
}

impl ChildAgentTimelineState {
    pub(in crate::app) fn new(session_id: VibexSessionId) -> Self {
        let mut timeline = TimelineModel::default();
        timeline.replace_authoritative(session_id, std::iter::empty());
        Self {
            session: None,
            timeline,
            loaded: false,
            loading: false,
            error: None,
            load_generation: 0,
            projection: ChildAgentProjection::default(),
        }
    }

    pub(in crate::app) fn projection_key(&self) -> ChildAgentProjectionKey {
        ChildAgentProjectionKey {
            revision: self.timeline.revision,
            item_count: self.timeline.items.len(),
            end_sequence: self.timeline.authoritative_end_sequence,
        }
    }

    pub(in crate::app) fn turns_key(
        &self,
        reasoning_display_mode: ReasoningDisplayMode,
    ) -> ChildAgentTurnsKey {
        let session_state = self.session.as_ref().map(|session| session.state);
        ChildAgentTurnsKey {
            content: self.projection_key(),
            session_state,
            pending_turn_active: matches!(session_state, Some(AgentSessionState::Running)),
            reasoning_display_mode,
        }
    }

    /// The child's rows, folded once per content change.
    pub(in crate::app) fn rows_projection(&mut self) -> Rc<Vec<ChildAgentTimelineRowProjection>> {
        let key = self.projection_key();
        if let Some((cached_key, rows)) = self.projection.rows.as_ref()
            && *cached_key == key
        {
            return rows.clone();
        }
        let rows = Rc::new(
            self.timeline
                .rows()
                .into_iter()
                .map(|row| ChildAgentTimelineRowProjection {
                    delegation: timeline_row_delegation(&row, &self.timeline.items),
                    row,
                })
                .collect::<Vec<_>>(),
        );
        self.projection.rows = Some((key, rows.clone()));
        rows
    }

    /// The child's turns, projected once per content, state or display change.
    pub(in crate::app) fn turns_projection(
        &mut self,
        reasoning_display_mode: ReasoningDisplayMode,
    ) -> Rc<Vec<Rc<TimelineConversationTurn>>> {
        let key = self.turns_key(reasoning_display_mode);
        if let Some((cached_key, turns)) = self.projection.turns.as_ref()
            && *cached_key == key
        {
            return turns.clone();
        }
        let turns = Rc::new(
            timeline_conversation_turns_with_reasoning_mode(
                &self.timeline.items,
                key.session_state,
                key.pending_turn_active,
                key.reasoning_display_mode,
            )
            .into_iter()
            .map(|mut turn| {
                nest_subagent_rows(&mut turn);
                Rc::new(turn)
            })
            .collect::<Vec<_>>(),
        );
        self.projection.turns = Some((key, turns.clone()));
        turns
    }
}

/// Reads one child Agent session as the caller asked for it.
///
/// Only [`ChildAgentSnapshotParts::Rows`] or [`ChildAgentSnapshotParts::Turns`]
/// is projected; the other half is handed back empty. A caller that renders
/// turns — the rail, on every frame — must not pay for the row fold it never
/// reads, and a delegation preview must not pay for the turn projection.
pub(in crate::app) fn child_agent_snapshot_from_state(
    state: &mut ChildAgentTimelineState,
    parts: ChildAgentSnapshotParts,
    reasoning_display_mode: ReasoningDisplayMode,
) -> ChildAgentTimelineSnapshot {
    let (rows, turns) = match parts {
        ChildAgentSnapshotParts::Rows => (state.rows_projection(), Rc::new(Vec::new())),
        ChildAgentSnapshotParts::Turns => (
            Rc::new(Vec::new()),
            state.turns_projection(reasoning_display_mode),
        ),
    };
    ChildAgentTimelineSnapshot {
        loading: state.loading,
        loaded: state.loaded,
        error: state.error.clone(),
        revision: state.timeline.revision,
        rows,
        turns,
    }
}

#[derive(Clone)]
pub(in crate::app) struct ChildAgentTimelineRowProjection {
    pub(in crate::app) row: TimelineRow,
    pub(in crate::app) delegation: Option<TimelineDelegationProjection>,
}

pub(in crate::app) struct ChildAgentTimelineSnapshot {
    pub(in crate::app) loading: bool,
    pub(in crate::app) loaded: bool,
    pub(in crate::app) error: Option<String>,
    /// The timeline revision the turns were projected from.
    ///
    /// The rail remeasures its virtual rows when this moves, so a streamed
    /// body that grew without changing the turn count is still laid out at its
    /// new height.
    pub(in crate::app) revision: u64,
    /// Empty unless the caller asked for rows.
    pub(in crate::app) rows: Rc<Vec<ChildAgentTimelineRowProjection>>,
    /// Empty unless the caller asked for turns; shared with the cache, so a
    /// frame that changed nothing does not copy the child's conversation.
    pub(in crate::app) turns: Rc<Vec<Rc<TimelineConversationTurn>>>,
}

impl TimelineItemIndex {
    pub(in crate::app) fn is_current_for(&self, timeline: &TimelineModel) -> bool {
        self.session_id.as_ref() == timeline.session_id.as_ref()
            && self.revision == timeline.revision
            && self.item_count == timeline.items.len()
            && self.end_sequence == timeline.authoritative_end_sequence
    }

    pub(in crate::app) fn rebuild(&mut self, timeline: &TimelineModel) {
        self.session_id = timeline.session_id.clone();
        self.revision = timeline.revision;
        self.item_count = timeline.items.len();
        self.end_sequence = timeline.authoritative_end_sequence;
        self.positions.clear();
        self.positions.reserve(timeline.items.len());
        // Items are ordered by sequence, so a later write always wins the id.
        for (position, item) in timeline.items.iter().enumerate() {
            self.positions.insert(item.id.to_string(), position);
        }
    }

    pub(in crate::app) fn sync(&mut self, timeline: &TimelineModel) {
        if self.is_current_for(timeline) {
            return;
        }

        let append_only = self.session_id.as_ref() == timeline.session_id.as_ref()
            && self.item_count < timeline.items.len()
            && (self.item_count == 0
                || timeline.items.get(self.item_count - 1).is_some_and(|item| {
                    Some(item.sequence) == self.end_sequence
                        && self.positions.get(item.id.as_str()) == Some(&(self.item_count - 1))
                }));
        if !append_only {
            self.rebuild(timeline);
            return;
        }

        self.positions
            .reserve(timeline.items.len().saturating_sub(self.item_count));
        for (position, item) in timeline.items.iter().enumerate().skip(self.item_count) {
            self.positions.insert(item.id.to_string(), position);
        }
        self.revision = timeline.revision;
        self.item_count = timeline.items.len();
        self.end_sequence = timeline.authoritative_end_sequence;
    }

    pub(in crate::app) fn invalidate(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::app) struct ConversationTurnsSummary {
    pub(in crate::app) has_incomplete_turn: bool,
    pub(in crate::app) has_pending_permission: bool,
}

impl ConversationTurnsSummary {
    pub(in crate::app) fn from_turns<T>(turns: &[T]) -> Self
    where
        T: std::borrow::Borrow<TimelineConversationTurn>,
    {
        Self {
            has_incomplete_turn: turns.iter().any(|turn| !turn.borrow().complete),
            has_pending_permission: turns.iter().any(|turn| turn.borrow().pending_permission),
        }
    }

    /// The summary of a projection whose leading turn may still be arriving.
    ///
    /// A turn that is missing its own first row is being read, not working: the
    /// rows still to come are older than the ones on screen. Reporting it as an
    /// incomplete turn would keep the duration ticker alive for a header that no
    /// longer shows a duration, and every tick it asks for is a repaint that
    /// cannot move anything.
    pub(in crate::app) fn from_turns_after_leading<T>(
        turns: &[T],
        leading_still_arriving: bool,
    ) -> Self
    where
        T: std::borrow::Borrow<TimelineConversationTurn>,
    {
        let mut summary = Self::from_turns(turns);
        if leading_still_arriving && summary.has_incomplete_turn {
            summary.has_incomplete_turn = turns
                .get(1..)
                .is_some_and(|rest| rest.iter().any(|turn| !turn.borrow().complete));
        }
        summary
    }
}

/// Where the permission alert has to scroll to reach the request it names.
pub(in crate::app) struct PendingPermissionRevealTarget {
    pub(in crate::app) turn_id: String,
    pub(in crate::app) turn_index: usize,
    pub(in crate::app) item_id: String,
}

/// What the transcript's scroll trace remembers between frames.
#[cfg(debug_assertions)]
#[derive(Default)]
pub(in crate::app) struct TimelineScrollTrace {
    pub(in crate::app) last_offset: Pixels,
    /// How far the wheel asked the list to move since the last trace.
    pub(in crate::app) expected: Pixels,
    /// Trace lines written so far, so a captured file can be read in order even
    /// though several frames may describe the same offset.
    pub(in crate::app) frames: u64,
    /// How many times the rows have been re-seeded. A document whose extent
    /// moves every frame is one thing when the table changed and another when
    /// nothing did, and only this count tells them apart.
    pub(in crate::app) seeds: u64,
}

#[derive(Clone)]
pub(in crate::app) struct ResolvedUiSurfacesCacheEntry {
    pub(in crate::app) session_id: Option<VibexSessionId>,
    pub(in crate::app) revision: u64,
    pub(in crate::app) item_count: usize,
    pub(in crate::app) surfaces: Rc<BTreeMap<vibex_core::UiSurfaceId, vibex_ui::ResolvedUiSurface>>,
}

impl SessionView {
    pub(in crate::app) fn new(content_width: SessionContentWidthMode) -> Self {
        Self {
            timeline: TimelineModel::default(),
            runtime_selection: None,
            token_usage: None,
            agent_generation_stats: None,
            agent_loading: true,
            agent_error: None,
            agent_turn_pending: false,
            pending_user_message_edit: None,
            inline_user_message_edit: None,
            turn_preview_rail_visible: false,
            turn_preview_active_index: None,
            rail_turn_index: None,
            rail_turn_index_loading: false,
            rail_turn_index_failed: None,
            rail_turn_preview_text: HashMap::new(),
            rail_turn_preview_in_flight: BTreeSet::new(),
            pending_rail_turn_jump: None,
            timeline_item_index: RefCell::new(TimelineItemIndex::default()),
            timeline_follow: TimelineFollowState::default(),
            timeline_scroll: gpui::ListState::new(0, gpui::ListAlignment::Top, px(0.0)),
            timeline_has_older: false,
            timeline_starts_mid_turn: false,
            timeline_live_gap_sequence: None,
            timeline_older_in_flight: 0,
            timeline_detail_in_flight: BTreeSet::new(),
            timeline_scroll_to_latest_pending: false,
            timeline_scroll_anchor_pending: false,
            timeline_list_padding_top_px: AGENT_TIMELINE_LIST_PADDING_TOP_PX,
            timeline_scroll_wheel_idle_task: None,
            timeline_bottom_control_visible: false,
            timeline_bottom_control_mounted: false,
            timeline_bottom_control_close_task: None,
            timeline_duration_tick_task: None,
            timeline_scrollbar_interaction_active: false,
            timeline_viewport: Bounds::default(),
            timeline_list_seen_width: px(0.0),
            timeline_list_hint_width: None,
            timeline_list_synced_turn_ids: Vec::new(),
            timeline_list_seed_pending: false,
            #[cfg(debug_assertions)]
            timeline_trace: TimelineScrollTrace::default(),
            pending_timeline_reveal_delta: px(0.0),
            timeline_row_sizes: Rc::new(Vec::new()),
            timeline_row_sizes_revision: 0,
            timeline_measured_turn_heights: BTreeMap::new(),
            timeline_measured_turn_layout_signatures: BTreeMap::new(),
            timeline_settled_turn_measured_fingerprints: BTreeMap::new(),
            timeline_streaming_shrink_candidates: BTreeMap::new(),
            timeline_pending_turn_heights: BTreeMap::new(),
            timeline_estimated_turn_heights: BTreeMap::new(),
            timeline_turn_layout_signature_cache: BTreeMap::new(),
            timeline_process_unit_heights: BTreeMap::new(),
            claude_subagent_card_facts_cache: HashMap::new(),
            claude_subagent_card_depth: 0,
            timeline_process_units_cache: BTreeMap::new(),
            timeline_group_row_heights: BTreeMap::new(),
            #[cfg(test)]
            timeline_group_rows_built: Vec::new(),
            timeline_disclosure_animating: false,
            timeline_rows_hang_from_bottom_cached: false,
            timeline_disclosure_settle_frames: 0,
            last_timeline_shell_passthrough_safe: false,
            timeline_inline_attachment_scan_revision: None,
            timeline_disclosure_holds_screen: false,
            timeline_smooth_scroll: crate::timeline_motion::TimelineSmoothScroll::default(),
            timeline_streaming_pacer: crate::timeline_motion::StreamingRevealPacer::default(),
            timeline_live_row_entrances: crate::timeline_motion::LiveRowEntranceTracker::default(),
            live_label_frame_gate: timeline_activity::LiveLabelFrameGate::default(),
            timeline_load_updates: Default::default(),
            timeline_layout_width: None,
            timeline_markdown_sources: BTreeMap::new(),
            markdown_text_states: BTreeMap::new(),
            timeline_reasoning_summaries: BTreeMap::new(),
            timeline_tool_card_projections: BTreeMap::new(),
            timeline_activity_projections: BTreeMap::new(),
            timeline_image_dimensions: HashMap::new(),
            timeline_file_diff_previews: BTreeMap::new(),
            timeline_file_diff_scrolls: BTreeMap::new(),
            timeline_turn_file_changes: BTreeMap::new(),
            timeline_resolved_ui_surfaces_cache: RefCell::new(None),
            timeline_turn_views: BTreeMap::new(),
            timeline_elapsed_duration_views: BTreeMap::new(),
            conversation_turns_cache: Rc::new(Vec::new()),
            conversation_turns_render_cache: Rc::new(RefCell::new(Rc::new(Vec::new()))),
            conversation_turns_cache_key: None,
            conversation_turns_summary: ConversationTurnsSummary::default(),
            streaming_row_state: None,
            content_width,
            collapsed_timeline_rows: BTreeSet::new(),
            reasoning_expansion: BTreeMap::new(),
            timeline_body_reveal: BTreeMap::new(),
            timeline_body_folds: BTreeMap::new(),
            timeline_body_windows: BTreeMap::new(),
            timeline_process_expansion: BTreeMap::new(),
            timeline_command_expansion: BTreeMap::new(),
            timeline_file_changes_expansion: BTreeMap::new(),
            composer_input: None,
            composer_attachments: Vec::new(),
            composer_attachment_serial: 0,
            composer_command_entry: None,
            suggestions: Vec::new(),
            phrase_suggestions: Vec::new(),
            delegation_suggestions: Vec::new(),
            session_suggestions: Vec::new(),
            suggestion_tab: ComposerSuggestionTab::default(),
            suggestion_selection: ComposerSuggestionSelection::default(),
            suggestion_delegation_action: ComposerDelegationAction::default(),
            suggestion_scroll: ScrollHandle::new(),
            suggestion_context: None,
            suggestion_dismissed: None,
            suggestion_loading: false,
            suggestion_request_serial: 0,
            suggestion_task: None,
            composer_history: ComposerHistoryState::default(),
            composer_expanded: false,
            composer_run_tray_collapsed: false,
            composer_rephrase: None,
            composer_surface_session: None,
            composer_density_probe: None,
            composer_applied_placeholder: SharedString::default(),
            dismissed_predicted_inputs: BTreeSet::new(),
            composer_goal_editing: false,
            composer_plan_expanded: None,
            dismissed_composer_plans: BTreeSet::new(),
            attachment_image_preview: None,
            user_message_thumbnail_cache: user_message_thumbnails::UserMessageThumbnailCache::new(
                USER_MESSAGE_THUMBNAIL_CACHE_LIMIT,
            ),
            composer_queue_editing_id: None,
            composer_queue_edit_attachments: Vec::new(),
            composer_queue_edit_geometry: ComposerGeometry::default(),
            composer_queue_edit_in_composer: None,
            composer_queue_drop_target: None,
            composer_geometry: ComposerGeometry::default(),
            composer_terminals: Vec::new(),
            selected_composer_terminal_id: None,
            composer_terminal_mode: false,
            composer_terminal_panel_open: false,
            composer_terminal_panel_mounted: false,
            composer_terminal_panel_close_task: None,
            composer_terminal_expanded: false,
            composer_terminal_height: COMPOSER_TERMINAL_DEFAULT_HEIGHT_PX,
            composer_terminal_resize_drag: None,
            composer_terminal_drop_target: None,
            composer_terminal_surfaces: BTreeMap::new(),
            active_composer_terminal_surface_id: None,
            composer_subscription: None,
            resident_bytes: 0,
        }
    }

    pub(in crate::app) fn scroll_timeline_to_latest(&self) {
        if !self.timeline_row_sizes.is_empty() {
            // `scroll_to_end` anchors past the last row and lets the list clamp
            // the offset to the extent it lays out in this same frame. Naming a
            // pixel position instead needs the content height before the list
            // has laid it out, and a turn that grew this frame would be missed.
            //
            // A transcript that fits its viewport has nowhere to go: the anchor
            // is dropped rather than placed past the last row, which would park
            // the viewport on a padding band below content that already shows.
            let content: Pixels = self.timeline_row_sizes.iter().map(|row| row.height).sum();
            let viewport = self.timeline_scroll.viewport_bounds().size.height;
            if content <= viewport {
                // Skip bumping `ListState.version` when the list cannot scroll
                // at all (`max_offset <= 0`): re-calling `scroll_to` on every
                // streaming growth frame spuriously promotes an unscrollable
                // list into a scroll layer (`inside_layer == true`) and
                // disables `.cached()` retention on settled `TimelineTurnView`s.
                if viewport <= px(0.0)
                    || self.timeline_scroll.max_offset_for_scrollbar().y > px(0.0)
                {
                    self.timeline_scroll.scroll_to(gpui::ListOffset::default());
                }
            } else if !self.timeline_scroll.is_following_tail() {
                // The list follows its own tail while the reader is on it: that is
                // the only state in which it paints from the end anchor instead of
                // re-deriving a row anchor one padding band lower every frame.
                // Once actively following tail, `gpui::list`'s layout pass
                // already pins `(item_count, 0px)` automatically; re-calling
                // `set_follow_mode(Tail)` or `scroll_to_end()` unconditionally
                // bumps `ListState.version` and spuriously promotes the scroll
                // layer during streaming.
                self.timeline_scroll.set_follow_mode(gpui::FollowMode::Tail);
                self.timeline_scroll.scroll_to_end();
            }
        }
    }

    /// Keeps the live edge on the list's own end anchor.
    ///
    /// `scroll_to_end` anchors past the last row, which the list paints by
    /// walking back from the end; a layout that instead resolves that into a row
    /// anchor places the same content one padding band lower, because its fill
    /// counts the list's padding and the end anchor does not. A capture shows
    /// exactly that pair alternating once a frame — the offset switching between
    /// the document's height and the maximum plus one padding — which is a
    /// padding-sized bounce painted sixty times a second. Re-stating the end
    /// anchor every frame keeps one of the two out of the picture.
    pub(in crate::app) fn hold_the_live_edge_anchor(&mut self) {
        if !self.timeline_follow.following_bottom
            || self.timeline_scrollbar_interaction_active
            || self.pending_timeline_reveal_delta != px(0.0)
            || self.timeline_scroll.is_following_tail()
            || self.timeline_smooth_scroll.is_active()
        {
            return;
        }
        // A transcript that fits inside its viewport cannot scroll. Calling
        // `scroll_to_end()` anyway bumps `ListState.version` on every frame
        // (`scrolled_to_end` returns `None` when `scroll_max <= 0`), which
        // spuriously promotes an unscrollable `gpui::list` into a scroll layer
        // (`inside_layer == true`) and disables `.cached()` retention on every
        // settled `TimelineTurnView`.
        if self.timeline_scroll.viewport_bounds().size.height > px(0.0)
            && self.timeline_scroll.max_offset_for_scrollbar().y <= px(0.0)
        {
            return;
        }
        if self.timeline_scroll.logical_scroll_top().item_ix < self.timeline_scroll.item_count() {
            self.timeline_scroll.scroll_to_end();
        }
    }

    pub(in crate::app) fn set_reasoning_expanded(
        &mut self,
        row_id: String,
        turn_id: Option<&str>,
        expanded: bool,
    ) {
        // A click changes one disclosure, not the contents of the turn. Keep
        // measured geometry as the seed for prepaint, including offscreen
        // process units: replacing it with estimates moves unrelated history.
        if let Some(height) = self.timeline_process_unit_heights.get_mut(&row_id) {
            height.layout_invalidated = true;
        }
        self.reasoning_expansion.insert(row_id, expanded);
        if let Some(turn_id) = turn_id {
            self.timeline_measured_turn_layout_signatures
                .remove(turn_id);
            self.timeline_settled_turn_measured_fingerprints
                .remove(turn_id);
            self.timeline_turn_layout_signature_cache.remove(turn_id);
            self.timeline_turn_views.remove(turn_id);
            self.timeline_streaming_shrink_candidates.remove(turn_id);
            self.timeline_estimated_turn_heights.remove(turn_id);
            self.timeline_pending_turn_heights
                .retain(|_, (pending_turn_id, _)| pending_turn_id != turn_id);
        }
    }

    /// Forgets every derived projection so the next render rebuilds it from
    /// `timeline`. Used when a view adopts a new authoritative timeline.
    pub(in crate::app) fn invalidate_render_caches(&mut self) {
        self.timeline_row_sizes = Rc::new(Vec::new());
        self.timeline_measured_turn_heights.clear();
        self.timeline_measured_turn_layout_signatures.clear();
        self.timeline_settled_turn_measured_fingerprints.clear();
        self.timeline_estimated_turn_heights.clear();
        self.timeline_turn_layout_signature_cache.clear();
        self.timeline_process_unit_heights.clear();
        self.timeline_process_units_cache.clear();
        self.timeline_group_row_heights.clear();
        self.timeline_pending_turn_heights.clear();
        self.conversation_turns_cache = Rc::new(Vec::new());
        self.conversation_turns_cache_key = None;
        self.conversation_turns_summary = ConversationTurnsSummary::default();
        self.streaming_row_state = None;
        *self.conversation_turns_render_cache.borrow_mut() = Rc::new(Vec::new());
        self.timeline_streaming_shrink_candidates.clear();
        self.timeline_markdown_sources.clear();
        self.timeline_body_folds.clear();
        self.timeline_body_windows.clear();
        self.markdown_text_states.clear();
        self.timeline_reasoning_summaries.clear();
        self.timeline_tool_card_projections.clear();
        self.timeline_activity_projections.clear();
        self.timeline_image_dimensions.clear();
        self.timeline_file_diff_previews.clear();
        self.timeline_file_diff_scrolls.clear();
        self.timeline_turn_file_changes.clear();
        *self.timeline_resolved_ui_surfaces_cache.borrow_mut() = None;
        self.timeline_turn_views.clear();
        self.timeline_elapsed_duration_views.clear();
        self.timeline_inline_attachment_scan_revision = None;
        self.timeline_item_index.get_mut().invalidate();
        self.timeline_smooth_scroll.cancel();
        self.timeline_streaming_pacer.reset();
        self.timeline_live_row_entrances.reset();
    }

    pub(in crate::app) fn calculate_estimated_resident_bytes(&self) -> usize {
        timeline_items_resident_bytes(&self.timeline.items)
            .saturating_add(
                self.conversation_turns_cache
                    .iter()
                    .map(|turn| timeline_conversation_turn_resident_bytes(turn))
                    .fold(0_usize, usize::saturating_add),
            )
            .saturating_add(
                self.timeline_row_sizes.len() * std::mem::size_of::<Size<gpui::Pixels>>(),
            )
            .saturating_add(
                self.timeline_measured_turn_heights
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.timeline_measured_turn_layout_signatures
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.timeline_settled_turn_measured_fingerprints
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.timeline_estimated_turn_heights
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.collapsed_timeline_rows
                    .iter()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.reasoning_expansion
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.timeline_body_reveal
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.timeline_body_folds
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.timeline_body_windows
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.timeline_process_expansion
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.timeline_command_expansion
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.timeline_file_changes_expansion
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(
                self.timeline_process_units_cache
                    .keys()
                    .map(String::len)
                    .sum::<usize>(),
            )
            .saturating_add(self.user_message_thumbnail_cache.estimated_bytes())
    }
}
