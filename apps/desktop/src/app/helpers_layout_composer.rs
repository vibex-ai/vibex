use super::*;

/// Where the workbench column draws the editor panel.
///
/// The panel has exactly one host at a time. While it is detached the workbench
/// draws none of these surfaces, because the detached window draws the same
/// panel entity instead.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::app) struct PreviewPanelPlacement {
    /// The docked slot hosts the panel — which is also how full screen is drawn:
    /// the slot widens over the workbench column instead of handing the panel to
    /// another host, so the panel keeps its right edge and its seam sweeps.
    pub(in crate::app) docked: bool,
    pub(in crate::app) overlay: bool,
    /// The panel covers the whole workbench column. A shell that docks no panels
    /// has no slot to widen, so there the column hosts the full screen panel.
    pub(in crate::app) fullscreen: bool,
}

pub(in crate::app) fn preview_panel_placement(
    detached: bool,
    agent_open: bool,
    preview_docked: bool,
    preview_visible: bool,
    overlay_open: bool,
    fullscreen_active: bool,
) -> PreviewPanelPlacement {
    if detached || !agent_open {
        return PreviewPanelPlacement::default();
    }
    let fullscreen = fullscreen_active;
    PreviewPanelPlacement {
        docked: preview_docked && preview_visible,
        overlay: !preview_docked && overlay_open && !fullscreen,
        fullscreen,
    }
}

/// Watches for the detached preview window closing.
///
/// Closing that window is a request to dock the panel back, not a request to
/// drop it, so the owner is told to rehost the panel instead of losing it.
///
/// The observer cannot call the owner inline. It fires from inside the window
/// teardown, which the workbench itself starts from inside its own update when
/// it docks the panel back, and updating an entity that is still leased panics.
/// It therefore skips the closes the owner started itself — recorded in
/// `closing` — and defers the rest to the end of the effect cycle, by which
/// point every entity has been returned to the app.
pub(in crate::app) fn observe_preview_window_close<T: 'static>(
    owner: WeakEntity<T>,
    closing: Rc<Cell<Option<WindowId>>>,
    on_closed: fn(&mut T, WindowId, &mut Context<T>),
    cx: &mut App,
) -> Subscription {
    cx.on_window_closed(move |cx, window_id| {
        if closing.get() == Some(window_id) {
            // The owner closed this window itself and has already put the
            // panel back where it belongs.
            return;
        }
        let Some(owner) = owner.upgrade() else {
            return;
        };
        cx.defer(move |cx| {
            owner.update(cx, |owner, cx| on_closed(owner, window_id, cx));
        });
    })
}

/// Watches every window close so the workbench can forget the computer panel's
/// handle when the reader closes it from the titlebar.
///
/// The panel has no hand-back to perform, so unlike the detached preview window
/// this needs no "the owner did it" marker: clearing a handle that is already
/// `None` is a no-op.
pub(in crate::app) fn observe_computer_panel_close(
    owner: WeakEntity<VibexWorkbench>,
    cx: &mut App,
) -> Subscription {
    cx.on_window_closed(move |cx, window_id| {
        let Some(owner) = owner.upgrade() else {
            return;
        };
        cx.defer(move |cx| {
            owner.update(cx, |owner, cx| {
                VibexWorkbench::handle_computer_panel_closed(owner, window_id, cx)
            });
        });
    })
}

pub(in crate::app) fn open_ssh_askpass_dialog_in_window(
    request: crate::ssh_connection::command::SshAskpassRequest,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    struct AskpassResponder(std::sync::Mutex<Option<std::sync::mpsc::SyncSender<Option<String>>>>);
    impl AskpassResponder {
        fn reply(&self, value: Option<String>) {
            if let Some(tx) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = tx.send(value);
            }
        }
    }
    impl Drop for AskpassResponder {
        fn drop(&mut self) {
            self.reply(None);
        }
    }

    let prompt_text = request.prompt;
    let destination_label = request.destination;
    let responder = Arc::new(AskpassResponder(std::sync::Mutex::new(Some(
        request.response,
    ))));
    let secret_input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(locale::text(
                "Enter passphrase, password, or verification code",
                "输入私钥密码、登录密码或二步验证码",
                "輸入私鑰密碼、登入密碼或二步驗證碼",
            ))
            .masked(true)
    });
    let resp_for_submit = responder.clone();
    let resp_for_cancel = responder.clone();
    let input_for_dialog = secret_input.clone();
    let title = format!(
        "{} · {destination_label}",
        locale::text("SSH Authentication", "SSH 身份验证", "SSH 身分驗證")
    );
    window.open_dialog(cx, move |dialog, _, _| {
        let resp_cancel = resp_for_cancel.clone();
        let resp_submit = resp_for_submit.clone();
        let input_view = input_for_dialog.clone();
        let input_read = input_for_dialog.clone();
        dialog
            .title(title.clone())
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child(prompt_text.clone()))
                    .child(Input::new(&input_view).mask_toggle()),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        DialogClose::new().child(
                            Button::new("ssh-askpass-cancel")
                                .outline()
                                .label(locale::text("Cancel", "取消", "取消")),
                        ),
                    )
                    .child(
                        DialogAction::new().child(
                            Button::new("ssh-askpass-submit")
                                .primary()
                                .label(locale::text("Continue", "继续", "繼續")),
                        ),
                    ),
            )
            .on_ok(move |_, _, cx| {
                let value = input_read.read(cx).value().to_string();
                resp_submit.reply(Some(value));
                true
            })
            .on_cancel(move |_, _, _| {
                resp_cancel.reply(None);
                true
            })
    });
    secret_input
}

pub(in crate::app) fn localize_network_proxy_error(error: &str) -> String {
    match error {
        "proxy address is required for a custom proxy" => locale::text(
            "Enter a proxy address to use a custom proxy.",
            "使用自定义代理前请输入代理地址。",
            "使用自訂代理前請輸入代理位址。",
        )
        .to_string(),
        "proxy address is empty or too long"
        | "proxy address is invalid"
        | "proxy address is not supported by the HTTP client" => locale::text(
            "Enter a valid http(s) or socks5 proxy address.",
            "请输入有效的 http(s) 或 socks5 代理地址。",
            "請輸入有效的 http(s) 或 socks5 代理位址。",
        )
        .to_string(),
        _ => error.to_string(),
    }
}

/// Turn the connection test's stable failure code into the sentence the user
/// reads. The codes are raised by `network_proxy::test_connection`; anything
/// unrecognized is passed through unchanged so a new code is still visible.
pub(in crate::app) fn localize_network_proxy_test_error(error: &str) -> String {
    match error {
        "the connection test timed out" => locale::text(
            "The proxy did not answer in time. Check the address and try again.",
            "代理未在规定时间内响应，请检查地址后重试。",
            "代理未在規定時間內回應，請檢查位址後重試。",
        )
        .to_string(),
        "the proxy could not be reached" => locale::text(
            "The proxy could not be reached. Check that it is running and the address is correct.",
            "无法连接代理，请确认代理已启动且地址正确。",
            "無法連線代理，請確認代理已啟動且位址正確。",
        )
        .to_string(),
        "the proxy rejected the credentials" => locale::text(
            "The proxy rejected the credentials in the address.",
            "代理拒绝了地址中的凭据。",
            "代理拒絕了位址中的認證資訊。",
        )
        .to_string(),
        "the connection test returned an unexpected response" => locale::text(
            "The proxy answered with an unexpected response.",
            "代理返回了意外的响应。",
            "代理傳回了意外的回應。",
        )
        .to_string(),
        "the connection test failed" => locale::text(
            "The connection test failed. Check the proxy and try again.",
            "连接测试失败，请检查代理后重试。",
            "連線測試失敗，請檢查代理後重試。",
        )
        .to_string(),
        other => localize_network_proxy_error(other),
    }
}

pub(in crate::app) fn timeline_row_preview_text(row: &TimelineRow) -> Option<&str> {
    let body = row.body.trim();
    if !body.is_empty() {
        return Some(body);
    }
    let title = row.title.trim();
    (!title.is_empty()).then_some(title)
}

pub(in crate::app) fn compact_agent_turn_preview_message(value: &str) -> String {
    let mut normalized = Vec::with_capacity(AGENT_TURN_PREVIEW_MESSAGE_MAX_CHARS + 1);
    let mut pending_space = false;
    for character in value.chars() {
        if character.is_whitespace() {
            pending_space = !normalized.is_empty();
            continue;
        }
        if pending_space {
            normalized.push(' ');
            pending_space = false;
        }
        normalized.push(character);
        if normalized.len() > AGENT_TURN_PREVIEW_MESSAGE_MAX_CHARS {
            break;
        }
    }
    if normalized.len() <= AGENT_TURN_PREVIEW_MESSAGE_MAX_CHARS {
        return normalized.into_iter().collect();
    }

    normalized.truncate(AGENT_TURN_PREVIEW_MESSAGE_MAX_CHARS - 3);
    while normalized
        .last()
        .is_some_and(|character| character.is_whitespace())
    {
        normalized.pop();
    }
    normalized.extend(['.', '.', '.']);
    normalized.into_iter().collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct AgentTurnPreviewContent {
    pub(in crate::app) title: String,
    pub(in crate::app) message: String,
    pub(in crate::app) file_paths: Vec<String>,
}

pub(in crate::app) fn agent_turn_preview_title(
    turn: &TimelineConversationTurn,
    fallback_title: &str,
) -> String {
    turn.user_row
        .as_ref()
        .and_then(timeline_row_preview_text)
        .map(compact_agent_turn_preview_message)
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| fallback_title.to_string())
}

pub(in crate::app) fn agent_turn_preview_content(
    turn: &TimelineConversationTurn,
    fallback_title: &str,
    empty_message: &str,
) -> AgentTurnPreviewContent {
    let title = agent_turn_preview_title(turn, fallback_title);
    let conclusion_projection = turn
        .conclusion_row
        .as_ref()
        .map(|row| agent_markdown_summary(&row.body));
    let message = conclusion_projection
        .as_ref()
        .map(|(text, _)| text.trim())
        .filter(|text| !text.is_empty())
        .or_else(|| {
            turn.conclusion_row
                .as_ref()
                .and_then(timeline_row_preview_text)
        })
        .or_else(|| {
            turn.process_rows
                .iter()
                .rev()
                .find(|row| row.kind == TimelineRowKind::AgentMessage)
                .and_then(timeline_row_preview_text)
        })
        .or_else(|| {
            turn.process_rows
                .first()
                .and_then(timeline_row_preview_text)
        })
        .or_else(|| turn.user_row.as_ref().and_then(timeline_row_preview_text))
        .unwrap_or(empty_message);
    let message = compact_agent_turn_preview_message(message);
    let message = if message.is_empty() {
        empty_message.to_string()
    } else {
        message
    };
    let mut seen_file_paths = BTreeSet::new();
    let file_paths = turn
        .process_rows
        .iter()
        .chain(turn.conclusion_row.iter())
        .filter_map(|row| row.file_path.as_ref())
        .chain(
            conclusion_projection
                .iter()
                .flat_map(|(_, file_paths)| file_paths.iter()),
        )
        .filter(|path| seen_file_paths.insert((*path).clone()))
        .cloned()
        .collect();

    AgentTurnPreviewContent {
        title,
        message,
        file_paths,
    }
}

pub(in crate::app) fn agent_file_display_name(path: &str) -> String {
    vibex_ui::timeline::file_display_name(path)
}

/// Whether a conversation turn owns a numbered slot in the session preview
/// rail.
///
/// Only turns the user started are numbered. A continuation turn — auto-continue
/// or an explicit continue after a failed turn — carries no user message: it is
/// an internal retry of the user turn that triggered it, so the rail folds it
/// into that turn instead of counting it as a round of its own.
pub(in crate::app) fn agent_turn_preview_rail_numbers_turn(
    turn: &TimelineConversationTurn,
) -> bool {
    turn.user_row.is_some()
}

/// The session's user-turn index as the rail holds it.
///
/// One `Rc` so a frame borrows it instead of copying it: the rail is rebuilt on
/// every render, and a four-thousand-turn index is not something to clone per
/// frame.
#[derive(Clone)]
pub(in crate::app) struct RailTurnIndex {
    pub(in crate::app) session_id: VibexSessionId,
    pub(in crate::app) entries: Vec<vibex_core::TimelineTurnIndexEntry>,
    pub(in crate::app) total_turns: usize,
}

impl RailTurnIndex {
    /// The newest user sequence the index covers.
    pub(in crate::app) fn newest_sequence(&self) -> Option<i64> {
        self.entries.last().map(|entry| entry.sequence)
    }

    /// Merges a freshly read page into the index.
    ///
    /// A refresh reads only the newest page, so the merge keeps every older
    /// entry and takes the page's entries above them. A cold read is the same
    /// operation with nothing held yet.
    pub(in crate::app) fn merge_page(&mut self, page: vibex_core::TimelineTurnIndex) {
        if self.entries.is_empty() {
            self.entries = page.entries;
        } else {
            let page_oldest = page.entries.first().map(|entry| entry.sequence);
            let keep = page_oldest
                .map(|sequence| {
                    self.entries
                        .partition_point(|entry| entry.sequence < sequence)
                })
                .unwrap_or(self.entries.len());
            self.entries.truncate(keep);
            self.entries.extend(page.entries);
        }
        self.total_turns = self.total_turns.max(page.total_turns);
    }
}

/// A rail click that has to page history before it can land.
pub(in crate::app) struct RailTurnJump {
    pub(in crate::app) session_id: VibexSessionId,
    /// The user-row sequence of the turn the reader asked for.
    pub(in crate::app) sequence: i64,
    /// Pages read so far, so a target the store cannot produce ends the chase
    /// instead of holding the reader in a read loop.
    pub(in crate::app) steps: usize,
}

/// One numbered turn of the window the reader has loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct AgentTurnPreviewRailEntry {
    /// Index of the turn inside the rendered conversation, which is also its
    /// virtual-list row. It survives the numbering filter so activating an entry
    /// still scrolls to the turn it previews.
    pub(in crate::app) turn_index: usize,
    /// Ordinal of the turn inside the loaded window. The rail numbers its slots
    /// against the whole conversation through the turn index; this keeps the
    /// window itself addressable.
    pub(in crate::app) turn_number: usize,
    /// The user row's sequence, which is the identity the turn index and the
    /// loaded projection share.
    pub(in crate::app) sequence: i64,
}

pub(in crate::app) fn agent_turn_preview_rail_entries(
    turns: &[Rc<TimelineConversationTurn>],
) -> Vec<AgentTurnPreviewRailEntry> {
    turns
        .iter()
        .enumerate()
        .filter(|(_, turn)| agent_turn_preview_rail_numbers_turn(turn))
        .enumerate()
        .filter_map(|(number_index, (turn_index, turn))| {
            let sequence = turn.user_row.as_ref()?.first_sequence;
            Some(AgentTurnPreviewRailEntry {
                turn_index,
                turn_number: number_index + 1,
                sequence,
            })
        })
        .collect()
}

/// One slot the rail draws: a turn of the conversation, numbered against the
/// whole session rather than against whatever window happens to be loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct AgentTurnPreviewRailSlot {
    /// The turn's user-row sequence — the same identity a turn index entry
    /// carries, which is how a slot finds its rows when they are loaded and how
    /// activating it asks the window to page back to it when they are not.
    pub(in crate::app) sequence: i64,
    /// One-based number over every user turn the session holds.
    pub(in crate::app) turn_number: usize,
    /// Position of the turn in the index, when the index named it.
    ///
    /// A position rather than a copied label: the rail is rebuilt every frame,
    /// and a conversation-long index is not something to clone per frame.
    pub(in crate::app) index_position: Option<usize>,
    /// Position of the turn in the loaded window, when it is loaded.
    pub(in crate::app) loaded_turn_index: Option<usize>,
}

/// Builds the rail's slots from the turn index.
///
/// The index is the authority: a window holds a bounded number of turns, so
/// numbering from it would renumber the conversation every time the reader
/// scrolled. `total_turns` offsets the page a client holds, which is what keeps
/// `#12` meaning the twelfth prompt of the session even when the index itself
/// is only a page. A turn the window shows but the index does not (an
/// optimistic prompt, or one sent after the index was read) is appended after
/// the index's newest entry so the rail never loses a turn to a race.
pub(in crate::app) fn agent_turn_preview_rail_slots(
    index: Option<&RailTurnIndex>,
    turns: &[Rc<TimelineConversationTurn>],
) -> Vec<AgentTurnPreviewRailSlot> {
    let loaded = agent_turn_preview_rail_entries(turns);
    let loaded_by_sequence = loaded
        .iter()
        .map(|entry| (entry.sequence, entry.turn_index))
        .collect::<BTreeMap<_, _>>();
    let Some(index) = index else {
        // No index yet: the window is all the rail knows, so it numbers what it
        // can see and grows into the real count once the read lands.
        return loaded
            .iter()
            .map(|entry| AgentTurnPreviewRailSlot {
                sequence: entry.sequence,
                turn_number: entry.turn_number,
                index_position: None,
                loaded_turn_index: Some(entry.turn_index),
            })
            .collect();
    };
    let covered = index.total_turns.saturating_sub(index.entries.len());
    let mut slots = index
        .entries
        .iter()
        .enumerate()
        .map(|(position, entry)| AgentTurnPreviewRailSlot {
            sequence: entry.sequence,
            turn_number: covered + position + 1,
            index_position: Some(position),
            loaded_turn_index: loaded_by_sequence.get(&entry.sequence).copied(),
        })
        .collect::<Vec<_>>();
    let newest_indexed = index.entries.last().map(|entry| entry.sequence);
    for entry in loaded
        .iter()
        .filter(|entry| newest_indexed.is_none_or(|newest| entry.sequence > newest))
    {
        slots.push(AgentTurnPreviewRailSlot {
            sequence: entry.sequence,
            turn_number: index.total_turns + slots.len() - index.entries.len() + 1,
            index_position: None,
            loaded_turn_index: Some(entry.turn_index),
        });
    }
    sample_agent_turn_preview_rail_slots(slots)
}

/// Bounds the slots the rail draws while keeping them spread over the history.
///
/// Every slot the rail holds is one element tree, and the rail is rebuilt on
/// every frame. Past [`AGENT_TURN_PREVIEW_MAX_SLOTS`] the strip keeps every
/// n-th turn instead of dropping the older ones: a sampled tick still carries
/// its real number and still activates its real turn, so the rail remains a map
/// of the whole conversation rather than of its tail.
pub(in crate::app) fn sample_agent_turn_preview_rail_slots(
    slots: Vec<AgentTurnPreviewRailSlot>,
) -> Vec<AgentTurnPreviewRailSlot> {
    if slots.len() <= AGENT_TURN_PREVIEW_MAX_SLOTS {
        return slots;
    }
    let stride = slots.len().div_ceil(AGENT_TURN_PREVIEW_MAX_SLOTS);
    let newest = slots.last().copied();
    let mut sampled = slots.into_iter().step_by(stride).collect::<Vec<_>>();
    if let Some(newest) = newest
        && sampled.last().map(|slot| slot.sequence) != Some(newest.sequence)
        && sampled.len() < AGENT_TURN_PREVIEW_MAX_SLOTS + 1
    {
        sampled.push(newest);
    }
    sampled
}

/// The rail slots that stand for the turns the timeline viewport shows.
///
/// The window knows which of its rows are on screen; the rail knows every turn
/// of the session. The two meet on the sequence, so the emphasis a scrolled
/// viewport paints is the same band whether or not the rest of the history has
/// been read.
pub(in crate::app) fn agent_turn_preview_rail_slot_range(
    loaded: &[AgentTurnPreviewRailEntry],
    slots: &[AgentTurnPreviewRailSlot],
    visible: Range<usize>,
) -> Range<usize> {
    if visible.is_empty() || slots.is_empty() {
        return 0..0;
    }
    let Some(first) = loaded.get(visible.start) else {
        return 0..0;
    };
    let Some(last) = loaded.get(visible.end - 1) else {
        return 0..0;
    };
    let start = slots.partition_point(|slot| slot.sequence < first.sequence);
    let end = slots.partition_point(|slot| slot.sequence <= last.sequence);
    if start == end {
        // A sampled strip can leave the viewport's turns between two ticks.
        // The band still has a position, so light the tick that stands for it
        // instead of leaving the rail with no reading marker at all.
        return start.saturating_sub(1)..start;
    }
    start..end
}

/// The loaded turns whose rows the timeline viewport shows.
///
/// A slot owns every row from its own turn down to the row before the next
/// numbered turn: a continuation turn carries no slot of its own, so the rows
/// it contributes still light the user turn that triggered it while they are on
/// screen. Entries are ordered by row, so one contiguous row range always
/// covers one contiguous slot range — the rail reports the whole range instead
/// of the single slot a pointer would name.
pub(in crate::app) fn agent_turn_preview_rail_visible_slots(
    entries: &[AgentTurnPreviewRailEntry],
    visible_rows: Range<usize>,
) -> Range<usize> {
    if entries.is_empty() || visible_rows.is_empty() {
        return 0..0;
    }
    // The last slot that reaches into the viewport is the last numbered turn
    // that starts above its bottom edge; every continuation row below that
    // turn still belongs to it.
    let Some(last) = entries
        .iter()
        .rposition(|entry| entry.turn_index < visible_rows.end)
    else {
        return 0..0;
    };
    // The first is the last slot starting at or above the viewport top. Rows
    // above the first numbered turn belong to no slot, so a viewport parked
    // there lights nothing.
    let first = entries
        .iter()
        .rposition(|entry| entry.turn_index <= visible_rows.start)
        .unwrap_or(0);
    first..last + 1
}

/// Publication time of a signed release, or `None` when the manifest carried a
/// value that is not an RFC 3339 timestamp.
pub(in crate::app) fn format_release_published_at(published_at: &str) -> Option<String> {
    let timestamp = chrono::DateTime::parse_from_rfc3339(published_at.trim()).ok()?;
    Some(
        timestamp
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
    )
}

pub(in crate::app) fn format_timeline_hover_time(
    timestamp_ms: i64,
    locale: locale::ResolvedLocale,
) -> String {
    let Some(timestamp) = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(timestamp_ms)
        .map(|timestamp| timestamp.with_timezone(&chrono::Local))
    else {
        return String::new();
    };
    match locale {
        locale::ResolvedLocale::En => timestamp.format("%m/%d/%Y, %H:%M:%S").to_string(),
        locale::ResolvedLocale::ZhCn | locale::ResolvedLocale::ZhTw => {
            timestamp.format("%Y/%m/%d %H:%M:%S").to_string()
        }
        _ => timestamp.format("%m/%d/%Y, %H:%M:%S").to_string(),
    }
}

/// Whether a silent turn should ask the reader what to do.
///
/// Only a running turn can be silent, and only one the reader has not already
/// dismissed. The comparison is against the turn's own last output rather than
/// against when it started: a turn that has been working for an hour and then
/// stops is exactly the case the notice exists for.
pub(in crate::app) fn turn_stall_notice_is_due(
    turn_running: bool,
    last_activity_ms: i64,
    dismissed: bool,
    now_ms: i64,
) -> bool {
    turn_running
        && !dismissed
        && now_ms.saturating_sub(last_activity_ms) >= AGENT_TURN_STALL_TIMEOUT.as_millis() as i64
}

/// The notice's one sentence, in the reader's language.
///
/// `silence` is the formatted stretch of silence, so the sentence says how long
/// the turn has been quiet instead of only that it has been.
pub(in crate::app) fn turn_stall_notice_label(
    locale: locale::ResolvedLocale,
    silence: &str,
) -> String {
    match locale {
        locale::ResolvedLocale::ZhCn => {
            format!("任务已 {silence} 没有任何输出，是否终止后继续任务？")
        }
        locale::ResolvedLocale::ZhTw => {
            format!("任務已 {silence} 沒有輸出，是否終止後繼續任務？")
        }
        _ => format!("No output for {silence}. Stop the turn and continue?"),
    }
}

pub(in crate::app) fn format_compact_duration(
    started_at_ms: i64,
    ended_at_ms: Option<i64>,
) -> String {
    let duration_ms = ended_at_ms
        .unwrap_or_else(unix_timestamp_ms)
        .saturating_sub(started_at_ms)
        .max(1_000);
    let total_seconds = (duration_ms / 1_000).max(1);
    let hours = total_seconds / 3_600;
    let minutes = (total_seconds % 3_600) / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

pub(in crate::app) const AGENT_FILE_DIFF_CONTEXT_LINES: usize = 3;
pub(in crate::app) const AGENT_FILE_DIFF_MAX_PREVIEW_LINES: usize = 160;
pub(in crate::app) const AGENT_FILE_DIFF_MAX_LINE_BYTES: usize = 2_048;
pub(in crate::app) const AGENT_FILE_DIFF_TIMEOUT: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct TurnFileChange {
    pub(in crate::app) display_path: String,
    pub(in crate::app) actionable_path: Option<String>,
    pub(in crate::app) review_path: Option<String>,
    pub(in crate::app) review_staged: bool,
    pub(in crate::app) added_lines: usize,
    pub(in crate::app) removed_lines: usize,
    pub(in crate::app) has_line_counts: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::app) struct TurnFileChangesSummary {
    pub(in crate::app) files: Vec<TurnFileChange>,
}

impl TurnFileChangesSummary {
    pub(in crate::app) fn approximate_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            .saturating_add(
                self.files
                    .len()
                    .saturating_mul(std::mem::size_of::<TurnFileChange>()),
            )
            .saturating_add(
                self.files
                    .iter()
                    .map(|file| {
                        file.display_path
                            .len()
                            .saturating_add(file.actionable_path.as_ref().map_or(0, String::len))
                            .saturating_add(file.review_path.as_ref().map_or(0, String::len))
                    })
                    .sum::<usize>(),
            )
    }
}

#[derive(Debug)]
pub(in crate::app) struct TurnFileChangeAccumulator {
    pub(in crate::app) display_path: String,
    pub(in crate::app) actionable_path: Option<String>,
    pub(in crate::app) old_text: Option<String>,
    pub(in crate::app) new_text: Option<String>,
    pub(in crate::app) has_text_snapshot: bool,
    pub(in crate::app) empty_baseline_line_count: Option<usize>,
    pub(in crate::app) patch_added_lines: usize,
    pub(in crate::app) patch_removed_lines: usize,
    pub(in crate::app) has_patch_counts: bool,
}

pub(in crate::app) fn timeline_turn_sequence_range(
    turn: &TimelineConversationTurn,
) -> Option<(i64, i64)> {
    let mut rows = turn.rows();
    let first = rows.next()?;
    let mut start = first.first_sequence;
    let mut end = first.last_sequence;
    for row in rows {
        start = start.min(row.first_sequence);
        end = end.max(row.last_sequence);
    }
    Some((start, end))
}

pub(in crate::app) fn agent_turn_file_changes(
    turn: &TimelineConversationTurn,
    timeline_items: &[TimelineItem],
    workspace_root: Option<&str>,
) -> TurnFileChangesSummary {
    let Some((start_sequence, end_sequence)) = timeline_turn_sequence_range(turn) else {
        return TurnFileChangesSummary::default();
    };
    let start_index = timeline_items.partition_point(|item| item.sequence < start_sequence);
    let mut indices = BTreeMap::<String, usize>::new();
    let mut files = Vec::<TurnFileChangeAccumulator>::new();

    for item in timeline_items[start_index..]
        .iter()
        .take_while(|item| item.sequence <= end_sequence)
    {
        let TimelinePayload::FileOperation(operation) = &item.payload else {
            continue;
        };
        if operation.operation == FileOperationKind::Read {
            continue;
        }
        let raw_path = operation.path.trim().replace('\\', "/");
        if raw_path.is_empty() {
            continue;
        }
        let actionable_path = agent_file_operation_preview_path(&raw_path, workspace_root);
        let display_path = actionable_path.clone().unwrap_or_else(|| raw_path.clone());
        let key = actionable_path
            .as_ref()
            .map(|path| format!("workspace:{path}"))
            .unwrap_or_else(|| format!("external:{display_path}"));
        let patch_preview = file_operation_patch_preview(operation);

        if let Some(index) = indices.get(&key).copied() {
            let file = &mut files[index];
            if file.old_text.is_none() {
                file.old_text.clone_from(&operation.old_text);
            }
            if file.old_text.as_deref() == Some("") {
                // Every remaining line is an addition against an empty baseline,
                // including edits compacted to patches when history is stored.
                if operation.operation == FileOperationKind::Delete {
                    file.empty_baseline_line_count = Some(0);
                } else if let Some(new_text) = operation.new_text.as_deref() {
                    file.empty_baseline_line_count = Some(new_text.lines().count());
                } else if let (Some(line_count), Some(preview)) =
                    (&mut file.empty_baseline_line_count, patch_preview.as_ref())
                {
                    *line_count = line_count
                        .saturating_add(preview.added_lines)
                        .saturating_sub(preview.removed_lines);
                }
            }
            if let Some(new_text) = operation.new_text.as_ref() {
                file.new_text = Some(new_text.clone());
            } else if operation.operation == FileOperationKind::Delete
                && (operation.old_text.is_some() || file.new_text.is_some())
            {
                file.new_text = Some(String::new());
            }
            file.has_text_snapshot |= operation.old_text.is_some() || operation.new_text.is_some();
            if let Some(preview) = patch_preview {
                file.patch_added_lines = file.patch_added_lines.saturating_add(preview.added_lines);
                file.patch_removed_lines = file
                    .patch_removed_lines
                    .saturating_add(preview.removed_lines);
                file.has_patch_counts = true;
            }
            continue;
        }

        let mut new_text = operation.new_text.clone();
        if operation.operation == FileOperationKind::Delete && operation.old_text.is_some() {
            new_text = Some(String::new());
        }
        // A write without old contents establishes an empty baseline. Keeping
        // None here would let a later edit replace it with the created file.
        let old_text = operation
            .old_text
            .clone()
            .or_else(|| (operation.operation == FileOperationKind::Write).then(String::new));
        let empty_baseline_line_count = (old_text.as_deref() == Some(""))
            .then(|| {
                new_text
                    .as_deref()
                    .map(|text| text.lines().count())
                    .or_else(|| {
                        patch_preview.as_ref().map(|preview| {
                            preview.added_lines.saturating_sub(preview.removed_lines)
                        })
                    })
            })
            .flatten();
        indices.insert(key, files.len());
        files.push(TurnFileChangeAccumulator {
            display_path,
            actionable_path,
            old_text,
            new_text,
            has_text_snapshot: operation.old_text.is_some() || operation.new_text.is_some(),
            empty_baseline_line_count,
            patch_added_lines: patch_preview
                .as_ref()
                .map_or(0, |preview| preview.added_lines),
            patch_removed_lines: patch_preview
                .as_ref()
                .map_or(0, |preview| preview.removed_lines),
            has_patch_counts: patch_preview.is_some(),
        });
    }

    TurnFileChangesSummary {
        files: files
            .into_iter()
            .map(|file| {
                let (added_lines, removed_lines) = if let Some(line_count) =
                    file.empty_baseline_line_count
                {
                    (line_count, 0)
                } else if file.has_text_snapshot {
                    let preview =
                        agent_file_diff_preview(file.old_text.as_deref(), file.new_text.as_deref());
                    (preview.added_lines, preview.removed_lines)
                } else if file.has_patch_counts {
                    (file.patch_added_lines, file.patch_removed_lines)
                } else {
                    (0, 0)
                };
                TurnFileChange {
                    review_path: file.actionable_path.clone(),
                    display_path: file.display_path,
                    actionable_path: file.actionable_path,
                    review_staged: false,
                    added_lines,
                    removed_lines,
                    has_line_counts: file.empty_baseline_line_count.is_some()
                        || file.has_text_snapshot
                        || file.has_patch_counts,
                }
            })
            .collect(),
    }
}

pub(in crate::app) fn apply_git_status_to_turn_file_changes(
    summary: &mut TurnFileChangesSummary,
    status: &GitStatusSummary,
) {
    for file in &mut summary.files {
        let Some(path) = file.actionable_path.as_deref() else {
            continue;
        };
        let Some(change) = status
            .changes
            .iter()
            .find(|change| change.path == path || change.original_path.as_deref() == Some(path))
        else {
            continue;
        };
        if !file.has_line_counts {
            file.added_lines = change.additions as usize;
            file.removed_lines = change.deletions as usize;
            file.has_line_counts = true;
        }
        file.review_path = Some(change.path.clone());
        file.review_staged = change.staged && !change.unstaged;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum AgentFileDiffLineKind {
    Context,
    Add,
    Delete,
    Omitted,
}

pub(in crate::app) const AGENT_FILE_DIFF_ROW_HEIGHT_PX: f32 = 20.0;
pub(in crate::app) const AGENT_FILE_DIFF_MAX_VIEWPORT_HEIGHT_PX: f32 = 320.0;
pub(in crate::app) const AGENT_FILE_DIFF_VIRTUALIZE_THRESHOLD: usize = 28;
pub(in crate::app) const AGENT_FILE_DIFF_OVERSCAN_ROWS: usize = 6;
pub(in crate::app) const AGENT_FILE_DIFF_REWINDOW_MARGIN_ROWS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct AgentFileDiffLine {
    pub(in crate::app) kind: AgentFileDiffLineKind,
    pub(in crate::app) text: SharedString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct AgentFileDiffPreview {
    pub(in crate::app) lines: Vec<AgentFileDiffLine>,
    pub(in crate::app) added_lines: usize,
    pub(in crate::app) removed_lines: usize,
    pub(in crate::app) omitted_lines: usize,
    pub(in crate::app) max_line_chars: usize,
}

impl AgentFileDiffPreview {
    pub(in crate::app) fn approximate_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            .saturating_add(
                self.lines
                    .len()
                    .saturating_mul(std::mem::size_of::<AgentFileDiffLine>()),
            )
            .saturating_add(self.lines.iter().map(|line| line.text.len()).sum::<usize>())
    }
}

pub(in crate::app) struct AgentFileDiffPreviewBuilder {
    pub(in crate::app) head: Vec<AgentFileDiffLine>,
    pub(in crate::app) tail: VecDeque<AgentFileDiffLine>,
    pub(in crate::app) head_limit: usize,
    pub(in crate::app) tail_limit: usize,
    pub(in crate::app) total_preview_lines: usize,
    pub(in crate::app) added_lines: usize,
    pub(in crate::app) removed_lines: usize,
}

impl AgentFileDiffPreviewBuilder {
    pub(in crate::app) fn new() -> Self {
        let head_limit = AGENT_FILE_DIFF_MAX_PREVIEW_LINES / 2;
        let tail_limit = AGENT_FILE_DIFF_MAX_PREVIEW_LINES.saturating_sub(head_limit);
        Self {
            head: Vec::with_capacity(head_limit),
            tail: VecDeque::with_capacity(tail_limit),
            head_limit,
            tail_limit,
            total_preview_lines: 0,
            added_lines: 0,
            removed_lines: 0,
        }
    }

    pub(in crate::app) fn push(&mut self, kind: AgentFileDiffLineKind, text: &str) {
        match kind {
            AgentFileDiffLineKind::Add => self.added_lines = self.added_lines.saturating_add(1),
            AgentFileDiffLineKind::Delete => {
                self.removed_lines = self.removed_lines.saturating_add(1)
            }
            AgentFileDiffLineKind::Context | AgentFileDiffLineKind::Omitted => {}
        }
        let line = AgentFileDiffLine {
            kind,
            text: SharedString::from(bounded_agent_diff_line(text)),
        };
        self.total_preview_lines = self.total_preview_lines.saturating_add(1);
        if self.head.len() < self.head_limit {
            self.head.push(line);
        } else if self.tail_limit > 0 {
            if self.tail.len() == self.tail_limit {
                self.tail.pop_front();
            }
            self.tail.push_back(line);
        }
    }

    pub(in crate::app) fn finish(self) -> AgentFileDiffPreview {
        let omitted_lines = self
            .total_preview_lines
            .saturating_sub(self.head.len().saturating_add(self.tail.len()));
        let mut lines = self.head;
        if omitted_lines > 0 {
            lines.push(AgentFileDiffLine {
                kind: AgentFileDiffLineKind::Omitted,
                text: SharedString::from(format!("{omitted_lines} diff lines omitted")),
            });
        }
        lines.extend(self.tail);
        let max_line_chars = lines
            .iter()
            .map(|line| line.text.chars().count())
            .max()
            .unwrap_or(0);
        AgentFileDiffPreview {
            lines,
            added_lines: self.added_lines,
            removed_lines: self.removed_lines,
            omitted_lines,
            max_line_chars,
        }
    }
}

pub(in crate::app) fn agent_file_diff_virtual_window(
    total_lines: usize,
    scroll_offset_y: Pixels,
) -> Range<usize> {
    if total_lines <= AGENT_FILE_DIFF_VIRTUALIZE_THRESHOLD {
        return 0..total_lines;
    }
    let visible_rows = (AGENT_FILE_DIFF_MAX_VIEWPORT_HEIGHT_PX / AGENT_FILE_DIFF_ROW_HEIGHT_PX)
        .ceil() as usize
        + 1;
    let window_span = visible_rows + AGENT_FILE_DIFF_OVERSCAN_ROWS * 2;
    if total_lines <= window_span {
        return 0..total_lines;
    }
    let scroll_top = (-f32::from(scroll_offset_y)).max(0.0);
    let first_visible = (scroll_top / AGENT_FILE_DIFF_ROW_HEIGHT_PX).floor() as usize;
    let end = (first_visible + visible_rows + AGENT_FILE_DIFF_OVERSCAN_ROWS).min(total_lines);
    let start = first_visible
        .saturating_sub(AGENT_FILE_DIFF_OVERSCAN_ROWS)
        .min(end.saturating_sub(window_span));
    start..end
}

pub(in crate::app) fn agent_file_diff_virtual_window_needs_update(
    total_lines: usize,
    mounted: &Range<usize>,
    scroll_offset_y: Pixels,
) -> bool {
    if total_lines <= AGENT_FILE_DIFF_VIRTUALIZE_THRESHOLD
        || (mounted.start == 0 && mounted.end >= total_lines)
    {
        return false;
    }
    let visible_rows = (AGENT_FILE_DIFF_MAX_VIEWPORT_HEIGHT_PX / AGENT_FILE_DIFF_ROW_HEIGHT_PX)
        .ceil() as usize
        + 1;
    let scroll_top = (-f32::from(scroll_offset_y)).max(0.0);
    let first_visible = ((scroll_top / AGENT_FILE_DIFF_ROW_HEIGHT_PX).floor() as usize)
        .min(total_lines.saturating_sub(1));
    let last_visible = (first_visible + visible_rows).min(total_lines);
    let low_guard = if mounted.start == 0 {
        0
    } else {
        mounted.start + AGENT_FILE_DIFF_REWINDOW_MARGIN_ROWS
    };
    let high_guard = if mounted.end >= total_lines {
        total_lines
    } else {
        mounted
            .end
            .saturating_sub(AGENT_FILE_DIFF_REWINDOW_MARGIN_ROWS)
    };
    first_visible < low_guard || last_visible > high_guard
}

pub(in crate::app) fn render_agent_file_diff_virtualized_scroll_area(
    rows: Vec<AnyElement>,
    mounted_window: Range<usize>,
    total_lines: usize,
    max_line_chars: usize,
    scroll: &gpui::ScrollHandle,
    workbench: WeakEntity<VibexWorkbench>,
    cx: &App,
) -> AnyElement {
    let viewport_height = (total_lines.max(1) as f32 * AGENT_FILE_DIFF_ROW_HEIGHT_PX)
        .min(AGENT_FILE_DIFF_MAX_VIEWPORT_HEIGHT_PX);
    let min_content_width = px((max_line_chars as f32
        * f32::from(cx.theme().mono_font_size)
        * 0.62
        + 38.0)
        .ceil()
        .max(1.0));
    let top_spacer_height = mounted_window.start as f32 * AGENT_FILE_DIFF_ROW_HEIGHT_PX;
    let bottom_spacer_height =
        total_lines.saturating_sub(mounted_window.end) as f32 * AGENT_FILE_DIFF_ROW_HEIGHT_PX;
    let scroll_for_wheel = scroll.clone();
    let wheel_window = mounted_window.clone();
    let wheel_workbench = workbench.clone();
    let scroll_for_prepaint = scroll.clone();
    let prepaint_window = mounted_window;

    v_flex()
        .w_full()
        .min_w_0()
        .h(px(viewport_height))
        .flex_none()
        .overflow_hidden()
        .border_t_1()
        .border_color(cx.theme().border.opacity(0.72))
        .child(
            v_flex().flex_1().min_h_0().overflow_hidden().child(
                div().flex_1().min_h_0().overflow_hidden().child(
                    v_flex()
                        .id("agent-file-diff-scroll-area")
                        .size_full()
                        .min_w_0()
                        .relative()
                        .track_scroll(scroll)
                        .overflow_scroll()
                        .scroll_gutter_both()
                        .on_scroll(move |_, _, cx| {
                            cx.stop_propagation();
                            if agent_file_diff_virtual_window_needs_update(
                                total_lines,
                                &wheel_window,
                                scroll_for_wheel.offset().y,
                            ) {
                                let _ = wheel_workbench.update(cx, |this, cx| {
                                    this.notify_timeline_surface_views_only(cx);
                                });
                            }
                        })
                        .on_prepaint(move |_, _, cx| {
                            if agent_file_diff_virtual_window_needs_update(
                                total_lines,
                                &prepaint_window,
                                scroll_for_prepaint.offset().y,
                            ) {
                                let _ = workbench.update(cx, |this, cx| {
                                    this.notify_timeline_surface_views_only(cx);
                                });
                            }
                        })
                        .when(top_spacer_height > 0.0, |this| {
                            this.child(
                                div()
                                    .h(px(top_spacer_height))
                                    .min_w(min_content_width)
                                    .flex_none(),
                            )
                        })
                        .children(rows)
                        .when(bottom_spacer_height > 0.0, |this| {
                            this.child(
                                div()
                                    .h(px(bottom_spacer_height))
                                    .min_w(min_content_width)
                                    .flex_none(),
                            )
                        })
                        .lazy_pinned_scrollbar(scroll, ScrollbarAxis::Both),
                ),
            ),
        )
        .into_any_element()
}

pub(in crate::app) fn render_agent_file_diff_scroll_area(
    rows: Vec<AnyElement>,
    scroll: &gpui::ScrollHandle,
    cx: &App,
) -> AnyElement {
    let viewport_height = (rows.len().max(1) as f32 * 20.0).min(320.0);
    v_flex()
        .w_full()
        .min_w_0()
        .h(px(viewport_height))
        .flex_none()
        .overflow_hidden()
        .border_t_1()
        .border_color(cx.theme().border.opacity(0.72))
        .child(
            v_flex().flex_1().min_h_0().overflow_hidden().child(
                div().flex_1().min_h_0().overflow_hidden().child(
                    v_flex()
                        .id("agent-file-diff-scroll-area")
                        .size_full()
                        .min_w_0()
                        .relative()
                        .track_scroll(scroll)
                        .overflow_scroll()
                        // A two-axis bar: the vertical thumb covers the last
                        // line's trailing glyphs and the horizontal one the
                        // last row, so both lanes are kept clear.
                        .scroll_gutter_both()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .children(rows)
                        .lazy_pinned_scrollbar(scroll, ScrollbarAxis::Both),
                ),
            ),
        )
        .into_any_element()
}

pub(in crate::app) fn agent_file_diff_preview(
    old_text: Option<&str>,
    new_text: Option<&str>,
) -> AgentFileDiffPreview {
    let old_text = old_text.unwrap_or_default();
    let new_text = new_text.unwrap_or_default();
    if old_text == new_text {
        return AgentFileDiffPreviewBuilder::new().finish();
    }

    let diff = TextDiff::configure()
        .timeout(AGENT_FILE_DIFF_TIMEOUT)
        .diff_lines(old_text, new_text);
    let mut preview = AgentFileDiffPreviewBuilder::new();
    let groups = diff.grouped_ops(AGENT_FILE_DIFF_CONTEXT_LINES);
    let mut previous_group_end = None;
    for group in groups {
        if let (Some((previous_old_end, previous_new_end)), Some(first)) =
            (previous_group_end, group.first())
        {
            let skipped = first
                .old_range()
                .start
                .saturating_sub(previous_old_end)
                .max(first.new_range().start.saturating_sub(previous_new_end));
            if skipped > 0 {
                let marker = format!("{skipped} unchanged lines omitted");
                preview.push(AgentFileDiffLineKind::Omitted, &marker);
            }
        }
        for operation in &group {
            for change in diff.iter_changes(operation) {
                let kind = match change.tag() {
                    ChangeTag::Equal => AgentFileDiffLineKind::Context,
                    ChangeTag::Insert => AgentFileDiffLineKind::Add,
                    ChangeTag::Delete => AgentFileDiffLineKind::Delete,
                };
                preview.push(kind, agent_diff_line_text(change.value()));
            }
        }
        previous_group_end = group
            .last()
            .map(|operation| (operation.old_range().end, operation.new_range().end));
    }
    preview.finish()
}

pub(in crate::app) fn file_operation_patch_preview(
    operation: &vibex_core::FileOperationPayload,
) -> Option<AgentFileDiffPreview> {
    let patch = operation.patch.as_ref()?;
    if patch.format != FileOperationPatchFormat::UnifiedDiffV1 {
        return None;
    }

    let mut preview = AgentFileDiffPreviewBuilder::new();
    let mut saw_hunk = false;
    for file in parse_unified_diff(&patch.text) {
        for line in file.lines {
            match line.kind {
                UnifiedDiffLineKind::Hunk => {
                    if saw_hunk {
                        preview.push(AgentFileDiffLineKind::Omitted, "unchanged lines omitted");
                    }
                    saw_hunk = true;
                }
                UnifiedDiffLineKind::Add => preview.push(AgentFileDiffLineKind::Add, &line.content),
                UnifiedDiffLineKind::Delete => {
                    preview.push(AgentFileDiffLineKind::Delete, &line.content)
                }
                UnifiedDiffLineKind::Context => {
                    preview.push(AgentFileDiffLineKind::Context, &line.content)
                }
                UnifiedDiffLineKind::Meta => {}
            }
        }
    }
    Some(preview.finish())
}

pub(in crate::app) fn agent_file_operation_diff_preview(
    operation: &vibex_core::FileOperationPayload,
) -> AgentFileDiffPreview {
    if operation.old_text.is_some() || operation.new_text.is_some() {
        agent_file_diff_preview(operation.old_text.as_deref(), operation.new_text.as_deref())
    } else {
        file_operation_patch_preview(operation)
            .unwrap_or_else(|| AgentFileDiffPreviewBuilder::new().finish())
    }
}

pub(in crate::app) fn file_operation_has_diff(
    operation: &vibex_core::FileOperationPayload,
) -> bool {
    operation.old_text.is_some()
        || operation.new_text.is_some()
        || operation
            .patch
            .as_ref()
            .is_some_and(|patch| patch.format == FileOperationPatchFormat::UnifiedDiffV1)
}

pub(in crate::app) fn agent_diff_line_text(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

pub(in crate::app) fn bounded_agent_diff_line(line: &str) -> String {
    let prefix = utf8_prefix(line, AGENT_FILE_DIFF_MAX_LINE_BYTES);
    if prefix.len() == line.len() {
        prefix.to_string()
    } else {
        format!("{prefix}...(truncated)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum GeneratedImagePreviewSource {
    Local(Arc<std::path::Path>),
    Remote(SharedString),
}

pub(in crate::app) fn generated_image_preview_source(
    reference: &str,
    workspace_root: Option<&str>,
) -> Option<GeneratedImagePreviewSource> {
    let reference = reference.trim();
    if reference.is_empty() || vibex_core::is_data_uri(reference) {
        return None;
    }
    if let Ok(url) = url::Url::parse(reference) {
        match url.scheme() {
            "http" | "https" => {
                return Some(GeneratedImagePreviewSource::Remote(reference.into()));
            }
            "file" => {
                let path = url.to_file_path().ok()?;
                return generated_image_local_source(path, workspace_root);
            }
            _ => return None,
        }
    }
    generated_image_local_source(std::path::PathBuf::from(reference), workspace_root)
}

pub(in crate::app) fn generated_image_local_source(
    path: std::path::PathBuf,
    workspace_root: Option<&str>,
) -> Option<GeneratedImagePreviewSource> {
    if path
        .components()
        .any(|component| component == std::path::Component::ParentDir)
    {
        return None;
    }
    let workspace_root = std::path::Path::new(workspace_root?);
    let path = if path.is_absolute() {
        path
    } else {
        workspace_root.join(path)
    };
    path.starts_with(workspace_root).then(|| {
        GeneratedImagePreviewSource::Local(Arc::<std::path::Path>::from(path.into_boxed_path()))
    })
}

pub(in crate::app) fn agent_activity_status_label(
    status: vibex_core::ToolCallStatus,
) -> &'static str {
    match status {
        vibex_core::ToolCallStatus::Started => locale::text("Started", "已开始", "已開始"),
        vibex_core::ToolCallStatus::Progress => locale::text("Running", "进行中", "進行中"),
        vibex_core::ToolCallStatus::Completed => locale::text("Completed", "已完成", "已完成"),
        vibex_core::ToolCallStatus::Failed => locale::text("Failed", "失败", "失敗"),
    }
}

pub(in crate::app) fn command_status_label(status: vibex_core::CommandStatus) -> &'static str {
    match status {
        vibex_core::CommandStatus::Started => locale::text("Running", "运行中", "執行中"),
        vibex_core::CommandStatus::Completed => locale::text("Completed", "已完成", "已完成"),
        vibex_core::CommandStatus::Failed => locale::text("Failed", "失败", "失敗"),
    }
}

pub(in crate::app) fn timeline_disclosure_body(
    id: String,
    progress: f32,
    body: AnyElement,
) -> AnyElement {
    timeline_disclosure::TimelineDisclosure::new(
        id,
        progress,
        div()
            .w_full()
            .min_w_0()
            .flex_none()
            // The content settles ahead of the height, so the last stretch of
            // the travel reveals finished rows instead of a half-faded block.
            .opacity((progress * 1.4).min(1.0))
            .child(body)
            .into_any_element(),
    )
    .into_any_element()
}

pub(in crate::app) struct ToolCardProjection {
    pub(in crate::app) locale: locale::ResolvedLocale,
    pub(in crate::app) activity: timeline_activity::Activity,
    pub(in crate::app) details: Vec<ToolCardDetailBlock>,
    /// Whether the backend still holds detail this projection could not show.
    ///
    /// A summary payload strips the parts an opened activity renders, so a
    /// stripped command can project to nothing at all while still having
    /// output to show. Without this the row would look like it has nothing to
    /// open, and the reader could never reach the detail.
    pub(in crate::app) details_pending: bool,
    /// The file change a generic tool call's arguments describe, so an edit
    /// reported as a plain tool call is drawn as a diff like any other.
    pub(in crate::app) file_operation: Option<Rc<vibex_core::FileOperationPayload>>,
}

/// One row's [`timeline_activity::Activity`], memoized on its own.
///
/// A tool-activity group summarizes every member row before it paints its one
/// header line, and a projection is not free: it single-lines the tool's
/// summary through a `Vec`, clones the target and a file path, and parses raw
/// tool input JSON to recover a target. A row's own card already reuses its
/// tool-card projection, so the summary reuses this table instead of building
/// the detail blocks it never shows.
pub(in crate::app) struct CachedActivityProjection {
    pub(in crate::app) locale: locale::ResolvedLocale,
    pub(in crate::app) activity: Rc<timeline_activity::Activity>,
}

impl CachedActivityProjection {
    /// The bytes this entry is worth to the bounded table, on the same order as
    /// the tool-card weight it stands in front of.
    pub(in crate::app) fn approximate_bytes(&self) -> usize {
        self.activity.action().len()
            + self.activity.target().len()
            + self.activity.path().map_or(0, str::len)
    }
}

/// Typed expanded content shared by compact activity rows and enhanced cards.
/// Arguments and results retain their own copy and presentation semantics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum ToolCardDetailBlock {
    /// Readable arguments with the exact invocation retained for copying.
    Invocation { value: String, raw: String },
    /// Terminal-style execution card: prompt line, captured output body, and
    /// a cwd / exit footer.
    Terminal {
        command: String,
        cwd: Option<String>,
        output: Option<String>,
        exit_code: Option<i32>,
        failed: bool,
        in_progress: bool,
    },
    /// Search-field-style row with the query, plus an optional muted result
    /// paragraph beneath it.
    Search {
        query: String,
        result: Option<String>,
        failed: bool,
    },
    /// File-path row with a file-type icon, plus an optional summary line.
    File {
        path: String,
        summary: Option<String>,
    },
    /// Bounded monospace result. Its label names the copy action in compact rows.
    Mono { label: String, value: String },
    /// Status-keyed rows, one line each (todo/plan step lists).
    Rows { rows: Vec<(String, String)> },
    /// Muted single-line field (secondary metadata such as an agent label).
    Text {
        label: String,
        value: String,
        accent: bool,
    },
}

impl ToolCardDetailBlock {
    pub(in crate::app) fn estimated_activity_height(
        &self,
        chars_per_line: usize,
        rem_size: f32,
        mono_font_size: f32,
        workspace_root: Option<&str>,
    ) -> f32 {
        let section = |value: &str| {
            (estimated_wrapped_lines(value.trim_end_matches(['\n', '\r']), chars_per_line) as f32
                * mono_font_size
                * 1.5)
                .min(10.0 * rem_size)
                .max(1.25 * rem_size)
        };
        match self {
            Self::Terminal {
                command,
                cwd,
                output,
                exit_code,
                ..
            } => {
                section(command)
                    + output
                        .as_deref()
                        .map_or(0.0, |output| section(output) + 0.5 * rem_size)
                    + if timeline_tool_detail::command_cwd(cwd.as_deref(), workspace_root).is_some()
                        || exit_code.is_some_and(|code| code != 0)
                    {
                        1.75 * rem_size
                    } else {
                        0.0
                    }
            }
            Self::Search { query, result, .. } => {
                section(query)
                    + result
                        .as_deref()
                        .map_or(0.0, |result| section(result) + 0.5 * rem_size)
            }
            Self::File { path, summary } => {
                section(path)
                    + summary
                        .as_deref()
                        .map_or(0.0, |summary| section(summary) + 0.5 * rem_size)
            }
            Self::Invocation { value, .. }
            | Self::Mono { value, .. }
            | Self::Text { value, .. } => section(value),
            Self::Rows { rows } => rows
                .iter()
                .map(|(_, value)| {
                    (estimated_wrapped_lines(value, chars_per_line) as f32 * 1.25 + 0.25) * rem_size
                })
                .sum::<f32>(),
        }
    }

    pub(in crate::app) fn approximate_bytes(&self) -> usize {
        match self {
            Self::Invocation { value, raw } => value.len().saturating_add(raw.len()),
            Self::Terminal {
                command,
                cwd,
                output,
                ..
            } => {
                command.len()
                    + cwd.as_ref().map_or(0, String::len)
                    + output.as_ref().map_or(0, String::len)
            }
            Self::Search { query, result, .. } => {
                query.len() + result.as_ref().map_or(0, String::len)
            }
            Self::File { path, summary } => path.len() + summary.as_ref().map_or(0, String::len),
            Self::Mono { label, value } => label.len().saturating_add(value.len()),
            Self::Rows { rows } => rows
                .iter()
                .map(|(key, value)| key.len().saturating_add(value.len()))
                .sum::<usize>(),
            Self::Text { label, value, .. } => label.len().saturating_add(value.len()),
        }
    }

    /// First-layout height of the block, wrapped against the content box the
    /// card will paint into.
    pub(in crate::app) fn estimated_height(&self, chars_per_line: usize) -> f32 {
        match self {
            Self::Terminal {
                command,
                output,
                in_progress,
                ..
            } => {
                // Prompt row, cwd/exit footer, and the exit banner padding.
                let mut height = 24.0 + 20.0 + estimated_pre_block_height(command) + 24.0;
                if let Some(output) = output {
                    height += 20.0 + estimated_pre_block_height(output);
                }
                if *in_progress {
                    height += 24.0;
                }
                height
            }
            Self::Search { query, result, .. } => {
                // Query truncates to one line inside the search-field row.
                let _ = query;
                let mut height = 36.0;
                if let Some(result) = result {
                    height +=
                        (estimated_wrapped_lines(result, chars_per_line) as f32) * 20.0 + 20.0;
                }
                height
            }
            Self::File { path, summary } => {
                let _ = path;
                let mut height = 36.0;
                if let Some(summary) = summary {
                    height +=
                        (estimated_wrapped_lines(summary, chars_per_line) as f32) * 20.0 + 4.0;
                }
                height
            }
            Self::Invocation { value, .. } | Self::Mono { value, .. } => {
                24.0 + estimated_pre_block_height(value)
            }
            Self::Rows { rows } => 24.0 + rows.len() as f32 * 24.0,
            Self::Text { value, .. } => {
                (estimated_wrapped_lines(value, chars_per_line) as f32) * 20.0 + 16.0
            }
        }
    }
}

impl ToolCardProjection {
    pub(in crate::app) fn approximate_bytes(&self) -> usize {
        self.activity.approximate_bytes()
            + self
                .details
                .iter()
                .map(ToolCardDetailBlock::approximate_bytes)
                .sum::<usize>()
            + self.file_operation.as_ref().map_or(0, |operation| {
                operation.path.len()
                    + operation.old_text.as_ref().map_or(0, String::len)
                    + operation.new_text.as_ref().map_or(0, String::len)
            })
    }
}

pub(in crate::app) use vibex_ui::timeline::ActivityKind as ProcessActivityIcon;
#[cfg(test)]
pub(in crate::app) use vibex_ui::timeline::generic_activity_kind as generic_tool_activity_icon;

pub(in crate::app) fn process_activity_icon(kind: ProcessActivityIcon) -> Icon {
    match kind {
        ProcessActivityIcon::Command => Icon::new(IconName::SquareTerminal),
        ProcessActivityIcon::Search => Icon::new(IconName::Search),
        ProcessActivityIcon::Directory => Icon::new(IconName::Folder),
        ProcessActivityIcon::FileRead => Icon::default().path("icons/vibex/file-text.svg"),
        ProcessActivityIcon::FileEdit => Icon::default().path("icons/vibex/pencil.svg"),
        ProcessActivityIcon::FileCreate => Icon::default().path("icons/vibex/file-plus.svg"),
        ProcessActivityIcon::FileDelete => Icon::default().path("icons/vibex/trash-2.svg"),
        ProcessActivityIcon::Todo => Icon::default().path("icons/vibex/list-checks.svg"),
        ProcessActivityIcon::Collaboration => Icon::new(IconName::User),
        ProcessActivityIcon::Image => Icon::default().path("icons/vibex/image.svg"),
        ProcessActivityIcon::Integration => Icon::default().path("icons/vibex/plug-zap.svg"),
        ProcessActivityIcon::Web => Icon::new(IconName::Globe),
        ProcessActivityIcon::Retry => Icon::default().path("icons/vibex/wifi-outlined.svg"),
        ProcessActivityIcon::Generic => Icon::default().path("icons/vibex/zap.svg"),
    }
}

pub(in crate::app) fn plan_step_status_text(status: vibex_core::PlanStepStatus) -> &'static str {
    match status {
        vibex_core::PlanStepStatus::Pending => "pending",
        vibex_core::PlanStepStatus::Running => "running",
        vibex_core::PlanStepStatus::Completed => "completed",
        vibex_core::PlanStepStatus::Failed => "failed",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct PermissionCardProjection {
    pub(in crate::app) action: Option<String>,
    pub(in crate::app) details: Vec<(String, String)>,
    /// The change an Edit or Write would make, as a unified diff.
    pub(in crate::app) diff: Option<String>,
}

pub(in crate::app) fn permission_request_is_pending(
    row: &TimelineRow,
    request: &vibex_core::PermissionRequest,
) -> bool {
    row.pending_permission
        && row.turn_pending_permission
        && request.status == vibex_core::PermissionRequestStatus::Pending
}

pub(in crate::app) fn elicitation_request_is_pending(
    row: &TimelineRow,
    request: &ElicitationRequest,
) -> bool {
    row.pending_permission
        && row.turn_pending_permission
        && request.status == vibex_core::ElicitationRequestStatus::Pending
}

/// One settled answer, ready to paint.
pub(in crate::app) struct ElicitationAnswerSummary {
    pub(in crate::app) label: String,
    /// Human-readable value for the collapsed one-line preview.
    pub(in crate::app) value: String,
    /// Chosen option titles, when the field offered a fixed option set. Option
    /// answers paint as chips so a choice stays scannable next to free text.
    pub(in crate::app) choices: Vec<String>,
}

pub(in crate::app) fn elicitation_field_options(
    kind: &ElicitationFieldKind,
) -> &[vibex_core::ElicitationOption] {
    match kind {
        ElicitationFieldKind::Text { options, .. }
        | ElicitationFieldKind::MultiSelect { options, .. } => options,
        ElicitationFieldKind::Number { .. }
        | ElicitationFieldKind::Integer { .. }
        | ElicitationFieldKind::Boolean { .. }
        | ElicitationFieldKind::Unsupported { .. } => &[],
    }
}

/// The fields a settled request actually recorded answers for, in form order.
///
/// Optional fields the user left empty have no answer entry, and a declined or
/// cancelled request has none at all — the caller decides how to say so.
pub(in crate::app) fn elicitation_answer_summaries(
    request: &ElicitationRequest,
    resolution: Option<&vibex_core::ElicitationResolution>,
) -> Vec<ElicitationAnswerSummary> {
    let Some(resolution) = resolution else {
        return Vec::new();
    };
    request
        .fields
        .iter()
        .filter_map(|field| {
            let answer = resolution.answers.get(&field.id)?;
            Some(elicitation_answer_summary(field, answer))
        })
        .collect()
}

pub(in crate::app) fn elicitation_answer_summary(
    field: &ElicitationField,
    answer: &vibex_core::ElicitationAnswerValue,
) -> ElicitationAnswerSummary {
    let options = elicitation_field_options(&field.kind);
    let option_title = |value: &str| {
        options
            .iter()
            .find(|option| option.value == value)
            .map(|option| option.title.clone())
            .unwrap_or_else(|| value.to_string())
    };
    let (value, choices) = match answer {
        vibex_core::ElicitationAnswerValue::String(value) => {
            let title = option_title(value);
            let choices = if options.is_empty() {
                Vec::new()
            } else {
                vec![title.clone()]
            };
            (title, choices)
        }
        vibex_core::ElicitationAnswerValue::Integer(value) => (value.to_string(), Vec::new()),
        vibex_core::ElicitationAnswerValue::Number(value) => (value.clone(), Vec::new()),
        vibex_core::ElicitationAnswerValue::Boolean(value) => (
            if *value {
                locale::text("Yes", "是", "是")
            } else {
                locale::text("No", "否", "否")
            }
            .to_string(),
            Vec::new(),
        ),
        vibex_core::ElicitationAnswerValue::StringArray(values) => {
            let titles = values
                .iter()
                .map(|value| option_title(value))
                .collect::<Vec<_>>();
            if titles.is_empty() {
                (locale::text("None", "未选择", "未選擇").to_string(), titles)
            } else {
                (titles.join(locale::text(", ", "、", "、")), titles)
            }
        }
    };
    let value = if value.trim().is_empty() {
        "—".to_string()
    } else {
        value
    };
    ElicitationAnswerSummary {
        label: field.title.clone(),
        value,
        choices,
    }
}

pub(in crate::app) fn elicitation_answer_preview_text(
    answers: &[ElicitationAnswerSummary],
) -> String {
    answers
        .iter()
        .map(|answer| format!("{}: {}", answer.label, answer.value))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The settled state of an elicitation as the timeline reports it: the durable
/// resolution action when the session kept one, otherwise the request status.
pub(in crate::app) fn elicitation_resolution_status(
    request: &ElicitationRequest,
    resolution: Option<&vibex_core::ElicitationResolution>,
) -> (Option<ElicitationResolutionAction>, &'static str) {
    match resolution.map(|resolution| resolution.action) {
        Some(action) => (Some(action), elicitation_resolution_action_label(action)),
        None => match request.status {
            vibex_core::ElicitationRequestStatus::Accepted => (
                Some(ElicitationResolutionAction::Accept),
                elicitation_resolution_action_label(ElicitationResolutionAction::Accept),
            ),
            vibex_core::ElicitationRequestStatus::Declined => (
                Some(ElicitationResolutionAction::Decline),
                elicitation_resolution_action_label(ElicitationResolutionAction::Decline),
            ),
            vibex_core::ElicitationRequestStatus::Cancelled => (
                Some(ElicitationResolutionAction::Cancel),
                elicitation_resolution_action_label(ElicitationResolutionAction::Cancel),
            ),
            vibex_core::ElicitationRequestStatus::Pending => {
                (None, locale::text("Resolved", "已完成", "已完成"))
            }
        },
    }
}

pub(in crate::app) fn elicitation_resolution_action_label(
    action: ElicitationResolutionAction,
) -> &'static str {
    match action {
        ElicitationResolutionAction::Accept => locale::text("Submitted", "已提交", "已提交"),
        ElicitationResolutionAction::Decline => locale::text("Declined", "已拒绝", "已拒絕"),
        ElicitationResolutionAction::Cancel => locale::text("Cancelled", "已取消", "已取消"),
    }
}

pub(in crate::app) fn permission_request_status_label(
    status: vibex_core::PermissionRequestStatus,
    pending: bool,
) -> &'static str {
    if pending {
        return locale::text("Waiting for confirmation", "等待确认", "等待確認");
    }
    match status {
        vibex_core::PermissionRequestStatus::Pending => {
            locale::text("Processed", "已处理", "已處理")
        }
        vibex_core::PermissionRequestStatus::Approved => {
            locale::text("Approved", "已允许", "已允許")
        }
        vibex_core::PermissionRequestStatus::Denied => locale::text("Denied", "已拒绝", "已拒絕"),
        vibex_core::PermissionRequestStatus::Expired => locale::text("Expired", "已过期", "已過期"),
    }
}

pub(in crate::app) fn permission_risk_label(
    risk: vibex_core::PermissionRiskCategory,
) -> &'static str {
    match risk {
        vibex_core::PermissionRiskCategory::Command => {
            locale::text("Command execution", "命令执行", "命令執行")
        }
        vibex_core::PermissionRiskCategory::FileReadSensitive => {
            locale::text("Sensitive file access", "敏感文件访问", "敏感檔案存取")
        }
        vibex_core::PermissionRiskCategory::FileWrite => {
            locale::text("File change", "文件修改", "檔案修改")
        }
        vibex_core::PermissionRiskCategory::FileDeleteOrMove => {
            locale::text("Delete or move", "删除或移动", "刪除或移動")
        }
        vibex_core::PermissionRiskCategory::Network => {
            locale::text("Network access", "网络访问", "網路存取")
        }
        vibex_core::PermissionRiskCategory::GitDestructive => {
            locale::text("Git destructive action", "Git 危险操作", "Git 危險操作")
        }
        vibex_core::PermissionRiskCategory::ProviderConfigExport => {
            locale::text("Configuration export", "配置导出", "設定匯出")
        }
        vibex_core::PermissionRiskCategory::CustomTool => {
            locale::text("Tool action", "工具操作", "工具操作")
        }
    }
}

pub(in crate::app) fn permission_embedded_description(
    risk: vibex_core::PermissionRiskCategory,
) -> &'static str {
    match risk {
        vibex_core::PermissionRiskCategory::Command => locale::text(
            "Confirm whether the Agent may run this command.",
            "请确认是否允许 Agent 执行此命令。",
            "請確認是否允許 Agent 執行此命令。",
        ),
        _ => locale::text(
            "Confirm this action before the Agent continues.",
            "请确认此操作，确认后 Agent 将继续。",
            "請確認此操作，確認後 Agent 將繼續。",
        ),
    }
}

pub(in crate::app) fn permission_request_display_title(
    request: &vibex_core::PermissionRequest,
) -> String {
    let normalized = normalize_permission_detail_label(&request.title);
    if matches!(
        normalized.as_str(),
        "execute" | "command" | "run" | "terminal" | "permission" | "allow"
    ) {
        return match request.risk_category {
            vibex_core::PermissionRiskCategory::Command => locale::text(
                "The Agent is requesting permission to run a command.",
                "Agent 请求运行一条命令。",
                "Agent 請求執行一條命令。",
            ),
            vibex_core::PermissionRiskCategory::FileReadSensitive => locale::text(
                "The Agent is requesting access to a sensitive file.",
                "Agent 请求访问敏感文件。",
                "Agent 請求存取敏感檔案。",
            ),
            vibex_core::PermissionRiskCategory::FileWrite => locale::text(
                "The Agent is requesting permission to change a file.",
                "Agent 请求修改文件。",
                "Agent 請求修改檔案。",
            ),
            vibex_core::PermissionRiskCategory::FileDeleteOrMove => locale::text(
                "The Agent is requesting permission to delete or move a file.",
                "Agent 请求删除或移动文件。",
                "Agent 請求刪除或移動檔案。",
            ),
            vibex_core::PermissionRiskCategory::Network => locale::text(
                "The Agent is requesting network access.",
                "Agent 请求访问网络。",
                "Agent 請求存取網路。",
            ),
            vibex_core::PermissionRiskCategory::GitDestructive => locale::text(
                "The Agent is requesting a destructive Git action.",
                "Agent 请求执行 Git 危险操作。",
                "Agent 請求執行 Git 危險操作。",
            ),
            vibex_core::PermissionRiskCategory::ProviderConfigExport => locale::text(
                "The Agent is requesting permission to export configuration.",
                "Agent 请求导出配置。",
                "Agent 請求匯出設定。",
            ),
            vibex_core::PermissionRiskCategory::CustomTool => locale::text(
                "The Agent is requesting permission to use a tool.",
                "Agent 请求执行工具操作。",
                "Agent 請求執行工具操作。",
            ),
        }
        .to_string();
    }
    if let Some(localized) = vibex_ui::permission_copy::localize_permission_title(
        locale::current_locale().shared(),
        &request.title,
    ) {
        return localized;
    }
    request.title.clone()
}

pub(in crate::app) fn permission_card_projection(
    request: &vibex_core::PermissionRequest,
) -> PermissionCardProjection {
    let mut projection = PermissionCardProjection {
        action: None,
        details: Vec::new(),
        diff: None,
    };
    for detail in &request.details {
        let value = detail.value.trim();
        if value.is_empty() {
            continue;
        }
        let label = normalize_permission_detail_label(&detail.label);
        match label.as_str() {
            "command" | "cmd" | "shellcommand" => {
                projection.action.get_or_insert_with(|| value.to_string());
            }
            "input" | "rawinput" => {
                project_permission_input(value, &mut projection);
            }
            "cwd" | "workdir" | "workingdirectory" => {
                push_permission_detail(&mut projection.details, "cwd", value);
            }
            "args" | "arguments" => {
                push_permission_detail(&mut projection.details, "args", value);
            }
            "diff" => {
                projection.diff.get_or_insert_with(|| value.to_string());
            }
            label if label.contains("env") => {
                push_permission_detail(&mut projection.details, "env", value);
            }
            "tool" | "toolcallid" | "requestid" | "providerrequestid" | "source" => {}
            label if label.starts_with("option") => {}
            _ => push_permission_detail(&mut projection.details, &detail.label, value),
        }
    }
    // An Edit or Write card's raw input is the diff again, as JSON.
    if projection.diff.is_some() {
        projection.details.retain(|(label, _)| label != "input");
    }
    projection
}

/// The option a bare `Y` or `N` answers with, if the key names one.
///
/// `Some(Some(id))` is the single option of that kind; `Some(None)` sends the
/// kind alone, for a provider without options or a card with several deny
/// options (each refuses, and the runtime takes the narrowest). `None` means
/// the key names nothing: the card offers no option of the kind, or offers
/// two allow options of it, and guessing could grant more than was meant.
pub(in crate::app) fn bare_key_permission_option(
    options: &[vibex_core::PermissionResponseOption],
    response: PermissionResponseKind,
) -> Option<Option<String>> {
    if options.is_empty() {
        return Some(None);
    }
    let mut matching = options.iter().filter(|option| option.response == response);
    let first = matching.next()?;
    if matching.next().is_none() {
        return Some(Some(first.option_id.clone()));
    }
    (response == PermissionResponseKind::Deny).then_some(None)
}

pub(in crate::app) fn project_permission_input(
    value: &str,
    projection: &mut PermissionCardProjection,
) {
    let Ok(input) = serde_json::from_str::<serde_json::Value>(value) else {
        // JSON that does not parse is a raw input the runtime cut at its
        // size limit, not a command; it is listed as a detail rather than
        // shown as the action. Anything else is the adapter's own text.
        if value.starts_with(['{', '[']) {
            push_permission_detail(&mut projection.details, "input", value);
        } else {
            projection.action.get_or_insert_with(|| value.to_string());
        }
        return;
    };
    let Some(object) = input.as_object() else {
        if let Some(value) = input.as_str() {
            projection.action.get_or_insert_with(|| value.to_string());
        }
        return;
    };
    if let Some(command) = ["command", "cmd", "shellCommand"]
        .iter()
        .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
    {
        projection.action.get_or_insert_with(|| command.to_string());
    }
    if let Some(cwd) = ["cwd", "workdir", "workingDirectory"]
        .iter()
        .find_map(|key| object.get(*key).and_then(serde_json::Value::as_str))
    {
        push_permission_detail(&mut projection.details, "cwd", cwd);
    }
    if let Some(args) = object.get("args").and_then(serde_json::Value::as_array) {
        let args = args
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        if !args.is_empty() {
            push_permission_detail(&mut projection.details, "args", &args);
        }
    }
}

/// An Edit or Write card's unified diff, one coloured line per row, in a
/// bounded scroll box so a large change does not push the answer buttons off
/// screen.
pub(in crate::app) fn render_permission_diff(id: String, diff: &str, cx: &App) -> AnyElement {
    let rows = permission_diff_lines(diff).into_iter().map(|(line, kind)| {
        let color = match kind {
            PermissionDiffLine::Header | PermissionDiffLine::Hunk => cx.theme().muted_foreground,
            PermissionDiffLine::Added => cx.theme().success,
            PermissionDiffLine::Removed => cx.theme().danger,
            PermissionDiffLine::Context => cx.theme().foreground.opacity(0.82),
        };
        div().min_w_0().text_color(color).child(if line.is_empty() {
            " ".to_string()
        } else {
            line.to_string()
        })
    });
    v_flex()
        .min_w_0()
        .max_h(px(320.0))
        .overflow_y_lazy_scrollbar(id)
        .rounded_md()
        .bg(cx.theme().muted.opacity(0.55))
        .px(px(10.0))
        .py_2()
        .scroll_gutter()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(cx.theme().mono_font_size)
        .font_weight(code_font_weight(cx))
        .line_height(gpui::relative(1.5))
        .children(rows)
        .into_any_element()
}

/// What one line of a permission diff is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum PermissionDiffLine {
    /// `--- path` / `+++ path`.
    Header,
    /// `@@ -a,b +c,d @@`.
    Hunk,
    Added,
    Removed,
    Context,
}

/// Each line of a unified diff with what it is.
///
/// A file header is a `--- ` line directly followed by a `+++ ` line (and
/// that `+++ ` line). Matching the prefix alone coloured a removed line whose
/// own text starts with `--` (a SQL or Lua comment) as a header.
pub(in crate::app) fn permission_diff_lines(diff: &str) -> Vec<(&str, PermissionDiffLine)> {
    let lines = diff.lines().collect::<Vec<_>>();
    let mut kinds = Vec::with_capacity(lines.len());
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        if line.starts_with("--- ")
            && lines
                .get(index + 1)
                .is_some_and(|next| next.starts_with("+++ "))
        {
            kinds.push((line, PermissionDiffLine::Header));
            kinds.push((lines[index + 1], PermissionDiffLine::Header));
            index += 2;
            continue;
        }
        let kind = if line.starts_with("@@") {
            PermissionDiffLine::Hunk
        } else if line.starts_with('+') {
            PermissionDiffLine::Added
        } else if line.starts_with('-') {
            PermissionDiffLine::Removed
        } else {
            PermissionDiffLine::Context
        };
        kinds.push((line, kind));
        index += 1;
    }
    kinds
}

pub(in crate::app) fn push_permission_detail(
    details: &mut Vec<(String, String)>,
    label: &str,
    value: &str,
) {
    if !details
        .iter()
        .any(|(existing_label, existing_value)| existing_label == label && existing_value == value)
    {
        details.push((label.to_string(), value.to_string()));
    }
}

pub(in crate::app) fn normalize_permission_detail_label(label: &str) -> String {
    label
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(in crate::app) fn permission_detail_label(label: &str) -> String {
    vibex_ui::permission_copy::localize_permission_detail_label(
        locale::current_locale().shared(),
        label,
    )
}

pub(in crate::app) fn permission_detail_value(value: &str) -> String {
    vibex_ui::permission_copy::localize_permission_detail_value(
        locale::current_locale().shared(),
        value,
    )
}

pub(in crate::app) fn permission_response_label(kind: PermissionResponseKind) -> &'static str {
    // Known-bug ledger `react.permission.raw-response-labels`: GPUI localizes the
    // response labels that Tauri rendered as raw enum values.
    match kind {
        PermissionResponseKind::Approve => locale::text("Approve", "允许", "允許"),
        PermissionResponseKind::Deny => locale::text("Deny", "拒绝", "拒絕"),
        PermissionResponseKind::AlwaysAllowForSession => locale::text(
            "Always allow for session",
            "本会话始终允许",
            "本會話始終允許",
        ),
    }
}

/// The live reading reduced to the one line a status surface can draw.
///
/// The runtime's markdown becomes plain text, whitespace collapses, a dangling
/// sentence stop is trimmed, and a line with no readable word falls back to
/// `fallback`. No ellipsis is added: the callers decide whether the mark of
/// work still in progress belongs on their surface.
pub(in crate::app) fn agent_progress_stem(label: &str, fallback: &str) -> String {
    let (plain_text, _) = agent_markdown_summary(label);
    let compact = compact_agent_turn_preview_message(&plain_text);
    let stem = compact.trim_end().trim_end_matches(['.', '…']).trim_end();
    let has_visible_content = stem.chars().any(|character| {
        character.is_alphanumeric()
            || (!character.is_whitespace() && !character.is_ascii_punctuation())
    });
    let stem = if has_visible_content {
        stem
    } else {
        fallback.trim_end().trim_end_matches(['.', '…']).trim_end()
    };
    stem.to_string()
}

/// The same stem closed with the one ellipsis an in-progress row wears.
///
/// This is the timeline's pending indicator: the row is the surface that says
/// work is still arriving, so the mark belongs here and nowhere else.
pub(in crate::app) fn agent_progress_label(label: &str, fallback: &str) -> String {
    format!("{}...", agent_progress_stem(label, fallback))
}

pub(in crate::app) fn agent_progress_tooltip(label: &str, fallback: &str) -> String {
    let (plain_text, _) = agent_markdown_summary(label);
    let text = plain_text.trim();
    if text.is_empty() {
        fallback.to_string()
    } else {
        text.to_string()
    }
}

pub(in crate::app) fn shimmer_scan_position(
    delta: f32,
    visible_start: f32,
    visible_span: f32,
) -> f32 {
    let pass_phase = (delta * SHIMMER_SCAN_PASSES).fract();
    // Reserve the last 12% of each pass as a clean off-edge breath and clear
    // 0.50 × visible_span past both ends (> 0.42 scan_radius) so loop wraps
    // never snap the first or last glyph.
    const ACTIVE_FRACTION: f32 = 0.88;
    let margin = visible_span * 0.50;
    if pass_phase >= ACTIVE_FRACTION {
        return visible_start + visible_span + margin;
    }
    let t = (pass_phase / ACTIVE_FRACTION).clamp(0.0, 1.0);
    let smooth = t * t * (3.0 - 2.0 * t);
    let travel = t * 0.85 + smooth * 0.15;
    visible_start - margin + travel * (visible_span + margin * 2.0)
}

pub(in crate::app) fn shimmer_color(
    base: Hsla,
    glow: Hsla,
    position: f32,
    scan_position: f32,
    scan_radius: f32,
) -> Hsla {
    let dist = (position - scan_position).abs() / scan_radius.max(1e-4);
    if dist >= 1.0 {
        return base;
    }
    let hann = 0.5 * (1.0 + (dist * std::f32::consts::PI).cos());
    let intensity = hann.powf(1.15);
    if intensity >= 0.998 {
        return glow;
    }
    base.mix_oklab(glow, 1.0 - intensity)
}

pub(in crate::app) fn truncate_agent_thinking_label(label: &str) -> String {
    let characters = label.chars().collect::<Vec<_>>();
    if characters.len() <= AGENT_THINKING_LABEL_MAX_CHARS {
        return label.to_string();
    }
    characters[..AGENT_THINKING_LABEL_MAX_CHARS - 3]
        .iter()
        .collect::<String>()
        + "..."
}

pub(in crate::app) fn reasoning_preview_text(label: &str) -> String {
    let normalized = label.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_agent_thinking_label(normalized.trim())
}

/// How much of a settled row body the reader sees before asking for the rest.
///
/// A settled body longer than this is drawn as its head, with a control on the
/// row that opens the rest. The allowance is a reading choice rather than a
/// performance one: a body past [`TIMELINE_BODY_VIEWPORT_MIN_BYTES`] is laid out
/// as chunks whether it is folded or opened, so what a fold hides costs a frame
/// nothing. Twelve kilobytes is about four thousand Chinese characters — a long
/// message, in a language where a smaller allowance reads as a third of the text.
pub(in crate::app) const TIMELINE_BODY_VISIBLE_BYTES: usize = 12 * 1024;

/// The shortest body that is read as chunks of itself.
///
/// Below this a body is small enough to hand to one surface whole. Above it the
/// body is cut into chunks and the transcript lays out only the chunks the
/// screen shows, so what the body costs stops following its length while the
/// body itself still scrolls with the page. The decision is the length's alone,
/// not whether the reader has opened the body: a folded body draws its head
/// through the same window, which is why the fold allowance sits above this one.
///
/// The allowance is deliberately below the folded one: a Markdown surface's
/// frame cost is not linear in what it is handed so much as it is punishing
/// past a point (measured: revealing every body of a real session cost 104 ms a
/// frame with one 31 KB surface in view, against 4.2 ms a frame for the same
/// page laid out as chunks).
pub(in crate::app) const TIMELINE_BODY_VIEWPORT_MIN_BYTES: usize = 8 * 1024;

/// How much prose one chunk of a windowed body holds.
pub(in crate::app) const TIMELINE_BODY_CHUNK_BYTES: usize = 4 * 1024;

/// What one chunk may hold before the split stops looking for a paragraph break.
///
/// A fence or a paragraph that outruns this is cut where it stands; a chunk is
/// a layout unit, not a semantic one.
pub(in crate::app) const TIMELINE_BODY_CHUNK_MAX_BYTES: usize = 16 * 1024;

/// Pixels of slack the window keeps above and below the chunks it shows.
///
/// A chunk is a few kilobytes of prose, so this is one chunk on either side of
/// the band at most.
pub(in crate::app) const TIMELINE_BODY_CHUNK_OVERSCAN_PX: f32 = 320.0;

/// The least of that allowance a cut at a line boundary keeps.
///
/// A body whose first line outruns the whole allowance is cut inside that line
/// rather than handed over as one endless row.
pub(in crate::app) const TIMELINE_BODY_VISIBLE_MIN_BYTES: usize = TIMELINE_BODY_VISIBLE_BYTES / 2;

/// The head of a body that outruns the allowance, and the bytes left behind.
///
/// The cut lands on the last line boundary inside the allowance, so the head
/// reads as whole prose instead of stopping mid-sentence where a paragraph
/// break was available — falling back to the allowance itself when a single
/// line outruns it.
pub(in crate::app) fn folded_body_parts(body: &str) -> (&str, usize) {
    if body.len() <= TIMELINE_BODY_VISIBLE_BYTES {
        return (body, 0);
    }
    let allowance = vibex_ui::markdown::utf8_prefix(body, TIMELINE_BODY_VISIBLE_BYTES);
    let cut = allowance
        .rfind('\n')
        .filter(|index| *index >= TIMELINE_BODY_VISIBLE_MIN_BYTES)
        .map_or(allowance.len(), |index| index + 1);
    let head = allowance.get(..cut).unwrap_or(allowance);
    (head, body.len() - head.len())
}

/// Whether a row's body is drawn folded.
///
/// Only prose bodies fold: a plan, a file diff or a tool card already bounds
/// itself, and the reader's own reveal always wins over this. A body still
/// arriving is the reader's live view of the Agent's work and is left alone —
/// but only while its turn is live. A row keeps its `streaming` flag after the
/// turn ends whenever the provider narrated an answer as deltas and never sent
/// a final message, and the projection folds those deltas into one row: that
/// row's body is the whole answer, and laying it out whole is what costs a
/// turn's worth of prose on every frame (measured: the rows of one finished
/// turn cost 12 ms a frame until the answer folded, 0.2 ms after).
pub(in crate::app) fn timeline_row_body_folds(row: &TimelineRow, turn_live: bool) -> bool {
    matches!(
        row.kind,
        TimelineRowKind::AgentMessage | TimelineRowKind::Reasoning
    ) && (!row.streaming || !turn_live)
}

/// Where one windowed body is cut into the chunks the window lays out.
///
/// A chunk breaks at a blank line when one is available, so a table, a list or a
/// paragraph travels inside one chunk and every chunk starts on a whole
/// Markdown block. A paragraph too long to fit is cut on its own line boundary
/// at the chunk size instead, so prose written as one block still travels in
/// chunks rather than in one body-sized surface. A fence travels whole when it
/// fits: the split refuses to cut inside one until a chunk has run past
/// [`TIMELINE_BODY_CHUNK_MAX_BYTES`], at which point the cut is forced and the
/// chunk is a layout unit rather than a semantic one. The chunks are the body's
/// own ranges: concatenating them is the body, so the window can address prose
/// by chunk without copying it.
pub(in crate::app) fn timeline_body_chunks(body: &str) -> Vec<Range<usize>> {
    let mut chunks = Vec::new();
    let mut start = 0_usize;
    let mut offset = 0_usize;
    let mut fence: Option<String> = None;
    let mut blank: Option<usize> = None;
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_start();
        match fence.as_deref() {
            Some(marker) if trimmed.starts_with(marker) => fence = None,
            Some(_) => {}
            None => {
                if let Some(marker) = timeline_markdown_fence(trimmed) {
                    fence = Some(marker);
                } else if line.trim().is_empty() {
                    blank = Some(offset + line.len());
                }
            }
        }
        offset += line.len();
        let held = offset - start;
        let at_chunk = fence.is_none() && held >= TIMELINE_BODY_CHUNK_BYTES;
        if at_chunk || held >= TIMELINE_BODY_CHUNK_MAX_BYTES {
            let end = match blank.filter(|end| *end > start && *end <= offset) {
                Some(end) if held < TIMELINE_BODY_CHUNK_MAX_BYTES => end,
                _ => offset,
            };
            chunks.push(start..end);
            start = end;
            blank = None;
        }
    }
    if start < body.len() {
        chunks.push(start..body.len());
    }
    if chunks.is_empty() {
        chunks.push(0..body.len());
    }
    chunks
}

/// The fence marker a line opens, when it opens one.
///
/// CommonMark's two fences are a run of three or more backticks or tildes; the
/// closer is a run of the same character at least as long, which
/// [`timeline_body_chunks`] approximates by the marker's own kind and length.
pub(in crate::app) fn timeline_markdown_fence(line: &str) -> Option<String> {
    let marker = line.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let run = line
        .chars()
        .take_while(|character| *character == marker)
        .count();
    (run >= 3).then(|| marker.to_string().repeat(run))
}

/// One windowed body's layout: where its chunks are and how tall each one is.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct TimelineBodyWindow {
    /// The row revision the chunks were cut from.
    pub(in crate::app) revision: i64,
    /// How many bytes the text these ranges address holds.
    ///
    /// A row draws its head while folded and the whole body once the reader
    /// opens it, and both shapes share a revision. The length is what tells the
    /// two tables apart, so a reveal cannot leave the frame addressing the
    /// opened body through the head's ranges.
    pub(in crate::app) body_len: usize,
    /// The body's own byte ranges, in order.
    pub(in crate::app) chunks: Vec<Range<usize>>,
    /// The height of each chunk: measured where the window has shown it,
    /// estimated from its text before that.
    pub(in crate::app) heights: Vec<f32>,
}

impl TimelineBodyWindow {
    /// The heights the window lays its chunks out with, as absolute origins.
    pub(in crate::app) fn origins(&self) -> Vec<Pixels> {
        let mut origins = Vec::with_capacity(self.heights.len());
        let mut offset = 0.0_f32;
        for height in &self.heights {
            origins.push(px(offset));
            offset += *height;
        }
        origins
    }

    pub(in crate::app) fn total_height(&self) -> Pixels {
        px(self.heights.iter().sum::<f32>())
    }

    /// The bytes a chunk addresses.
    pub(in crate::app) fn source<'a>(&self, body: &'a str, index: usize) -> &'a str {
        self.chunks
            .get(index)
            .and_then(|range| body.get(range.clone()))
            .unwrap_or_default()
    }
}

/// Where a settled body is cut for the folded shape.
///
/// The row's own revision answers it, so a visible row asks for its cut once
/// per revision rather than once per frame — and a reader who opens the whole
/// body gets a different cut (the whole body) under the same key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct TimelineBodyFold {
    /// Whether the reader had asked for the whole body when the cut was taken.
    pub(in crate::app) revealed: bool,
    /// How many bytes of the body the folded shape draws.
    pub(in crate::app) cut: usize,
}

pub(in crate::app) fn reasoning_source_parts(source: &str) -> (&str, Option<&str>) {
    let source = source.trim_start_matches(['\r', '\n']);
    let Some((first_line, remaining)) = source.split_once('\n') else {
        return (source.trim_end_matches('\r'), None);
    };
    let first_line = first_line.trim_end_matches('\r');
    let remaining = remaining.trim_start_matches(['\r', '\n']);
    (
        first_line,
        (!remaining.trim().is_empty()).then_some(remaining),
    )
}

/// How many rows of a reasoning body the window shows before its oldest rows
/// start leaving the top.
///
/// The same six the TUI's `STREAMING_WINDOW_LINES` keeps, so both clients show
/// the same amount of a thought that is still arriving.
pub(in crate::app) const REASONING_WINDOW_LINES: f32 =
    vibex_ui::timeline::REASONING_WINDOW_LINES as f32;

/// The Markdown surface's line height, which turns the window's row count into
/// the pixel box the timeline clips against. The view lays its body out at
/// `line_height(px(22.0))`, so a window of `REASONING_WINDOW_LINES` rows is
/// that many lines of prose — a block gap inside the window only makes the
/// visible slice slightly shorter than six lines, never taller.
pub(in crate::app) const REASONING_WINDOW_LINE_HEIGHT: f32 = 22.0;

/// The height of the fixed window an expanded reasoning body is held to while
/// the Agent is still producing it.
pub(in crate::app) const REASONING_WINDOW_HEIGHT: f32 =
    REASONING_WINDOW_LINES * REASONING_WINDOW_LINE_HEIGHT;

/// The height a live reasoning body is held to: its natural height while the
/// thought still fits the window, the window's cap once it outgrows it.
///
/// The measurement is the same wrapped-line estimate the timeline already sizes
/// its rows with, so the row's height and the drawn window agree about when the
/// content stopped fitting. It is an estimate: Markdown reflows the source, and
/// a body measured a hair over the cap is clipped a hair sooner than the
/// estimate predicted. Nothing is drawn to announce the rows that leave the
/// top — the window is the newest rows, and the reader who wants the rest opens
/// the row rather than reading a marker.
pub(in crate::app) fn reasoning_window_height(body: &str, chars_per_line: usize) -> f32 {
    estimated_markdown_body_height(body, chars_per_line).min(REASONING_WINDOW_HEIGHT)
}

/// [`vibex_ui::timeline::reasoning_window_tail`] for a shared source, reusing it when it is short.
pub(in crate::app) fn reasoning_window_source(source: &Arc<str>) -> Arc<str> {
    let tail = vibex_ui::timeline::reasoning_window_tail(source);
    if tail.len() == source.len() {
        source.clone()
    } else {
        Arc::from(tail)
    }
}

/// Hold a reasoning body to its window.
///
/// The body keeps its natural height and is pinned to the bottom of a box that
/// is capped at the window: the free space is negative once the thought is
/// longer than the window, so the first row sits above the box's top edge and
/// the clip takes it — the newest rows are what stays in view, and every row a
/// delta adds pushes one row off the top instead of making the row taller. The
/// body is `flex_shrink_0` because a shrunken child would hand its overflow back
/// to the bottom of the box and cut the newest rows instead.
pub(in crate::app) fn reasoning_window_body(body: AnyElement, height: f32) -> AnyElement {
    div()
        .w_full()
        .min_w_0()
        .max_h(px(height))
        .overflow_hidden()
        .flex()
        .flex_col()
        .justify_end()
        .child(div().w_full().min_w_0().flex_shrink_0().child(body))
        .into_any_element()
}

/// The body an expanded reasoning row draws under its first line.
///
/// The two halves travel together: a body is only ever windowed when there is
/// one to window, and the reveal has nothing to size without it.
pub(in crate::app) struct ReasoningBody {
    /// Everything after the first line, already rendered. `None` for a thought
    /// that is a single line.
    pub(in crate::app) remaining: Option<AnyElement>,
    /// The height the body is clipped to while the Agent is still producing it;
    /// `None` draws every row the thought has.
    pub(in crate::app) window: Option<f32>,
}

/// How far an expanded reasoning row has revealed the body under its first
/// line, and the state that header answers to while it moves.
///
/// A reasoning row travels on the same spring a tool card's detail does, and it
/// keeps the same split: the header follows the reader's answer at once — the
/// chevron turns and the click flips with `open` — while the body's height is
/// `progress`, the spring the disclosure element sizes the reveal with. Holding
/// the two apart is what lets a closing body stay on screen for the length of
/// its travel instead of vanishing in one frame.
pub(in crate::app) struct ReasoningReveal {
    /// Element id of the body's disclosure, stable across the travel.
    pub(in crate::app) id: String,
    /// The state the reader asked for, which the chevron and the click follow.
    pub(in crate::app) open: bool,
    /// The spring's position: `1.0` fully revealed, `0.0` fully closed.
    pub(in crate::app) progress: f32,
}

impl ReasoningReveal {
    pub(in crate::app) fn new(id: String, open: bool, progress: f32) -> Self {
        Self {
            id,
            open,
            progress: progress.clamp(0.0, 1.0),
        }
    }

    /// Whether the body has height left to draw. A reveal that has landed at
    /// zero draws the header alone, exactly as the closed row does.
    pub(in crate::app) fn draws_body(&self) -> bool {
        self.progress > 0.0
    }
}

/// Pure layout for the expanded reasoning row: a brain icon beside the first
/// line (with a collapse chevron), and any remaining lines under a thin
/// connector. Interaction handlers are attached by the caller.
///
/// The connector is the height bar of the body it stands beside: it stretches
/// to whatever the remaining content takes, so a body held to the reasoning
/// window draws a bar exactly as tall as the window the reader is watching
/// instead of as tall as the whole thought. The whole second row rides inside
/// `reveal`, so the bar grows and shrinks with the body it belongs to.
///
/// `control` — the fold control of a body too long to draw whole — is a row of
/// its own under the body, so it rides in the vertical column. The root here is
/// horizontal, and a full-width sibling beside a horizontal row takes the width
/// from the flexible child: the control carries `w_full()`, so hanging it off
/// the root squeezed this column to zero, laid the first line out one character
/// per line and grew the row to the height of the whole thought (measured: a
/// 4959-byte thought drew 46814px tall, with the header and the entire timeline
/// below it pushed out of the viewport).
#[cfg(test)]
pub(in crate::app) fn render_reasoning_first_line_layout(
    icon_color: Hsla,
    first_line: AnyElement,
    remaining: Option<AnyElement>,
    window: Option<f32>,
    reveal: ReasoningReveal,
    control: Option<AnyElement>,
) -> gpui::Div {
    render_reasoning_first_line_layout_with_header(
        icon_color,
        first_line,
        remaining,
        window,
        reveal,
        control,
        |row| row.into_any_element(),
    )
}

pub(in crate::app) fn render_reasoning_first_line_layout_with_header(
    icon_color: Hsla,
    first_line: AnyElement,
    remaining: Option<AnyElement>,
    window: Option<f32>,
    reveal: ReasoningReveal,
    control: Option<AnyElement>,
    decorate_header: impl FnOnce(gpui::Div) -> AnyElement,
) -> gpui::Div {
    let connector_color = icon_color.opacity(0.46);
    let first_line_row = decorate_header(
        h_flex()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(
                div()
                    .size(px(16.0))
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .text_color(icon_color)
                    .child(
                        Icon::default()
                            .path("icons/vibex/brain.svg")
                            .size(px(14.0))
                            .text_color(icon_color),
                    ),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .flex_1()
                    .items_center()
                    .gap_1()
                    .child(first_line)
                    .child(
                        Icon::new(if reveal.open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(px(14.0))
                        .flex_none(),
                    ),
            ),
    );
    let mut content = v_flex().min_w_0().flex_1().child(first_line_row);
    if let Some(remaining) = remaining
        && reveal.draws_body()
    {
        // A windowed body is clipped to its height; a body with no window is
        // the single element it has always been.
        let body = match window {
            Some(height) => reasoning_window_body(remaining, height),
            None => remaining,
        };
        let body_selector = reveal.id.clone();
        content = content.child(timeline_disclosure_body(
            reveal.id,
            reveal.progress,
            h_flex()
                .w_full()
                .min_w_0()
                .items_stretch()
                .gap_2()
                .child(
                    v_flex()
                        .w(px(16.0))
                        .flex_none()
                        .items_center()
                        .child(div().w(px(1.0)).flex_1().bg(connector_color)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .debug_selector(move || body_selector.clone())
                        .child(body),
                )
                .into_any_element(),
        ));
    }
    if let Some(control) = control {
        // The connector stops at the body; the control spans the row under it.
        content = content.child(control);
    }

    h_flex().w_full().min_w_0().items_stretch().child(content)
}

/// The muted line that stands for work still in flight: a shimmering label with
/// an optional hover hint.
///
/// `tooltip` is for a caller whose label is an abbreviation of something the
/// reader cannot see anywhere else — a pending status, say. A collapsed thought
/// passes `None`: its preview is the whole shape the row means to show, and the
/// body behind it belongs to the disclosure rather than to a hover.
pub(in crate::app) fn render_agent_thinking_indicator(
    turn_id: &str,
    label: &str,
    tooltip: Option<&str>,
    live: bool,
    live_labels_animate: bool,
    cx: &App,
) -> AnyElement {
    let label: SharedString = truncate_agent_thinking_label(label).into();
    let tooltip = tooltip.map(|tooltip| tooltip.to_string());
    let element_id = format!("agent-thinking-{turn_id}");
    let animation_id = format!("{element_id}-animation");
    // The kit's `ShimmerText` owns the sweep: the label stays one text node,
    // the highlight follows the theme, and reduced motion leaves it static.
    // The indicator hugs that label so callers can place a disclosure chevron
    // directly after it. Constrained rows shrink it via `min_w_0` and clip the
    // nowrap label with `overflow_hidden`.
    // The sweep repeats for as long as it is mounted, so it is reserved for a
    // turn that is actually in flight. A row whose session is idle keeps the
    // label and drops the animation, and so does a workbench whose frames are
    // already over budget: the sweep asks for the next frame on every display
    // refresh, which only adds requests a late frame cannot answer.
    let body: AnyElement = if live && live_labels_animate {
        ShimmerText::new(label)
            .id(animation_id)
            .text_color(cx.theme().muted_foreground)
            .duration(TIMELINE_SHIMMER_SWEEP)
            .spread(TIMELINE_SHIMMER_SPREAD)
            .into_any_element()
    } else {
        div()
            .min_w_0()
            .truncate()
            .text_color(cx.theme().muted_foreground)
            .child(label)
            .into_any_element()
    };
    h_flex()
        .min_w_0()
        .justify_start()
        .gap_2()
        .py_1()
        .when(live, |this| {
            this.child(ActivityIndicator::new(format!("agent-activity-{turn_id}")))
        })
        .child(
            div()
                .id(element_id)
                .relative()
                .min_w_0()
                .overflow_hidden()
                .text_sm()
                .when_some(tooltip, |this, tooltip| {
                    this.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                })
                .child(body),
        )
        .into_any_element()
}

pub(in crate::app) fn tool_card_projection(
    row: &TimelineRow,
    payload: Option<&vibex_core::TimelinePayload>,
) -> ToolCardProjection {
    use vibex_core::TimelinePayload as Payload;
    let activity = timeline_activity::project(row, payload);
    let file_operation = match payload {
        Some(Payload::ToolCall(tool)) => vibex_ui::tool_detail::file_operation(tool).map(Rc::new),
        _ => None,
    };
    let details = match payload {
        Some(Payload::ToolCall(tool)) => {
            let mut details = Vec::new();
            // A todo list reads as the checklist it is, not as its arguments.
            if let Some(todos) = vibex_ui::tool_detail::todo_items(tool) {
                details.push(ToolCardDetailBlock::Rows {
                    rows: todos
                        .into_iter()
                        .map(|(status, text)| (status.key().to_string(), text))
                        .collect(),
                });
            } else if let Some((value, raw)) =
                timeline_tool_detail::invocation(tool, activity.icon())
            {
                details.push(ToolCardDetailBlock::Invocation { value, raw });
            }
            // A command Claude Code ran itself settles as a tool call with
            // the exit status in its metadata, as `tool_detail::project`
            // reads it.
            let exit_code = tool
                .raw_extension
                .as_ref()
                .and_then(|extension| extension.meta.get("exit_code"))
                .and_then(|code| code.parse::<i32>().ok());
            if let Some(output) = timeline_tool_detail::output(
                tool.raw_extension.as_ref(),
                tool.output_summary.as_deref(),
                exit_code,
            ) {
                details.push(ToolCardDetailBlock::Mono {
                    label: locale::text("Output", "输出", "輸出").to_string(),
                    value: output,
                });
            }
            if let Some(code) = exit_code.filter(|code| *code != 0) {
                details.push(ToolCardDetailBlock::Text {
                    label: locale::text("Exit code", "退出码", "結束代碼").to_string(),
                    value: code.to_string(),
                    accent: false,
                });
            }
            if details.is_empty()
                && let Some(extension) = tool.raw_extension.as_ref().filter(|e| !e.meta.is_empty())
            {
                details.push(ToolCardDetailBlock::Rows {
                    rows: extension
                        .meta
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                });
            }
            if details.is_empty() {
                details.push(ToolCardDetailBlock::Text {
                    label: locale::text("Tool", "工具", "工具").to_string(),
                    value: tool.tool_name.clone(),
                    accent: false,
                });
            }
            details
        }
        Some(Payload::FileOperation(operation)) => vec![ToolCardDetailBlock::File {
            path: operation.path.clone(),
            summary: timeline_tool_detail::output(
                operation.raw_extension.as_ref(),
                Some(&operation.summary),
                None,
            )
            .filter(|summary| {
                operation
                    .raw_extension
                    .as_ref()
                    .is_some_and(|extension| extension.reader_output().is_some())
                    || timeline_activity::activity_target(summary, activity.icon())
                        != operation.path
            }),
        }],
        Some(Payload::WebSearch(search)) => vec![ToolCardDetailBlock::Search {
            query: search.query.clone(),
            result: timeline_tool_detail::output(
                search.raw_extension.as_ref(),
                search.result_summary.as_deref(),
                None,
            ),
            failed: activity.is_failed(),
        }],
        Some(Payload::TodoUpdate(todo)) => vec![ToolCardDetailBlock::Rows {
            rows: todo
                .items
                .iter()
                .map(|item| {
                    (
                        plan_step_status_text(item.status).to_string(),
                        item.title.clone(),
                    )
                })
                .collect(),
        }],
        Some(Payload::Plan(plan)) => vec![ToolCardDetailBlock::Rows {
            rows: plan
                .steps
                .iter()
                .map(|item| {
                    (
                        plan_step_status_text(item.status).to_string(),
                        item.title.clone(),
                    )
                })
                .collect(),
        }],
        Some(Payload::Collaboration(collaboration)) => {
            let mut details = Vec::new();
            if let Some(agent) = collaboration.agent_label.as_ref().filter(|s| !s.is_empty()) {
                details.push(ToolCardDetailBlock::Text {
                    label: locale::text("Agent", "代理", "代理").to_string(),
                    value: agent.clone(),
                    accent: true,
                });
            }
            details.push(ToolCardDetailBlock::Text {
                label: locale::text("Action", "动作", "動作").to_string(),
                value: collaboration.action.clone(),
                accent: false,
            });
            details.push(ToolCardDetailBlock::Text {
                label: locale::text("Summary", "摘要", "摘要").to_string(),
                value: collaboration.summary.clone(),
                accent: false,
            });
            details
        }
        Some(Payload::Command(command)) => vec![ToolCardDetailBlock::Terminal {
            command: command.command.clone(),
            cwd: command.cwd.clone().filter(|cwd| !cwd.is_empty()),
            output: timeline_tool_detail::output(
                command.raw_extension.as_ref(),
                command.output_summary.as_deref(),
                command.exit_code,
            ),
            exit_code: command.exit_code,
            failed: activity.is_failed(),
            in_progress: command.status == vibex_core::CommandStatus::Started,
        }],
        Some(Payload::ImageGeneration(image)) => {
            let mut details = Vec::new();
            if let Some(mime) = image.mime_type.as_ref().filter(|s| !s.is_empty()) {
                details.push(ToolCardDetailBlock::Text {
                    label: locale::text("Type", "类型", "類型").to_string(),
                    value: mime.clone(),
                    accent: false,
                });
            }
            if let Some(reference) = image.image_reference.as_ref().filter(|s| !s.is_empty()) {
                details.push(ToolCardDetailBlock::Mono {
                    label: locale::text("Reference", "引用", "引用").to_string(),
                    value: reference.clone(),
                });
            }
            details.push(ToolCardDetailBlock::Text {
                label: locale::text("Summary", "摘要", "摘要").to_string(),
                value: image.summary.clone(),
                accent: false,
            });
            details
        }
        _ => {
            if row.body.is_empty() {
                Vec::new()
            } else {
                vec![ToolCardDetailBlock::Text {
                    label: locale::text("Summary", "摘要", "摘要").to_string(),
                    value: row.body.clone(),
                    accent: false,
                }]
            }
        }
    };
    ToolCardProjection {
        locale: locale::current_locale(),
        activity,
        details,
        // Only a caller that can see the item behind the row knows whether
        // detail was withheld; the projection itself cannot.
        details_pending: false,
        file_operation,
    }
}
/// Characters per line a content box `width` pixels wide fits.
///
/// The first-layout estimator answers for the rows that have never reported an
/// intrinsic height — everything below the viewport, and the whole table for
/// the frame a projection is adopted in — so the column count has to follow the
/// box those rows are about to be laid out in. A fixed count over-estimated a
/// narrow timeline's rows and under-counted a wide one's, which every pane
/// resize turned into a rebuilt row table whose heights could not match the
/// content it was sizing.
pub(in crate::app) fn estimated_chars_per_line(width: f32) -> usize {
    if !width.is_finite() || width <= 0.0 {
        return TIMELINE_ESTIMATED_CHARS_PER_LINE_MIN;
    }
    (width / TIMELINE_ESTIMATED_CHAR_WIDTH_PX).floor().clamp(
        TIMELINE_ESTIMATED_CHARS_PER_LINE_MIN as f32,
        TIMELINE_ESTIMATED_CHARS_PER_LINE_MAX as f32,
    ) as usize
}

pub(in crate::app) fn estimated_wrapped_lines(text: &str, chars_per_line: usize) -> usize {
    text.lines()
        .map(|line| line.chars().count().max(1).div_ceil(chars_per_line))
        .sum::<usize>()
        .max(1)
}

pub(in crate::app) fn estimated_markdown_body_height(text: &str, chars_per_line: usize) -> f32 {
    estimated_wrapped_lines(text, chars_per_line) as f32 * 24.0
}

pub(in crate::app) fn estimated_pre_block_height(value: &str) -> f32 {
    // Mirrors the mono detail block: 20px lines, 16px padding, 160px max height.
    // Mono 13px fits ~90 chars at the narrowest content width.
    ((estimated_wrapped_lines(value, 90) as f32) * 20.0 + 16.0).min(160.0)
}

pub(in crate::app) fn terminal_cwd_for_workspace_target(
    path: &str,
    kind: FileEntryKind,
) -> Option<String> {
    if std::path::Path::new(path).is_absolute() {
        return None;
    }
    let normalized = path.replace('\\', "/");
    let normalized = normalized.trim_matches('/');
    if normalized.is_empty() {
        return None;
    }
    if kind == FileEntryKind::Directory {
        return Some(normalized.to_string());
    }
    normalized
        .rsplit_once('/')
        .map(|(parent, _)| parent.to_string())
        .filter(|parent| !parent.is_empty())
}

pub(in crate::app) fn this_terminal_shell(shell: &Option<String>) -> Option<String> {
    shell
        .as_ref()
        .map(|shell| shell.trim().to_string())
        .filter(|shell| !shell.is_empty())
}

pub(in crate::app) fn terminal_preference_cwd(
    worktree_root: &str,
    project_root: Option<&str>,
    current_file: Option<&str>,
    preference: &TerminalWorkingDirectory,
) -> Option<String> {
    match preference {
        TerminalWorkingDirectory::CurrentWorktree => Some(worktree_root.to_string()),
        TerminalWorkingDirectory::ProjectRoot => project_root
            .filter(|project_root| {
                std::path::Path::new(project_root).starts_with(std::path::Path::new(worktree_root))
            })
            .map(str::to_string)
            .or_else(|| Some(worktree_root.to_string())),
        TerminalWorkingDirectory::CurrentFile => current_file
            .and_then(|path| terminal_cwd_for_workspace_target(path, FileEntryKind::File))
            .or_else(|| Some(worktree_root.to_string())),
    }
}

pub(in crate::app) fn terminal_preference_target(
    worktree_root: &str,
    project_root: Option<&str>,
    current_file: Option<&str>,
    preference: &TerminalWorkingDirectory,
) -> (String, Option<String>) {
    let cwd = terminal_preference_cwd(worktree_root, project_root, current_file, preference);
    (worktree_root.to_string(), cwd)
}

pub(in crate::app) fn workbench_route(
    ui_state: &DesktopUiStateV1,
    selected_session_id: Option<&VibexSessionId>,
) -> WorkbenchRoute {
    WorkbenchRoute {
        runtime_id: None,
        workspace_id: ui_state.workbench.selected_workspace_id.clone(),
        session_id: selected_session_id.map(|session_id| session_id.as_str().to_string()),
        usage_session_id: None,
        primary_tab: ui_state.workbench.active_tab.clone(),
        right_rail: if ui_state.workbench.right_rail_visible {
            ui_state
                .right_rail
                .selected_activity_id
                .clone()
                .unwrap_or_else(|| right_rail_activity_id(RightRailMode::Files).to_string())
        } else {
            String::new()
        },
        selected_file_path: ui_state.workbench.selected_file_path.clone(),
        selected_git_path: ui_state.workbench.selected_git_path.clone(),
        selected_terminal_id: ui_state.terminal.selected_terminal_id.clone(),
    }
}

#[cfg(test)]
pub(in crate::app) fn reordered_string_ids(
    ordered_ids: &[String],
    moving_id: &str,
    target_id: &str,
    after: bool,
) -> Vec<String> {
    reordered_string_ids_many(
        ordered_ids,
        std::slice::from_ref(&moving_id.to_string()),
        target_id,
        after,
    )
}

pub(in crate::app) fn reordered_string_ids_many(
    ordered_ids: &[String],
    moving_ids: &[String],
    target_id: &str,
    after: bool,
) -> Vec<String> {
    let mut reordered = ordered_ids.to_vec();
    let _ = move_strings_relative(&mut reordered, moving_ids, target_id, after);
    reordered
}

#[cfg(test)]
pub(in crate::app) fn reorder_target_from_preview(
    original_ids: &[String],
    preview_ids: &[String],
    moving_id: &str,
) -> Option<(String, bool)> {
    reorder_target_from_preview_many(
        original_ids,
        preview_ids,
        std::slice::from_ref(&moving_id.to_string()),
    )
}

pub(in crate::app) fn reorder_target_from_preview_many(
    original_ids: &[String],
    preview_ids: &[String],
    moving_ids: &[String],
) -> Option<(String, bool)> {
    if original_ids == preview_ids || original_ids.len() != preview_ids.len() {
        return None;
    }
    let moving = moving_ids.iter().cloned().collect::<BTreeSet<_>>();
    let first = preview_ids.iter().position(|id| moving.contains(id))?;
    let last = preview_ids.iter().rposition(|id| moving.contains(id))?;
    if first > 0 {
        preview_ids
            .get(first - 1)
            .filter(|id| !moving.contains(*id))
            .cloned()
            .map(|target_id| (target_id, true))
    } else {
        preview_ids
            .get(last + 1)
            .filter(|id| !moving.contains(*id))
            .cloned()
            .map(|target_id| (target_id, false))
    }
}

pub(in crate::app) fn reorder_target_from_cursor_offset(
    ordered_ids: &[String],
    moving_id: &str,
    cursor_offset_y: f32,
    row_height: f32,
    row_gap: f32,
) -> Option<(String, bool)> {
    let moving_index = ordered_ids.iter().position(|id| id == moving_id)?;
    let stride = row_height + row_gap;
    if stride <= 0.0 {
        return None;
    }
    let row_delta = ((cursor_offset_y - row_height / 2.0) / stride).round() as isize;
    if row_delta == 0 {
        return None;
    }
    let target_index = moving_index
        .saturating_add_signed(row_delta)
        .min(ordered_ids.len().saturating_sub(1));
    (target_index != moving_index).then(|| {
        (
            ordered_ids[target_index].clone(),
            target_index > moving_index,
        )
    })
}

pub(in crate::app) fn sidebar_reorder_row_offset(
    original_ids: &[String],
    preview_ids: &[String],
    row_id: &str,
) -> Option<isize> {
    let original_index = original_ids.iter().position(|id| id == row_id)?;
    let preview_index = preview_ids.iter().position(|id| id == row_id)?;
    let offset = isize::try_from(original_index).ok()? - isize::try_from(preview_index).ok()?;
    (offset != 0).then_some(offset)
}

pub(in crate::app) fn sidebar_organization_items_with_drag_preview(
    items: &[SidebarOrganizationItem],
    preview_items: &[SidebarOrganizationItem],
) -> Vec<SidebarOrganizationItem> {
    if items
        .iter()
        .any(|item| matches!(item, SidebarOrganizationItem::Folder(_)))
    {
        return items.to_vec();
    }
    let preview_set = preview_items.iter().cloned().collect::<BTreeSet<_>>();
    let slots = items
        .iter()
        .enumerate()
        .filter(|(_, item)| preview_set.contains(*item))
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    if slots.len() != preview_items.len() {
        return items.to_vec();
    }
    let mut reordered = items.to_vec();
    for (slot, item) in slots.into_iter().zip(preview_items) {
        reordered[slot] = item.clone();
    }
    reordered
}

pub(in crate::app) fn sidebar_drag_count_badge(count: usize, cx: &App) -> AnyElement {
    div()
        .h(px(20.0))
        .min_w(px(20.0))
        .flex_none()
        .rounded(px(6.0))
        .px(px(5.0))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .font_semibold()
        .bg(cx.theme().primary)
        .text_color(cx.theme().primary_foreground)
        .child(count.to_string())
        .into_any_element()
}

/// What one click leaves selected in the sidebar's multi-selection.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::app) struct SidebarMoveSelectionUpdate {
    /// The rows the clicked set holds after the click.
    pub(in crate::app) items: BTreeSet<SidebarOrganizationItem>,
    /// The row a following shift range extends from.
    pub(in crate::app) anchor: Option<SidebarOrganizationItem>,
}

/// Resolves one click of a sidebar row against the rows the sidebar paints.
///
/// The painted set is the clicked set plus the current session's row, which
/// wears the same wash while a selection is on screen. Reading the clicked set
/// alone left that row out of the two gestures that need it: a shift range
/// started nowhere and collapsed to the row just clicked — the rows between it
/// and the row the user saw selected stayed unselected — and a row menu counted
/// one session less than the selection on screen.
///
/// A click without a modifier replaces the selection outright, a shift click
/// replaces it with the range its anchor and the clicked row span, and a ctrl
/// click toggles the clicked row. Shift and ctrl together keep the selection and
/// add the range to it. `order` is the order the sidebar painted the clicked
/// row's band in, and `compatible` says the anchor may form one selection with
/// that row.
pub(in crate::app) fn sidebar_move_selection_after_click(
    mut selected: BTreeSet<SidebarOrganizationItem>,
    item: &SidebarOrganizationItem,
    anchor: Option<&SidebarOrganizationItem>,
    order: &[SidebarOrganizationItem],
    shift: bool,
    toggle: bool,
    compatible: bool,
) -> SidebarMoveSelectionUpdate {
    if shift {
        let range = anchor.filter(|_| compatible).and_then(|anchor| {
            let anchor_index = order.iter().position(|candidate| candidate == anchor)?;
            let item_index = order.iter().position(|candidate| candidate == item)?;
            Some((
                anchor.clone(),
                anchor_index.min(item_index),
                anchor_index.max(item_index),
            ))
        });
        let Some((anchor, first, last)) = range else {
            // A click that cannot span a range stands for its own row, and that
            // row becomes the anchor the next range starts from.
            return SidebarMoveSelectionUpdate {
                items: BTreeSet::from([item.clone()]),
                anchor: Some(item.clone()),
            };
        };
        if !toggle {
            selected.clear();
        }
        selected.extend(order[first..=last].iter().cloned());
        SidebarMoveSelectionUpdate {
            items: selected,
            anchor: Some(anchor),
        }
    } else if toggle {
        if !selected.remove(item) {
            selected.insert(item.clone());
        }
        SidebarMoveSelectionUpdate {
            items: selected,
            anchor: Some(item.clone()),
        }
    } else {
        SidebarMoveSelectionUpdate {
            items: BTreeSet::from([item.clone()]),
            anchor: Some(item.clone()),
        }
    }
}

/// Whether two sidebar rows may be moved together.
///
/// Only the project has to agree: a move is a placement inside one project, and
/// the pinned band is an order the sidebar paints rather than a boundary a move
/// cannot cross. Project rows always match, because a selection of them is a
/// reorder of the sidebar itself. Two session rows match when the project scope
/// the sidebar places them in and the project they belong to are both the same;
/// a row the projection does not know never matches. The comparison runs for
/// every candidate row of every selected row, so it reads a map built once per
/// frame instead of rebuilding the projection for each candidate.
pub(in crate::app) fn sidebar_items_share_move_scope(
    project_scopes: &BTreeMap<String, SidebarRowScope>,
    left: &SidebarOrganizationItem,
    right: &SidebarOrganizationItem,
) -> bool {
    match (left, right) {
        (SidebarOrganizationItem::Project(_), SidebarOrganizationItem::Project(_)) => true,
        (SidebarOrganizationItem::Session(left_id), SidebarOrganizationItem::Session(right_id)) => {
            let left = project_scopes.get(left_id);
            let right = project_scopes.get(right_id);
            left.zip(right).is_some_and(|(left, right)| {
                project_scopes.get(left_id) == project_scopes.get(right_id)
                    && left.project_id == right.project_id
            })
        }
        _ => false,
    }
}

/// The session rows of `painted`, in the order the column drew them.
///
/// `painted` is the render pass's record of every session row it drew, in paint
/// order — the rows a long band virtualizes offscreen included. A shift range
/// has to span the rows that sit between its two ends *on screen*, so it reads
/// this order rather than the placement tree: a band is sorted by the reader's
/// session order and split into a pinned and an unpinned run, a group paints its
/// members from the group, and a delegated child is painted under its parent
/// with no placement of its own. A placement range therefore skipped rows the
/// reader could see, which broke the selection into holes.
///
/// Only rows that can move with `target` survive, because the recording is the
/// whole column and a range never spans two projects. The clicked row is kept
/// even when the recording has not drawn it yet — a pass clears the recording,
/// so the first click after a switch of authority would otherwise resolve to
/// nothing.
pub(in crate::app) fn sidebar_painted_session_order(
    painted: &[String],
    target: &SidebarOrganizationItem,
    project_scopes: &BTreeMap<String, SidebarRowScope>,
) -> Vec<SidebarOrganizationItem> {
    let mut seen = BTreeSet::new();
    let mut ordered = painted
        .iter()
        .filter(|session_id| seen.insert((*session_id).clone()))
        .map(|session_id| SidebarOrganizationItem::Session(session_id.clone()))
        .filter(|item| sidebar_items_share_move_scope(project_scopes, target, item))
        .collect::<Vec<_>>();
    if !ordered.iter().any(|item| item == target) {
        ordered.push(target.clone());
    }
    ordered
}

pub(in crate::app) fn sidebar_selection_state(
    session_ids: &[String],
    selected_ids: &BTreeSet<String>,
) -> SidebarSelectionState {
    let selected_count = session_ids
        .iter()
        .filter(|id| selected_ids.contains(*id))
        .count();
    if selected_count == 0 {
        SidebarSelectionState::Unchecked
    } else if selected_count == session_ids.len() {
        SidebarSelectionState::Checked
    } else {
        SidebarSelectionState::Indeterminate
    }
}

/// The sessions each folder's batch checkbox governs, keyed by folder id.
///
/// A folder governs every session it shows, at any depth: the sessions filed
/// directly under it, the ones filed under its nested folders, and the members
/// of the groups it holds. A root folder also holds projects, and a project
/// paints its own sessions inside whatever holds it, so those sessions belong
/// to the root folder as well. A session that a group shows is filed where the
/// *group* is placed, because that is the row it renders under; its own
/// placement is stale once the group owns it.
///
/// Only sessions the sidebar knows are listed: a delegated child is painted
/// under its parent's row and has no placement of its own, exactly as the
/// project checkbox treats it.
pub(in crate::app) fn sidebar_folder_batch_ids(
    organization: &SidebarOrganizationState,
    sessions: &[AgentSession],
) -> BTreeMap<String, Vec<String>> {
    let mut batches = organization
        .folders
        .keys()
        .map(|folder_id| (folder_id.clone(), BTreeSet::new()))
        .collect::<BTreeMap<String, BTreeSet<String>>>();
    if batches.is_empty() {
        return BTreeMap::new();
    }

    // Every item reaches its parent folder through this map, so a session's
    // containing folders are one walk up the tree instead of a scan per level.
    let mut parents = BTreeMap::<SidebarOrganizationItem, Option<String>>::new();
    for placement in &organization.placements {
        parents.insert(placement.item.clone(), placement.parent_folder_id.clone());
    }
    // A group answers for its members: the group row is where they render.
    let mut session_groups = BTreeMap::<&str, &str>::new();
    for (group_id, group) in &organization.groups {
        for session_id in &group.member_session_ids {
            session_groups.insert(session_id.as_str(), group_id.as_str());
        }
    }

    fn file_under_folders(
        session_id: &str,
        owner_folder_id: Option<&str>,
        parents: &BTreeMap<SidebarOrganizationItem, Option<String>>,
        batches: &mut BTreeMap<String, BTreeSet<String>>,
    ) {
        let mut current = owner_folder_id.map(str::to_string);
        let mut seen = BTreeSet::new();
        while let Some(folder_id) = current {
            if !seen.insert(folder_id.clone()) {
                return;
            }
            if let Some(governed) = batches.get_mut(&folder_id) {
                governed.insert(session_id.to_string());
            }
            current = parents
                .get(&SidebarOrganizationItem::Folder(folder_id))
                .cloned()
                .flatten();
        }
    }

    for session in sessions {
        let session_id = session.id.as_str();
        let owner = match session_groups.get(session_id) {
            Some(group_id) => parents
                .get(&SidebarOrganizationItem::Group((*group_id).to_string()))
                .cloned()
                .flatten(),
            None => parents
                .get(&SidebarOrganizationItem::Session(session_id.to_string()))
                .cloned()
                .flatten(),
        };
        file_under_folders(session_id, owner.as_deref(), &parents, &mut batches);
        // A root folder holds projects rather than sessions, and a project
        // paints every session it owns inside its holder.
        let project_holder = parents
            .get(&SidebarOrganizationItem::Project(
                session.project_id.as_str().to_string(),
            ))
            .cloned()
            .flatten();
        file_under_folders(
            session_id,
            project_holder.as_deref(),
            &parents,
            &mut batches,
        );
    }

    batches
        .into_iter()
        .map(|(folder_id, governed)| (folder_id, governed.into_iter().collect()))
        .collect()
}

pub(in crate::app) fn sidebar_project_is_active(
    selected_workspace_id: Option<&str>,
    workspace_id: &str,
    session_selected: bool,
) -> bool {
    !session_selected && selected_workspace_id == Some(workspace_id)
}

pub(in crate::app) fn sidebar_empty_sessions(strings: &'static Strings, cx: &App) -> AnyElement {
    h_flex()
        .h(px(28.0))
        .items_center()
        .gap_2()
        .text_sm()
        .text_color(cx.theme().sidebar_foreground.opacity(0.45))
        .child(sidebar_icon("icons/vibex/message-square.svg").size(px(14.0)))
        .child(strings.sidebar_no_sessions)
        .into_any_element()
}

/// How far past the visible edge a session run still builds rows, so a scroll
/// step never uncovers a row that has not been built yet.
///
/// Every pixel of band is a row the run builds, lays out and prepaints on each
/// scrolled frame, so the value trades the cost of a scroll against the chance
/// of showing an empty row while one. Measured on a 200-session column in a
/// release build, the frame's prepaint averaged 6.4 ms at 480, 4.9 ms at 240 and
/// 4.4 ms at 160: past 240 the cost climbs for a band no wheel step reaches,
/// while 160 leaves too little for a dragged scrollbar.
pub(in crate::app) const SIDEBAR_SESSION_RUN_OVERSCAN_PX: f32 = 240.0;
/// Rows a run lays out in flow rather than windowing. Below this the run costs
/// less to build outright than to place row by row; keeping the limit compact
/// ensures multi-folder projects (where several folders hold 10-25 sessions
/// each) still window off-screen rows instead of rebuilding all of them.
pub(in crate::app) const SIDEBAR_SESSION_RUN_FLOW_LIMIT: usize = 8;
/// The vertical pitch of one session row: the row plus the gap its container
/// inserts between it and the next row.
pub(in crate::app) const SIDEBAR_SESSION_ROW_STRIDE: f32 =
    SIDEBAR_SESSION_ROW_HEIGHT + SIDEBAR_SESSION_CONTENT_GAP;

/// The session rows one [`SidebarSessionRun`] stands for.
///
/// The sidebar renders a cached projection behind an `Rc`, so a run can hold
/// that projection and resolve its own sessions while it lays them out instead
/// of copying any of them.
pub(in crate::app) struct SidebarSessionRunSource {
    pub(in crate::app) rt: Rc<SidebarRuntimeRenderContext>,
    pub(in crate::app) groups: Rc<Vec<SidebarProjectProjection>>,
    pub(in crate::app) project_index: usize,
    /// `Some` when the rows belong to one worktree of the project.
    pub(in crate::app) workspace_index: Option<usize>,
    /// Indices into the source slice, in display order.
    pub(in crate::app) session_indices: Vec<usize>,
    pub(in crate::app) project_scope_id: String,
    pub(in crate::app) reorder_enabled: bool,
    pub(in crate::app) show_worktree_identity: bool,
    pub(in crate::app) strings: &'static Strings,
}

impl SidebarSessionRunSource {
    pub(in crate::app) fn sessions(&self) -> &[AgentSession] {
        let group = &self.groups[self.project_index];
        match self.workspace_index {
            Some(index) => &group.workspaces[index].sessions,
            None => &group.compact_sessions,
        }
    }

    pub(in crate::app) fn session(&self, row: usize) -> Option<&AgentSession> {
        let index = *self.session_indices.get(row)?;
        self.sessions().get(index)
    }

    /// Whether the session being renamed sits in this run. The rename row is a
    /// different height from a session row, so a run holding it lays out in flow
    /// where its measured height is always the real one.
    pub(in crate::app) fn renames_a_row(&self, rename_target: Option<&str>) -> bool {
        let Some(rename_target) = rename_target else {
            return false;
        };
        let sessions = self.sessions();
        self.session_indices
            .iter()
            .any(|index| sessions[*index].id.as_str() == rename_target)
    }
}

/// One contiguous band of session rows inside a sidebar container.
///
/// Project, worktree, and folder containers are ordinary flex columns, so a
/// folder holding hundreds of sessions used to build, lay out, and paint every
/// one of its rows on every frame the sidebar redrew — the sidebar's per-frame
/// cost grew with the number of sessions it held, not with the number it
/// showed. A run keeps the height its rows occupy in the flow and builds only
/// the ones the sidebar's scroll container actually shows, placing each at its
/// own origin. It is the same shape `MarkdownVirtualFlow` uses inside the
/// timeline.
/// Builds one row of a [`SidebarSessionRun`] on demand.
///
/// Runs are built during layout and prepaint, after the view's render has
/// returned, so the builder may update the workbench to reach the row's current
/// state.
pub(in crate::app) type SidebarSessionRowBuilder =
    Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

pub(in crate::app) struct SidebarSessionRun {
    /// Rows this run stands for, in display order.
    pub(in crate::app) row_count: usize,
    /// Whether to window the rows; a short run lays out in flow instead.
    pub(in crate::app) windowed: bool,
    /// The row holding the selected session, which is built even when it is
    /// outside the window: it carries the scroll anchor the workbench uses to
    /// locate the current session.
    pub(in crate::app) selected_row: Option<usize>,
    /// Builds row `index` on demand.
    pub(in crate::app) build_row: SidebarSessionRowBuilder,
}

impl SidebarSessionRun {
    /// The height the rows occupy, gaps included.
    pub(in crate::app) fn flow_height(&self) -> f32 {
        if self.row_count == 0 {
            return 0.0;
        }
        self.row_count as f32 * SIDEBAR_SESSION_ROW_HEIGHT
            + (self.row_count - 1) as f32 * SIDEBAR_SESSION_CONTENT_GAP
    }

    /// Where row `index` starts, relative to the run's own origin.
    pub(in crate::app) fn row_origin(&self, index: usize) -> f32 {
        index as f32 * SIDEBAR_SESSION_ROW_STRIDE
    }

    /// The rows the content mask can see, widened by
    /// [`SIDEBAR_SESSION_RUN_OVERSCAN_PX`].
    ///
    /// Rows are one fixed height, so the range is arithmetic rather than a
    /// scan: row `i` covers `[i * stride, i * stride + row_height]`, and both
    /// edges are divided by the same stride.
    pub(in crate::app) fn visible_rows(
        &self,
        bounds: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
    ) -> Range<usize> {
        if self.row_count == 0 {
            return 0..0;
        }
        let top =
            f32::from(viewport.top()) - SIDEBAR_SESSION_RUN_OVERSCAN_PX - f32::from(bounds.top());
        let bottom = f32::from(viewport.bottom()) + SIDEBAR_SESSION_RUN_OVERSCAN_PX
            - f32::from(bounds.top());
        let first = if top <= 0.0 {
            0
        } else {
            (((top - SIDEBAR_SESSION_ROW_HEIGHT) / SIDEBAR_SESSION_ROW_STRIDE)
                .ceil()
                .max(0.0) as usize)
                .min(self.row_count)
        };
        let end = if bottom < 0.0 {
            0
        } else {
            ((bottom / SIDEBAR_SESSION_ROW_STRIDE).floor().max(0.0) as usize + 1)
                .min(self.row_count)
        };
        first..end.max(first)
    }
}

/// The flow child a run reserves its height with, or the column a run that
/// lays out in flow holds its rows in.
pub(in crate::app) struct SidebarSessionRunLayout {
    pub(in crate::app) spacer: Option<AnyElement>,
    pub(in crate::app) column: Option<AnyElement>,
    pub(in crate::app) rows: Vec<AnyElement>,
}

impl Element for SidebarSessionRun {
    type RequestLayoutState = SidebarSessionRunLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        if !self.windowed {
            let mut column = v_flex()
                .w_full()
                .min_w_0()
                .gap(px(SIDEBAR_SESSION_CONTENT_GAP));
            for index in 0..self.row_count {
                column = column.child((self.build_row)(index, window, cx));
            }
            let mut column = column.into_any_element();
            let layout_id = column.request_layout(window, cx);
            return (
                layout_id,
                SidebarSessionRunLayout {
                    spacer: None,
                    column: Some(column),
                    rows: Vec::new(),
                },
            );
        }
        // The rows are placed by hand during prepaint, so the run only has to
        // reserve the height they would have taken in the flow.
        let mut spacer = div()
            .w_full()
            .min_w_0()
            .h(px(self.flow_height()))
            .flex_none()
            .into_any_element();
        let layout_id = spacer.request_layout(window, cx);
        (
            layout_id,
            SidebarSessionRunLayout {
                spacer: Some(spacer),
                column: None,
                rows: Vec::new(),
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(column) = layout.column.as_mut() {
            column.prepaint(window, cx);
            return;
        }
        let Some(spacer) = layout.spacer.as_mut() else {
            return;
        };
        spacer.prepaint(window, cx);
        layout.rows.clear();
        if bounds.size.width <= px(0.0) {
            return;
        }
        let viewport = window.content_mask().bounds;
        let available_space = size(
            AvailableSpace::Definite(bounds.size.width),
            AvailableSpace::MinContent,
        );
        let visible = self.visible_rows(bounds, viewport);
        // The selected row keeps its anchor even when it is scrolled out of the
        // window, so `locate current session` still has somewhere to scroll to.
        let selected = self
            .selected_row
            .filter(|index| !visible.contains(index))
            .into_iter();
        for index in visible.chain(selected) {
            let mut row = (self.build_row)(index, window, cx);
            row.layout_as_root(available_space, window, cx);
            row.prepaint_at(
                bounds.origin + point(px(0.0), px(self.row_origin(index))),
                window,
                cx,
            );
            layout.rows.push(row);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(column) = layout.column.as_mut() {
            column.paint(window, cx);
            return;
        }
        if let Some(spacer) = layout.spacer.as_mut() {
            spacer.paint(window, cx);
        }
        for row in &mut layout.rows {
            row.paint(window, cx);
        }
    }
}

/// One painted unit of a turn's process section.
///
/// Runs of tool activity collapse into a single summary row and a command can
/// pair with the permission prompt that follows it, so the unit — not the raw
/// row — is what the renderer paints and what the windowed run culls.
#[derive(Clone)]
pub(in crate::app) struct TimelineProcessUnit {
    /// Rows this unit covers, as indices into `turn.process_rows`.
    pub(in crate::app) rows: Range<usize>,
    /// Element id and height-table key.
    pub(in crate::app) id: String,
    /// Content revision the measured height belongs to.
    pub(in crate::app) revision: i64,
    /// Whether any row of this unit is still streaming.
    pub(in crate::app) streaming: bool,
    /// Height the unit takes before it has been measured.
    pub(in crate::app) estimated_height: f32,
    /// What the renderer paints for this unit.
    pub(in crate::app) kind: TimelineProcessUnitKind,
}

#[derive(Clone)]
pub(in crate::app) enum TimelineProcessUnitKind {
    /// A single row painted on its own.
    Row,
    /// A collapsed run of tool activity, painted as one summary row.
    Group(TimelineProcessActivityGroup),
    /// A command and the permission prompt that follows it.
    CommandPair,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum TimelineTurnUiSegment {
    /// A contiguous slice of indices into `timeline_process_units(turn)`.
    ProcessUnits(Range<usize>),
    /// An index into `turn.process_rows` for an always-visible UI surface card.
    UiSurface(usize),
    /// The turn's conclusion row.
    Conclusion,
}

/// Orders a turn's collapsible process units, always-visible UI surface cards,
/// and conclusion row so cards keep the same relative position to response text
/// while streaming and after completion.
pub(in crate::app) fn timeline_turn_ui_segments(
    process_rows: &[TimelineRow],
    units: &[TimelineProcessUnit],
    conclusion_row: Option<&TimelineRow>,
) -> Vec<TimelineTurnUiSegment> {
    let mut segments = Vec::new();
    let mut unit_cursor = 0;

    for (row_index, row) in process_rows.iter().enumerate() {
        if row.kind != TimelineRowKind::UiSurface {
            continue;
        }
        let split = unit_cursor
            + units[unit_cursor..]
                .iter()
                .take_while(|unit| unit.rows.start < row_index)
                .count();
        if split > unit_cursor {
            segments.push(TimelineTurnUiSegment::ProcessUnits(unit_cursor..split));
        }
        segments.push(TimelineTurnUiSegment::UiSurface(row_index));
        unit_cursor = split;
    }

    if unit_cursor < units.len() {
        segments.push(TimelineTurnUiSegment::ProcessUnits(
            unit_cursor..units.len(),
        ));
    }

    if let Some(conclusion) = conclusion_row {
        let has_ui_surface_after_conclusion = process_rows.iter().any(|row| {
            row.kind == TimelineRowKind::UiSurface && row.first_sequence > conclusion.last_sequence
        });
        if !has_ui_surface_after_conclusion {
            segments.push(TimelineTurnUiSegment::Conclusion);
        } else {
            let mut inserted = false;
            let mut ordered = Vec::with_capacity(segments.len() + 2);
            for segment in segments {
                if inserted {
                    ordered.push(segment);
                    continue;
                }
                match segment {
                    TimelineTurnUiSegment::UiSurface(row_index) => {
                        if process_rows[row_index].first_sequence > conclusion.last_sequence {
                            ordered.push(TimelineTurnUiSegment::Conclusion);
                            inserted = true;
                        }
                        ordered.push(TimelineTurnUiSegment::UiSurface(row_index));
                    }
                    TimelineTurnUiSegment::ProcessUnits(range) => {
                        let split_offset = units[range.clone()].iter().position(|unit| {
                            process_rows
                                .get(unit.rows.start)
                                .is_some_and(|row| row.first_sequence > conclusion.last_sequence)
                        });
                        match split_offset {
                            Some(0) => {
                                ordered.push(TimelineTurnUiSegment::Conclusion);
                                inserted = true;
                                ordered.push(TimelineTurnUiSegment::ProcessUnits(range));
                            }
                            Some(offset) => {
                                let mid = range.start + offset;
                                ordered.push(TimelineTurnUiSegment::ProcessUnits(range.start..mid));
                                ordered.push(TimelineTurnUiSegment::Conclusion);
                                inserted = true;
                                ordered.push(TimelineTurnUiSegment::ProcessUnits(mid..range.end));
                            }
                            None => {
                                ordered.push(TimelineTurnUiSegment::ProcessUnits(range));
                            }
                        }
                    }
                    TimelineTurnUiSegment::Conclusion => ordered.push(segment),
                }
            }
            if !inserted {
                ordered.push(TimelineTurnUiSegment::Conclusion);
            }
            return ordered;
        }
    }

    segments
}

/// Builds one unit of a [`TimelineProcessRun`] on demand.
///
/// Runs are built during prepaint, after the view's render has returned, so the
/// builder may update the workbench to reach the unit's current state.
pub(in crate::app) type TimelineProcessUnitBuilder =
    Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

/// One contiguous band of a turn's process rows.
///
/// The timeline virtualizes by turn, so one virtual row is a whole turn and an
/// expanded turn used to build, lay out and paint every one of its process rows
/// on every frame — a session that ran for hours is a single turn with hundreds
/// of them, and a running turn keeps its process expanded. The run keeps the
/// height its units occupy in the flow and builds only the ones the timeline
/// viewport shows, placing each at its own origin. It is the same shape
/// `SidebarSessionRun` uses for a folder's sessions and `MarkdownVirtualFlow`
/// uses inside a single Markdown document.
pub(in crate::app) struct TimelineProcessRun {
    /// Units this run stands for, in paint order.
    pub(in crate::app) units: Rc<Vec<TimelineProcessUnit>>,
    /// Origin of each unit, relative to the run's own origin.
    pub(in crate::app) origins: Arc<Vec<Pixels>>,
    /// The height the units occupy in the flow, gaps included.
    pub(in crate::app) total_height: Pixels,
    /// Unit holding the pending find-in-conversation reveal, built even when it
    /// falls outside the window so the match can still be scrolled to.
    pub(in crate::app) pinned_unit: Option<usize>,
    /// See [`VibexWorkbench::timeline_rows_hang_from_bottom`].
    pub(in crate::app) hangs_from_bottom: bool,
    /// The session whose view this run's units belong to.
    ///
    /// Prepaint borrows it back before building or measuring a unit, so a run
    /// that is not the focused pane's own still reads its own expansions and
    /// records its own measurements.
    pub(in crate::app) session_id: Option<VibexSessionId>,
    /// The workbench, for recording what the run measured.
    pub(in crate::app) entity: WeakEntity<VibexWorkbench>,
    /// Builds unit `index` on demand.
    pub(in crate::app) build_unit: TimelineProcessUnitBuilder,
}

impl TimelineProcessRun {
    /// The units the content mask can see, widened by
    /// [`TIMELINE_PROCESS_RUN_OVERSCAN_PX`].
    pub(in crate::app) fn visible_units(
        &self,
        bounds: Bounds<Pixels>,
        viewport: Bounds<Pixels>,
    ) -> Range<usize> {
        if bounds.size.width <= px(0.0) {
            return 0..0;
        }
        timeline_process_visible_units(
            &self.origins,
            self.total_height,
            bounds,
            viewport,
            px(TIMELINE_PROCESS_RUN_OVERSCAN_PX),
        )
    }
}

/// One process unit's measured height.
///
/// The height is only as good as the content box it was measured in: a unit the
/// pane wrapped into four lines at 420px paints two at 880px, so the box the
/// measurement belongs to is part of the entry. Without it every squeeze of the
/// timeline left the taller wrapping behind, the run reserved the difference as
/// blank height, and the units below were pushed down by it — the gap grew with
/// each squeeze and never came back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct TimelineProcessUnitHeight {
    /// Content revision the measurement belongs to.
    pub(in crate::app) revision: i64,
    /// Layout width the unit was measured in, while one is known.
    pub(in crate::app) layout_width: Option<f32>,
    /// The retained extent precedes a content or disclosure change. It remains
    /// a layout seed across revisions, and its next measurement may shrink.
    pub(in crate::app) layout_invalidated: bool,
    /// The measured height.
    pub(in crate::app) height: f32,
}

/// What one row of an expanded process group was last known to take.
///
/// SPIKE: the row analogue of [`TimelineProcessUnitHeight`], and deliberately
/// simpler — the real element settles row heights with the same rules the unit
/// table does. A row is stamped with the revision of its content and with the
/// disclosure it paints, so a streamed delta or a toggle re-estimates it, and
/// with the width it was measured in, so a resize does too.
#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct TimelineGroupRowHeight {
    /// `TimelineRow::last_sequence` the height belongs to.
    pub(in crate::app) last_sequence: i64,
    /// Whether the row's own disclosure was open when it was measured.
    pub(in crate::app) expanded: bool,
    /// Layout width the height belongs to, while one is known.
    pub(in crate::app) layout_width: Option<f32>,
    /// The height itself.
    pub(in crate::app) height: f32,
}

/// The height a run may lay one of its units out at.
///
/// A content or disclosure update can retain the last measurement as a seed
/// across revisions until prepaint measures the new content. Streaming units
/// do the same while their text parses. Whether the height still describes the
/// current box is the settle rule's business: a prior measurement describes
/// rendered content, while its replacement estimate would only know the text.
pub(in crate::app) fn cached_timeline_process_unit_height(
    cached: Option<&TimelineProcessUnitHeight>,
    revision: i64,
    streaming: bool,
) -> Option<f32> {
    let cached = cached?;
    (cached.revision == revision || streaming || cached.layout_invalidated).then_some(cached.height)
}

/// Whether two measurements describe the same content box.
///
/// A box nobody reported yet cannot prove a measurement stale, so an unknown
/// width counts as the same box. That leaves the child-agent timeline, which
/// never reports a pane width, on the behaviour it had before the timeline
/// tracked one.
pub(in crate::app) fn same_timeline_layout_width(
    measured: Option<f32>,
    current: Option<f32>,
) -> bool {
    match (measured, current) {
        (Some(measured), Some(current)) => {
            (measured - current).abs() < AGENT_TIMELINE_LAYOUT_WIDTH_EPSILON_PX
        }
        _ => true,
    }
}

/// Folds one measurement into a unit's cached height.
pub(in crate::app) fn settle_timeline_process_unit_height(
    cached: Option<TimelineProcessUnitHeight>,
    revision: i64,
    measured: f32,
    streaming: bool,
    layout_width: Option<f32>,
) -> TimelineProcessUnitHeight {
    TimelineProcessUnitHeight {
        revision,
        layout_width,
        layout_invalidated: false,
        height: stable_process_unit_height(cached, measured, streaming, layout_width),
    }
}

/// The height a process unit settles at after a measurement.
///
/// While a unit is still streaming it never shrinks *within one content box*:
/// incomplete Markdown lays out shorter between parses, and the outer timeline
/// measures the run's total, so following a transient dip makes the whole turn —
/// and the viewport following it — bounce. A settled unit takes the measurement
/// as it is.
///
/// A measurement taken in another box is not that transient. The hold is what
/// made a narrower pane's height permanent: each squeeze re-measured the units
/// on screen into more lines, and once the pane came back the smaller
/// measurement was refused, so the run kept reserving the taller wrapping for
/// the rest of the session. A reflow is accepted even mid-stream. An explicit
/// disclosure change also releases the hold for its next measurement while
/// retaining the previous extent as the layout seed.
pub(in crate::app) fn stable_process_unit_height(
    current: Option<TimelineProcessUnitHeight>,
    measured: f32,
    streaming: bool,
    layout_width: Option<f32>,
) -> f32 {
    match current {
        Some(current) if current.layout_invalidated => measured,
        Some(current) if !same_timeline_layout_width(current.layout_width, layout_width) => {
            measured
        }
        Some(current) if (current.height - measured).abs() < 1.0 => current.height,
        Some(current) if streaming && measured < current.height => current.height,
        _ => measured,
    }
}

/// The units of a process run the viewport shows, widened by
/// [`TIMELINE_PROCESS_RUN_OVERSCAN_PX`].
///
/// Unit heights differ — a reasoning row is hundreds of pixels, a tool line is
/// one — so the range comes from the cumulative origins rather than from
/// arithmetic on a single stride. The origins are sorted, which keeps the two
/// lookups logarithmic even for a turn holding hundreds of units.
pub(in crate::app) fn timeline_process_visible_units(
    origins: &[Pixels],
    total_height: Pixels,
    bounds: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
    overscan: Pixels,
) -> Range<usize> {
    let unit_count = origins.len();
    if unit_count == 0 {
        return 0..0;
    }
    let visible_top = viewport.top() - overscan;
    let visible_bottom = viewport.bottom() + overscan;
    let local_top = visible_top - bounds.top();
    let first = if local_top < px(0.0) {
        0
    } else if local_top >= total_height {
        unit_count
    } else {
        origins
            .partition_point(|origin| *origin <= local_top)
            .saturating_sub(1)
    };
    let end = origins[first..]
        .partition_point(|origin| bounds.top() + *origin < visible_bottom)
        .saturating_add(first)
        .min(unit_count);
    first..end.max(first)
}

/// Place consecutive visible units using this frame's measured extent.
///
/// `gap` is the space the window's own container puts between two siblings —
/// the unit run separates its units by [`TIMELINE_PROCESS_UNIT_GAP`], while an
/// expanded group's body stacks its rows adjacently, exactly as the inline body
/// that stands in for the window does. The placement and the extent the window
/// reserves have to agree on it: a larger gap than the row table was summed
/// with walks every row after the first past the reserved bottom, and the
/// window's own clip then cuts the newest rows off. See
/// [`TimelineGroupBody::prepaint`].
pub(in crate::app) fn timeline_process_measured_origin(
    index: usize,
    cached_origin: Pixels,
    previous_end: Option<(usize, Pixels)>,
    gap: Pixels,
) -> Pixels {
    match previous_end {
        Some((previous, end)) if previous + 1 == index => end + gap,
        _ => cached_origin,
    }
}

/// Where the units a window built go this frame, given what each one measured.
///
/// The table's origins are a frame behind a unit whose height just changed, so
/// neighbours are placed against each other's measured edges. Normally that is
/// the bottom of the unit above: the window's top stays and the difference falls
/// below it, which is [`timeline_process_measured_origin`]. On the bottom edge
/// of the timeline it is the top of the unit below instead: the window's bottom
/// stays, so what is under a disclosure holds still, and the difference falls
/// above it. A unit with no measured neighbour starts from the table.
pub(in crate::app) fn timeline_window_origins(
    origins: &[Pixels],
    total_height: Pixels,
    measured: &[(usize, f32)],
    gap: Pixels,
    hangs_from_bottom: bool,
) -> Vec<Pixels> {
    if !hangs_from_bottom {
        let mut previous_end = None;
        return measured
            .iter()
            .map(|(index, height)| {
                let origin =
                    timeline_process_measured_origin(*index, origins[*index], previous_end, gap);
                previous_end = Some((*index, origin + px(*height)));
                origin
            })
            .collect();
    }
    let mut placed = vec![px(0.0); measured.len()];
    let mut next_top = None;
    for (slot, (index, height)) in measured.iter().enumerate().rev() {
        let bottom = match next_top {
            Some((next, top)) if *index + 1 == next => top - gap,
            _ => origins
                .get(*index + 1)
                .map_or(total_height, |next| *next - gap),
        };
        placed[slot] = bottom - px(*height);
        next_top = Some((*index, placed[slot]));
    }
    placed
}

/// The flow child a run reserves its height with, and the units it placed.
pub(in crate::app) struct TimelineProcessRunLayout {
    pub(in crate::app) spacer: AnyElement,
    pub(in crate::app) units: Vec<AnyElement>,
}

impl Element for TimelineProcessRun {
    type RequestLayoutState = TimelineProcessRunLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // The units are placed by hand during prepaint, so the run only has to
        // reserve the height they would have taken in the flow.
        let mut spacer = div()
            .w_full()
            .min_w_0()
            .h(self.total_height)
            .flex_none()
            .into_any_element();
        let layout_id = spacer.request_layout(window, cx);
        (
            layout_id,
            TimelineProcessRunLayout {
                spacer,
                units: Vec::new(),
            },
        )
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        layout.spacer.prepaint(window, cx);
        layout.units.clear();
        if bounds.size.width <= px(0.0) {
            return;
        }
        let viewport = window.content_mask().bounds;
        let available_space = size(
            AvailableSpace::Definite(bounds.size.width),
            AvailableSpace::MinContent,
        );
        let visible = self.visible_units(bounds, viewport);
        let pinned = self
            .pinned_unit
            .filter(|index| !visible.contains(index))
            .into_iter();
        let mut measurements = Vec::new();
        for index in visible.chain(pinned) {
            if index >= self.origins.len() {
                continue;
            }
            let mut unit = (self.build_unit)(index, window, cx);
            let measured = unit.layout_as_root(available_space, window, cx);
            measurements.push((index, f32::from(measured.height)));
            layout.units.push(unit);
        }
        // A disclosure may have changed height in this very frame, so siblings
        // are placed from what was just measured, not their stale cached
        // origins. A pinned offscreen unit keeps its own origin.
        let origins = timeline_window_origins(
            &self.origins,
            self.total_height,
            &measurements,
            px(TIMELINE_PROCESS_UNIT_GAP),
            self.hangs_from_bottom,
        );
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            for (unit, origin) in layout.units.iter_mut().zip(origins) {
                unit.prepaint_at(bounds.origin + point(px(0.0), origin), window, cx);
            }
        });
        if !measurements.is_empty() {
            let Some(entity) = self.entity.upgrade() else {
                return;
            };
            let already_settled = {
                let this = entity.read(cx);
                let view = match self.session_id.as_ref() {
                    Some(sid) if this.timeline.session_id.as_ref() != Some(sid) => {
                        this.session_views.get(sid.as_str())
                    }
                    _ => Some(&this.view),
                };
                view.is_some_and(|view| {
                    let layout_width = view.timeline_layout_width;
                    measurements.iter().all(|&(index, measured)| {
                        let Some(unit) = self.units.get(index) else {
                            return true;
                        };
                        if !measured.is_finite() || measured <= 0.0 {
                            return true;
                        }
                        let measured = measured.ceil().max(1.0);
                        let current = view.timeline_process_unit_heights.get(&unit.id).copied();
                        let settled = settle_timeline_process_unit_height(
                            current,
                            unit.revision,
                            measured,
                            unit.streaming,
                            layout_width,
                        );
                        current == Some(settled)
                    })
                })
            };
            if !already_settled {
                let units = self.units.clone();
                let session_id = self.session_id.clone();
                entity.update(cx, |this, cx| {
                    this.with_session_view_for_render(session_id.as_ref(), |this| {
                        this.record_timeline_process_unit_heights(&units, &measurements, cx)
                    })
                });
            }
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        layout.spacer.paint(window, cx);
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            for unit in &mut layout.units {
                unit.paint(window, cx);
            }
        });
    }
}

pub(in crate::app) fn workbench_listener<E: 'static>(
    workbench: WeakEntity<VibexWorkbench>,
    f: impl Fn(&mut VibexWorkbench, &E, &mut Window, &mut Context<VibexWorkbench>) + 'static,
) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    move |event, window, cx| {
        let _ = workbench.update(cx, |this, cx| f(this, event, window, cx));
    }
}

/// One sidebar element standing for `source`'s rows.
pub(in crate::app) fn sidebar_session_run(
    entity: WeakEntity<VibexWorkbench>,
    source: Rc<SidebarSessionRunSource>,
    rename_target: Option<&str>,
    selected_session: Option<&str>,
) -> AnyElement {
    let windowed = !source.renames_a_row(rename_target)
        && source.session_indices.len() > SIDEBAR_SESSION_RUN_FLOW_LIMIT;
    let row_count = source.session_indices.len();
    let selected_row = selected_session.and_then(|selected| {
        let sessions = source.sessions();
        source
            .session_indices
            .iter()
            .position(|index| sessions[*index].id.as_str() == selected)
    });
    let build_source = source;
    SidebarSessionRun {
        row_count,
        windowed,
        selected_row,
        build_row: Box::new(move |index, window, cx| {
            let Some(session) = build_source.session(index) else {
                return Empty.into_any_element();
            };
            let Some(strong) = entity.upgrade() else {
                return Empty.into_any_element();
            };
            let workbench_id = strong.entity_id();
            let hover_owner = window.current_view();
            motion::with_hover_owner(hover_owner, || {
                strong.read(cx).build_sidebar_session_read(
                    entity.clone(),
                    workbench_id,
                    &build_source.rt,
                    session,
                    &build_source.groups,
                    &build_source.project_scope_id,
                    build_source.reorder_enabled,
                    build_source.show_worktree_identity,
                    // A run bands the project's own rows; a group's members
                    // are painted by the group, not by a run.
                    None,
                    build_source.strings,
                    cx,
                )
            })
        }),
    }
    .into_any_element()
}

/// Flushes the pending band of session rows into one run element.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn push_sidebar_session_run(
    rt: &Rc<SidebarRuntimeRenderContext>,
    elements: &mut Vec<AnyElement>,
    run: &mut Vec<usize>,
    entity: &WeakEntity<VibexWorkbench>,
    groups: &Rc<Vec<SidebarProjectProjection>>,
    project_index: usize,
    workspace_index: Option<usize>,
    project_scope_id: &str,
    reorder_enabled: bool,
    show_worktree_identity: bool,
    rename_target: Option<&str>,
    selected_session: Option<&str>,
    strings: &'static Strings,
) {
    if run.is_empty() {
        return;
    }
    elements.push(sidebar_session_run(
        entity.clone(),
        Rc::new(SidebarSessionRunSource {
            rt: rt.clone(),
            groups: groups.clone(),
            project_index,
            workspace_index,
            session_indices: std::mem::take(run),
            project_scope_id: project_scope_id.to_string(),
            reorder_enabled,
            show_worktree_identity,
            strings,
        }),
        rename_target,
        selected_session,
    ));
}

pub(in crate::app) fn sidebar_workspace_branch_name(branch: &str) -> &str {
    branch
        .rsplit_once('/')
        .map(|(_, name)| name)
        .filter(|name| !name.is_empty())
        .unwrap_or(branch)
}

pub(in crate::app) fn sidebar_worktree_branch_for_title(
    current_branch: &str,
    title: &str,
) -> String {
    let slug = managed_worktree_name_slug(title.trim());
    current_branch
        .rsplit_once('/')
        .map(|(prefix, _)| format!("{prefix}/{slug}"))
        .unwrap_or(slug)
}

pub(in crate::app) fn new_session_worktree_unavailable_reason(
    locale: locale::ResolvedLocale,
    state: &NewSessionWorkspaceState,
    probe_error: Option<&str>,
    mutation_supported: bool,
) -> Option<String> {
    let localized = |en: &'static str, zh_cn: &'static str, zh_tw: &'static str| {
        locale::text_for(locale, en, zh_cn, zh_tw).to_string()
    };
    if !mutation_supported {
        return Some(localized(
            "Worktree creation is unavailable on this client",
            "此客户端不支持创建 Worktree",
            "此用戶端不支援建立 Worktree",
        ));
    }
    if state.project_id.is_none() {
        return Some(localized(
            "Choose a Project first",
            "请先选择项目",
            "請先選擇專案",
        ));
    }
    if probe_error.is_some() {
        return Some(localized(
            "Git status could not be checked",
            "无法检查 Git 状态",
            "無法檢查 Git 狀態",
        ));
    }
    let eligibility = state.eligibility.as_ref()?;
    match eligibility.state {
        GitProjectEligibilityState::Probing => None,
        GitProjectEligibilityState::Eligible if eligibility.is_eligible() => None,
        GitProjectEligibilityState::Eligible => Some(localized(
            "No valid base branch is available",
            "没有可用的基线分支",
            "沒有可用的基線分支",
        )),
        GitProjectEligibilityState::Ineligible | GitProjectEligibilityState::Unknown => {
            let reason = match eligibility.disabled_reason {
                Some(GitProjectIneligibleReason::PathMissing) => localized(
                    "Project path does not exist",
                    "项目路径不存在",
                    "專案路徑不存在",
                ),
                Some(GitProjectIneligibleReason::PathNotDirectory) => localized(
                    "Project path is not a directory",
                    "项目路径不是目录",
                    "專案路徑不是目錄",
                ),
                Some(GitProjectIneligibleReason::GitUnavailable) => {
                    localized("Git is unavailable", "Git 不可用", "Git 不可用")
                }
                Some(GitProjectIneligibleReason::NotWorkingTree) => localized(
                    "Project is not a Git working tree",
                    "项目不是 Git 工作目录",
                    "專案不是 Git 工作目錄",
                ),
                Some(GitProjectIneligibleReason::BareRepository) => localized(
                    "Bare repositories cannot create Worktrees here",
                    "裸仓库无法在此创建 Worktree",
                    "裸儲存庫無法在此建立 Worktree",
                ),
                Some(GitProjectIneligibleReason::UnbornHead) => localized(
                    "Create the first commit before using Worktrees",
                    "首次提交后才能使用 Worktree",
                    "首次提交後才能使用 Worktree",
                ),
                Some(GitProjectIneligibleReason::BaseRefUnavailable) => localized(
                    "No valid base branch is available",
                    "没有可用的基线分支",
                    "沒有可用的基線分支",
                ),
                Some(GitProjectIneligibleReason::RepositoryIdentityUnavailable) => localized(
                    "Git repository identity is unavailable",
                    "无法识别 Git 仓库",
                    "無法識別 Git 儲存庫",
                ),
                Some(GitProjectIneligibleReason::Unknown) | None => localized(
                    "Project is not eligible for Worktrees",
                    "此项目无法使用 Worktree",
                    "此專案無法使用 Worktree",
                ),
            };
            Some(reason)
        }
    }
}

pub(in crate::app) fn toggle_sidebar_project_collapse_all(
    collapsed_ids: &mut BTreeSet<String>,
    restore_snapshot: &mut Option<BTreeSet<String>>,
    project_ids: &BTreeSet<String>,
) {
    if let Some(snapshot) = restore_snapshot.take() {
        *collapsed_ids = snapshot.intersection(project_ids).cloned().collect();
    } else {
        *restore_snapshot = Some(collapsed_ids.intersection(project_ids).cloned().collect());
        collapsed_ids.extend(project_ids.iter().cloned());
    }
}

pub(in crate::app) fn reveal_sidebar_session(
    collapsed_project_ids: &mut BTreeSet<String>,
    collapsed_workspace_ids: &mut BTreeSet<String>,
    project_id: &str,
    workspace_id: &str,
    hierarchy_mode: SidebarHierarchyMode,
) -> bool {
    let project_revealed = collapsed_project_ids.remove(project_id);
    let workspace_revealed = hierarchy_mode == SidebarHierarchyMode::Detailed
        && collapsed_workspace_ids.remove(workspace_id);
    project_revealed || workspace_revealed
}

pub(in crate::app) fn sidebar_project_uses_detailed_hierarchy(
    hierarchy_mode: SidebarHierarchyMode,
    workspaces: &[SidebarWorkspaceProjection],
) -> bool {
    hierarchy_mode == SidebarHierarchyMode::Detailed
        && workspaces.iter().any(|workspace| {
            workspace.context.git_available
                || workspace.workspace.mode == WorkspaceMode::VibexWorktree
        })
}

/// One column of the ownership tree's connector.
///
/// The trunk runs down the column's center — the center of the parent row's
/// Agent logo — and an elbow turns off it into the child's logo, so a branch
/// reads as one trunk with sessions hanging off it. The column starts one row
/// gap above its own row so the segments of two consecutive rows meet instead
/// of leaving the flow gap between them unpainted, and the last child's trunk
/// stops at its own elbow instead of running past the branch.
pub(in crate::app) fn delegated_tree_guide_line(
    session_id: &str,
    level: usize,
    continues: bool,
    elbow: bool,
    cx: &App,
) -> AnyElement {
    let trunk = cx.theme().border.opacity(0.70);
    // A branch's last child stops its trunk at the elbow; every other column
    // paints through its whole row so the trunk reaches the next one.
    let trunk_height = if elbow && !continues {
        SIDEBAR_SESSION_ROW_HEIGHT / 2.0 + SIDEBAR_SESSION_CONTENT_GAP
    } else {
        SIDEBAR_SESSION_ROW_HEIGHT + SIDEBAR_SESSION_CONTENT_GAP
    };
    div()
        .relative()
        .flex_none()
        .w(px(SIDEBAR_DELEGATED_GUIDE_WIDTH))
        .h_full()
        .when(continues || elbow, |slot| {
            slot.child(
                div()
                    .debug_selector({
                        let selector = format!("delegated-trunk-{session_id}-{level}");
                        move || selector.clone()
                    })
                    .absolute()
                    .left(px(SIDEBAR_DELEGATED_GUIDE_TRUNK_OFFSET))
                    .top(px(-SIDEBAR_SESSION_CONTENT_GAP))
                    .w(px(1.0))
                    .h(px(trunk_height))
                    .bg(trunk),
            )
        })
        .when(elbow, |slot| {
            slot.child(
                div()
                    .debug_selector({
                        let selector = format!("delegated-elbow-{session_id}-{level}");
                        move || selector.clone()
                    })
                    .absolute()
                    .left(px(SIDEBAR_DELEGATED_GUIDE_TRUNK_OFFSET))
                    .top(gpui::relative(0.5))
                    .w(px(SIDEBAR_DELEGATED_GUIDE_ELBOW_WIDTH))
                    .h(px(1.0))
                    .bg(trunk),
            )
        })
        .into_any_element()
}

/// The connector a group draws beside each of its member rows.
///
/// An expanded group already indents its members, which says "these rows belong
/// to that group" only by position. The connector says the same thing with the
/// tree language the rest of the sidebar uses: a trunk down the group's indent
/// and an elbow turning into the member's Agent logo, exactly the way a
/// delegated child hangs off its parent.
///
/// It is painted over the indent rather than laid out beside the row, so the
/// member keeps the geometry every other session row has — the same height, the
/// same logo column and the same hit area. `last` stops the trunk at its own
/// elbow, so the run ends at the final member instead of continuing into the
/// rows below the group.
pub(in crate::app) fn sidebar_group_tree_guide(last: bool, cx: &App) -> AnyElement {
    let trunk = cx.theme().border.opacity(0.70);
    // The trunk runs in the indent gutter the group reserves, which is to the
    // left of the row; the elbow crosses the row's own leading padding to end
    // on the member's Agent logo. Both are negative because they are painted
    // over space the row does not own.
    let trunk_left = SIDEBAR_GROUP_GUIDE_TRUNK_OFFSET;
    let elbow_end = SIDEBAR_WORKSPACE_SESSION_CARD_OVERHANG;
    let trunk_height = if last {
        SIDEBAR_SESSION_ROW_HEIGHT / 2.0
    } else {
        SIDEBAR_SESSION_ROW_HEIGHT + SIDEBAR_SESSION_CONTENT_GAP
    };
    div()
        .absolute()
        .left(px(trunk_left))
        .top_0()
        .bottom_0()
        .w(px(elbow_end - trunk_left))
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .w(px(1.0))
                .h(px(trunk_height))
                .bg(trunk),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(SIDEBAR_SESSION_ROW_HEIGHT / 2.0))
                .w(px(elbow_end - trunk_left))
                .h(px(1.0))
                .bg(trunk),
        )
        .into_any_element()
}

/// The tint an unselected session row's title reads in.
///
/// The row sits one step below the selected one, but the light sidebar is
/// near-white: at the quiet 0.72 wash a light title composites below the 4.5:1
/// contrast floor, so light rows take a stronger tint while dark rows keep the
/// quieter one. The selected row still owns full strength.
pub(in crate::app) fn sidebar_unselected_session_foreground(
    foreground: Hsla,
    is_dark: bool,
) -> Hsla {
    foreground.opacity(if is_dark { 0.72 } else { 0.88 })
}

pub(in crate::app) fn sidebar_selected_session_background_for(
    accent: Hsla,
    is_dark: bool,
    frosted: bool,
) -> Hsla {
    if frosted {
        return theme::sidebar_frosted_selection_surface(is_dark, false);
    }
    if is_dark {
        accent.lighten(0.24)
    } else {
        accent.darken(0.04)
    }
}

pub(in crate::app) fn sidebar_selected_session_background(accent: Hsla, is_dark: bool) -> Hsla {
    sidebar_selected_session_background_for(accent, is_dark, theme::sidebar_frosted_glass_enabled())
}

pub(in crate::app) fn sidebar_move_selected_background_for(
    accent: Hsla,
    is_dark: bool,
    frosted: bool,
) -> Hsla {
    if frosted {
        return theme::sidebar_frosted_selection_surface(is_dark, true);
    }
    if is_dark {
        accent.lighten(0.30)
    } else {
        accent.darken(0.12)
    }
}

pub(in crate::app) fn sidebar_move_selected_background(accent: Hsla, is_dark: bool) -> Hsla {
    sidebar_move_selected_background_for(accent, is_dark, theme::sidebar_frosted_glass_enabled())
}

pub(in crate::app) fn sidebar_workspace_focus_border(accent: Hsla, is_dark: bool) -> Hsla {
    if is_dark {
        accent.lighten(0.46)
    } else {
        accent.darken(0.14)
    }
}

pub(in crate::app) fn sidebar_selection_indicator(
    state: SidebarSelectionState,
    cx: &App,
) -> AnyElement {
    div()
        .size(px(14.0))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(3.0))
        .border_1()
        .border_color(if state == SidebarSelectionState::Unchecked {
            cx.theme().sidebar_foreground.opacity(0.42)
        } else {
            cx.theme().primary
        })
        .bg(if state == SidebarSelectionState::Unchecked {
            cx.theme().transparent
        } else {
            cx.theme().primary
        })
        .text_color(cx.theme().primary_foreground)
        .when(state == SidebarSelectionState::Checked, |this| {
            this.child(Icon::new(IconName::Check).size(px(10.0)))
        })
        .when(state == SidebarSelectionState::Indeterminate, |this| {
            this.child(
                div()
                    .w(px(8.0))
                    .h(px(1.5))
                    .bg(cx.theme().primary_foreground),
            )
        })
        .into_any_element()
}

pub(in crate::app) fn runtime_selection_cancellation_is_pending(
    selected_session_id: Option<&VibexSessionId>,
    pending_session_ids: &BTreeSet<String>,
) -> bool {
    selected_session_id.is_some_and(|session_id| pending_session_ids.contains(session_id.as_str()))
}

/// Whether the catalogue still describes every dimension of `selection`.
///
/// A dimension the catalogue publishes nothing about is unknown, not a
/// rejection: startup first publishes a provisional configured-model catalogue
/// whose evidence has not reached it yet, so Effort, Mode and feature values
/// appear only once a probe answers. Reading that silence as "this value was
/// removed" discarded a remembered Effort on the first frame and replaced the
/// draft with the bare catalogue option — the new session was then created with
/// no depth at all, even though the reader had just chosen one. Only a
/// dimension the catalogue actually populates can disprove a value; see
/// `docs/specs/surfaces/gpui-workbench-projection.md`.
pub(in crate::app) fn catalog_has_runtime_selection(
    catalog: &SessionRuntimeOptionCatalog,
    selection: &SessionRuntimeSelection,
) -> bool {
    catalog.options.iter().any(|option| {
        option.availability == vibex_core::RuntimeOptionAvailability::Available
            && option.selection.agent_id == selection.agent_id
            && option.selection.auth_source == selection.auth_source
            && option.selection.model == selection.model
            && selection.reasoning_effort.as_ref().is_none_or(|value| {
                option.reasoning_efforts.is_empty()
                    || option
                        .reasoning_efforts
                        .iter()
                        .any(|candidate| &candidate.value == value)
            })
            && selection.mode_id.as_ref().is_none_or(|value| {
                option.modes.is_empty()
                    || option
                        .modes
                        .iter()
                        .any(|candidate| &candidate.value == value)
            })
            && (option.features.is_empty()
                || selection.config_values.iter().all(|(key, value)| {
                    option
                        .features
                        .iter()
                        .find(|feature| &feature.id == key)
                        .is_some_and(|feature| feature.accepts_value(value))
                }))
    })
}

pub(in crate::app) fn runtime_selection_identity_matches(
    left: &SessionRuntimeSelection,
    right: &SessionRuntimeSelection,
) -> bool {
    left.agent_id == right.agent_id
        && left.auth_source == right.auth_source
        && left.model == right.model
}

pub(in crate::app) fn runtime_reasoning_effort_value(
    selection: Option<&SessionRuntimeSelection>,
) -> String {
    selection
        .and_then(|selection| selection.reasoning_effort.clone())
        .unwrap_or_default()
}

pub(in crate::app) fn runtime_feature_for_selection<'a>(
    catalog: &'a SessionRuntimeOptionCatalog,
    selection: &SessionRuntimeSelection,
    feature_id: &str,
) -> Option<&'a SessionRuntimeFeature> {
    catalog
        .options
        .iter()
        .find(|option| {
            option.availability == vibex_core::RuntimeOptionAvailability::Available
                && option.selection.agent_id == selection.agent_id
                && option.selection.auth_source == selection.auth_source
                && option.selection.model == selection.model
        })?
        .features
        .iter()
        .find(|feature| feature.id == feature_id)
}

pub(in crate::app) fn runtime_feature_values(
    feature: &SessionRuntimeFeature,
) -> Vec<vibex_core::SessionConfigValue> {
    let mut values = feature.values.clone();
    for value in [
        feature.default_value.as_ref(),
        feature.current_value.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if !values
            .iter()
            .any(|candidate| candidate.value == value.value)
        {
            values.push(value.clone());
        }
    }
    values
}

pub(in crate::app) fn runtime_feature_tooltip(
    feature: &SessionRuntimeFeature,
    current: Option<&vibex_core::SessionConfigValue>,
) -> String {
    let current = current.map(|value| value.label.clone().unwrap_or_else(|| value.value.clone()));
    match (feature.description.as_deref(), current) {
        (Some(description), Some(current)) => {
            format!("{}: {current}\n{description}", feature.label)
        }
        (Some(description), None) => format!("{}\n{description}", feature.label),
        (None, Some(current)) => format!("{}: {current}", feature.label),
        (None, None) => feature.label.clone(),
    }
}

#[cfg(test)]
pub(in crate::app) fn default_new_session_runtime_selection(
    catalog: &SessionRuntimeOptionCatalog,
    preferred: Option<&SessionRuntimeSelection>,
) -> Option<SessionRuntimeSelection> {
    if let Some(preferred) =
        preferred.filter(|selection| catalog_has_runtime_selection(catalog, selection))
    {
        return Some(preferred.clone());
    }
    let available = catalog
        .options
        .iter()
        .filter(|option| option.availability == vibex_core::RuntimeOptionAvailability::Available);
    available
        .clone()
        .find(|option| {
            let identity = format!("{} {}", option.selection.agent_id, option.agent_label)
                .to_ascii_lowercase();
            identity.contains("codex") || identity.contains("openai")
        })
        .or_else(|| available.into_iter().next())
        .map(|option| option.selection.clone())
}

/// Whether the new-session page offers a choice of interfaces for this Agent.
///
/// Both halves of the switch have to be runnable, or it is not a choice: an
/// Agent without a verified terminal opens only the interface mode, so the page
/// omits the control rather than advertising a mode that can never be selected.
pub(in crate::app) fn new_session_terminal_mode_available(agent_id: Option<&AgentId>) -> bool {
    agent_id.is_some_and(|agent_id| vibex_core::terminal_session_support(agent_id).is_supported())
}

/// The transport the new-session page can actually run for this Agent.
///
/// The remembered choice outlives the Agent that offered it: a reader who last
/// created a terminal session and then returns on an Agent without a verified
/// terminal keeps that stored value. The page no longer draws a switch there,
/// and the prompt would wear a terminal mark for a mode submission will not
/// use. The page therefore reads the stored choice through this function,
/// which falls back to the interface mode whenever the Agent cannot run a
/// terminal.
pub(in crate::app) fn effective_new_session_transport(
    stored: NewSessionTransport,
    agent_id: Option<&AgentId>,
) -> NewSessionTransport {
    if stored.is_terminal() && !new_session_terminal_mode_available(agent_id) {
        NewSessionTransport::Acp
    } else {
        stored
    }
}

/// Why a panel cannot reach an Agent's native terminal, if it cannot.
///
/// A terminal session receives the browser and computer use through the MCP
/// input its CLI reads at launch (`vibex_config_switch::terminal_mcp`). An
/// Agent with no such input gets neither, except that pi's computer use is a
/// Skill plus a command line, which only needs the process environment. `None`
/// leaves the answer to the delivery rules every transport shares.
pub(in crate::app) fn terminal_tool_unavailable_reason(
    agent_id: &str,
    tool: AgentBuiltinTool,
) -> Option<&'static str> {
    use vibex_config_switch::terminal_mcp::{TerminalMcpChannel, terminal_mcp_channel};

    let channel = terminal_mcp_channel(agent_id);
    if channel.carries_mcp_servers() {
        return None;
    }
    match tool {
        AgentBuiltinTool::Browser => Some(locale::text(
            "This Agent's native terminal cannot receive browser tools",
            "该 Agent 的原生终端无法接收浏览器工具",
            "該 Agent 的原生終端無法接收瀏覽器工具",
        )),
        AgentBuiltinTool::Computer
            if channel == TerminalMcpChannel::EnvironmentOnly
                && vibex_desktop_runtime::ComputerRuntime::use_delivery_for(agent_id)
                    == vibex_core::ComputerUseDelivery::CliSkill =>
        {
            None
        }
        AgentBuiltinTool::Computer => Some(locale::text(
            "This Agent's native terminal cannot receive computer use",
            "该 Agent 的原生终端无法接收电脑操作",
            "該 Agent 的原生終端無法接收電腦操作",
        )),
        AgentBuiltinTool::Phone => Some(locale::text(
            "This Agent's native terminal cannot receive phone control tools",
            "该 Agent 的原生终端无法接收手机控制工具",
            "該 Agent 的原生終端無法接收手機控制工具",
        )),
    }
}

pub(in crate::app) fn default_new_session_agent_id(
    agents: &[AgentSnapshotEntry],
    preferred: Option<&AgentId>,
) -> Option<AgentId> {
    // A download the reader is waiting on is still their choice. The page
    // shows that Agent, so a catalogue reload — the provider event fires after
    // every Agent the bootstrap prepares — must not quietly swap it for a
    // different Agent that happens to be installed already.
    let preferred = preferred.filter(|preferred| {
        agents
            .iter()
            .any(|agent| &agent.id == *preferred && is_new_session_agent_offered(agent))
    });
    if let Some(preferred) = preferred
        && agents
            .iter()
            .any(|agent| &agent.id == preferred && is_new_session_agent_downloading(agent))
    {
        return Some(preferred.clone());
    }
    let mut enabled = agents
        .iter()
        .filter(|agent| is_new_session_agent_available(agent))
        .collect::<Vec<_>>();
    enabled.sort_by_key(|agent| agent.order_index);
    preferred
        .filter(|preferred| enabled.iter().any(|agent| &agent.id == *preferred))
        .cloned()
        .or_else(|| {
            enabled
                .iter()
                .find(|agent| {
                    agent.id.as_str().eq_ignore_ascii_case("codex")
                        || agent.label.to_ascii_lowercase().contains("codex")
                })
                .map(|agent| agent.id.clone())
        })
        .or_else(|| enabled.first().map(|agent| agent.id.clone()))
        // Nothing is installed yet, so there is no ready Agent to open on. The
        // page still has the waiting ones, and landing on the first of them is
        // what lets a first run press the button it was just shown instead of
        // typing into a prompt with no Agent behind it at all.
        .or_else(|| {
            let mut waiting = agents
                .iter()
                .filter(|agent| is_new_session_agent_downloading(agent))
                .collect::<Vec<_>>();
            waiting.sort_by_key(|agent| agent.order_index);
            waiting.first().map(|agent| agent.id.clone())
        })
}

pub(in crate::app) fn new_session_runtime_selection_for_agent(
    catalog: &SessionRuntimeOptionCatalog,
    agent_id: Option<&AgentId>,
    preferred: Option<&SessionRuntimeSelection>,
) -> Option<SessionRuntimeSelection> {
    let agent_id = agent_id?;
    if let Some(preferred) = preferred.filter(|selection| {
        &selection.agent_id == agent_id && catalog_has_runtime_selection(catalog, selection)
    }) {
        return Some(preferred.clone());
    }
    // Each runtime instance generates its own random `AgentAuthContextId`, so
    // an `AgentAccount` preference remembered on another authority fails exact
    // `auth_source` equality. Match the target authority's `AgentAccount` by
    // Agent + model (then any available `AgentAccount` option for that Agent)
    // before falling back to third-party Provider profiles.
    if let Some(preferred) = preferred.filter(|selection| {
        &selection.agent_id == agent_id
            && matches!(
                selection.auth_source,
                RuntimeAuthSource::AgentAccount { .. }
            )
    }) {
        if let Some(option) = catalog.options.iter().find(|option| {
            option.availability == vibex_core::RuntimeOptionAvailability::Available
                && &option.selection.agent_id == agent_id
                && matches!(
                    option.selection.auth_source,
                    RuntimeAuthSource::AgentAccount { .. }
                )
                && option.selection.model == preferred.model
        }) {
            return Some(adapt_selection_to_option(option, preferred));
        }
        if let Some(option) = catalog.options.iter().find(|option| {
            option.availability == vibex_core::RuntimeOptionAvailability::Available
                && &option.selection.agent_id == agent_id
                && matches!(
                    option.selection.auth_source,
                    RuntimeAuthSource::AgentAccount { .. }
                )
        }) {
            return Some(option.selection.clone());
        }
    }
    // Align the default fallback with the model picker UI, which orders
    // authenticated Agent accounts ahead of third-party Provider profiles.
    if let Some(option) = catalog.options.iter().find(|option| {
        option.availability == vibex_core::RuntimeOptionAvailability::Available
            && &option.selection.agent_id == agent_id
            && matches!(
                option.selection.auth_source,
                RuntimeAuthSource::AgentAccount { .. }
            )
    }) {
        return Some(option.selection.clone());
    }
    catalog
        .options
        .iter()
        .find(|option| {
            option.availability == vibex_core::RuntimeOptionAvailability::Available
                && &option.selection.agent_id == agent_id
        })
        .map(|option| option.selection.clone())
}

pub(in crate::app) fn adapt_selection_to_option(
    option: &SessionRuntimeOption,
    preferred: &SessionRuntimeSelection,
) -> SessionRuntimeSelection {
    let mut adapted = option.selection.clone();
    if let Some(effort) = preferred.reasoning_effort.as_ref().filter(|value| {
        option.reasoning_efforts.is_empty()
            || option
                .reasoning_efforts
                .iter()
                .any(|candidate| &candidate.value == *value)
    }) {
        adapted.reasoning_effort = Some(effort.clone());
    }
    if let Some(mode_id) = preferred.mode_id.as_ref().filter(|value| {
        option.modes.is_empty()
            || option
                .modes
                .iter()
                .any(|candidate| &candidate.value == *value)
    }) {
        adapted.mode_id = Some(mode_id.clone());
    }
    for (key, value) in &preferred.config_values {
        let accepted = option.features.is_empty()
            || option
                .features
                .iter()
                .find(|feature| &feature.id == key)
                .is_some_and(|feature| feature.accepts_value(value));
        if accepted {
            adapted.config_values.insert(key.clone(), value.clone());
        }
    }
    adapted
}

pub(in crate::app) fn new_session_runtime_preference_for_agent(
    agent_id: &AgentId,
    draft: Option<&SessionRuntimeSelection>,
    remembered: &BTreeMap<AgentId, SessionRuntimeSelection>,
    active_session: Option<&SessionRuntimeSelection>,
) -> Option<SessionRuntimeSelection> {
    let draft = draft.filter(|selection| &selection.agent_id == agent_id);
    let remembered = remembered.get(agent_id);
    draft
        .filter(|draft| {
            remembered
                .is_none_or(|remembered| draft_preserves_remembered_runtime(draft, remembered))
        })
        .or(remembered)
        .or_else(|| active_session.filter(|selection| &selection.agent_id == agent_id))
        .cloned()
}

pub(in crate::app) fn draft_preserves_remembered_runtime(
    draft: &SessionRuntimeSelection,
    remembered: &SessionRuntimeSelection,
) -> bool {
    draft.agent_id == remembered.agent_id
        && draft.auth_source == remembered.auth_source
        && draft.model == remembered.model
        && draft.reasoning_effort == remembered.reasoning_effort
        && draft.mode_id == remembered.mode_id
        && remembered
            .config_values
            .iter()
            .all(|(key, value)| draft.config_values.get(key) == Some(value))
}

pub(in crate::app) fn persisted_runtime_selection(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    selection: &SessionRuntimeSelection,
) -> SessionRuntimeSelection {
    let mut persisted = selection.clone();
    persisted.config_values.retain(|key, value| {
        catalog
            .and_then(|catalog| runtime_feature_for_selection(catalog, selection, key))
            .is_some_and(|feature| {
                matches!(
                    feature.kind,
                    SessionRuntimeFeatureKind::Toggle | SessionRuntimeFeatureKind::Select
                ) && feature.accepts_value(value)
            })
    });
    persisted
}

/// The rows the workbench keeps from an Agent read.
///
/// The read asks the authority for disabled rows, because the authority's own
/// filter is "enabled and installed" and a managed Agent that is downloading
/// right now is neither. This is the filter that replaces it: the Agents the
/// workbench can actually offer, which is the installed ones plus the ones
/// whose download is running. The downloaded-not-yet-installed row survives on
/// purpose — the new-session page shows it with the working pulse while its
/// Adapter arrives — and consumers that need "ready" ask
/// [`is_new_session_agent_available`] instead of trusting the list.
pub(in crate::app) fn new_session_agent_snapshots(
    agents: Vec<AgentSnapshotEntry>,
) -> Vec<AgentSnapshotEntry> {
    agents
        .into_iter()
        .filter(is_new_session_agent_offered)
        .collect()
}

/// Whether the new-session home may offer this Agent at all.
///
/// Being offered is not the same as being ready: an Agent whose managed
/// Adapter is still arriving is a choice the page shows, so the reader can
/// see what it is waiting for, and [`is_new_session_agent_available`] is the
/// narrower question of whether that choice can create a session today.
pub(in crate::app) fn is_new_session_agent_choice(agent: &AgentSnapshotEntry) -> bool {
    agent.is_user_visible() && agent.added && agent.enabled && agent.deleted_at_ms.is_none()
}

pub(in crate::app) fn is_new_session_agent_available(agent: &AgentSnapshotEntry) -> bool {
    is_new_session_agent_choice(agent) && agent.installed
}

/// Whether the new-session home draws this Agent as one of its chips.
///
/// A downloading Agent is drawn because the reader asked for it; whether that
/// chip can create a session is [`is_new_session_agent_available`]'s question,
/// asked again when the chip is pressed.
pub(in crate::app) fn is_new_session_agent_offered(agent: &AgentSnapshotEntry) -> bool {
    is_new_session_agent_available(agent) || is_new_session_agent_downloading(agent)
}

/// Whether this Agent is waiting on a download that leaves it unusable.
///
/// The chip stays on the page in this state — hiding it until the download
/// finished was how an Agent that the reader had just enabled looked missing —
/// but its brand mark is replaced by the working pulse the session rows walk,
/// so the option reads as "on its way in" rather than as "ready".
///
/// The wait is "a download with nothing on disk yet", which is why
/// [`AgentSnapshotEntry::installed`] is not the question. Discovery reports an
/// Agent as installed when its own CLI is on the machine — the first-run shape
/// this mark exists for, where `claude` was found but the Adapter Vibex runs is
/// still arriving — so the chip would keep its logo in exactly the state that
/// looks ready and is not. `installed_version` is the version the Adapter
/// record carries: while a download has none, there is nothing to run, and once
/// one exists the Agent can create a session even while a newer version is
/// being written beside it.
///
/// `NotInstalled` is excluded because no download is running; a spinner for
/// one that has not started would never stop.
pub(in crate::app) fn is_new_session_agent_downloading(agent: &AgentSnapshotEntry) -> bool {
    is_new_session_agent_choice(agent)
        && agent.managed_install.managed
        && agent.managed_install.installed_version.is_none()
        && matches!(
            agent.managed_install.status,
            AgentManagedInstallStatus::Installing | AgentManagedInstallStatus::Upgrading
        )
}

/// What the page says when a session is asked for on a downloading Agent.
///
/// It names the Agent and points at Config Center, which is where the
/// download's progress actually is. It does not say the draft was lost,
/// because the draft is still in the prompt behind the hint.
pub(in crate::app) fn new_session_agent_downloading_notice(agent_label: &str) -> String {
    locale::text(
        "{agent} is still downloading. Follow the download in Config Center; you can create this session when it finishes.",
        "{agent} 正在下载。请进入配置中心查看下载进度，下载完成后即可创建会话。",
        "{agent} 正在下載。請進入配置中心查看下載進度，下載完成後即可建立會話。",
    )
    .replace("{agent}", agent_label)
}

/// Whether this Agent has a local CLI on disk (so discovery marks it
/// `installed`), is not currently downloading, yet cannot start ACP sessions
/// until its Vibex-managed ACP adapter or runtime is installed.
pub(in crate::app) fn is_new_session_agent_missing_managed_runtime(
    agent: &AgentSnapshotEntry,
) -> bool {
    is_new_session_agent_choice(agent)
        && agent.installed
        && !is_new_session_agent_downloading(agent)
        && agent.managed_install.managed
        && !agent.managed_install.has_usable_installation()
        && agent.runtime_status == vibex_core::AgentRuntimeStatus::Unavailable
        && matches!(
            agent.resolved_origin,
            Some(vibex_core::ResolvedAgentProgramOrigin::Unavailable { .. })
        )
}

pub(in crate::app) fn new_session_agent_missing_runtime_action_label(
    agent: &AgentSnapshotEntry,
    locale: vibex_ui::locale::Locale,
) -> &'static str {
    if vibex_core::builtin_agent_launch_class(&agent.id)
        == vibex_core::AgentLaunchClass::AdapterBridgedCli
    {
        locale.text("Install Adapter", "安装适配器", "安裝適配器")
    } else {
        locale.text("Install Runtime", "安装运行时", "安裝執行階段")
    }
}

pub(in crate::app) fn new_session_agent_missing_runtime_notice(
    agent: &AgentSnapshotEntry,
) -> String {
    let is_bridged = vibex_core::builtin_agent_launch_class(&agent.id)
        == vibex_core::AgentLaunchClass::AdapterBridgedCli;
    let supports_terminal = vibex_core::terminal_session_support(&agent.id).is_supported();
    if is_bridged && supports_terminal {
        locale::text(
            "{agent} CLI was detected locally, but its ACP adapter is not installed yet. Click Install Adapter below, or switch to Native Terminal mode.",
            "已检测到本机 {agent} CLI，但尚未安装 ACP 适配器。请点击下方「安装适配器」，或切换为原生终端模式。",
            "已偵測到本機 {agent} CLI，但尚未安裝 ACP 適配器。請點擊下方「安裝適配器」，或切換為原生終端模式。",
        )
        .replace("{agent}", &agent.label)
    } else if is_bridged {
        locale::text(
            "{agent} CLI was detected locally, but its ACP adapter is not installed yet. Click Install Adapter below to finish setup.",
            "已检测到本机 {agent} CLI，但尚未安装 ACP 适配器。请点击下方「安装适配器」完成安装。",
            "已偵測到本機 {agent} CLI，但尚未安裝 ACP 適配器。請點擊下方「安裝適配器」完成安裝。",
        )
        .replace("{agent}", &agent.label)
    } else if let Some(vibex_core::ResolvedAgentProgramOrigin::Unavailable { reason }) =
        agent.resolved_origin.as_ref()
    {
        locale::text(
            "{agent} cannot start yet ({reason}). Click Install Runtime below to install the Vibex-managed runtime.",
            "{agent} 暂无法启动（{reason}）。请点击下方「安装运行时」安装 Vibex 托管版本。",
            "{agent} 暫無法啟動（{reason}）。請點擊下方「安裝執行階段」安裝 Vibex 託管版本。",
        )
        .replace("{agent}", &agent.label)
        .replace("{reason}", reason)
    } else {
        locale::text(
            "{agent} needs its Vibex-managed runtime installed before starting an ACP session. Click Install Runtime below.",
            "{agent} 需要先安装 Vibex 托管运行时才能启动会话。请点击下方「安装运行时」。",
            "{agent} 需要先安裝 Vibex 託管執行階段才能啟動工作階段。請點擊下方「安裝執行階段」。",
        )
        .replace("{agent}", &agent.label)
    }
}

/// Resolves a composer trigger through the authority.
///
/// The Agent catalogue, the workspace file tree and the workspace Skills all
/// live with whichever runtime owns the workspace, so the composite is one
/// backend read instead of three local ones.
/// Resolves one composer trigger into the popup's two lists.
///
/// The command entries and the quick phrases come back together, so the popup
/// can switch tabs without asking the authority again — which matters most when
/// this client is remote and every request is a network round trip.
pub(in crate::app) async fn discover_desktop_composer_commands(
    backend: BackendFacade,
    request: AgentCommandDiscoverRequest,
) -> vibex_core::VibexResult<vibex_core::AgentCommandDiscovery> {
    backend
        .agent()
        .discover_agent_commands(request)
        .await
        .map_err(|error| {
            vibex_core::VibexError::new(
                vibex_core::ErrorCategory::Storage,
                error.code,
                error.message,
            )
        })
}

pub(in crate::app) fn floor_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

pub(in crate::app) fn composer_trigger_for_selection(
    text: &str,
    selection: Range<usize>,
) -> Option<ComposerTrigger> {
    if selection.start != selection.end {
        return None;
    }
    let caret_byte = floor_char_boundary(text, selection.end);
    let caret_character = text[..caret_byte].chars().count();
    composer_trigger_at(text, caret_character)
}

pub(in crate::app) fn character_offset_to_byte(text: &str, offset: usize) -> usize {
    text.char_indices()
        .nth(offset)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

/// The token id prefix a file mention carries, so a click can find the path
/// again without holding on to the entry that produced it.
///
/// The rest of the id is the workspace-relative path the mention names.
pub(in crate::app) const COMPOSER_FILE_TOKEN_PREFIX: &str = "reference:file:";

/// The atomic token an accepted suggestion inserts, or `None` when the entry
/// inserts prose instead of a reference.
///
/// A picked `/command`, `@file` or `$skill` is a reference the Agent resolves,
/// so it goes in as one editing unit: the caret steps over it, backspace
/// deletes it whole, and the chip shows the entry's own name while the document
/// keeps the exact text the Agent is sent. A quick phrase inserts a paragraph —
/// prose, not a reference — and stays ordinary text. The entry has to be a
/// single word after its trigger for the same reason: a mention that spans
/// whitespace could not be one unit.
pub(in crate::app) fn composer_token_for_entry(entry: &AgentCommandEntry) -> Option<InlineToken> {
    let text = entry.insertion_text.trim_end();
    let mention = composer_entry_mention(entry);
    let mut characters = text.chars();
    if !matches!(characters.next(), Some('/' | '@' | '$'))
        || (mention.is_none() && characters.any(char::is_whitespace))
    {
        return None;
    }
    // A collaborator or conversation reference carries its typed identity in the
    // token rather than in a side table: the token survives a draft, a copy and
    // a paste, and the send boundary reads the same reference back out.
    let id = match mention {
        Some(mention) => mention.encode(),
        None => entry.id.clone(),
    };
    Some(InlineToken::new(id, text).with_label(entry.label.clone()))
}

/// The typed `@` reference behind one suggestion entry, when it has one.
pub(in crate::app) fn composer_entry_mention(entry: &AgentCommandEntry) -> Option<VibexUseMention> {
    let metadata = |key: &str| {
        entry
            .metadata
            .iter()
            .find(|metadata| metadata.key == key)
            .map(|metadata| metadata.value.as_str())
    };
    if let (Some(agent_id), Some(option)) = (
        metadata(vibex_desktop_runtime::COMPOSER_AGENT_REFERENCE_KEY),
        metadata(vibex_desktop_runtime::COMPOSER_SELECTION_REFERENCE_KEY),
    ) {
        let agent_id = AgentId::parse(agent_id).ok()?;
        let option = vibex_core::VibexUseRef::parse(option)?;
        return Some(VibexUseMention::agent(
            &agent_id,
            &option,
            Some(entry.label.as_str()),
        ));
    }
    if let Some(session) = metadata(vibex_desktop_runtime::COMPOSER_SESSION_REFERENCE_KEY) {
        let reference = vibex_core::VibexUseRef::parse(session)?;
        let session_id = reference.session_id()?;
        return Some(VibexUseMention::session(
            &session_id,
            Some(entry.label.as_str()),
        ));
    }
    None
}

/// The Agent identity behind one inline `@Agent` chip.
///
/// The label is the fast path; a restored mention also carries a
/// `vibex://runtime-option/...` id, which survives a rename of the visible
/// label. A file or session token returns `None` and keeps the stock chip.
/// Whether one token names a collaborator, by its typed id.
pub(in crate::app) fn composer_token_is_collaborator(token: &InlineToken) -> bool {
    VibexUseMention::parse(token.id()).is_some_and(|mention| {
        mention.kind == vibex_core::VibexUseMentionKind::Agent && mention.agent_id.is_some()
    })
}

pub(in crate::app) fn composer_token_agent_identity(
    token: &InlineToken,
    agents: &[(String, String)],
) -> Option<String> {
    let label = token.label().trim_start_matches('@').trim();
    if let Some((_, identity)) = agents.iter().find(|(name, _)| name.trim() == label) {
        return Some(identity.clone());
    }
    let mention = VibexUseMention::parse(token.id())?;
    if !matches!(mention.kind, vibex_core::VibexUseMentionKind::Agent) {
        return None;
    }
    let label = mention
        .label
        .as_deref()
        .unwrap_or(label)
        .trim_start_matches('@')
        .trim();
    agents
        .iter()
        .find(|(name, _)| name.trim() == label)
        .map(|(_, identity)| identity.clone())
}

/// One inline token rendered with its semantic icon and color.
pub(in crate::app) fn render_composer_inline_token(
    context: &InlineTokenContext,
    agents: &[(String, String)],
    bots: &[(String, String, vibex_core::BotAvatar)],
    active: Option<std::ops::Range<usize>>,
    cx: &mut App,
) -> AnyElement {
    inline_tokens::render_styled_composer_token(context, agents, bots, active, cx)
}

/// The workspace path a composer token points at, when it points at a file.
pub(in crate::app) fn composer_token_reference_path(id: &str) -> Option<&str> {
    id.strip_prefix(COMPOSER_FILE_TOKEN_PREFIX)
}

/// Write an accepted suggestion over the range its trigger occupies.
///
/// A reference goes in atomically, and the separator the entry carries lands
/// after it as ordinary text: the token owns the mention alone, so the chip
/// never swallows the space that follows it, while the document still reads
/// exactly as it did before tokens existed. A plain-text insertion replaces the
/// whole range in one edit so the caret and the undo history stay where the
/// typing path leaves them.
pub(in crate::app) fn replace_composer_trigger(
    input: &mut TextareaState,
    entry: &AgentCommandEntry,
    range: Range<usize>,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) {
    if let Some(token) = composer_token_for_entry(entry) {
        let token_text = token.text().clone();
        // Whether this insertion is a collaborator chip, decided before the
        // token is moved into the editor.
        let collaborator = composer_entry_mention(entry).is_some_and(|mention| {
            mention.kind == vibex_core::VibexUseMentionKind::Agent && mention.agent_id.is_some()
        });
        if input
            .replace_range_with_token(range.clone(), token, window, cx)
            .is_ok()
        {
            let separator = &entry.insertion_text[token_text.len()..];
            if !separator.is_empty() {
                input.replace(separator, window, cx);
            }
            if collaborator {
                // Put the caret on the chip's right edge, which is what clicking
                // the chip does: the reader has just chosen this collaborator, so
                // the runtime controls should already be pointed at it. One Enter
                // both picks the collaborator and opens its parameters.
                //
                // `end` — not `end + 1` — is the chip's own edge: the separator
                // stays ordinary text the reader can keep typing after, and
                // moving the caret off the chip exits the mode as usual.
                //
                // The write has to come after the separator insert, which moves
                // the caret to its own end.
                let end = range.start + token_text.len();
                input.set_selected_range(end..end, cx);
            }
            return;
        }
    }
    let value = input.value().to_string();
    let mut replacement = String::with_capacity(value.len() + entry.insertion_text.len());
    replacement.push_str(&value[..range.start]);
    replacement.push_str(&entry.insertion_text);
    replacement.push_str(&value[range.end..]);
    input.replace_all(replacement, window, cx);
    let cursor = range.start + entry.insertion_text.len();
    input.set_selected_range(cursor..cursor, cx);
}

/// Reads the collaborator target out of one suggestion entry.
///
/// The same two metadata keys ride on a plain `@Agent` reference and on the
/// legacy direct-action entry, so a row can offer the delegate half without a
/// second wire row.
pub(in crate::app) fn delegation_target(entry: &AgentCommandEntry) -> Option<(String, String)> {
    let metadata = |key: &str| {
        entry
            .metadata
            .iter()
            .find(|metadata| metadata.key == key)
            .map(|metadata| metadata.value.clone())
    };
    Some((
        metadata(vibex_desktop_runtime::COMPOSER_AGENT_REFERENCE_KEY)?,
        metadata(vibex_desktop_runtime::COMPOSER_SELECTION_REFERENCE_KEY)?,
    ))
}

pub(in crate::app) fn parse_slash_command_invocation(
    text: &str,
) -> Option<(String, Option<String>)> {
    let command_text = text.trim();
    let remainder = command_text.strip_prefix('/')?;
    let command_end = remainder
        .find(char::is_whitespace)
        .unwrap_or(remainder.len());
    let command_name = &remainder[..command_end];
    if command_name.is_empty() || command_name.contains('/') {
        return None;
    }
    let arguments = remainder[command_end..].trim().to_string();
    let arguments = (!arguments.is_empty()).then_some(arguments);
    Some((command_name.to_string(), arguments))
}

/// Whether applying this entry makes the draft an executable slash command.
///
/// Both a `/name` Prompt and a quick phrase carry the `Prompt` source kind, so
/// the source alone cannot tell them apart: a quick phrase is inserted into the
/// draft, while an executable command declares what to run. Without the
/// behavior check, pasting a quick phrase would arm the composer to send the
/// phrase's own text as `/command` on the next Enter.
pub(in crate::app) fn is_executable_command_source(entry: &AgentCommandEntry) -> bool {
    matches!(
        entry.source_kind,
        AgentCommandSourceKind::Provider | AgentCommandSourceKind::Prompt
    ) && entry.execution_behavior != AgentCommandExecutionBehavior::None
}

/// The reusable Prompt behind a quick-phrase entry, if the entry is one.
///
/// A quick phrase is a `Prompt` entry whose selection only inserts text; the
/// Prompt id is what its usage counter is keyed by.
pub(in crate::app) fn quick_phrase_prompt_id(entry: &AgentCommandEntry) -> Option<PromptId> {
    (entry.source_kind == AgentCommandSourceKind::Prompt
        && entry.execution_behavior == AgentCommandExecutionBehavior::None)
        .then(|| entry.prompt_id.clone())
        .flatten()
}

pub(in crate::app) fn command_entry_matches_draft(
    text: &str,
    entry: Option<&AgentCommandEntry>,
) -> bool {
    let Some(entry) = entry else {
        return false;
    };
    if !is_executable_command_source(entry) || entry.trigger != AgentCommandTrigger::Slash {
        return false;
    }
    let Some((command_name, _)) = parse_slash_command_invocation(text) else {
        return false;
    };
    entry
        .command_name
        .as_deref()
        .is_none_or(|entry_name| entry_name == command_name)
}

/// The command a draft executes on send, or `None` when the draft is prose.
///
/// Only a command the reader picked from the Composer menu executes. Typing
/// `/name` by hand is not enough: text that merely begins with a slash — a
/// pasted shell line, a sentence about `/status` — must reach the Agent as the
/// message the person wrote instead of being sent to the provider as a slash
/// command it never advertised. `entry` is set by the menu's own selection and
/// cleared whenever the draft stops matching it, so the reader's intent is the
/// key, not the leading character.
pub(in crate::app) fn resolve_composer_command_invocation(
    text: &str,
    entry: Option<&AgentCommandEntry>,
) -> Option<ComposerCommandInvocation> {
    let entry = entry?;
    let (command_name, arguments) = parse_slash_command_invocation(text)?;
    if !command_entry_matches_draft(text, Some(entry)) {
        return None;
    }
    Some(ComposerCommandInvocation {
        command_id: Some(entry.id.clone()),
        trigger: entry.trigger,
        source_kind: entry.source_kind,
        command_text: text.trim().to_string(),
        command_name: Some(command_name),
        arguments,
        prompt_id: entry.prompt_id.clone(),
    })
}

pub(in crate::app) fn command_source_icon(source_kind: AgentCommandSourceKind) -> IconName {
    match source_kind {
        AgentCommandSourceKind::Provider => IconName::SquareTerminal,
        AgentCommandSourceKind::Prompt => IconName::BookOpen,
        AgentCommandSourceKind::Skill => IconName::Bot,
        AgentCommandSourceKind::Reference => IconName::File,
        AgentCommandSourceKind::ClientBuiltin => IconName::Settings2,
    }
}

pub(in crate::app) fn command_source_label(source_kind: AgentCommandSourceKind) -> &'static str {
    match source_kind {
        AgentCommandSourceKind::Provider => "Provider",
        AgentCommandSourceKind::Prompt => "Prompt",
        AgentCommandSourceKind::Skill => "Skill",
        AgentCommandSourceKind::Reference => "Reference",
        AgentCommandSourceKind::ClientBuiltin => "Built-in",
    }
}

pub(in crate::app) fn attachment_mime_type(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .and_then(|extension| match extension.to_ascii_lowercase().as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            "svg" => Some("image/svg+xml"),
            "bmp" => Some("image/bmp"),
            "tif" | "tiff" => Some("image/tiff"),
            "ico" => Some("image/ico"),
            "pbm" | "pgm" | "ppm" | "pnm" => Some("image/x-portable-anymap"),
            _ => None,
        })
        .map(str::to_string)
}

pub(in crate::app) fn inline_composer_attachment_marker(serial: u64) -> String {
    format!(
        "{COMPOSER_INLINE_ATTACHMENT_PREFIX}{serial}{COMPOSER_INLINE_ATTACHMENT_MARKER_RESERVE}{COMPOSER_INLINE_ATTACHMENT_SUFFIX}"
    )
}

pub(in crate::app) fn inline_composer_attachment_insertion(marker: &str) -> String {
    format!(" {marker} ")
}

pub(in crate::app) fn inline_composer_attachment_padded_range(
    text: &str,
    range: Range<usize>,
) -> Range<usize> {
    let bytes = text.as_bytes();
    let start = range
        .start
        .checked_sub(1)
        .filter(|start| bytes.get(*start) == Some(&b' '))
        .unwrap_or(range.start);
    let end = if bytes.get(range.end) == Some(&b' ') {
        range.end + 1
    } else {
        range.end
    };
    start..end
}

pub(in crate::app) fn composer_buffer_row_for_offset(text: &str, offset: usize) -> usize {
    text.as_bytes()[..offset.min(text.len())]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
}

/// Whether a marker's laid-out box still has any pixel inside the input viewport.
///
/// The overlay paints over the marker text, so the two must appear together:
/// whenever the textarea has a row partially in view, the chip has to be
/// painted over it. Requiring the whole box to fit inside the viewport made a
/// row clipped by the top or bottom edge drop its chip while its marker text was
/// still painted, which showed the raw `attachment_…_vbx` marker instead. Any
/// overlap means some of the text is on screen, so it is exactly the condition
/// under which the chip must be drawn too.
pub(in crate::app) fn composer_attachment_bounds_are_visible(
    bounds: Bounds<Pixels>,
    input_bounds: Bounds<Pixels>,
) -> bool {
    bounds.intersects(&input_bounds)
}

/// The `@` references one composer document carries, in reading order.
///
/// The token id is the typed mention itself, so a mention restored from a draft
/// (or pasted in from another window) still names the same collaborator and the
/// same configuration. Duplicates collapse: typing `@Codex` twice asks once.
pub(in crate::app) fn composer_mentions(tokens: &[InlineTokenSpan]) -> Vec<VibexUseMention> {
    let mut mentions: Vec<VibexUseMention> = Vec::new();
    for span in tokens {
        let Some(mention) = VibexUseMention::parse(span.token().id().as_ref()) else {
            continue;
        };
        if mentions.iter().any(|existing| {
            existing.reference == mention.reference
                && existing.kind == mention.kind
                && existing.agent_id == mention.agent_id
        }) {
            continue;
        }
        // A last label wins: the token carries the name the user saw, and a
        // draft that was saved before the Agent was renamed should read with
        // the current name.
        let mut mention = mention;
        mention.label = Some(span.token().label().to_string());
        mentions.push(mention);
        if mentions.len() >= VIBEX_USE_MAX_MENTIONS {
            break;
        }
    }
    mentions
}

/// Which `@Agent` chip the runtime controls are editing, if any.
///
/// The composer's runtime cascade normally edits the session it belongs to. A
/// draft that addresses a collaborator can instead tune *that* collaborator, and
/// the controls are the same ones — the cascade only needs a selection, not a
/// session. Rather than adding a mode the reader has to enter and leave, the
/// subject is derived from what the draft already shows:
///
/// 1. the chip the caret sits in or immediately after,
/// 2. else the only chip the draft carries,
/// 3. else nothing, and the controls belong to the session.
///
/// A mode would have to answer "which chip?" the moment a draft names two, and
/// would need an exit gesture for every way focus can leave a text field. This
/// answers both by construction: delete the chip, or move the caret away, and
/// the controls are the session's again.
pub(in crate::app) fn delegation_edit_subject(
    tokens: &[InlineTokenSpan],
    cursor: usize,
) -> Option<VibexUseMention> {
    let agent_mentions = || {
        tokens.iter().filter_map(|span| {
            let mention = VibexUseMention::parse(span.token().id().as_ref())?;
            (mention.kind == vibex_core::VibexUseMentionKind::Agent
                && mention.agent_id.is_some()
                && mention.reference.kind == vibex_core::VibexUseResourceKind::RuntimeOption)
                .then_some((span.range(), mention))
        })
    };
    // The caret decides, and nothing else. An earlier version also claimed the
    // only chip in the draft, which made the mode inescapable exactly where it
    // matters most: with one chip there was no caret position that returned the
    // controls to the session, so the reader could not get back to their own
    // runtime without deleting the chip.
    //
    // The chip owns its own characters and nothing past them. A token covers
    // `start..end`, so `end` is the caret that sits immediately after its last
    // character and still reads as "on the chip". One byte further is the
    // separator an insertion appends — that position belongs to the sentence,
    // not to the chip, and the reader who pressed Right past it has left.
    //
    // This used to accept `end + 1` as well, which kept the controls pointed at
    // the chip after the caret had visibly moved off it: the reader had to walk
    // two characters away before the composer was theirs again.
    agent_mentions()
        .find(|(range, _)| cursor >= range.start && cursor <= range.end)
        .map(|(_, mention)| mention)
}

/// Whether one chip should paint its selected state for `cursor`.
///
/// The chip's highlight and the runtime controls have to agree, or the reader
/// sees a chip that is not lit while the controls below it edit that chip. The
/// input's own highlight is a range overlap (`start < caret && caret < end`),
/// which leaves both edges dark — and `start` is exactly where a caret rests
/// after the chip when the reader walks left into it, so the chip that *is*
/// being edited looked inert.
///
/// `delegation_edit_subject` is the authority here: whatever it returns is what
/// the controls edit, so it is also what the chip must show as selected.
pub(in crate::app) fn delegation_chip_is_active(
    range: &std::ops::Range<usize>,
    cursor: usize,
) -> bool {
    cursor >= range.start && cursor <= range.end
}

/// The catalogue entry an `@Agent` chip's reference names.
///
/// The chip carries a runtime option reference, which is a fingerprint of a
/// complete selection. A tuned chip names a depth or a mode the catalogue does
/// not publish as its own entry, so the lookup also accepts an entry whose
/// selection carries the same Agent, source and model.
pub(in crate::app) fn delegation_chip_option<'a>(
    catalog: &'a SessionRuntimeOptionCatalog,
    mention: &VibexUseMention,
) -> Option<&'a SessionRuntimeOption> {
    let reference = mention.reference.as_uri();
    if let Some(exact) = catalog
        .options
        .iter()
        .find(|option| runtime_option_ref(option) == reference)
    {
        return Some(exact);
    }
    // A tuned chip names a selection the catalogue never publishes, so the
    // entry it came from is found by replaying the tuning: apply it to each
    // candidate and compare fingerprints. That recovers the exact entry instead
    // of guessing the Agent's first one.
    //
    // A chip can also carry a tuned reference with no tuning beside it: a draft
    // written before the tuning was stored, a token pasted from another window,
    // or a mention rebuilt from the message it produced. Those still have to
    // resolve — falling through to the Agent's entry is far better than the
    // empty controls a `None` here would produce.
    let agent_id = mention.agent_id.as_ref()?;
    let candidates = catalog
        .options
        .iter()
        .filter(|option| &option.selection.agent_id == agent_id);
    for option in candidates {
        let mut candidate = option.selection.clone();
        if let Some(tuning) = mention.tuning.as_ref() {
            candidate.reasoning_effort = tuning.reasoning_effort.clone();
            candidate.mode_id = tuning.mode_id.clone();
            candidate.config_values = tuning.config_values.clone();
        }
        if vibex_core::VibexUseRef::runtime_option(&vibex_desktop_runtime::selection_fingerprint(
            &candidate,
        ))
        .as_uri()
            == reference
        {
            return Some(option);
        }
    }
    // The reference names a configuration this catalogue no longer publishes —
    // the model was removed, or the depth it named is gone. The Agent's own
    // entry is still a truthful answer to "which collaborator is this", and the
    // controls stay usable instead of going blank.
    catalog
        .options
        .iter()
        .find(|option| &option.selection.agent_id == agent_id)
}

/// The exact selection one `@Agent` chip names.
///
/// The chip's reference fingerprints a complete selection, so a tuned chip
/// matches no catalogue entry as-is. Its tuning is carried beside the reference
/// precisely so the controls can show what the reader chose instead of falling
/// back to the Agent's first entry — which would silently report a provider and
/// model they never picked.
pub(in crate::app) fn delegation_chip_selection(
    catalog: &SessionRuntimeOptionCatalog,
    mention: &VibexUseMention,
) -> Option<SessionRuntimeSelection> {
    let mut selection = delegation_chip_option(catalog, mention)?.selection.clone();
    if let Some(tuning) = mention.tuning.as_ref() {
        selection.reasoning_effort = tuning.reasoning_effort.clone();
        selection.mode_id = tuning.mode_id.clone();
        selection.config_values = tuning.config_values.clone();
    }
    Some(selection)
}

/// Rebuilds editing tokens only from references the user already selected.
/// Labels are matched to the saved text; pasted or typed names alone never
/// become typed references or acquire session access.
pub(in crate::app) fn composer_content_with_mentions(
    text: &str,
    mentions: &[VibexUseMention],
) -> InputContent {
    let mut content = InputContent::new(text.to_string());
    let mut occupied: Vec<Range<usize>> = Vec::new();
    for mention in mentions.iter().take(VIBEX_USE_MAX_MENTIONS) {
        let Some(label) = mention.label.as_deref().filter(|label| !label.is_empty()) else {
            continue;
        };
        let label = if label.starts_with('@') {
            label.to_string()
        } else {
            format!("@{label}")
        };
        let Some((start, _)) = text.match_indices(&label).find(|(start, _)| {
            let end = *start + label.len();
            occupied
                .iter()
                .all(|range| end <= range.start || *start >= range.end)
                && (*start == 0
                    || text[..*start]
                        .chars()
                        .next_back()
                        .is_some_and(|ch| !ch.is_alphanumeric() && !matches!(ch, '_' | '@')))
                && (end == text.len()
                    || text[end..]
                        .chars()
                        .next()
                        .is_some_and(|ch| !ch.is_alphanumeric() && ch != '_'))
        }) else {
            continue;
        };
        let range = start..start + label.len();
        if let Ok(next) = content.clone().with_token(
            range.clone(),
            InlineToken::new(mention.encode(), label.clone()).with_label(label),
        ) {
            content = next;
            occupied.push(range);
        }
    }
    content
}

pub(in crate::app) fn insert_composer_content(
    input: &mut TextareaState,
    content: InputContent,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) {
    input.replace(content.text().clone(), window, cx);
    let end = input.selected_range().end;
    let start = end.saturating_sub(content.text().len());
    for span in content.tokens() {
        let range = span.range();
        let _ = input.replace_range_with_token(
            start + range.start..start + range.end,
            span.token().clone(),
            window,
            cx,
        );
    }
    input.set_selected_range(end..end, cx);
}

pub(in crate::app) fn composer_submission_payload(
    raw_text: &str,
    inline_attachments: &[InlineComposerAttachment],
) -> (String, Vec<MessageAttachment>) {
    let mut positioned = inline_attachments
        .iter()
        .filter_map(|item| {
            item.range_in(raw_text).map(|range| {
                (
                    inline_composer_attachment_padded_range(raw_text, range),
                    item,
                )
            })
        })
        .collect::<Vec<_>>();
    positioned.sort_by_key(|(range, _)| range.start);

    let mut text = String::with_capacity(raw_text.len());
    let mut attachments = Vec::with_capacity(positioned.len());
    let mut cursor = 0;
    for (range, item) in positioned {
        if range.start < cursor {
            continue;
        }
        text.push_str(&raw_text[cursor..range.start]);
        let inline_text_offset = u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX);
        attachments.push(MessageAttachment {
            label: item.attachment.label.clone(),
            mime_type: item.attachment.mime_type.clone(),
            uri: item.attachment.path.as_ref().map(|path| {
                if path.starts_with(vibex_core::UI_SURFACE_QUOTE_URI_PREFIX) {
                    path.clone()
                } else {
                    format!("file://{path}")
                }
            }),
            inline_text_offset: Some(inline_text_offset),
        });
        let previous = text.chars().next_back();
        let next = raw_text[range.end..].chars().next();
        if previous.is_some_and(|character| !character.is_whitespace())
            && next.is_some_and(|character| !character.is_whitespace())
        {
            text.push(' ');
        }
        cursor = range.end;
    }
    text.push_str(&raw_text[cursor..]);
    (text, attachments)
}

pub(in crate::app) fn utf16_offset_to_byte_index(text: &str, offset: usize) -> usize {
    if offset == 0 {
        return 0;
    }
    let mut utf16_cursor = 0;
    for (byte_index, character) in text.char_indices() {
        let next_utf16_cursor = utf16_cursor + character.len_utf16();
        if offset < next_utf16_cursor {
            return byte_index;
        }
        if offset == next_utf16_cursor {
            return byte_index + character.len_utf8();
        }
        utf16_cursor = next_utf16_cursor;
    }
    text.len()
}

pub(in crate::app) fn user_message_inline_segment_refs<'t, 'a>(
    text: &'t str,
    attachments: &'a [MessageAttachment],
) -> Vec<UserMessageInlineSegmentRef<'t, 'a>> {
    let mut positioned = attachments
        .iter()
        .enumerate()
        .filter_map(|(index, attachment)| {
            attachment
                .inline_text_offset
                .map(|offset| (offset as usize, index, attachment))
        })
        .collect::<Vec<_>>();
    positioned.sort_by_key(|(offset, index, _)| (*offset, *index));
    let mut positioned_flags = vec![false; attachments.len()];
    for (_, index, _) in &positioned {
        positioned_flags[*index] = true;
    }
    let mut segments = Vec::with_capacity(attachments.len() * 2 + 1);
    let mut cursor = 0;

    for (offset, index, attachment) in positioned {
        let attachment_byte = utf16_offset_to_byte_index(text, offset).max(cursor);
        if attachment_byte > cursor {
            segments.push(UserMessageInlineSegmentRef::Text(
                &text[cursor..attachment_byte],
            ));
        }
        segments.push(UserMessageInlineSegmentRef::Attachment { index, attachment });
        cursor = attachment_byte;
        if text[cursor..].starts_with(' ') {
            cursor += 1;
        }
    }

    if cursor < text.len() {
        segments.push(UserMessageInlineSegmentRef::Text(&text[cursor..]));
    }
    for (index, attachment) in attachments.iter().enumerate() {
        if !positioned_flags[index] {
            segments.push(UserMessageInlineSegmentRef::Attachment { index, attachment });
        }
    }
    if segments.is_empty() {
        segments.push(UserMessageInlineSegmentRef::Text(""));
    }
    segments
}

pub(in crate::app) fn user_message_inline_segments(
    text: &str,
    attachments: &[MessageAttachment],
) -> Vec<UserMessageInlineSegment> {
    user_message_inline_segment_refs(text, attachments)
        .into_iter()
        .map(|segment| match segment {
            UserMessageInlineSegmentRef::Text(value) => {
                UserMessageInlineSegment::Text(value.to_string())
            }
            UserMessageInlineSegmentRef::Attachment { attachment, .. } => {
                UserMessageInlineSegment::Attachment(attachment.clone())
            }
        })
        .collect()
}

pub(in crate::app) fn message_attachment_is_image(attachment: &MessageAttachment) -> bool {
    if attachment.mime_type.as_deref().is_some_and(|mime| {
        mime.trim()
            .as_bytes()
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"image/"))
    }) {
        return true;
    }
    let Some(uri) = attachment.uri.as_deref() else {
        return false;
    };
    if vibex_core::is_data_image_uri(uri) {
        return true;
    }
    if vibex_core::is_data_uri(uri) {
        return false;
    }
    attachment_local_path(uri)
        .is_some_and(|path| attachment_preview_image_format(Path::new(&path), None).is_some())
}

pub(in crate::app) fn user_message_clipboard_plain_text(
    text: &str,
    attachments: &[MessageAttachment],
) -> String {
    let mut output = String::with_capacity(text.len() + attachments.len() * "image".len());
    let mut image_needs_trailing_space = false;
    for segment in user_message_inline_segments(text, attachments) {
        match segment {
            UserMessageInlineSegment::Text(value) => {
                if image_needs_trailing_space
                    && value
                        .chars()
                        .next()
                        .is_some_and(|character| !character.is_whitespace())
                {
                    output.push(' ');
                }
                output.push_str(&value);
                image_needs_trailing_space = false;
            }
            UserMessageInlineSegment::Attachment(_) => {
                if output
                    .chars()
                    .next_back()
                    .is_some_and(|character| !character.is_whitespace())
                {
                    output.push(' ');
                }
                output.push_str("image");
                image_needs_trailing_space = true;
            }
        }
    }
    output
}

#[cfg(test)]
pub(in crate::app) fn user_message_clipboard_item(
    text: &str,
    attachments: &[MessageAttachment],
) -> ClipboardItem {
    user_message_clipboard_item_with_mentions(text, attachments, &[])
}

pub(in crate::app) fn user_message_clipboard_item_with_mentions(
    text: &str,
    attachments: &[MessageAttachment],
    mentions: &[VibexUseMention],
) -> ClipboardItem {
    let image_attachments = attachments
        .iter()
        .filter(|attachment| message_attachment_is_image(attachment))
        .take(VIBEX_MESSAGE_CLIPBOARD_MAX_ATTACHMENTS)
        .cloned()
        .collect::<Vec<_>>();
    if image_attachments.is_empty() && mentions.is_empty() {
        return ClipboardItem::new_string(text.to_string());
    }
    let plain_text = user_message_clipboard_plain_text(text, &image_attachments);
    ClipboardItem::new_string_with_json_metadata(
        plain_text,
        VibexMessageClipboard::new(text.to_string(), image_attachments).with_mentions(mentions),
    )
}

pub(in crate::app) fn inline_composer_clipboard_item(
    raw_text: &str,
    inline_attachments: &[InlineComposerAttachment],
    selection: Range<usize>,
) -> Option<ClipboardItem> {
    let selected_text = raw_text.get(selection.clone())?;
    let selected_attachments = inline_attachments
        .iter()
        .filter_map(|attachment| {
            let range = attachment.range_in(raw_text)?;
            (range.start >= selection.start && range.end <= selection.end).then_some(attachment)
        })
        .cloned()
        .collect::<Vec<_>>();
    if selected_attachments.is_empty()
        || selected_attachments.len() > VIBEX_MESSAGE_CLIPBOARD_MAX_ATTACHMENTS
        || selected_attachments.iter().any(|attachment| {
            !attachment.attachment.is_image() || attachment.attachment.path.is_none()
        })
    {
        return None;
    }

    let (text, attachments) = composer_submission_payload(selected_text, &selected_attachments);
    (!attachments.is_empty()).then(|| {
        let plain_text = user_message_clipboard_plain_text(&text, &attachments);
        ClipboardItem::new_string_with_json_metadata(
            plain_text,
            VibexMessageClipboard::new(text, attachments),
        )
    })
}

pub(in crate::app) fn composer_queue_edit_insertion(
    text: &str,
    attachments: &[MessageAttachment],
    mut serial: u64,
) -> (String, Vec<InlineComposerAttachment>, u64) {
    let segments = user_message_inline_segments(text, attachments);
    let mut insertion = String::with_capacity(text.len());
    let mut inline_attachments = Vec::with_capacity(attachments.len());
    for segment in segments {
        match segment {
            UserMessageInlineSegment::Text(value) => insertion.push_str(&value),
            UserMessageInlineSegment::Attachment(attachment) => {
                serial = serial.saturating_add(1);
                let marker = inline_composer_attachment_marker(serial);
                let mut composer_attachment =
                    composer_attachment_from_message(&attachment, format!("attachment:{serial}"));
                composer_attachment.id = format!("attachment:{serial}");
                insertion.push_str(&inline_composer_attachment_insertion(&marker));
                inline_attachments.push(InlineComposerAttachment {
                    attachment: composer_attachment,
                    marker,
                });
            }
        }
    }
    (insertion, inline_attachments, serial)
}

#[cfg(test)]
pub(in crate::app) fn vibex_message_composer_insertion(
    text: &str,
    attachments: &[MessageAttachment],
    serial: u64,
) -> Option<(String, Vec<InlineComposerAttachment>, u64)> {
    vibex_message_composer_insertion_in(text, attachments, serial, None)
}

pub(in crate::app) fn vibex_message_composer_insertion_in(
    text: &str,
    attachments: &[MessageAttachment],
    mut serial: u64,
    clipboard_bucket: Option<&Path>,
) -> Option<(String, Vec<InlineComposerAttachment>, u64)> {
    if attachments.len() > VIBEX_MESSAGE_CLIPBOARD_MAX_ATTACHMENTS {
        return None;
    }
    let mut insertion = String::with_capacity(text.len());
    let mut inline_attachments = Vec::with_capacity(attachments.len());
    for segment in user_message_inline_segments(text, attachments) {
        match segment {
            UserMessageInlineSegment::Text(value) => insertion.push_str(&value),
            UserMessageInlineSegment::Attachment(attachment) => {
                let mut composer_attachment =
                    composer_attachment_from_message(&attachment, String::new());
                if composer_attachment.path.is_none()
                    && let Some(path) = message_attachment_image_file(&attachment, clipboard_bucket)
                {
                    composer_attachment.path = Some(path.to_string_lossy().into_owned());
                }
                if !composer_attachment.is_image() || composer_attachment.path.is_none() {
                    return None;
                }
                serial = serial.saturating_add(1);
                let marker = inline_composer_attachment_marker(serial);
                composer_attachment.id = format!("attachment:{serial}");
                insertion.push_str(&inline_composer_attachment_insertion(&marker));
                inline_attachments.push(InlineComposerAttachment {
                    attachment: composer_attachment,
                    marker,
                });
            }
        }
    }
    Some((insertion, inline_attachments, serial))
}

pub(in crate::app) fn strip_leading_slash_before_windows_drive(path: String) -> String {
    if is_windows_drive_path(&path)
        && let Some(stripped) = path.strip_prefix('/')
    {
        return stripped.to_string();
    }
    path
}

pub(in crate::app) fn attachment_local_path(uri: &str) -> Option<String> {
    let uri = uri.trim();
    if uri.is_empty() {
        return None;
    }
    // Check the scheme prefix before calling `url::Url::parse`: remote image
    // attachments can carry multi-megabyte `data:image/...;base64,...` URIs,
    // which are valid URLs and would otherwise be scanned and copied in full
    // only to fail the `url.scheme() == "file"` check.
    let is_file_scheme = uri
        .as_bytes()
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"file:"));
    if is_file_scheme {
        if let Ok(url) = url::Url::parse(uri)
            && url.scheme() == "file"
        {
            return file_url_to_path(&url).map(|path| {
                strip_leading_slash_before_windows_drive(path.to_string_lossy().into_owned())
            });
        }
        if let Some(rest) = uri
            .strip_prefix("file://localhost/")
            .or_else(|| uri.strip_prefix("file://"))
        {
            let decoded = percent_encoding::percent_decode_str(rest)
                .decode_utf8_lossy()
                .into_owned();
            if decoded.is_empty() {
                return None;
            }
            let normalized = if is_windows_drive_path(&decoded) {
                strip_leading_slash_before_windows_drive(decoded)
            } else if decoded.starts_with('/') {
                decoded
            } else {
                format!("/{decoded}")
            };
            return Some(normalized);
        }
        return None;
    }
    (std::path::Path::new(uri).is_absolute() || uri.starts_with('/') || is_windows_drive_path(uri))
        .then(|| uri.to_string())
}

pub(in crate::app) fn composer_attachment_from_message(
    attachment: &MessageAttachment,
    id: String,
) -> ComposerAttachment {
    ComposerAttachment {
        id,
        label: attachment.label.clone(),
        path: attachment.uri.as_deref().and_then(attachment_local_path),
        mime_type: attachment.mime_type.clone(),
    }
}

/// The file a message's picture can be read from.
///
/// A URI the client that wrote the message could read is already a path. One
/// that carries its own bytes (`data:image/…;base64,…`) has none, so those
/// bytes are written into `clipboard_bucket` — the same home directory a
/// locally pasted picture uses — and the path they landed on is the answer.
/// `None` when the URI names no picture this client can read.
pub(in crate::app) fn message_attachment_image_file(
    attachment: &MessageAttachment,
    clipboard_bucket: Option<&Path>,
) -> Option<PathBuf> {
    let uri = attachment.uri.as_deref()?;
    if let Some(path) = attachment_local_path(uri) {
        return Some(PathBuf::from(path));
    }
    let (format, bytes) = decode_data_image(uri)?;
    persist_clipboard_image(clipboard_bucket?, &Image::from_bytes(format, bytes)).ok()
}

/// Whether a timeline item is a remote summary user message whose inline image
/// bytes were replaced with a `vibex-inline-attachment://` marker and should be
/// hydrated via `fetch_timeline_item`.
pub(in crate::app) fn timeline_item_needs_inline_attachment_detail(
    item: &vibex_core::TimelineItem,
) -> bool {
    if item.has_complete_payload() {
        return false;
    }
    let vibex_core::TimelinePayload::UserMessage(message) = &item.payload else {
        return false;
    };
    message.attachments.iter().any(|attachment| {
        attachment
            .uri
            .as_deref()
            .is_some_and(|uri| vibex_core::inline_attachment_index(uri).is_some())
    })
}

/// Whether `item` is a `UserMessage` carrying at least one inline
/// `data:image/...` attachment URI.
pub(in crate::app) fn timeline_item_has_data_image_attachment(
    item: &vibex_core::TimelineItem,
) -> bool {
    let vibex_core::TimelinePayload::UserMessage(message) = &item.payload else {
        return false;
    };
    message.attachments.iter().any(|attachment| {
        attachment
            .uri
            .as_deref()
            .is_some_and(vibex_core::is_data_image_uri)
    })
}

/// Whether any timeline item in `items` is a `UserMessage` carrying at least
/// one inline `data:image/...` attachment URI.
pub(in crate::app) fn timeline_items_have_data_image_attachment(
    items: &[vibex_core::TimelineItem],
) -> bool {
    items.iter().any(timeline_item_has_data_image_attachment)
}

/// Materializes inline `data:image/...;base64,...` attachments on a
/// `UserMessage` item into the content-addressed `clipboard-attachments`
/// directory and rewrites their URIs to local `file://` URLs.
///
/// Running this off the UI thread keeps multi-megabyte base64 strings out of
/// resident timeline state so local, remote, older, group, and live loads all
/// share one content-addressed disk cache. When no cache directory is available
/// (or decoding/writing fails), the original `data:` URI is left intact.
pub(in crate::app) fn materialize_timeline_item_images(
    item: &mut vibex_core::TimelineItem,
    clipboard_bucket: Option<&Path>,
) {
    let Some(bucket) = clipboard_bucket else {
        return;
    };
    let vibex_core::TimelinePayload::UserMessage(message) = &mut item.payload else {
        return;
    };
    for attachment in &mut message.attachments {
        if !attachment
            .uri
            .as_deref()
            .is_some_and(vibex_core::is_data_image_uri)
        {
            continue;
        }
        if let Some(path) = message_attachment_image_file(attachment, Some(bucket)) {
            let file_uri = url::Url::from_file_path(&path)
                .map(|url| url.to_string())
                .unwrap_or_else(|_| format!("file://{}", path.to_string_lossy()));
            attachment.uri = Some(file_uri);
        }
    }
}

/// Materializes inline `data:image/...` attachments across a batch of timeline
/// items off the UI thread.
pub(in crate::app) fn materialize_timeline_items_images(
    items: &mut [vibex_core::TimelineItem],
    clipboard_bucket: Option<&Path>,
) {
    let Some(bucket) = clipboard_bucket else {
        return;
    };
    for item in items {
        if timeline_item_has_data_image_attachment(item) {
            materialize_timeline_item_images(item, Some(bucket));
        }
    }
}

/// Materializes inline `data:image/...;base64,...` attachments on a hydrated
/// remote `UserMessage` item into the content-addressed `clipboard-attachments`
/// directory and rewrites their URIs to local `file://` URLs.
pub(in crate::app) fn materialize_remote_timeline_item_images(
    item: &mut vibex_core::TimelineItem,
    clipboard_bucket: Option<&Path>,
) {
    materialize_timeline_item_images(item, clipboard_bucket);
}

/// Write picture bytes into the clipboard attachment bucket and answer the
/// path they now have.
///
/// Named by content, so the same screenshot pasted twice — or pasted on two
/// clients — writes one file, and bounded, because these bytes arrived over a
/// wire and a message cannot be allowed to fill the disk.
pub(in crate::app) fn persist_clipboard_image(
    root: &Path,
    image: &Image,
) -> std::io::Result<PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};

    const MAX_CLIPBOARD_IMAGE_BYTES: usize = 32 * 1024 * 1024;
    static TEMP_NONCE: AtomicU64 = AtomicU64::new(0);

    if image.bytes().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "clipboard image is empty",
        ));
    }
    if image.bytes().len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "clipboard image exceeds 32 MiB",
        ));
    }
    std::fs::create_dir_all(root)?;
    let digest = Sha256::digest(image.bytes());
    let digest = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let destination = root.join(format!(
        "clipboard-image-{digest}.{}",
        image.format().extension()
    ));
    if !destination.exists() {
        let nonce = TEMP_NONCE.fetch_add(1, Ordering::Relaxed);
        let temporary = root.join(format!(
            ".clipboard-image-{digest}-{}-{nonce}.tmp",
            std::process::id()
        ));
        if let Err(error) = std::fs::write(&temporary, image.bytes()) {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
        if let Err(error) = std::fs::rename(&temporary, &destination) {
            let _ = std::fs::remove_file(&temporary);
            if !destination.is_file() {
                return Err(error);
            }
        }
    }
    Ok(destination)
}

pub(in crate::app) fn safe_attachment_file_name(label: &str, source: &str) -> String {
    let mut name = label
        .trim()
        .chars()
        .map(|character| {
            if matches!(
                character,
                '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
            ) {
                '-'
            } else {
                character
            }
        })
        .collect::<String>();
    if name.is_empty() {
        name = "image".into();
    }
    if std::path::Path::new(&name).extension().is_none()
        && let Some(extension) = std::path::Path::new(source)
            .extension()
            .and_then(|extension| extension.to_str())
    {
        name.push('.');
        name.push_str(extension);
    }
    name
}

pub(in crate::app) fn edited_attachment_file_name(label: &str) -> String {
    let label = label.trim();
    let stem = Path::new(label)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("image");
    format!("{stem}.png")
}

pub(in crate::app) fn attachment_preview_image_format(
    path: &std::path::Path,
    mime_type: Option<&str>,
) -> Option<ImageFormat> {
    mime_type.and_then(ImageFormat::from_mime_type).or_else(|| {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        match extension.as_str() {
            "png" => Some(ImageFormat::Png),
            "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
            "gif" => Some(ImageFormat::Gif),
            "webp" => Some(ImageFormat::Webp),
            "svg" => Some(ImageFormat::Svg),
            "bmp" => Some(ImageFormat::Bmp),
            "tif" | "tiff" => Some(ImageFormat::Tiff),
            "ico" => Some(ImageFormat::Ico),
            "pbm" | "pgm" | "ppm" | "pnm" => Some(ImageFormat::Pnm),
            _ => None,
        }
    })
}

pub(in crate::app) fn encode_editor_image(image: &image::RgbaImage) -> image::ImageResult<Vec<u8>> {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image.clone()).write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

pub(in crate::app) fn decode_attachment_editor_image(
    path: &Path,
) -> image::ImageResult<image::RgbaImage> {
    let mut decoder = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = image::DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image.to_rgba8())
}

pub(in crate::app) fn fitted_attachment_preview_size(
    intrinsic_size: Option<(u32, u32)>,
    max_width: f32,
    max_height: f32,
) -> (f32, f32) {
    let Some((width, height)) = intrinsic_size.filter(|(width, height)| *width > 0 && *height > 0)
    else {
        return (max_width, max_height);
    };
    let width = width as f32;
    let height = height as f32;
    let scale = (max_width / width).min(max_height / height).min(1.0);
    (width * scale, height * scale)
}

/// Convert an overlay pointer position into a source pixel of the preview.
///
/// It is a free function rather than a method because the gesture handlers need
/// `&mut` access to the preview state while they convert: going through
/// `&self` would borrow the whole workbench and force the handlers to clone the
/// state — including the `Arc`s whose extra strong counts turned every
/// `Arc::make_mut` into a deep copy of the whole undo history.
pub(in crate::app) fn attachment_preview_point(
    preview: &AttachmentImagePreviewState,
    viewport_width: f32,
    viewport_height: f32,
    pointer_x: f32,
    pointer_y: f32,
) -> Option<(u32, u32)> {
    let (source_width, source_height) = preview.intrinsic_size?;
    let layout = attachment_image_preview_layout(
        preview.intrinsic_size,
        preview.zoom,
        viewport_width,
        viewport_height,
    );
    if layout.image_width <= 0.0 || layout.image_height <= 0.0 {
        return None;
    }
    // The centered image lives inside the padded viewport child. Pointer events
    // are reported in overlay coordinates, so include that inset before
    // converting back to source pixels.
    let origin_x = IMAGE_PREVIEW_HORIZONTAL_PADDING
        + (layout.viewport_width - layout.image_width) / 2.0
        + preview.pan_x;
    let origin_y = IMAGE_PREVIEW_VERTICAL_PADDING
        + (layout.viewport_height - layout.image_height) / 2.0
        + preview.pan_y;
    let x = ((pointer_x - origin_x) / layout.image_width * source_width as f32).round();
    let y = ((pointer_y - origin_y) / layout.image_height * source_height as f32).round();
    if x < 0.0 || y < 0.0 || x >= source_width as f32 || y >= source_height as f32 {
        return None;
    }
    Some((x as u32, y as u32))
}

pub(in crate::app) fn attachment_image_preview_layout(
    intrinsic_size: Option<(u32, u32)>,
    zoom: f32,
    viewport_width: f32,
    viewport_height: f32,
) -> AttachmentImagePreviewLayout {
    let viewport_width = (viewport_width - IMAGE_PREVIEW_HORIZONTAL_PADDING * 2.0).max(80.0);
    let viewport_height = (viewport_height - IMAGE_PREVIEW_VERTICAL_PADDING * 2.0).max(80.0);
    let (base_width, base_height) =
        fitted_attachment_preview_size(intrinsic_size, viewport_width, viewport_height);
    AttachmentImagePreviewLayout {
        viewport_width,
        viewport_height,
        image_width: base_width * zoom,
        image_height: base_height * zoom,
    }
}

pub(in crate::app) fn composer_image_hover_preview_max_size(
    viewport_width: f32,
    viewport_height: f32,
) -> (f32, f32) {
    (
        (viewport_width - COMPOSER_IMAGE_HOVER_PREVIEW_MARGIN * 2.0)
            .clamp(160.0, COMPOSER_IMAGE_HOVER_PREVIEW_MAX_WIDTH),
        (viewport_height - COMPOSER_IMAGE_HOVER_PREVIEW_MARGIN * 2.0)
            .clamp(120.0, COMPOSER_IMAGE_HOVER_PREVIEW_MAX_HEIGHT),
    )
}

pub(in crate::app) fn clamp_attachment_preview_zoom(zoom: f32) -> f32 {
    zoom.clamp(IMAGE_PREVIEW_MIN_ZOOM, IMAGE_PREVIEW_MAX_ZOOM)
}

pub(in crate::app) fn clamp_attachment_preview_pan(
    pan_x: f32,
    pan_y: f32,
    image_width: f32,
    image_height: f32,
    viewport_width: f32,
    viewport_height: f32,
) -> (f32, f32) {
    let max_x = ((image_width - viewport_width) / 2.0).max(0.0);
    let max_y = ((image_height - viewport_height) / 2.0).max(0.0);
    (pan_x.clamp(-max_x, max_x), pan_y.clamp(-max_y, max_y))
}

pub(in crate::app) fn plugin_authoring_template_label(
    template: vibex_core::PluginStarterTemplate,
) -> &'static str {
    match template {
        vibex_core::PluginStarterTemplate::NativeUi => {
            locale::text("Native panel", "原生面板", "原生面板")
        }
        vibex_core::PluginStarterTemplate::Theme => {
            locale::text("Theme skin", "主题皮肤", "主題外觀")
        }
        vibex_core::PluginStarterTemplate::Connector => {
            locale::text("Connector", "连接器", "連接器")
        }
        vibex_core::PluginStarterTemplate::McpBundle => {
            locale::text("AI workflow", "AI 工作流", "AI 工作流")
        }
    }
}

pub(in crate::app) fn plugin_authoring_input_placeholder(
    template: vibex_core::PluginStarterTemplate,
) -> &'static str {
    match template {
        vibex_core::PluginStarterTemplate::NativeUi => locale::text(
            "Describe the plugin panel, interactions, and data you want to build",
            "描述你想做的插件面板功能、交互方式与展示内容",
            "描述你想做的外掛面板功能、互動方式與顯示內容",
        ),
        vibex_core::PluginStarterTemplate::Theme => locale::text(
            "Describe the theme mood, color palette, and light/dark style you want",
            "描述你想要的主题风格、色彩氛围与浅色/深色配对效果",
            "描述你想要的主題風格、色彩氛圍與淺色/深色配對效果",
        ),
        vibex_core::PluginStarterTemplate::Connector => locale::text(
            "Describe the external service, APIs, webhooks, or sync workflow to connect",
            "描述要对接的外部服务、API 能力、Webhook 或定时同步流程",
            "描述要對接的外部服務、API 能力、Webhook 或排程同步流程",
        ),
        vibex_core::PluginStarterTemplate::McpBundle => locale::text(
            "Describe the skills, prompts, and tools you want to bundle for Agents",
            "描述你想打包给 Agent 的技能、提示词与工具能力",
            "描述你想打包給 Agent 的技能、提示詞與工具能力",
        ),
    }
}

pub(in crate::app) fn derive_plugin_short_description(prompt: &str) -> Option<String> {
    let first_line = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let collapsed: String = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let truncated: String = collapsed.chars().take(140).collect();
    Some(truncated)
}

pub(in crate::app) fn short_plugin_target_dir_label(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let parts: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    match parts.as_slice() {
        [.., parent, leaf] => format!("{parent}/{leaf}"),
        [only] => (*only).to_owned(),
        [] => path.to_owned(),
    }
}

/// The name a first message gives its session, pictures included.
///
/// A message is its text and its attachments together: a paste that carries no
/// prose still has a label — the one the composer drew in the picture's place —
/// and that label is what names the row until an Agent supplies a title of its
/// own. Reading only the text left the row unnamed and the sidebar's echo
/// starting after where the picture sat.
pub(in crate::app) fn session_title_from_first_message(
    message: &str,
    attachments: &[MessageAttachment],
) -> Option<String> {
    normalize_agent_session_title(&vibex_core::user_message_display_text(message, attachments))
}

/// The manager persists a newly created session with this default title when
/// the creation request carries no explicit title (the desktop keeps the
/// prompt-derived title unlocked so a later ACP title can replace it). Keep a
/// single source of truth for the desktop so optimistic titles can recognize
/// — and outlast — the fallback snapshot.
pub(in crate::app) fn agent_session_fallback_title(agent_id: impl std::fmt::Display) -> String {
    format!("{agent_id} session")
}

pub(in crate::app) fn title_bar_session_context_visible(
    active_tab: &str,
    new_session_open: bool,
    settings_open: bool,
    has_selected_session: bool,
) -> bool {
    active_tab == "agent" && !new_session_open && !settings_open && has_selected_session
}

pub(in crate::app) fn truncate_title_bar_session_menu_title(title: &str) -> String {
    let characters = title.chars().collect::<Vec<_>>();
    if characters.len() <= TITLE_BAR_SESSION_MENU_TITLE_MAX_CHARS {
        return title.to_string();
    }
    characters[..TITLE_BAR_SESSION_MENU_TITLE_MAX_CHARS - 3]
        .iter()
        .collect::<String>()
        + "..."
}

pub(in crate::app) fn worktree_assistance_prompt(operation: &GitWorktreeOperationRecord) -> String {
    const CONFLICT_LIMIT: usize = 256;
    const PROMPT_CHAR_LIMIT: usize = 64 * 1024;
    let source_branch = operation.branch.as_deref().unwrap_or("source");
    let target_branch = operation
        .detail
        .target_branch
        .as_deref()
        .unwrap_or("target");
    let source_head = operation
        .detail
        .expected_source_head
        .as_deref()
        .unwrap_or("unknown");
    let target_head = operation
        .detail
        .expected_target_head
        .as_deref()
        .unwrap_or("unknown");
    let mut lines = vec![
        "Help resolve the active Vibex-managed Git integration in this Workspace.".to_string(),
        format!("Operation: {}", operation.operation_id.as_str()),
        format!("Source: {source_branch} at {source_head}"),
        format!("Target: {target_branch} at {target_head}"),
        format!(
            "Strategy: {}",
            match operation.detail.merge_strategy {
                Some(vibex_core::GitWorktreeMergeStrategy::NoFfMerge) => "no-ff merge",
                Some(vibex_core::GitWorktreeMergeStrategy::RebaseAndMerge) => {
                    "rebase and fast-forward"
                }
                Some(vibex_core::GitWorktreeMergeStrategy::Unknown) | None => "unknown",
            }
        ),
        String::new(),
        "Conflict files:".to_string(),
    ];
    lines.extend(
        operation
            .detail
            .conflicts
            .iter()
            .take(CONFLICT_LIMIT)
            .map(|conflict| {
                format!(
                    "- {} [{}{}]",
                    conflict.path,
                    worktree_assistance_conflict_kind(conflict.kind),
                    if conflict.binary { ", binary" } else { "" }
                )
            }),
    );
    if operation.detail.conflicts.len() > CONFLICT_LIMIT {
        lines.push(format!(
            "- ... {} additional conflict(s) omitted from this bounded context",
            operation.detail.conflicts.len() - CONFLICT_LIMIT
        ));
    }
    lines.extend([
        String::new(),
        "Inspect the index and working tree, edit the resolution, and explain what you changed. You may use normal file and terminal tools in this Workspace.".to_string(),
        "Do not run git merge --continue, git merge --abort, commit the merge, reset, checkout another branch, archive, or discard the Worktree. The user owns staging review and final continue/abort through Vibex.".to_string(),
    ]);
    lines.join("\n").chars().take(PROMPT_CHAR_LIMIT).collect()
}

pub(in crate::app) fn worktree_assistance_conflict_kind(
    kind: GitWorktreeConflictKind,
) -> &'static str {
    match kind {
        GitWorktreeConflictKind::BothModified => "both_modified",
        GitWorktreeConflictKind::BothAdded => "both_added",
        GitWorktreeConflictKind::DeletedBySource => "deleted_by_source",
        GitWorktreeConflictKind::DeletedByTarget => "deleted_by_target",
        GitWorktreeConflictKind::Binary => "binary",
        GitWorktreeConflictKind::Other => "other",
        GitWorktreeConflictKind::Unknown => "unknown",
    }
}

/// Loads the authority's workspaces as the project/workspace pairs the
/// workbench keeps in memory.
pub(in crate::app) async fn list_workspace_records(
    backend: &BackendFacade,
) -> Option<Vec<(ProjectRecord, WorkspaceRecord)>> {
    backend
        .workspace()
        .list_workspaces()
        .await
        .ok()
        .map(|summaries| {
            summaries
                .into_iter()
                .map(|summary| (summary.project, summary.workspace))
                .collect()
        })
}

pub(in crate::app) fn sidebar_icon(path: &'static str) -> Icon {
    Icon::default().path(path).small()
}

/// What one automatic pass retired, kept so the Archived page can account for
/// a batch that appeared without the reader pressing anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct AutoArchivePassReport {
    pub(in crate::app) window_days: u8,
    pub(in crate::app) archived: usize,
    pub(in crate::app) at_ms: i64,
}

/// The inactivity window's current effect, as the Archived page reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct AutoArchiveStatus {
    pub(in crate::app) window_days: u8,
    /// Sessions the window can still act on, and so the ones it can report on.
    pub(in crate::app) eligible_sessions: usize,
    /// Whole days the oldest eligible session has been idle.
    pub(in crate::app) oldest_idle_days: Option<i64>,
    pub(in crate::app) last_pass: Option<AutoArchivePassReport>,
}

/// A day count in a sentence: "1 day" / "7 days".
pub(in crate::app) fn auto_archive_days_label(days: i64) -> String {
    match days {
        0 => locale::text("less than a day", "不到 1 天", "不到 1 天").to_string(),
        1 => locale::text("1 day", "1 天", "1 天").to_string(),
        days => format!("{days} {}", locale::text("days", "天", "天")),
    }
}

/// The supporting line under the window control.
///
/// A pass that ran under the current window is the most direct evidence the
/// reader can get that automatic archiving is alive, so it leads the line.
/// While nothing has been retired yet the line answers the other question an
/// empty list raises — how far the oldest session still is from the window.
pub(in crate::app) fn auto_archive_status_label(status: &AutoArchiveStatus) -> String {
    let window = auto_archive_days_label(i64::from(status.window_days));
    if let Some(pass) = status.last_pass {
        let archived = match pass.archived {
            1 => locale::text("1 session", "1 个会话", "1 個會話").to_string(),
            count => format!("{count} {}", locale::text("sessions", "个会话", "個會話")),
        };
        return format!(
            "{} {archived} ({} {window}) · {}",
            locale::text("Last check archived", "上次检查已归档", "上次檢查已封存"),
            locale::text("idle over", "空闲超过", "閒置超過"),
            relative_time_label(pass.at_ms),
        );
    }
    match status.oldest_idle_days {
        Some(oldest_idle_days) => format!(
            "{} {} · {} {window}",
            locale::text(
                "Oldest idle session:",
                "最久空闲的会话：",
                "最久閒置的會話：",
            ),
            auto_archive_days_label(oldest_idle_days),
            locale::text("window:", "窗口：", "視窗："),
        ),
        None => locale::text(
            "No sessions to check yet.",
            "还没有可检查的会话。",
            "還沒有可檢查的會話。",
        )
        .to_string(),
    }
}

/// How many sessions the archived page holds, phrased for the reader.
pub(in crate::app) fn archived_session_count_label(count: usize) -> String {
    match count {
        1 => locale::text("1 session", "1 个会话", "1 個會話").to_string(),
        count => format!("{count} {}", locale::text("sessions", "个会话", "個會話")),
    }
}

pub(in crate::app) fn archive_undo_notice_message(target: &ArchiveUndoTarget) -> String {
    match target {
        ArchiveUndoTarget::Folder {
            name,
            session_count,
            ..
        } => {
            if *session_count == 0 {
                format!(
                    "{} \"{name}\"",
                    locale::text("Archived folder", "已归档文件夹", "已封存資料夾")
                )
            } else {
                format!(
                    "{} \"{name}\" ({})",
                    locale::text("Archived folder", "已归档文件夹", "已封存資料夾"),
                    archived_session_count_label(*session_count),
                )
            }
        }
        ArchiveUndoTarget::Group {
            name,
            session_count,
            ..
        } => format!(
            "{} \"{name}\" ({})",
            locale::text("Archived group", "已归档会话组", "已封存會話組"),
            archived_session_count_label(*session_count),
        ),
        // A session's notice names the count, never its title: the title is
        // the content the reader just put away, and quoting it in a toast that
        // outlives the click re-surfaces exactly what they hid.
        ArchiveUndoTarget::Sessions { session_ids } => format!(
            "{} {}",
            locale::text("Archived", "已归档", "已封存"),
            archived_session_count_label(session_ids.len()),
        ),
    }
}

#[cfg(test)]
pub(in crate::app) fn archived_session_loaded_count_label(loaded: usize, total: usize) -> String {
    if total > loaded {
        format!(
            "{} / {}",
            archived_session_count_label(loaded),
            archived_session_count_label(total),
        )
    } else {
        archived_session_count_label(total.max(loaded))
    }
}

#[cfg(test)]
pub(in crate::app) fn archived_container_summary_label(
    folder_count: usize,
    group_count: usize,
    session_count: usize,
) -> String {
    let mut parts = Vec::new();
    if folder_count > 0 {
        parts.push(match folder_count {
            1 => locale::text("1 subfolder", "1 个子文件夹", "1 個子資料夾").to_string(),
            n => format!(
                "{n} {}",
                locale::text("subfolders", "个子文件夹", "個子資料夾")
            ),
        });
    }
    if group_count > 0 {
        parts.push(match group_count {
            1 => locale::text("1 group", "1 个会话组", "1 個會話組").to_string(),
            n => format!("{n} {}", locale::text("groups", "个会话组", "個會話組")),
        });
    }
    parts.push(archived_session_count_label(session_count));
    parts.join(" · ")
}

#[cfg(test)]
pub(in crate::app) fn archived_session_sort_key(
    session: &AgentSession,
    sort: ArchivedSortOrder,
) -> i64 {
    match sort {
        ArchivedSortOrder::Archived => session.archived_at_ms.unwrap_or(session.updated_at_ms),
        ArchivedSortOrder::Active => session.last_message_at_ms.max(session.updated_at_ms),
        ArchivedSortOrder::Created => session.created_at_ms,
    }
}

#[cfg(test)]
pub(in crate::app) fn archived_query_matches(haystack: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    haystack.to_lowercase().contains(query)
}

#[cfg(test)]
pub(in crate::app) fn archived_session_matches_query(
    session: &AgentSession,
    project_name: &str,
    query: &str,
) -> bool {
    if query.is_empty() {
        return true;
    }
    archived_query_matches(&session.title, query)
        || archived_query_matches(&session.workspace_root, query)
        || archived_query_matches(project_name, query)
        || archived_query_matches(session.agent_id.as_str(), query)
}

pub(in crate::app) fn archived_timeline_row_role_label(kind: TimelineRowKind) -> &'static str {
    match kind {
        TimelineRowKind::UserMessage => locale::text("You", "用户", "使用者"),
        TimelineRowKind::AgentMessage => locale::text("Assistant", "助手", "助手"),
        TimelineRowKind::Reasoning => locale::text("Thinking", "思考", "思考"),
        TimelineRowKind::Plan => locale::text("Plan", "计划", "計劃"),
        TimelineRowKind::ToolCall => locale::text("Tool", "工具", "工具"),
        TimelineRowKind::Command => locale::text("Command", "命令", "命令"),
        TimelineRowKind::FileOperation => locale::text("File", "文件", "檔案"),
        TimelineRowKind::Error => locale::text("Error", "错误", "錯誤"),
        _ => locale::text("Activity", "活动", "活動"),
    }
}

pub(in crate::app) fn sidebar_auto_archive_days_label(
    days: u8,
    locale: locale::ResolvedLocale,
) -> String {
    match locale {
        locale::ResolvedLocale::En => {
            if days == 1 {
                "After 1 day".to_string()
            } else {
                format!("After {days} days")
            }
        }
        locale::ResolvedLocale::ZhCn => format!("{days}天后"),
        locale::ResolvedLocale::ZhTw => format!("{days}天後"),
        _ => {
            if days == 1 {
                "After 1 day".to_string()
            } else {
                format!("After {days} days")
            }
        }
    }
}

pub(in crate::app) fn sidebar_project_logo_icon(logo: SidebarProjectLogo) -> Icon {
    sidebar_icon(match logo {
        SidebarProjectLogo::Boxes => "icons/vibex/boxes.svg",
        SidebarProjectLogo::Code => "icons/vibex/code-xml.svg",
        SidebarProjectLogo::Terminal => "icons/vibex/file-terminal.svg",
        SidebarProjectLogo::Database => "icons/vibex/database.svg",
        SidebarProjectLogo::GitBranch => "icons/vibex/git-branch.svg",
        SidebarProjectLogo::Hash => "icons/vibex/hash.svg",
        SidebarProjectLogo::Book => "icons/vibex/book-open-text.svg",
        SidebarProjectLogo::Sparkles => "icons/vibex/sparkles.svg",
        SidebarProjectLogo::Folder => "icons/vibex/folder.svg",
        SidebarProjectLogo::Briefcase => "icons/vibex/briefcase.svg",
        SidebarProjectLogo::Box => "icons/vibex/box.svg",
        SidebarProjectLogo::Globe => "icons/vibex/globe.svg",
        SidebarProjectLogo::Server => "icons/vibex/server.svg",
        SidebarProjectLogo::Cpu => "icons/vibex/cpu.svg",
        SidebarProjectLogo::Layers => "icons/vibex/layers.svg",
        SidebarProjectLogo::Braces => "icons/vibex/braces.svg",
        SidebarProjectLogo::Rocket => "icons/vibex/rocket.svg",
        SidebarProjectLogo::Wrench => "icons/vibex/wrench.svg",
        SidebarProjectLogo::Gift => "icons/vibex/gift.svg",
        SidebarProjectLogo::Chart => "icons/vibex/chart-column.svg",
        SidebarProjectLogo::Palette => "icons/vibex/palette.svg",
        SidebarProjectLogo::Gauge => "icons/vibex/gauge.svg",
        SidebarProjectLogo::Workflow => "icons/vibex/workflow.svg",
        SidebarProjectLogo::Package => "icons/vibex/package.svg",
    })
}

pub(in crate::app) fn sidebar_project_logo(
    appearance: &SidebarProjectAppearance,
    home: Option<&Path>,
    size: Pixels,
    cx: &App,
) -> AnyElement {
    if let Some(path) = appearance
        .custom_logo_file
        .as_deref()
        .and_then(|file_name| sidebar_project_logo_path(home?, file_name))
        .filter(|path| path.is_file())
    {
        return img(path)
            .size(size)
            .flex_none()
            .overflow_hidden()
            .rounded(px(3.0))
            .object_fit(ObjectFit::Cover)
            .into_any_element();
    }
    sidebar_project_logo_icon(appearance.logo)
        .with_size(size)
        .text_color(sidebar_project_logo_color(appearance.color, cx))
        .into_any_element()
}

pub(in crate::app) fn sidebar_project_logo_path(home: &Path, file_name: &str) -> Option<PathBuf> {
    sidebar_project_custom_logo_file_is_valid(file_name)
        .then(|| home.join(SIDEBAR_PROJECT_LOGO_DIRECTORY).join(file_name))
}

pub(in crate::app) fn import_sidebar_project_logo(
    source: &Path,
    home: &Path,
) -> Result<String, String> {
    let metadata = std::fs::metadata(source)
        .map_err(|error| format!("could not read selected file: {error}"))?;
    if !metadata.is_file() {
        return Err("the selected path is not a file".to_string());
    }
    if metadata.len() > SIDEBAR_PROJECT_LOGO_MAX_SOURCE_BYTES {
        return Err("the selected image is larger than 16 MB".to_string());
    }
    let is_svg = source
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("svg"));
    let image = if is_svg {
        rasterize_sidebar_project_svg(source)?
    } else {
        let (width, height) = image::image_dimensions(source)
            .map_err(|error| format!("unsupported or invalid image: {error}"))?;
        validate_sidebar_project_logo_dimensions(u64::from(width), u64::from(height))?;
        image::open(source)
            .map_err(|error| format!("could not decode selected image: {error}"))?
            .resize_to_fill(
                SIDEBAR_PROJECT_LOGO_IMAGE_SIZE,
                SIDEBAR_PROJECT_LOGO_IMAGE_SIZE,
                image::imageops::FilterType::Lanczos3,
            )
            .to_rgba8()
    };

    let digest = format!("{:x}", Sha256::digest(image.as_raw()));
    let file_name = format!("{digest}.png");
    let directory = home.join(SIDEBAR_PROJECT_LOGO_DIRECTORY);
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("could not create project icon storage: {error}"))?;
    let destination = directory.join(&file_name);
    if !destination.exists() {
        let temporary = directory.join(format!(".{digest}.tmp"));
        if let Err(error) = image.save_with_format(&temporary, image::ImageFormat::Png) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("could not save project icon: {error}"));
        }
        if let Err(error) = std::fs::rename(&temporary, &destination) {
            let _ = std::fs::remove_file(&temporary);
            return Err(format!("could not install project icon: {error}"));
        }
    }
    Ok(file_name)
}

pub(in crate::app) fn validate_sidebar_project_logo_dimensions(
    width: u64,
    height: u64,
) -> Result<(), String> {
    if width == 0
        || height == 0
        || width
            .checked_mul(height)
            .is_none_or(|pixels| pixels > SIDEBAR_PROJECT_LOGO_MAX_SOURCE_PIXELS)
    {
        return Err("the selected image dimensions are too large".to_string());
    }
    Ok(())
}

pub(in crate::app) fn rasterize_sidebar_project_svg(
    source: &Path,
) -> Result<image::RgbaImage, String> {
    let bytes =
        std::fs::read(source).map_err(|error| format!("could not read selected SVG: {error}"))?;
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(&bytes, &options)
        .map_err(|error| format!("unsupported or invalid SVG: {error}"))?;
    let source_size = tree.size();
    let source_width = source_size.width();
    let source_height = source_size.height();
    if !source_width.is_finite() || !source_height.is_finite() {
        return Err("the selected image dimensions are too large".to_string());
    }
    validate_sidebar_project_logo_dimensions(
        source_width.ceil() as u64,
        source_height.ceil() as u64,
    )?;

    let output_size = SIDEBAR_PROJECT_LOGO_IMAGE_SIZE;
    let output_size_f32 = output_size as f32;
    let scale = (output_size_f32 / source_width).max(output_size_f32 / source_height);
    let translate_x = (output_size_f32 - source_width * scale) / 2.0;
    let translate_y = (output_size_f32 - source_height * scale) / 2.0;
    let transform =
        resvg::tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, translate_x, translate_y);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(output_size, output_size)
        .ok_or_else(|| "could not allocate project icon image".to_string())?;
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let mut pixels = pixmap.take();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            if let Some(channel_value) = (u16::from(*channel) * 255 + alpha / 2).checked_div(alpha)
            {
                *channel = channel_value.min(255) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(output_size, output_size, pixels)
        .ok_or_else(|| "could not create project icon image".to_string())
}

pub(in crate::app) fn sidebar_project_logo_color(color: SidebarProjectLogoColor, cx: &App) -> Hsla {
    match color {
        SidebarProjectLogoColor::Neutral => cx.theme().sidebar_foreground.opacity(0.72),
        SidebarProjectLogoColor::Blue => cx.theme().blue,
        SidebarProjectLogoColor::Cyan => cx.theme().cyan,
        SidebarProjectLogoColor::Green => cx.theme().green,
        SidebarProjectLogoColor::Yellow => cx.theme().yellow,
        SidebarProjectLogoColor::Orange => rgb(0xf97316).into(),
        SidebarProjectLogoColor::Red => cx.theme().red,
        SidebarProjectLogoColor::Magenta => cx.theme().magenta,
    }
}

pub(in crate::app) fn sidebar_project_logo_color_for_new_project(
    project_id: &ProjectId,
) -> SidebarProjectLogoColor {
    let accent_colors = &SidebarProjectLogoColor::ALL[1..];
    let digest = Sha256::digest(project_id.as_str().as_bytes());
    accent_colors[usize::from(digest[0]) % accent_colors.len()]
}

pub(in crate::app) fn split_project_name_tokens(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut tokens = Vec::new();
    let mut current = String::new();
    for (idx, &ch) in chars.iter().enumerate() {
        if !ch.is_ascii_alphanumeric() {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
            continue;
        }
        if ch.is_ascii_uppercase() && !current.is_empty() {
            let prev = chars[idx - 1];
            let next_is_lower = chars.get(idx + 1).is_some_and(|c| c.is_ascii_lowercase());
            if prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase() && next_is_lower)
            {
                tokens.push(std::mem::take(&mut current));
            }
        }
        current.push(ch.to_ascii_lowercase());
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Picks a fitting built-in project logo when the project name clearly signals
/// a domain (English tokens or CJK terms), returning `None` for generic names.
pub(in crate::app) fn sidebar_project_logo_for_name(name: &str) -> Option<SidebarProjectLogo> {
    const RULES: &[(SidebarProjectLogo, &[&str], &[&str])] = &[
        (
            SidebarProjectLogo::Database,
            &[
                "db",
                "database",
                "sql",
                "sqlite",
                "postgres",
                "postgresql",
                "mysql",
                "mariadb",
                "mongo",
                "mongodb",
                "redis",
                "clickhouse",
                "duckdb",
                "supabase",
                "prisma",
                "drizzle",
                "orm",
                "warehouse",
                "storage",
                "kv",
                "cache",
                "migration",
                "migrations",
                "schema",
            ],
            &["数据库", "資料庫", "存储", "儲存", "缓存", "快取"],
        ),
        (
            SidebarProjectLogo::GitBranch,
            &[
                "git", "github", "gitlab", "gitea", "branch", "worktree", "merge", "vcs", "repo",
                "repos", "gitops",
            ],
            &["分支", "仓库", "倉庫"],
        ),
        (
            SidebarProjectLogo::Terminal,
            &[
                "cli", "tui", "term", "terminal", "shell", "bash", "zsh", "fish", "pty", "tty",
                "console", "repl", "cmd", "command", "dotfiles", "tmux", "vim", "nvim", "neovim",
            ],
            &["终端", "終端", "命令行"],
        ),
        (
            SidebarProjectLogo::Sparkles,
            &[
                "ai",
                "llm",
                "gpt",
                "claude",
                "codex",
                "gemini",
                "openai",
                "anthropic",
                "agent",
                "agents",
                "copilot",
                "assistant",
                "bot",
                "chatbot",
                "ml",
                "rag",
                "mcp",
                "magic",
                "spark",
                "sparkles",
                "genai",
                "prompt",
                "neural",
                "model",
                "models",
            ],
            &["智能", "助手", "模型", "人工智能"],
        ),
        (
            SidebarProjectLogo::Book,
            &[
                "doc",
                "docs",
                "documentation",
                "wiki",
                "book",
                "guide",
                "guides",
                "manual",
                "handbook",
                "note",
                "notes",
                "notebook",
                "blog",
                "journal",
                "knowledge",
                "kb",
                "readme",
                "spec",
                "specs",
                "rfc",
                "rfcs",
                "paper",
                "papers",
                "learn",
                "tutorial",
                "course",
            ],
            &[
                "文档",
                "說明文件",
                "笔记",
                "筆記",
                "手册",
                "手冊",
                "博客",
                "部落格",
                "知识",
                "知識",
                "教程",
                "指南",
            ],
        ),
        (
            SidebarProjectLogo::Palette,
            &[
                "design", "ui", "ux", "theme", "themes", "style", "styles", "css", "tailwind",
                "figma", "icon", "icons", "brand", "art", "canvas", "draw", "paint", "palette",
                "color", "colors", "font", "fonts", "svg", "media", "photo", "video", "studio",
                "creative",
            ],
            &[
                "设计", "設計", "主题", "主題", "样式", "樣式", "图标", "圖示", "画板", "畫板",
                "美术", "美術", "视觉", "視覺",
            ],
        ),
        (
            SidebarProjectLogo::Chart,
            &[
                "chart",
                "charts",
                "analytics",
                "metric",
                "metrics",
                "stat",
                "stats",
                "telemetry",
                "bi",
                "report",
                "reports",
                "reporting",
                "insight",
                "insights",
                "data",
                "dataset",
                "finance",
                "billing",
                "ledger",
                "accounting",
                "trade",
                "trading",
                "stock",
                "stocks",
                "quant",
                "graph",
                "viz",
                "plot",
            ],
            &[
                "图表", "圖表", "分析", "统计", "統計", "报表", "報表", "数据", "數據", "财务",
                "財務", "交易",
            ],
        ),
        (
            SidebarProjectLogo::Gauge,
            &[
                "bench",
                "benchmark",
                "benchmarks",
                "perf",
                "performance",
                "speed",
                "monitor",
                "monitoring",
                "observability",
                "dashboard",
                "health",
                "status",
                "probe",
                "profile",
                "profiler",
                "trace",
                "tracing",
                "latency",
                "meter",
                "gauge",
                "uptime",
                "alert",
                "alerts",
            ],
            &[
                "监控",
                "監控",
                "性能",
                "效能",
                "仪表盘",
                "儀表板",
                "压测",
                "壓測",
                "基准",
                "基準",
            ],
        ),
        (
            SidebarProjectLogo::Workflow,
            &[
                "workflow",
                "workflows",
                "pipeline",
                "pipelines",
                "flow",
                "flows",
                "ci",
                "cd",
                "cicd",
                "action",
                "actions",
                "dag",
                "queue",
                "scheduler",
                "cron",
                "job",
                "jobs",
                "automation",
                "automate",
                "orchestrator",
                "orchestration",
                "sync",
                "etl",
                "n8n",
                "temporal",
                "airflow",
            ],
            &[
                "工作流",
                "流程",
                "流水线",
                "流水線",
                "自动化",
                "自動化",
                "调度",
                "排程",
                "编排",
                "編排",
            ],
        ),
        (
            SidebarProjectLogo::Package,
            &[
                "pkg",
                "package",
                "packages",
                "sdk",
                "lib",
                "libs",
                "library",
                "crate",
                "crates",
                "module",
                "modules",
                "npm",
                "cargo",
                "brew",
                "wheel",
                "plugin",
                "plugins",
                "extension",
                "extensions",
                "addon",
                "bundle",
                "registry",
                "artifact",
                "release",
                "dist",
                "installer",
            ],
            &[
                "插件",
                "扩展",
                "擴展",
                "组件库",
                "元件庫",
                "软件包",
                "套件",
                "安装包",
                "安裝包",
            ],
        ),
        (
            SidebarProjectLogo::Cpu,
            &[
                "cpu",
                "gpu",
                "cuda",
                "kernel",
                "os",
                "driver",
                "firmware",
                "embedded",
                "iot",
                "hardware",
                "chip",
                "wasm",
                "llvm",
                "compiler",
                "vm",
                "runtime",
                "engine",
                "core",
                "sys",
                "system",
                "systems",
                "rust",
                "zig",
                "asm",
                "compute",
                "hpc",
                "sim",
                "simulator",
            ],
            &[
                "内核",
                "核心",
                "引擎",
                "编译",
                "編譯",
                "硬件",
                "硬體",
                "驱动",
                "驅動",
                "嵌入式",
            ],
        ),
        (
            SidebarProjectLogo::Server,
            &[
                "server",
                "servers",
                "backend",
                "api",
                "apis",
                "gateway",
                "proxy",
                "relay",
                "grpc",
                "graphql",
                "rest",
                "rpc",
                "service",
                "services",
                "microservice",
                "infra",
                "infrastructure",
                "cloud",
                "k8s",
                "kubernetes",
                "docker",
                "terraform",
                "ansible",
                "devops",
                "ops",
                "deploy",
                "host",
                "cluster",
                "node",
                "daemon",
                "worker",
                "auth",
                "iam",
                "sso",
            ],
            &[
                "服务", "服務", "后端", "後端", "网关", "閘道", "代理", "接口", "介面", "运维",
                "維運", "集群", "叢集", "部署",
            ],
        ),
        (
            SidebarProjectLogo::Globe,
            &[
                "web", "webapp", "website", "site", "www", "http", "https", "html", "frontend",
                "browser", "portal", "landing", "homepage", "domain", "dns", "cdn", "net",
                "network", "edge", "nextjs", "nuxt", "astro", "svelte", "react", "vue", "i18n",
                "locale", "map", "maps", "geo", "world", "global", "web3",
            ],
            &[
                "官网",
                "官網",
                "网站",
                "網站",
                "网页",
                "網頁",
                "前端",
                "门户",
                "入口網站",
                "网络",
                "網路",
                "浏览器",
                "瀏覽器",
                "地图",
                "地圖",
            ],
        ),
        (
            SidebarProjectLogo::Rocket,
            &[
                "rocket",
                "launch",
                "starter",
                "boilerplate",
                "template",
                "scaffold",
                "init",
                "bootstrap",
                "mvp",
                "demo",
                "proto",
                "prototype",
                "experiment",
                "lab",
                "labs",
                "playground",
                "hack",
                "hackathon",
                "ship",
                "fast",
                "turbo",
                "nitro",
                "fly",
                "space",
                "mission",
                "startup",
            ],
            &[
                "启动",
                "啟動",
                "模板",
                "脚手架",
                "鷹架",
                "原型",
                "实验",
                "實驗",
                "演示",
                "示例",
                "範例",
                "发布",
                "發布",
            ],
        ),
        (
            SidebarProjectLogo::Wrench,
            &[
                "tool",
                "tools",
                "toolkit",
                "devtools",
                "util",
                "utils",
                "utility",
                "helper",
                "helpers",
                "script",
                "scripts",
                "fix",
                "lint",
                "linter",
                "format",
                "formatter",
                "debug",
                "debugger",
                "test",
                "tests",
                "testing",
                "qa",
                "e2e",
                "setup",
                "config",
                "configs",
                "settings",
                "build",
                "make",
                "repair",
                "maintenance",
            ],
            &[
                "工具", "脚本", "腳本", "测试", "測試", "调试", "除錯", "配置", "設定", "构建",
                "建置",
            ],
        ),
        (
            SidebarProjectLogo::Layers,
            &[
                "layer",
                "layers",
                "stack",
                "fullstack",
                "arch",
                "architecture",
                "platform",
                "desktop",
                "mobile",
                "ios",
                "android",
                "flutter",
                "native",
                "app",
                "apps",
                "client",
                "clients",
                "surface",
                "surfaces",
                "layout",
                "grid",
                "component",
                "components",
                "kit",
            ],
            &[
                "平台",
                "架构",
                "架構",
                "客户端",
                "用戶端",
                "桌面",
                "移动",
                "行動",
                "应用",
                "應用",
                "组件",
                "元件",
                "图层",
                "圖層",
            ],
        ),
        (
            SidebarProjectLogo::Braces,
            &[
                "json", "yaml", "toml", "xml", "protobuf", "openapi", "swagger", "ast", "parser",
                "lexer", "dsl", "syntax", "grammar", "codec", "serde", "types", "typing",
                "protocol",
            ],
            &["协议", "協議", "语法", "語法", "解析", "格式"],
        ),
        (
            SidebarProjectLogo::Gift,
            &[
                "gift",
                "reward",
                "rewards",
                "bonus",
                "coupon",
                "promo",
                "promotion",
                "loyalty",
                "campaign",
                "event",
                "events",
                "party",
                "holiday",
                "perk",
                "perks",
                "prize",
                "giveaway",
                "shop",
                "store",
                "storefront",
                "cart",
                "checkout",
                "commerce",
                "ecommerce",
                "mall",
                "market",
                "marketplace",
                "order",
                "orders",
            ],
            &[
                "礼物", "禮物", "活动", "活動", "优惠", "優惠", "商城", "电商", "電商", "订单",
                "訂單", "奖励", "獎勵",
            ],
        ),
        (
            SidebarProjectLogo::Hash,
            &[
                "hash",
                "tag",
                "tags",
                "label",
                "labels",
                "channel",
                "channels",
                "chat",
                "im",
                "slack",
                "discord",
                "telegram",
                "matrix",
                "forum",
                "community",
                "social",
                "feed",
                "post",
                "posts",
                "comment",
                "comments",
                "index",
                "search",
                "crypto",
                "cipher",
                "token",
                "tokens",
            ],
            &[
                "标签", "標籤", "频道", "頻道", "聊天", "社区", "社群", "搜索", "搜尋", "索引",
                "加密",
            ],
        ),
        (
            SidebarProjectLogo::Box,
            &[
                "box",
                "sandbox",
                "container",
                "containers",
                "pod",
                "pods",
                "image",
                "images",
                "vault",
                "archive",
                "backup",
                "backups",
                "snapshot",
                "snapshots",
                "pack",
                "freight",
                "inventory",
            ],
            &[
                "沙箱", "容器", "备份", "備份", "归档", "歸檔", "镜像", "映像", "快照",
            ],
        ),
        (
            SidebarProjectLogo::Boxes,
            &[
                "mono",
                "monorepo",
                "workspace",
                "workspaces",
                "multi",
                "suite",
                "hub",
                "umbrella",
                "ecosystem",
                "collection",
                "catalog",
                "catalogue",
                "blocks",
                "bricks",
                "micro",
            ],
            &["工作区", "工作區", "集合", "生态", "生態", "模块", "模組"],
        ),
        (
            SidebarProjectLogo::Briefcase,
            &[
                "work",
                "workplace",
                "business",
                "biz",
                "corp",
                "enterprise",
                "company",
                "org",
                "team",
                "hr",
                "crm",
                "erp",
                "saas",
                "office",
                "admin",
                "backoffice",
                "project",
                "projects",
                "pm",
                "product",
                "sales",
                "marketing",
                "customer",
                "support",
                "helpdesk",
                "invoice",
                "contract",
                "legal",
            ],
            &[
                "企业", "企業", "商业", "商業", "办公", "辦公", "管理", "后台", "後台", "客户",
                "客戶", "运营", "營運", "合同", "合約", "项目", "專案",
            ],
        ),
        (
            SidebarProjectLogo::Folder,
            &[
                "folder",
                "folders",
                "dir",
                "files",
                "file",
                "fs",
                "drive",
                "dropbox",
                "assets",
                "asset",
                "static",
                "public",
                "downloads",
                "uploads",
                "documents",
                "inbox",
                "home",
                "local",
                "tmp",
                "temp",
                "scratch",
            ],
            &[
                "文件夹",
                "資料夾",
                "文件管理",
                "档案",
                "檔案",
                "目录",
                "目錄",
                "资源",
                "資源",
                "网盘",
                "雲端硬碟",
                "本地",
            ],
        ),
        (
            SidebarProjectLogo::Code,
            &[
                "code",
                "coder",
                "coding",
                "dev",
                "develop",
                "developer",
                "src",
                "source",
                "ide",
                "editor",
                "lang",
                "language",
                "ts",
                "typescript",
                "js",
                "javascript",
                "py",
                "python",
                "go",
                "golang",
                "java",
                "kotlin",
                "swift",
                "ruby",
                "php",
                "elixir",
                "scala",
                "haskell",
                "ocaml",
                "lua",
                "cpp",
                "csharp",
                "dotnet",
            ],
            &[
                "代码",
                "程式碼",
                "开发",
                "開發",
                "编程",
                "程式",
                "源码",
                "原始碼",
            ],
        ),
    ];

    let tokens = split_project_name_tokens(name);
    for &(logo, ascii_keywords, cjk_keywords) in RULES {
        if tokens
            .iter()
            .any(|token| ascii_keywords.contains(&token.as_str()))
            || cjk_keywords.iter().any(|keyword| name.contains(keyword))
        {
            return Some(logo);
        }
    }
    None
}

pub(in crate::app) fn sidebar_project_logo_for_new_project(
    project_id: &ProjectId,
    project_name: &str,
) -> SidebarProjectLogo {
    if let Some(logo) = sidebar_project_logo_for_name(project_name) {
        return logo;
    }
    let digest = Sha256::digest(project_id.as_str().as_bytes());
    // Uses digest[1] so the fallback logo is independent of the accent colour
    // derived from digest[0].
    SidebarProjectLogo::ALL[usize::from(digest[1]) % SidebarProjectLogo::ALL.len()]
}

pub(in crate::app) fn sidebar_project_logo_random_distinct(
    exclude: Option<SidebarProjectLogo>,
) -> SidebarProjectLogo {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(1);

    let candidates: Vec<SidebarProjectLogo> = SidebarProjectLogo::ALL
        .into_iter()
        .filter(|logo| Some(*logo) != exclude)
        .collect();
    let pool = if candidates.is_empty() {
        SidebarProjectLogo::ALL.as_slice()
    } else {
        candidates.as_slice()
    };

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut seed = [0u8; 24];
    seed[..16].copy_from_slice(&nanos.to_le_bytes());
    seed[16..].copy_from_slice(&seq.to_le_bytes());
    let digest = Sha256::digest(seed);
    let index = u64::from_le_bytes(digest[..8].try_into().unwrap_or([0; 8])) as usize;
    pool[index % pool.len()]
}

pub(in crate::app) fn sidebar_project_logo_label(logo: SidebarProjectLogo) -> &'static str {
    match logo {
        SidebarProjectLogo::Boxes => locale::text("Boxes", "模块", "模組"),
        SidebarProjectLogo::Code => locale::text("Code", "代码", "程式碼"),
        SidebarProjectLogo::Terminal => locale::text("Terminal", "终端", "終端機"),
        SidebarProjectLogo::Database => locale::text("Database", "数据库", "資料庫"),
        SidebarProjectLogo::GitBranch => locale::text("Git branch", "Git 分支", "Git 分支"),
        SidebarProjectLogo::Hash => locale::text("Hash", "井号", "井號"),
        SidebarProjectLogo::Book => locale::text("Book", "文档", "文件"),
        SidebarProjectLogo::Sparkles => locale::text("Sparkles", "闪光", "閃光"),
        SidebarProjectLogo::Folder => locale::text("Folder", "文件夹", "資料夾"),
        SidebarProjectLogo::Briefcase => locale::text("Briefcase", "公文包", "公事包"),
        SidebarProjectLogo::Box => locale::text("Box", "盒子", "盒子"),
        SidebarProjectLogo::Globe => locale::text("Globe", "地球", "地球"),
        SidebarProjectLogo::Server => locale::text("Server", "服务器", "伺服器"),
        SidebarProjectLogo::Cpu => locale::text("CPU", "处理器", "處理器"),
        SidebarProjectLogo::Layers => locale::text("Layers", "图层", "圖層"),
        SidebarProjectLogo::Braces => locale::text("Braces", "代码括号", "程式括號"),
        SidebarProjectLogo::Rocket => locale::text("Rocket", "火箭", "火箭"),
        SidebarProjectLogo::Wrench => locale::text("Wrench", "工具", "工具"),
        SidebarProjectLogo::Gift => locale::text("Gift", "礼物", "禮物"),
        SidebarProjectLogo::Chart => locale::text("Chart", "图表", "圖表"),
        SidebarProjectLogo::Palette => locale::text("Palette", "调色板", "調色盤"),
        SidebarProjectLogo::Gauge => locale::text("Gauge", "仪表盘", "儀表板"),
        SidebarProjectLogo::Workflow => locale::text("Workflow", "工作流", "工作流程"),
        SidebarProjectLogo::Package => locale::text("Package", "软件包", "套件"),
    }
}

pub(in crate::app) fn sidebar_project_logo_color_label(
    color: SidebarProjectLogoColor,
) -> &'static str {
    match color {
        SidebarProjectLogoColor::Neutral => locale::text("Neutral", "中性", "中性"),
        SidebarProjectLogoColor::Blue => locale::text("Blue", "蓝色", "藍色"),
        SidebarProjectLogoColor::Cyan => locale::text("Cyan", "青色", "青色"),
        SidebarProjectLogoColor::Green => locale::text("Green", "绿色", "綠色"),
        SidebarProjectLogoColor::Yellow => locale::text("Yellow", "黄色", "黃色"),
        SidebarProjectLogoColor::Orange => locale::text("Orange", "橙色", "橙色"),
        SidebarProjectLogoColor::Red => locale::text("Red", "红色", "紅色"),
        SidebarProjectLogoColor::Magenta => locale::text("Magenta", "洋红", "洋紅"),
    }
}

pub(in crate::app) fn sidebar_worktree_lifecycle_label(
    state: WorktreeLifecycleDisplayState,
) -> &'static str {
    match state {
        WorktreeLifecycleDisplayState::Working => locale::text("Working", "开发中", "開發中"),
        WorktreeLifecycleDisplayState::Reviewing => locale::text("Reviewing", "检查中", "檢查中"),
        WorktreeLifecycleDisplayState::Ready => locale::text("Ready", "可合并", "可合併"),
        WorktreeLifecycleDisplayState::Queued => locale::text("Queued", "排队中", "排隊中"),
        WorktreeLifecycleDisplayState::Merging => locale::text("Merging", "合并中", "合併中"),
        WorktreeLifecycleDisplayState::NeedsResolution => locale::text("Conflict", "冲突", "衝突"),
        WorktreeLifecycleDisplayState::Aborting => locale::text("Aborting", "中止中", "中止中"),
        WorktreeLifecycleDisplayState::Archiving => locale::text("Archiving", "归档中", "封存中"),
        WorktreeLifecycleDisplayState::Archived => locale::text("Archived", "已归档", "已封存"),
        WorktreeLifecycleDisplayState::Restoring => locale::text("Restoring", "恢复中", "還原中"),
        WorktreeLifecycleDisplayState::Discarding => locale::text("Discarding", "丢弃中", "捨棄中"),
        WorktreeLifecycleDisplayState::Discarded => locale::text("Discarded", "已丢弃", "已捨棄"),
        WorktreeLifecycleDisplayState::Failed => locale::text("Failed", "失败", "失敗"),
        WorktreeLifecycleDisplayState::NeedsAttention => {
            locale::text("Needs attention", "需要处理", "需要處理")
        }
    }
}

pub(in crate::app) fn sidebar_worktree_lifecycle_color(
    state: WorktreeLifecycleDisplayState,
    cx: &App,
) -> Hsla {
    match state {
        WorktreeLifecycleDisplayState::Ready => cx.theme().success,
        WorktreeLifecycleDisplayState::Reviewing
        | WorktreeLifecycleDisplayState::Queued
        | WorktreeLifecycleDisplayState::Archiving
        | WorktreeLifecycleDisplayState::Restoring
        | WorktreeLifecycleDisplayState::Discarding => cx.theme().warning,
        WorktreeLifecycleDisplayState::Merging => cx.theme().primary,
        WorktreeLifecycleDisplayState::NeedsResolution
        | WorktreeLifecycleDisplayState::Aborting
        | WorktreeLifecycleDisplayState::Failed
        | WorktreeLifecycleDisplayState::NeedsAttention => cx.theme().danger,
        WorktreeLifecycleDisplayState::Working
        | WorktreeLifecycleDisplayState::Archived
        | WorktreeLifecycleDisplayState::Discarded => cx.theme().sidebar_foreground.opacity(0.48),
    }
}

pub(in crate::app) fn agent_brand_identity(agent: &AgentSnapshotEntry) -> String {
    let mut identity = format!("{} {}", agent.id.as_str(), agent.label);
    if let Some(command) = agent.command.as_ref() {
        identity.push(' ');
        identity.push_str(&command.command);
    }
    if let Some(preset) = agent.params.get("preset") {
        identity.push(' ');
        if let Some(preset) = preset.as_str() {
            identity.push_str(preset);
        } else {
            identity.push_str(&preset.to_string());
        }
    }
    identity
}

pub(in crate::app) fn runtime_agent_icon(identity: &str) -> AnyElement {
    runtime_agent_icon_sized(identity, px(16.0))
}

/// An Agent's brand mark at a surface's own size.
///
/// The rows draw one at 16 px because a row is a list, not a page; the
/// new-session sentence draws one at the size of the word it stands in for, and
/// a mark painted at the row's size there would read as a stamp beside the
/// sentence rather than as a word inside it.
pub(in crate::app) fn runtime_agent_icon_sized(identity: &str, size: Pixels) -> AnyElement {
    agent_brand_icon(identity, size, None)
}

/// Enabled Agents in the ordering shared with the new-session home selector, so
/// the provider/model Agent row and the home-page Agent chips never disagree.
pub(in crate::app) fn ordered_runtime_agent_choices(
    agents: &[AgentSnapshotEntry],
    ordering: &AgentOrdering,
) -> Vec<AgentSnapshotEntry> {
    ordered_agent_choices(agents, ordering, is_new_session_agent_available)
}

/// The new-session home's chips, in the same order as the Agent row.
///
/// The page is wider than that row on purpose: a row switches the runtime of a
/// session that already exists, which an Agent still downloading cannot carry,
/// while the page also shows the Agents whose download is running — the choices
/// the reader made and is waiting on. Leaving those out is what made a first
/// run look like the two default Agents had never been offered.
pub(in crate::app) fn ordered_new_session_agent_choices(
    agents: &[AgentSnapshotEntry],
    ordering: &AgentOrdering,
) -> Vec<AgentSnapshotEntry> {
    ordered_agent_choices(agents, ordering, is_new_session_agent_offered)
}

pub(in crate::app) fn ordered_agent_choices(
    agents: &[AgentSnapshotEntry],
    ordering: &AgentOrdering,
    offered: fn(&AgentSnapshotEntry) -> bool,
) -> Vec<AgentSnapshotEntry> {
    let mut choices = agents
        .iter()
        .filter(|agent| offered(agent))
        .cloned()
        .collect::<Vec<_>>();
    let ordered_ids = ordered_agent_ids(
        &choices
            .iter()
            .map(|agent| AgentOrderEntry {
                id: agent.id.as_str().to_string(),
                label: agent.label.clone(),
            })
            .collect::<Vec<_>>(),
        ordering,
    );
    choices.sort_by_key(|agent| {
        ordered_ids
            .iter()
            .position(|id| id == agent.id.as_str())
            .unwrap_or(usize::MAX)
    });
    choices
}

pub(in crate::app) fn runtime_auth_sources_for_agent(
    catalog: &SessionRuntimeOptionCatalog,
    agent_id: &AgentId,
) -> Vec<RuntimeAuthSourceSummary> {
    let mut choices = catalog
        .auth_sources
        .iter()
        .filter(|source| &source.agent_id == agent_id)
        .cloned()
        .collect::<Vec<_>>();
    choices.sort_by(|left, right| {
        left.kind
            .cmp(&right.kind)
            .then_with(|| left.label.cmp(&right.label))
            .then_with(|| left.source.cmp(&right.source))
    });
    choices
}

pub(in crate::app) fn runtime_auth_source_model_count(
    catalog: &SessionRuntimeOptionCatalog,
    agent_id: &AgentId,
    auth_source: &RuntimeAuthSource,
) -> usize {
    catalog
        .options
        .iter()
        .filter(|option| {
            &option.selection.agent_id == agent_id
                && &option.selection.auth_source == auth_source
                && option.availability == vibex_core::RuntimeOptionAvailability::Available
        })
        .map(|option| runtime_model_selection_key(&option.selection.model))
        .collect::<BTreeSet<_>>()
        .len()
}

pub(in crate::app) fn runtime_model_choices(
    catalog: &SessionRuntimeOptionCatalog,
    agent_id: &AgentId,
    auth_source: &RuntimeAuthSource,
    preferred: Option<&SessionRuntimeSelection>,
    remembered: &[SessionRuntimeSelection],
) -> Vec<RuntimeCascadeChoice> {
    let Some(seed) = catalog.options.iter().find(|option| {
        option.availability == vibex_core::RuntimeOptionAvailability::Available
            && &option.selection.agent_id == agent_id
            && &option.selection.auth_source == auth_source
    }) else {
        return Vec::new();
    };
    let mut choices = RuntimeCascadeProjection::from_catalog(catalog, &seed.selection).models;
    for choice in &mut choices {
        let restored = preferred
            .filter(|selection| {
                runtime_selection_identity_matches(selection, &choice.selection)
                    && catalog_has_runtime_selection(catalog, selection)
            })
            .or_else(|| {
                remembered.iter().rev().find(|selection| {
                    runtime_selection_identity_matches(selection, &choice.selection)
                        && catalog_has_runtime_selection(catalog, selection)
                })
            });
        if let Some(restored) = restored {
            choice.selection = restored.clone();
        }
    }
    choices
}

pub(in crate::app) fn runtime_agent_label(
    agents: &[AgentSnapshotEntry],
    agent_id: &AgentId,
) -> String {
    agents
        .iter()
        .find(|agent| &agent.id == agent_id)
        .map(|agent| agent.label.clone())
        .unwrap_or_else(|| agent_id.to_string())
}

pub(in crate::app) fn runtime_auth_source_label(
    catalog: &SessionRuntimeOptionCatalog,
    auth_source: &RuntimeAuthSource,
) -> String {
    catalog
        .auth_sources
        .iter()
        .find(|summary| &summary.source == auth_source)
        .map(runtime_auth_source_display_label)
        .unwrap_or_else(|| runtime_auth_source_kind_label(auth_source.kind()))
}

pub(in crate::app) fn runtime_auth_source_kind_label(kind: RuntimeAuthSourceKind) -> String {
    match kind {
        RuntimeAuthSourceKind::AgentAccount => {
            locale::text("Agent account", "Agent 账户", "Agent 帳戶").to_string()
        }
        RuntimeAuthSourceKind::ProviderProfile => {
            locale::text("Provider", "供应商", "供應商").to_string()
        }
        RuntimeAuthSourceKind::ModelRoute => {
            locale::text("Route group", "路由组", "路由組").to_string()
        }
    }
}

pub(in crate::app) fn runtime_auth_source_display_label(
    source: &RuntimeAuthSourceSummary,
) -> String {
    match source.kind {
        RuntimeAuthSourceKind::AgentAccount => runtime_auth_source_kind_label(source.kind),
        // A route keeps the name its owner gave it, like a Provider. A record
        // that could not resolve its name must not fall back to its id.
        RuntimeAuthSourceKind::ProviderProfile | RuntimeAuthSourceKind::ModelRoute => {
            let label = source.label.trim();
            if label.is_empty() || label == source.source.id() {
                runtime_auth_source_kind_label(source.kind)
            } else {
                source.label.clone()
            }
        }
    }
}

pub(in crate::app) fn runtime_auth_source_selection_label(
    auth_source: &RuntimeAuthSource,
    fallback: &str,
) -> String {
    match auth_source {
        RuntimeAuthSource::AgentAccount { .. } => {
            locale::text("Agent account", "Agent 账户", "Agent 帳戶").to_string()
        }
        RuntimeAuthSource::ProviderProfile { .. } | RuntimeAuthSource::ModelRoute { .. } => {
            fallback.to_string()
        }
    }
}

/// The account a turn ran as, named in the reader's language.
///
/// The runtime writes the account's label itself, in English, because it serves
/// every client at once; an Agent account is the product's own concept, so this
/// client names it from the kind instead, while a Provider Profile keeps the
/// name its owner gave it. A record written before the kind travelled with the
/// label has only the label, so there the runtime's own wording is what decides
/// — which is how a turn that ran before the account was renamed still reads as
/// an Agent account.
pub(in crate::app) fn runtime_attribution_auth_label(
    attribution: &vibex_core::TurnExecutionAttributionView,
) -> String {
    match attribution.auth_source.as_ref() {
        Some(vibex_core::RuntimeAuthSource::AgentAccount { .. }) => {
            locale::agent_account_display_label(&attribution.auth_source_label)
        }
        Some(vibex_core::RuntimeAuthSource::ProviderProfile { .. })
        | Some(vibex_core::RuntimeAuthSource::ModelRoute { .. }) => {
            attribution.auth_source_label.clone()
        }
        None => locale::agent_account_display_label(&attribution.auth_source_label),
    }
}

/// A line the runtime composed out of names, with its Agent account named in the
/// reader's language.
///
/// A turn whose rows no longer carry the item they were projected from has only
/// this composed line — Agent, account, model — and no account kind to name the
/// account by, and a collaborator reference is described by a line of the same
/// shape. The runtime's own wording is what is recognised here, so a Provider
/// Profile keeps the name its owner gave it.
pub(in crate::app) fn runtime_attribution_line(attribution: &str) -> String {
    const SEPARATOR: &str = " · ";
    attribution
        .split(SEPARATOR)
        .map(locale::agent_account_display_label)
        .collect::<Vec<_>>()
        .join(SEPARATOR)
}

/// The model a selection names, without the account it runs as.
///
/// The run-configuration trigger is a chip on the Composer's bar, where the
/// model name is the part the reader scans for; the account is the same for
/// most of a session's life and is reported in the tooltip and in the panel.
/// Both branches read the catalogue when it describes the selection, because
/// the catalogue's labels are the names the reader chose.
///
/// The chip itself now names the `supplier/model` pair, so this bare form is
/// kept only as the reference the paired label is tested against.
#[cfg(test)]
pub(in crate::app) fn runtime_model_label(
    option: Option<&SessionRuntimeOption>,
    selection: &SessionRuntimeSelection,
) -> String {
    option
        .map(|option| option.model_label.clone())
        .unwrap_or_else(|| runtime_model_selection_label(&selection.model))
}

/// The account a selection runs as, named for a tooltip.
///
/// The catalogue's own auth-source label is the name the reader gave the
/// Provider Profile; a selection the catalogue has not described yet falls
/// back to the kind, as the chip's composed label does.
pub(in crate::app) fn runtime_selection_account_label(
    option: Option<&SessionRuntimeOption>,
    selection: &SessionRuntimeSelection,
) -> String {
    option
        .map(|option| {
            runtime_auth_source_selection_label(&selection.auth_source, &option.auth_source_label)
        })
        .unwrap_or_else(|| runtime_auth_source_placeholder_label(&selection.auth_source))
}

pub(in crate::app) fn runtime_provider_model_label(
    option: Option<&SessionRuntimeOption>,
    selection: &SessionRuntimeSelection,
) -> String {
    option
        .map(|option| {
            format!(
                "{}/{}",
                runtime_auth_source_selection_label(
                    &selection.auth_source,
                    &option.auth_source_label,
                ),
                option.model_label
            )
        })
        .unwrap_or_else(|| {
            // The catalogue normally carries this selection, so this is the
            // window between a switch being requested and the new catalogue
            // arriving. A route's auth-source id is `model_route_<hex>` and its
            // model id is the gateway address `group/<id>/<model>`; neither is
            // a name the reader chose, so the route's own label and the model
            // part are shown instead of the addresses.
            format!(
                "{}/{}",
                runtime_auth_source_placeholder_label(&selection.auth_source),
                runtime_model_selection_label(&selection.model)
            )
        })
}

/// The label a conversation mode is shown with, falling back to its raw id.
///
/// The catalogue is the only place a mode's human label lives; a selection the
/// catalogue no longer describes still has to be reported, so the id stands in
/// rather than the notice naming nothing.
pub(in crate::app) fn runtime_mode_label(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    selection: &SessionRuntimeSelection,
    mode_id: &str,
) -> String {
    catalog
        .and_then(|catalog| catalog_option_for(catalog, selection))
        .and_then(|option| option.modes.iter().find(|mode| mode.value == mode_id))
        .and_then(|mode| mode.label.clone())
        .unwrap_or_else(|| mode_id.to_string())
}

pub(in crate::app) fn runtime_reasoning_effort_label(
    catalog: Option<&SessionRuntimeOptionCatalog>,
    selection: &SessionRuntimeSelection,
    effort: &str,
) -> String {
    catalog
        .and_then(|catalog| catalog_option_for(catalog, selection))
        .and_then(|option| {
            option
                .reasoning_efforts
                .iter()
                .find(|candidate| candidate.value == effort)
        })
        .and_then(|candidate| candidate.label.clone())
        .unwrap_or_else(|| effort.to_string())
}

/// A name for an auth source that the catalogue has not described yet.
pub(in crate::app) fn runtime_auth_source_placeholder_label(
    auth_source: &RuntimeAuthSource,
) -> String {
    match auth_source {
        RuntimeAuthSource::AgentAccount { .. } => {
            locale::text("Agent account", "Agent 账户", "Agent 帳戶").to_string()
        }
        RuntimeAuthSource::ProviderProfile {
            provider_profile_id,
        } => provider_profile_id.as_str().to_string(),
        RuntimeAuthSource::ModelRoute { .. } => {
            locale::text("Route group", "路由组", "路由組").to_string()
        }
    }
}

pub(in crate::app) fn runtime_model_selection_label(model: &RuntimeModelSelection) -> String {
    match model {
        RuntimeModelSelection::Explicit { model_id } => {
            // A route model is addressed as `group/<id>/<model>`; only the
            // model part is a name.
            vibex_core::route_group_model_ref(model_id)
                .map(|parsed| parsed.model_id.to_string())
                .unwrap_or_else(|| model_id.clone())
        }
        RuntimeModelSelection::AgentDefault => locale::text(
            "Selected automatically by Agent",
            "由 Agent 自动选择",
            "由 Agent 自動選擇",
        )
        .to_string(),
    }
}

pub(in crate::app) fn runtime_model_selection_key(model: &RuntimeModelSelection) -> String {
    match model {
        RuntimeModelSelection::Explicit { model_id } => format!("model:{model_id}"),
        RuntimeModelSelection::AgentDefault => "agent-default".to_string(),
    }
}

pub(in crate::app) fn runtime_search_matches<'a>(
    normalized_query: &str,
    values: impl IntoIterator<Item = &'a str>,
) -> bool {
    normalized_query.is_empty()
        || values
            .into_iter()
            .any(|value| value.to_lowercase().contains(normalized_query))
}

/// Match rank of one model row: `0` label prefix, `1` label substring, `2` a
/// provider-name hit. `None` filters the row out.
///
/// Prefix beats substring so typing `glm` puts `GLM-5.2` above `Turbo-GLM`,
/// and an empty query matches everything at rank 1 (input order preserved).
pub(in crate::app) fn runtime_model_search_rank(
    normalized_query: &str,
    label: &str,
    provider: &str,
) -> Option<usize> {
    if normalized_query.is_empty() {
        return Some(1);
    }
    let label = label.to_lowercase();
    if label.starts_with(normalized_query) {
        return Some(0);
    }
    if label.contains(normalized_query) {
        return Some(1);
    }
    provider
        .to_lowercase()
        .contains(normalized_query)
        .then_some(2)
}

/// One provider group in the provider/model layer: a heading plus the models
/// it advertises, already filtered and ordered.
///
/// Rendering and keyboard navigation walk the same groups, so the arrow keys
/// and Enter can never disagree with what is on screen.
pub(in crate::app) struct RuntimeProviderGroup {
    pub(in crate::app) agent_id: AgentId,
    pub(in crate::app) source: RuntimeAuthSourceSummary,
    pub(in crate::app) source_label: String,
    pub(in crate::app) status: String,
    pub(in crate::app) can_authenticate: bool,
    pub(in crate::app) choices: Vec<RuntimeCascadeChoice>,
}

/// Build the visible provider groups for one query.
///
/// `agent_ids` is the Agent filter — one id normally, every enabled Agent in
/// the favorites view. `favorites_only` keeps just the starred Agent + source +
/// model triples. Providers, route groups, and their models are ordered by the
/// usage counts in `usage`, highest first; `route_group_order` breaks ties
/// between route groups so the Agent page's drag order still applies when two
/// routes have been used equally often.
#[allow(clippy::too_many_arguments)]
pub(in crate::app) fn runtime_provider_groups_for_query(
    catalog: &SessionRuntimeOptionCatalog,
    agent_ids: &[AgentId],
    query: &str,
    favorites_only: bool,
    favorites: &[RuntimeModelFavorite],
    preferred: Option<&SessionRuntimeSelection>,
    remembered: &[SessionRuntimeSelection],
    usage: &BTreeMap<String, u64>,
    route_group_order: &BTreeMap<String, i64>,
) -> Vec<RuntimeProviderGroup> {
    let query = normalized_session_search_query(query);
    let is_favorite = |agent_id: &AgentId, source: &RuntimeAuthSource, model_key: &str| {
        is_runtime_model_favorite(favorites, agent_id, source, model_key)
    };
    let mut groups = Vec::new();
    for agent_id in agent_ids {
        let mut sources = runtime_auth_sources_for_agent(catalog, agent_id);
        // Usage frequency leads; Agent accounts then provider profiles by name
        // break ties so an unused list still reads the same every time.
        sources.sort_by(|left, right| {
            runtime_auth_source_use_count(usage, agent_id, &right.source)
                .cmp(&runtime_auth_source_use_count(
                    usage,
                    agent_id,
                    &left.source,
                ))
                .then_with(|| {
                    (!matches!(left.kind, RuntimeAuthSourceKind::AgentAccount))
                        .cmp(&!matches!(right.kind, RuntimeAuthSourceKind::AgentAccount))
                })
                .then_with(|| left.label.cmp(&right.label))
                .then_with(|| left.source.cmp(&right.source))
        });
        for source in sources {
            let model_count = runtime_auth_source_model_count(catalog, agent_id, &source.source);
            if source.kind == RuntimeAuthSourceKind::ProviderProfile && model_count == 0 {
                continue;
            }
            let source_label = runtime_auth_source_display_label(&source);
            let source_matches =
                runtime_search_matches(&query, [source_label.as_str(), source.label.as_str()]);
            let mut ranked = Vec::new();
            let mut input_index = 0usize;
            for choice in
                runtime_model_choices(catalog, agent_id, &source.source, preferred, remembered)
            {
                let model_key = runtime_model_selection_key(&choice.selection.model);
                let favorite = is_favorite(agent_id, &source.source, &model_key);
                if favorites_only && !favorite {
                    continue;
                }
                let rank = if source_matches {
                    Some(1)
                } else {
                    runtime_model_search_rank(
                        &query,
                        &choice.label,
                        &runtime_model_selection_label(&choice.selection.model),
                    )
                };
                if let Some(rank) = rank {
                    // A search term outranks frequency, then the most-used
                    // triple leads, and catalogue order breaks the tie.
                    ranked.push((
                        rank,
                        std::cmp::Reverse(runtime_selection_use_count(usage, &choice.selection)),
                        input_index,
                        choice,
                    ));
                }
                input_index += 1;
            }
            ranked.sort_by_key(|(rank, usage, index, _)| (*rank, *usage, *index));
            let choices = ranked
                .into_iter()
                .map(|(_, _, _, choice)| choice)
                .collect::<Vec<_>>();
            // An Agent account group stays visible with no models so its
            // sign-in affordance remains reachable; provider profiles and the
            // favorites view drop empty groups.
            if choices.is_empty() && (favorites_only || !source_matches) {
                continue;
            }
            // The route's own shape travels on its options; a Provider has one
            // source and nothing to fail over to. The subtitle reads it, so it
            // is computed first.
            let member_count = choices
                .iter()
                .map(|choice| choice_option_member_count(catalog, &choice.selection))
                .max()
                .unwrap_or(1);
            let status = runtime_auth_source_status_label(&source, model_count, member_count);
            let can_authenticate = source.kind == RuntimeAuthSourceKind::AgentAccount
                && !matches!(
                    source.availability,
                    RuntimeAuthSourceAvailability::Available
                        | RuntimeAuthSourceAvailability::Verifying
                        | RuntimeAuthSourceAvailability::DiscoveringModels
                );
            groups.push(RuntimeProviderGroup {
                agent_id: agent_id.clone(),
                source,
                source_label,
                status,
                can_authenticate,
                choices,
            });
        }
    }
    // Frequency leads across every source kind. A tie falls back to the
    // established banding: Agent accounts and Providers before route groups,
    // with route groups following their saved drag order.
    groups.sort_by(|left, right| {
        runtime_auth_source_use_count(usage, &right.agent_id, &right.source.source)
            .cmp(&runtime_auth_source_use_count(
                usage,
                &left.agent_id,
                &left.source.source,
            ))
            .then_with(|| {
                runtime_provider_group_sort_key(left, route_group_order)
                    .cmp(&runtime_provider_group_sort_key(right, route_group_order))
            })
            .then_with(|| left.source_label.cmp(&right.source_label))
            .then_with(|| left.source.source.cmp(&right.source.source))
    });
    groups
}

/// Stable identity of one provider/route group inside the picker.
///
/// One Agent may expose an account, Providers, and routes at once, so the
/// source id alone is not unique across a favorites view that spans Agents.
pub(in crate::app) fn runtime_provider_group_key(group: &RuntimeProviderGroup) -> String {
    format!("{}:{}", group.agent_id.as_str(), group.source.source.id())
}

/// The brand mark of one provider or route heading.
///
/// A Provider's own metadata is not on the runtime summary, so the mark is
/// resolved from what the catalogue and the loaded Provider list do carry: the
/// vendor name, the default model, then the configured models. An Agent account
/// uses the Agent's mark, and a route keeps the branch glyph because it is a
/// composition rather than a vendor.
pub(in crate::app) fn runtime_provider_group_icon(
    group: &RuntimeProviderGroup,
    profiles: &[ProviderProfileSummary],
    cx: &App,
) -> AnyElement {
    let size = px(16.0);
    match group.source.kind {
        RuntimeAuthSourceKind::AgentAccount => {
            agent_brand_icon(group.agent_id.as_str(), size, None)
        }
        RuntimeAuthSourceKind::ModelRoute => new_session_selector_icon(
            "icons/vibex/directions.svg",
            theme::semantic_color("chart-1", cx.theme().is_dark()),
        ),
        RuntimeAuthSourceKind::ProviderProfile => {
            let profile = profiles
                .iter()
                .find(|profile| profile.id.as_str() == group.source.source.id());
            let default_model = profile.and_then(|profile| {
                profile.default_model.as_deref().or_else(|| {
                    profile
                        .configured_models
                        .first()
                        .map(|model| model.id.as_str())
                })
            });
            let candidates = [
                Some(group.source_label.as_str()),
                Some(group.source.label.as_str()),
                profile.map(|profile| profile.display_name.as_str()),
                default_model,
            ];
            candidates
                .into_iter()
                .flatten()
                .find_map(|candidate| {
                    model_brand_icon(candidate, size, Some(cx.theme().foreground.opacity(0.88)))
                })
                .unwrap_or_else(|| {
                    new_session_selector_icon(
                        "icons/vibex/database.svg",
                        theme::semantic_color("chart-2", cx.theme().is_dark()),
                    )
                })
        }
    }
}

/// The sort rank of one provider group.
///
/// Agent accounts and Providers keep `i64::MIN`, so they stay ahead of route
/// groups and keep their existing relative order. A route group with a saved
/// drag index uses it; one without an entry sorts last in name order.
pub(in crate::app) fn runtime_provider_group_sort_key(
    group: &RuntimeProviderGroup,
    route_group_order: &BTreeMap<String, i64>,
) -> i64 {
    if group.source.kind == RuntimeAuthSourceKind::ModelRoute {
        route_group_order
            .get(&format!(
                "{}:{}",
                group.agent_id.as_str(),
                group.source.source.id()
            ))
            .copied()
            .unwrap_or(i64::MAX)
    } else {
        i64::MIN
    }
}

/// Flatten the groups into the order the keyboard cursor walks.
pub(in crate::app) fn runtime_provider_group_choices(
    groups: &[RuntimeProviderGroup],
) -> Vec<RuntimeCascadeChoice> {
    groups
        .iter()
        .flat_map(|group| group.choices.iter().cloned())
        .collect()
}

// ---------------------------------------------------------------------------
// Provider/model menu surface tokens
// ---------------------------------------------------------------------------
//
// The floating menus share one recipe: a translucent wash for hover and for
// the keyboard cursor, a slightly stronger wash plus a 1px inset ring for the
// selection, and a hairline for the pane dividers. All four derive from
// `foreground` so they invert with the appearance.

/// Resting fill of a menu row or chip — invisible at rest, so a fade can start
/// from it without passing through grey.
pub(in crate::app) fn runtime_menu_rest_background(_cx: &App) -> Hsla {
    gpui::transparent_black()
}

/// Wash under the pointer.
pub(in crate::app) fn runtime_menu_highlight_background(cx: &App) -> Hsla {
    let alpha = if cx.theme().is_dark() { 0.08 } else { 0.05 };
    cx.theme().foreground.opacity(alpha)
}

/// Wash under the current selection. A touch stronger than the hover wash, so
/// the two read as different states when both are on screen.
pub(in crate::app) fn runtime_menu_selected_background(cx: &App) -> Hsla {
    let alpha = if cx.theme().is_dark() { 0.11 } else { 0.06 };
    cx.theme().foreground.opacity(alpha)
}

/// The selected row's outline, as an INSET shadow: gpui paints inset shadows
/// on top of the background, edges only, so the ring costs no layout and
/// cannot show through the translucent fill. A drop shadow would paint behind
/// the wash and read as a grey plate.
pub(in crate::app) fn runtime_menu_selected_shadows(cx: &App) -> Vec<BoxShadow> {
    let color = if cx.theme().is_dark() {
        cx.theme().foreground.opacity(0.09)
    } else {
        gpui::black().opacity(0.07)
    };
    vec![BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(1.0),
        inset: true,
    }]
}

/// Pane divider inside a floating menu.
pub(in crate::app) fn runtime_menu_hairline(cx: &App) -> Hsla {
    cx.theme().border
}

/// Entrance or exit motion for a provider/model popover panel.
///
/// The exit branch drops the panel's outer shadow so GPUI's per-primitive
/// opacity fade cannot expose a dark shadow slab through the translucent
/// surface, and lays an occluding overlay over the panel so dying rows cannot
/// take clicks or let stray presses reach what sits underneath.
pub(in crate::app) fn runtime_menu_motion(
    id: String,
    closing: Option<Instant>,
    panel: gpui::Stateful<Div>,
) -> AnyElement {
    match closing {
        Some(since) => motion::menu_out(
            SharedString::from(format!("{id}-out")),
            motion::exit_progress(since),
            panel
                .shadow_none()
                .relative()
                .child(div().absolute().inset_0().occlude()),
        )
        .into_any_element(),
        None => motion::menu_in(SharedString::from(id), panel).into_any_element(),
    }
}

/// A full-bleed divider between menu sections. The card is flush, so the
/// hairline already runs edge to edge without negative margins.
pub(in crate::app) fn runtime_menu_separator(cx: &App) -> AnyElement {
    div()
        .w_full()
        .h(px(1.0))
        .flex_none()
        .bg(runtime_menu_hairline(cx))
        .into_any_element()
}

/// The "Default" marker on a menu row: the value an unset selection settles on.
pub(in crate::app) fn runtime_menu_default_badge(cx: &App) -> AnyElement {
    div()
        .flex_none()
        .text_size(type_scale::menu_heading())
        .font_semibold()
        .text_color(cx.theme().muted_foreground.opacity(0.6))
        .child(locale::text("Default", "默认", "預設"))
        .into_any_element()
}

/// The reasoning level an unset selection settles on.
///
/// The catalog sorts the ladder shallow→deep, so its first entry is the
/// cheapest rather than the default. Agents that advertise a default do so by
/// name; when none is present the ladder's midpoint is the closest stand-in.
pub(in crate::app) fn runtime_default_reasoning_effort(
    choices: &[RuntimeCascadeChoice],
) -> Option<String> {
    const NAMED_DEFAULTS: [&str; 3] = ["xhigh", "high", "medium"];
    for candidate in NAMED_DEFAULTS {
        if let Some(choice) = choices.iter().find(|choice| choice.value == candidate) {
            return Some(choice.value.clone());
        }
    }
    choices.first().map(|choice| choice.value.clone())
}

/// The star toggle trailing a model row.
pub(in crate::app) fn runtime_menu_star_toggle(
    id: String,
    starred: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    owner: EntityId,
    cx: &App,
) -> AnyElement {
    let hover_key = format!("{id}:star");
    div()
        .id(SharedString::from(hover_key.clone()))
        .flex_none()
        .size(px(22.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(hover_blend(
            &hover_key,
            runtime_menu_rest_background(cx),
            runtime_menu_highlight_background(cx),
        ))
        .on_hover(hover_listener(owner, hover_key.clone()))
        .aria_label(if starred {
            locale::text("Unstar model", "取消收藏模型", "取消收藏模型")
        } else {
            locale::text("Star model", "收藏模型", "收藏模型")
        })
        // The row itself is clickable; starring must not also pick the model.
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            on_click(event, window, cx);
        })
        .child(
            Icon::new(if starred {
                IconName::StarFill
            } else {
                IconName::Star
            })
            .size(px(13.0))
            .text_color(if starred {
                cx.theme().warning
            } else {
                cx.theme().muted_foreground.opacity(0.45)
            }),
        )
        .into_any_element()
}

/// What a chip in the provider/model header row does when clicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum RuntimeAgentChipAction {
    /// Scope the list to starred models across every Agent.
    Favorites,
    /// Scope the list to one Agent.
    Agent(AgentId),
}

pub(in crate::app) fn wrap_runtime_provider_model_selection(
    index: usize,
    delta: isize,
    count: usize,
) -> usize {
    if count == 0 {
        return 0;
    }
    if delta < 0 {
        let steps = delta.unsigned_abs() % count;
        (index + count - steps) % count
    } else {
        index.saturating_add(delta as usize) % count
    }
}

/// The option a selection names, when the catalogue still carries it.
pub(in crate::app) fn catalog_option_for<'a>(
    catalog: &'a SessionRuntimeOptionCatalog,
    selection: &SessionRuntimeSelection,
) -> Option<&'a SessionRuntimeOption> {
    catalog.options.iter().find(|option| {
        option.selection.agent_id == selection.agent_id
            && option.selection.auth_source == selection.auth_source
            && option.selection.model == selection.model
    })
}

pub(in crate::app) fn choice_option_member_count(
    catalog: &SessionRuntimeOptionCatalog,
    selection: &SessionRuntimeSelection,
) -> usize {
    catalog_option_for(catalog, selection)
        .map(|option| option.member_count.max(1))
        .unwrap_or(1)
}

/// The one line a route's group heading shows.
///
/// Only a multi-source route says anything about its shape: the count tells the
/// reader it can fail over, which is the one thing worth promising. A route
/// with a single source has nothing to switch to, and what it *is* — a direct
/// route or a one-member group — describes how it reaches the gateway, which
/// the picker has no business putting in front of the reader. It gets the plain
/// model count every other source gets.
pub(in crate::app) fn runtime_route_subtitle(sources: usize, model_count: usize) -> String {
    let models = runtime_model_count_label(model_count);
    if sources > 1 {
        match locale::current_locale() {
            locale::ResolvedLocale::En => format!("{sources} sources · {models}"),
            locale::ResolvedLocale::ZhCn => format!("{sources} 个来源 · {models}"),
            locale::ResolvedLocale::ZhTw => format!("{sources} 個來源 · {models}"),
            _ => format!("{sources} sources · {models}"),
        }
    } else {
        models
    }
}

pub(in crate::app) fn runtime_auth_source_status_label(
    source: &RuntimeAuthSourceSummary,
    model_count: usize,
    route_member_count: usize,
) -> String {
    match source.availability {
        // A route's subtitle leads with how many sources back it, because that
        // is what tells the reader whether a stale Key heals itself. A direct
        // route says so instead of counting one source, which says nothing.
        RuntimeAuthSourceAvailability::Available
            if source.kind == RuntimeAuthSourceKind::ModelRoute =>
        {
            runtime_route_subtitle(route_member_count, model_count)
        }
        RuntimeAuthSourceAvailability::Available => runtime_model_count_label(model_count),
        RuntimeAuthSourceAvailability::RequiresAuthentication => {
            locale::text("Sign in", "需要登录", "需要登入").to_string()
        }
        RuntimeAuthSourceAvailability::Verifying => {
            locale::text("Verifying", "正在验证", "正在驗證").to_string()
        }
        RuntimeAuthSourceAvailability::DiscoveringModels => {
            locale::text("Loading models", "正在读取模型", "正在讀取模型").to_string()
        }
        RuntimeAuthSourceAvailability::TemporarilyUnavailable => {
            locale::text("Unavailable", "暂不可用", "暫不可用").to_string()
        }
        RuntimeAuthSourceAvailability::RequiresConfiguration => {
            locale::text("Configure", "需要配置", "需要設定").to_string()
        }
        RuntimeAuthSourceAvailability::Unsupported => {
            locale::text("Unsupported", "暂不支持", "暫不支援").to_string()
        }
    }
}

/// Axis a minimum-scroll reveal moves along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum RevealAxis {
    Horizontal,
    Vertical,
}

/// Overshoot between a child and its scroll viewport along one axis, or `None`
/// when the child is already fully visible. Child and viewport bounds are both
/// window coordinates captured in the same prepaint pass, so the overshoot can
/// be read off directly.
pub(in crate::app) fn scroll_reveal_delta(
    viewport: Bounds<Pixels>,
    child_bounds: Bounds<Pixels>,
    axis: RevealAxis,
) -> Option<Pixels> {
    let (child_start, child_end, viewport_start, viewport_end) = match axis {
        RevealAxis::Horizontal => (
            child_bounds.left(),
            child_bounds.right(),
            viewport.left(),
            viewport.right(),
        ),
        RevealAxis::Vertical => (
            child_bounds.top(),
            child_bounds.bottom(),
            viewport.top(),
            viewport.bottom(),
        ),
    };
    if child_start < viewport_start {
        Some(viewport_start - child_start)
    } else if child_end > viewport_end {
        Some(viewport_end - child_end)
    } else {
        None
    }
}

/// Scroll the provider/model list by the minimum amount needed to bring a row
/// into view. `ScrollAnchor::scroll_to` aligns the anchored row to the viewport
/// top, which makes arrow-key stepping feel like the list is jumping; a fully
/// visible row must keep the current scroll offset untouched. The offset is
/// applied on the next frame because the scroll container translates its
/// children from the handle offset that was current while this frame was being
/// laid out.
pub(in crate::app) fn scroll_row_into_view(
    handle: &ScrollHandle,
    row_bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let viewport = handle.bounds();
    if viewport.size.height <= px(0.0) {
        return;
    }
    let Some(delta_y) = scroll_reveal_delta(viewport, row_bounds, RevealAxis::Vertical) else {
        return;
    };
    let offset = handle.offset();
    let max_offset = handle.max_offset();
    let target = point(offset.x, (offset.y + delta_y).clamp(-max_offset.y, px(0.0)));
    let handle = handle.clone();
    window.on_next_frame(move |_, _| handle.set_offset(target));
}

/// Horizontal twin of [`scroll_row_into_view`] for the Agent logo row, so the
/// selected Agent is revealed with the minimum horizontal scroll and an already
/// visible chip leaves the offset untouched. A vertical wheel over the row
/// still scrolls it: GPUI maps an unused wheel axis onto the row's only
/// scrollable axis.
pub(in crate::app) fn scroll_chip_into_view(
    handle: &ScrollHandle,
    chip_bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let viewport = handle.bounds();
    if viewport.size.width <= px(0.0) {
        return;
    }
    let Some(delta_x) = scroll_reveal_delta(viewport, chip_bounds, RevealAxis::Horizontal) else {
        return;
    };
    let offset = handle.offset();
    let max_offset = handle.max_offset();
    let target = point((offset.x + delta_x).clamp(-max_offset.x, px(0.0)), offset.y);
    let handle = handle.clone();
    window.on_next_frame(move |_, _| handle.set_offset(target));
}

/// Reveals the selected Agent tab in the new-session horizontal bar once per
/// `(AgentId, index)` arrival.
///
/// Using [`ScrollHandle::scroll_to_item`] lets GPUI resolve the offset on the
/// very first frame from layout bounds (before the strip has ever been painted)
/// and leaves an already-visible tab untouched. Suppressing the scroll during an
/// active drag prevents reordering another tab from yanking the viewport away
/// from the pointer.
pub(in crate::app) fn reveal_new_session_agent_tab(
    revealed: &mut Option<(AgentId, usize)>,
    scroll: &ScrollHandle,
    selected: Option<(AgentId, usize)>,
    active_drag: bool,
) {
    if let Some(target) = selected {
        if revealed.as_ref() != Some(&target) {
            *revealed = Some(target.clone());
            if !active_drag {
                scroll.scroll_to_item(target.1);
            }
        }
    } else {
        *revealed = None;
    }
}

/// The words an empty search shows: the query echoed back, and the next step.
///
/// The list is filtered across Providers, so "the Provider is missing" and "the
/// spelling is off" look the same from inside an empty panel; naming both is
/// what makes the panel a dead end only for the user who stops reading.
pub(in crate::app) fn runtime_menu_search_empty_copy(query: &str) -> (String, &'static str) {
    (
        format!(
            "{} \u{201c}{query}\u{201d}",
            locale::text("No match for", "没有匹配", "沒有符合")
        ),
        locale::text(
            "Try a Provider name, or check whether that Provider has been added.",
            "试试供应商名，或检查是否已添加该供应商。",
            "試試供應商名稱，或檢查是否已新增該供應商。",
        ),
    )
}

/// What the grouped model list shows when a search matched nothing.
pub(in crate::app) fn runtime_menu_search_empty_state(query: &str, cx: &App) -> AnyElement {
    let (title, hint) = runtime_menu_search_empty_copy(query);
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_1()
        .px_3()
        .child(
            div()
                .text_size(type_scale::menu_body())
                .text_color(cx.theme().foreground.opacity(0.8))
                .child(title),
        )
        .child(
            div()
                .text_center()
                .text_size(type_scale::menu_subline())
                .text_color(cx.theme().muted_foreground.opacity(0.8))
                .child(hint),
        )
        .into_any_element()
}

pub(in crate::app) fn runtime_menu_empty_state(favorites_view: bool, cx: &App) -> AnyElement {
    let copy = if favorites_view {
        locale::text(
            "No starred models yet",
            "还没有收藏的模型",
            "還沒有收藏的模型",
        )
    } else {
        locale::text("No configuration", "暂无配置", "暫無配置")
    };
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .px_3()
        .text_size(type_scale::menu_body())
        .text_color(cx.theme().muted_foreground.opacity(0.6))
        .child(copy)
        .into_any_element()
}

pub(in crate::app) fn new_session_selector_icon(
    path: &'static str,
    color: gpui::Hsla,
) -> AnyElement {
    Icon::default()
        .path(path)
        .size(px(16.0))
        .text_color(color)
        .into_any_element()
}

pub(in crate::app) fn runtime_selector_dropdown_content(
    icon: AnyElement,
    selected_label: String,
    compact: bool,
    cx: &App,
) -> AnyElement {
    runtime_selector_dropdown_content_parts(icon, selected_label, None, compact, cx)
}

/// The control's label in two parts: the name that may truncate, and a suffix
/// that names the rest of the configuration and must not.
///
/// The run-configuration trigger reads "provider/model · thinking depth". When
/// one label carried both, a long model name ate the depth: the whole string
/// truncated from the right. The depth is the part that tells two otherwise
/// identical trigger labels apart, so it keeps its width and the model name —
/// the part a long name makes unreadable anyway — is the one that truncates.
/// With room to spare both are shown in full.
pub(in crate::app) fn runtime_selector_dropdown_content_parts(
    icon: AnyElement,
    selected_label: String,
    suffix: Option<String>,
    compact: bool,
    cx: &App,
) -> AnyElement {
    if compact {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(icon)
            .into_any_element()
    } else {
        let has_suffix = suffix.is_some();
        let content = h_flex()
            .min_w_0()
            .gap(px(6.0))
            .child(div().flex_none().child(icon))
            .child(div().min_w_0().truncate().child(selected_label))
            .when_some(suffix, |this, suffix| {
                this.child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_color(cx.theme().muted_foreground)
                        .child(suffix),
                )
            })
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(px(13.0))
                    .flex_none()
                    .text_color(cx.theme().muted_foreground),
            );
        // Without a suffix the row keeps its legacy sizing: it is as wide as
        // its label and the surrounding chip clips it. With a suffix the row
        // caps itself instead, so the flex layout shrinks the label and keeps
        // the suffix and the chevron at their full width.
        // The chip and its content box share one cap: the ghost button's
        // padding sits outside the content, and the density estimate reads the
        // same total so the bar's input is never credited with the chip's
        // width.
        let content = if has_suffix {
            content.max_w(px(COMPOSER_RUNTIME_CHIP_CONTENT_MAX_WIDTH))
        } else {
            content.flex_none()
        };
        content.into_any_element()
    }
}

pub(in crate::app) fn runtime_profile_count_label(count: usize) -> String {
    match locale::current_locale() {
        locale::ResolvedLocale::En => format!("{count} profiles"),
        locale::ResolvedLocale::ZhCn => format!("{count} 个配置"),
        locale::ResolvedLocale::ZhTw => format!("{count} 個設定"),
        _ => format!("{count} profiles"),
    }
}

pub(in crate::app) fn runtime_model_count_label(count: usize) -> String {
    match locale::current_locale() {
        locale::ResolvedLocale::En => format!("{count} models"),
        locale::ResolvedLocale::ZhCn => format!("{count} 个模型"),
        locale::ResolvedLocale::ZhTw => format!("{count} 個模型"),
        _ => format!("{count} models"),
    }
}

pub(in crate::app) fn sidebar_session_agent_id(
    persisted_agent_id: &AgentId,
    selected_desired_agent_id: Option<&AgentId>,
    cached_desired_agent_id: Option<&AgentId>,
) -> AgentId {
    selected_desired_agent_id
        .or(cached_desired_agent_id)
        .unwrap_or(persisted_agent_id)
        .clone()
}

pub(in crate::app) fn sidebar_agent_logo(identity: &str, active: bool, cx: &App) -> AnyElement {
    agent_brand_icon(
        identity,
        px(SIDEBAR_LOGO_DISPLAY_SIZE),
        Some(if active {
            cx.theme().sidebar_foreground.opacity(0.80)
        } else {
            cx.theme().sidebar_foreground.opacity(0.58)
        }),
    )
}

pub(in crate::app) fn sidebar_selected_count_label(
    locale: locale::ResolvedLocale,
    selected: usize,
    total: usize,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!("{selected}/{total} selected"),
        locale::ResolvedLocale::ZhCn | locale::ResolvedLocale::ZhTw => {
            format!("已选 {selected}/{total}")
        }
        _ => format!("{selected}/{total} selected"),
    }
}

/// The menu entry that turns a shift/ctrl selection into a group. The count is
/// in the label because the selection can be scrolled out of sight by the time
/// the menu is open.
pub(in crate::app) fn sidebar_group_creation_menu_label(
    locale: locale::ResolvedLocale,
    count: usize,
) -> String {
    sidebar_batch_menu_label(
        locale,
        locale::text("Create session group", "创建会话组", "建立會話組"),
        count,
    )
}

/// The menu label of a command a shift/ctrl selection widened to many rows.
///
/// The count names the scope the way the group item already does, so a menu
/// opened on a selection reads as one command over that many sessions.
pub(in crate::app) fn sidebar_batch_menu_label(
    locale: locale::ResolvedLocale,
    label: impl AsRef<str>,
    count: usize,
) -> String {
    let label = label.as_ref();
    match locale {
        locale::ResolvedLocale::En => format!("{label} ({count})"),
        locale::ResolvedLocale::ZhCn | locale::ResolvedLocale::ZhTw => {
            format!("{label}（{count}）")
        }
        _ => format!("{label} ({count})"),
    }
}

pub(in crate::app) fn sidebar_project_actions_label(
    locale: locale::ResolvedLocale,
    project_name: &str,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!("Project actions for {project_name}"),
        locale::ResolvedLocale::ZhCn => format!("{project_name} 的项目操作"),
        locale::ResolvedLocale::ZhTw => format!("{project_name} 的專案操作"),
        _ => format!("Project actions for {project_name}"),
    }
}

pub(in crate::app) fn sidebar_new_session_for_project_label(
    locale: locale::ResolvedLocale,
    project_name: &str,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!("New chat in {project_name}"),
        locale::ResolvedLocale::ZhCn => format!("在「{project_name}」中新建会话"),
        locale::ResolvedLocale::ZhTw => format!("在「{project_name}」中建立會話"),
        _ => format!("New chat in {project_name}"),
    }
}

pub(in crate::app) fn sidebar_new_session_for_folder_label(
    locale: locale::ResolvedLocale,
    folder_name: &str,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!("New chat in folder {folder_name}"),
        locale::ResolvedLocale::ZhCn => format!("在「{folder_name}」文件夹中新建会话"),
        locale::ResolvedLocale::ZhTw => format!("在「{folder_name}」資料夾中建立會話"),
        _ => format!("New chat in folder {folder_name}"),
    }
}

pub(in crate::app) fn sidebar_session_group_actions_label(
    locale: locale::ResolvedLocale,
    group_name: &str,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!("Actions for group {group_name}"),
        locale::ResolvedLocale::ZhCn => format!("「{group_name}」会话组操作"),
        locale::ResolvedLocale::ZhTw => format!("「{group_name}」會話組操作"),
        _ => format!("Actions for group {group_name}"),
    }
}

pub(in crate::app) fn sidebar_new_session_for_group_label(
    locale: locale::ResolvedLocale,
    group_name: &str,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!("New chat in group {group_name}"),
        locale::ResolvedLocale::ZhCn => format!("在「{group_name}」会话组中新建会话"),
        locale::ResolvedLocale::ZhTw => format!("在「{group_name}」會話組中建立會話"),
        _ => format!("New chat in group {group_name}"),
    }
}

pub(in crate::app) fn sidebar_delete_session_description(
    locale: locale::ResolvedLocale,
    title: &str,
) -> String {
    match locale {
        locale::ResolvedLocale::En => {
            format!("Delete \"{title}\"? This action cannot be undone.")
        }
        locale::ResolvedLocale::ZhCn => format!("删除「{title}」？此操作无法撤销。"),
        locale::ResolvedLocale::ZhTw => format!("刪除「{title}」？此操作無法復原。"),
        _ => {
            format!("Delete \"{title}\"? This action cannot be undone.")
        }
    }
}

/// Paints one state of a group pane's frame off the theme's `border` hairline.
///
/// The weight multiplies the token's alpha directly: `Hsla::opacity` clamps its
/// factor below 1, so a hover weight through it would silently hand back the
/// resting hairline. Hue and lightness stay the token's, which is what keeps
/// hover a brightening of the same line rather than a second colour on screen.
pub(in crate::app) fn session_group_pane_frame(border: Hsla, weight: f32) -> Hsla {
    Hsla {
        a: (border.a * weight).min(1.0),
        ..border
    }
}

/// The invisible band that keeps a split resize from selecting text.
///
/// A divider is a drag source, so the pointer leaves its nine-pixel grab area
/// on the first move and travels across the panes with the button down. The
/// window-level selection layer anchors a selection at the press regardless of
/// what the press was for, and while a drag is live it deliberately ignores the
/// pointer — so the selection is extended by the *next* moves after the button
/// comes back up, and a resize leaves a paragraph selected in the pane beside
/// the seam. Base only suppresses that for controls that ask, and the divider's
/// own hitbox cannot: it blocks the mouse, so no ancestor of it is in the
/// press's bubble path. This guard sits in front of the band instead — it does
/// not occlude, so the divider underneath still reads as hovered and still owns
/// the drag — and suppresses selection for the press.
///
/// `fraction` is the divider's position along the split's axis, from the shares
/// the layout stores, so the band lands on the seam without measuring the flex
/// pass.
pub(in crate::app) fn session_group_split_guard(
    split_id: &str,
    divider: usize,
    fraction: f32,
    direction: vibex_desktop_model::SplitDirection,
) -> AnyElement {
    let inset = SESSION_GROUP_SPLIT_GUARD_INSET;
    let fraction = fraction.clamp(0.0, 1.0);
    div()
        .id(SharedString::from(format!(
            "session-group-split-guard-{split_id}-{divider}"
        )))
        .absolute()
        .map(|band| match direction {
            vibex_desktop_model::SplitDirection::Horizontal => band
                .top_0()
                .bottom_0()
                .left(relative(fraction))
                .ml(px(-inset))
                .w(px(SESSION_GROUP_SPLIT_GUARD_WIDTH)),
            vibex_desktop_model::SplitDirection::Vertical => band
                .left_0()
                .right_0()
                .top(relative(fraction))
                .mt(px(-inset))
                .h(px(SESSION_GROUP_SPLIT_GUARD_WIDTH)),
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            gpui_base::GlobalState::suppress_text_selection(cx);
        })
        .into_any_element()
}

/// The half-pane hint shown while a session tab hovers a split edge.
pub(in crate::app) fn session_group_drop_overlay(
    region: SessionGroupPaneDropRegion,
    cx: &App,
) -> AnyElement {
    let accent = cx.theme().primary;
    div()
        .absolute()
        .map(|this| match region {
            SessionGroupPaneDropRegion::Right => {
                this.left(relative(0.5)).top_0().bottom_0().w(relative(0.5))
            }
            SessionGroupPaneDropRegion::Bottom => {
                this.top(relative(0.5)).left_0().right_0().h(relative(0.5))
            }
            SessionGroupPaneDropRegion::TabGroup | SessionGroupPaneDropRegion::Content => {
                this.inset_0()
            }
        })
        .bg(accent.opacity(0.15))
        .border_1()
        .border_color(accent.opacity(0.45))
        .into_any_element()
}

pub(in crate::app) fn sidebar_delete_group_description(
    locale: locale::ResolvedLocale,
    count: usize,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!(
            "Delete this session group and its {count} sessions? This action cannot be undone."
        ),
        locale::ResolvedLocale::ZhCn => {
            format!("将删除该会话组及其中的 {count} 个会话，此操作无法撤销。")
        }
        locale::ResolvedLocale::ZhTw => {
            format!("將刪除該會話組及其中的 {count} 個會話，此操作無法復原。")
        }
        _ => format!(
            "Delete this session group and its {count} sessions? This action cannot be undone."
        ),
    }
}

pub(in crate::app) fn sidebar_delete_sessions_title(
    locale: locale::ResolvedLocale,
    count: usize,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!("Delete {count} selected sessions?"),
        locale::ResolvedLocale::ZhCn => format!("删除选中的 {count} 个会话？"),
        locale::ResolvedLocale::ZhTw => format!("刪除選中的 {count} 個會話？"),
        _ => format!("Delete {count} selected sessions?"),
    }
}

pub(in crate::app) fn sidebar_delete_sessions_description(
    locale: locale::ResolvedLocale,
    count: usize,
) -> String {
    match locale {
        locale::ResolvedLocale::En => {
            format!("Delete {count} selected sessions? This action cannot be undone.")
        }
        locale::ResolvedLocale::ZhCn => {
            format!("将删除选中的 {count} 个会话，此操作无法撤销。")
        }
        locale::ResolvedLocale::ZhTw => {
            format!("將刪除選中的 {count} 個會話，此操作無法復原。")
        }
        _ => {
            format!("Delete {count} selected sessions? This action cannot be undone.")
        }
    }
}

pub(in crate::app) fn sidebar_delete_project_description(
    locale: locale::ResolvedLocale,
    project_name: &str,
) -> String {
    match locale {
        locale::ResolvedLocale::En => format!(
            "Remove \"{project_name}\" from Vibex? Project files stay on disk, and associated Vibex sessions are removed from the sidebar."
        ),
        locale::ResolvedLocale::ZhCn => format!(
            "从 Vibex 中移除「{project_name}」？不会删除磁盘上的项目文件，关联的 Vibex 会话会从侧栏移除。"
        ),
        locale::ResolvedLocale::ZhTw => format!(
            "從 Vibex 中移除「{project_name}」？不會刪除磁碟上的專案檔案，關聯的 Vibex 會話會從側欄移除。"
        ),
        _ => format!(
            "Remove \"{project_name}\" from Vibex? Project files stay on disk, and associated Vibex sessions are removed from the sidebar."
        ),
    }
}

pub(in crate::app) fn sidebar_session_state_label(
    state: AgentSessionState,
    strings: &'static Strings,
) -> Option<&'static str> {
    match state {
        AgentSessionState::NeedsInput => Some(strings.sidebar_state_pending),
        AgentSessionState::Error => Some(strings.sidebar_state_error),
        AgentSessionState::Archived => Some(strings.sidebar_state_archived),
        AgentSessionState::Idle
        | AgentSessionState::Initializing
        | AgentSessionState::Running
        | AgentSessionState::Closed => None,
    }
}

/// Whether a session was created or received a message on `today` in the local
/// time zone.
pub(in crate::app) fn sidebar_session_is_today(
    session: &AgentSession,
    today: chrono::NaiveDate,
) -> bool {
    let activity_at_ms = session.last_message_at_ms.max(session.created_at_ms);
    activity_at_ms > 0
        && chrono::DateTime::<chrono::Utc>::from_timestamp_millis(activity_at_ms)
            .is_some_and(|timestamp| timestamp.with_timezone(&chrono::Local).date_naive() == today)
}

/// Whether one session answers the filters the reader checked.
///
/// Checked posture filters form a union: a session stays visible when it
/// matches any one of them. [`SidebarSessionFilter::Today`] narrows the column
/// to sessions from today's local calendar day, and
/// [`SidebarSessionFilter::UserSessions`] / [`SidebarSessionFilter::BotSessions`]
/// narrow by Bot control & origin; both intersect with any checked posture
/// filters. No checked filter is the "All sessions" state and keeps every row.
///
/// `display_state` is resolved by the caller the way
/// [`VibexWorkbench::sidebar_session_row_state`] resolves it, so the filter and
/// the row can never disagree about whether a session is running, parked on the
/// reader or failed. `unread`, `pinned`, and `control` are passed in because
/// the status column draws them from sets only the shell holds in front of the
/// projection.
pub(in crate::app) fn sidebar_session_matches_filter(
    session: &AgentSession,
    filters: SidebarSessionFilters,
    display_state: AgentSessionState,
    unread: &BTreeSet<String>,
    pinned: &BTreeSet<String>,
    control: SidebarSessionControlKind,
) -> bool {
    sidebar_session_matches_filter_on_date(
        session,
        filters,
        display_state,
        unread,
        pinned,
        control,
        chrono::Local::now().date_naive(),
    )
}

pub(in crate::app) fn session_display_state_suppresses_unread(
    display_state: AgentSessionState,
) -> bool {
    matches!(
        display_state,
        AgentSessionState::Running
            | AgentSessionState::Initializing
            | AgentSessionState::NeedsInput
            | AgentSessionState::Error
    )
}

pub(in crate::app) fn sidebar_session_matches_filter_on_date(
    session: &AgentSession,
    filters: SidebarSessionFilters,
    display_state: AgentSessionState,
    unread: &BTreeSet<String>,
    pinned: &BTreeSet<String>,
    control: SidebarSessionControlKind,
    today: chrono::NaiveDate,
) -> bool {
    if !filters.narrowed() {
        return true;
    }
    if filters.contains(SidebarSessionFilter::Today) && !sidebar_session_is_today(session, today) {
        return false;
    }
    if filters.contains(SidebarSessionFilter::UserSessions) && !control.user_controlled {
        return false;
    }
    if filters.contains(SidebarSessionFilter::BotSessions) && !control.bot_created_or_controllable {
        return false;
    }
    let posture_filters = filters
        .without(SidebarSessionFilter::Today)
        .without(SidebarSessionFilter::UserSessions)
        .without(SidebarSessionFilter::BotSessions);
    if !posture_filters.narrowed() {
        return true;
    }
    // An initializing session has no row yet for the reader to watch, so it
    // reads as running here exactly as it does in the status column.
    let running = matches!(
        display_state,
        AgentSessionState::Running | AgentSessionState::Initializing
    );
    (posture_filters.contains(SidebarSessionFilter::Running) && running)
        || (posture_filters.contains(SidebarSessionFilter::WaitingForYou)
            && display_state == AgentSessionState::NeedsInput)
        || (posture_filters.contains(SidebarSessionFilter::Unread)
            && !session_display_state_suppresses_unread(display_state)
            && unread.contains(session.id.as_str()))
        || (posture_filters.contains(SidebarSessionFilter::Failed)
            && display_state == AgentSessionState::Error)
        || (posture_filters.contains(SidebarSessionFilter::Pinned)
            && pinned.contains(session.id.as_str()))
}

/// What a branch is holding back, in the sidebar's own words.
pub(in crate::app) struct SidebarHiddenBranch {
    /// The counts, as the one line a session row paints under its title.
    pub(in crate::app) line: String,
    /// Whether one of them is a session parked on the user.
    pub(in crate::app) asks_for_user: bool,
}

/// The line a session row owes the reader about the branch it is hiding.
///
/// The counts come from the ownership tree, so they describe the session's
/// subtree and not the row they hang under: a bare "0 running · 1 waiting"
/// beside an idle row reads as that row's own state, so only the counts that
/// carry information are painted, the sessions being counted are named in the
/// locales that have room for it, and the one that waits says who it waits on.
/// A count of zero is not news, and a branch with nothing running and nobody
/// waiting paints no line at all.
///
/// The waiting count leads: it is the one that asks the reader to act.
pub(in crate::app) fn sidebar_hidden_branch_summary(
    locale: locale::ResolvedLocale,
    active_descendants: usize,
    blocked_descendants: usize,
) -> Option<SidebarHiddenBranch> {
    let mut parts = Vec::new();
    if blocked_descendants > 0 {
        parts.push(format!(
            "{blocked_descendants} {}",
            locale::text_for(locale, "waiting for you", "等待用户", "等待使用者")
        ));
    }
    if active_descendants > 0 {
        parts.push(format!(
            "{active_descendants} {}",
            locale::text_for(locale, "running", "运行中", "執行中")
        ));
    }
    let counts = parts.join(" · ");
    (!counts.is_empty()).then(|| SidebarHiddenBranch {
        line: match locale {
            // English has no room for a leading label and needs none: "waiting
            // for you" already says whose branch is being counted.
            locale::ResolvedLocale::En => counts,
            locale::ResolvedLocale::ZhCn => format!("子会话：{counts}"),
            locale::ResolvedLocale::ZhTw => format!("子會話：{counts}"),
            _ => counts,
        },
        asks_for_user: blocked_descendants > 0,
    })
}

pub(in crate::app) fn sidebar_status_dot(color: Hsla) -> AnyElement {
    div()
        .size(px(8.0))
        .flex_none()
        .rounded_full()
        .bg(color)
        .into_any_element()
}

/// The call to action for a session the Agent parked on the user.
///
/// An approval or input request is not progress: a spinner would claim the
/// Agent is still working and a bare dot disappears among the other status
/// dots, so this state gets a glyph that reads as "answer me".
pub(in crate::app) fn sidebar_attention_glyph(cx: &App) -> Icon {
    sidebar_icon("icons/vibex/circle-question-mark.svg")
        .size(px(14.0))
        .flex_none()
        .text_color(cx.theme().warning)
}

pub(in crate::app) fn sidebar_attention_icon(
    id: String,
    tooltip: &'static str,
    cx: &App,
) -> AnyElement {
    div()
        .id(id)
        .size(px(16.0))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .tooltip(move |window, cx| Tooltip::new(tooltip).build(window, cx))
        .child(sidebar_attention_glyph(cx))
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SidebarWorkspaceStatus {
    Running,
    Error,
    NeedsInput,
    UnreadCompletion,
    Complete,
}

pub(in crate::app) fn sidebar_workspace_status(
    summary: vibex_desktop_model::WorkspaceAgentSummary,
    lifecycle_running: bool,
    lifecycle_error: bool,
    has_unread_completion: bool,
    awaiting_user: bool,
    turn_pending: bool,
) -> SidebarWorkspaceStatus {
    // A workspace holding a session that cannot move without the user is more
    // actionable than one that is merely busy, so the call to action wins over
    // the progress spinner.
    if awaiting_user || summary.needs_input > 0 {
        SidebarWorkspaceStatus::NeedsInput
    } else if summary.running > 0 || lifecycle_running || turn_pending {
        // `turn_pending` covers the window where the local dispatch is
        // optimistic and the summary still counts the session's previous
        // (possibly failed) state, so the workspace row agrees with the
        // session row it aggregates.
        SidebarWorkspaceStatus::Running
    } else if lifecycle_error || summary.failed > 0 {
        SidebarWorkspaceStatus::Error
    } else if has_unread_completion {
        SidebarWorkspaceStatus::UnreadCompletion
    } else {
        SidebarWorkspaceStatus::Complete
    }
}

/// The indicator an aggregate row shows for the sessions it stands for.
///
/// A workspace row and a collapsed group row answer the same question — "what
/// is the most actionable thing among my sessions" — so they draw it the same
/// way.
///
/// `auto_continue_enabled` recolors only the running mark, the same way a
/// session row's light pulse turns green when that session continues on its own.
/// The other states keep their own colors: the pulse is the one mark that says
/// "still working", so it is also the one mark that can say "and it will keep
/// going by itself".
pub(in crate::app) fn sidebar_aggregate_status_indicator(
    status: SidebarWorkspaceStatus,
    auto_continue_enabled: bool,
    cx: &App,
) -> AnyElement {
    match status {
        SidebarWorkspaceStatus::Running => ActivityIndicator::sidebar("sidebar-aggregate-activity")
            .color(if auto_continue_enabled {
                cx.theme().success
            } else {
                cx.theme().primary
            })
            .into_any_element(),
        SidebarWorkspaceStatus::Error => sidebar_status_dot(cx.theme().danger),
        SidebarWorkspaceStatus::NeedsInput => sidebar_attention_glyph(cx).into_any_element(),
        SidebarWorkspaceStatus::UnreadCompletion => sidebar_status_dot(cx.theme().success),
        SidebarWorkspaceStatus::Complete => {
            sidebar_status_dot(cx.theme().sidebar_foreground.opacity(0.28))
        }
    }
}

/// The compact state mark for one listed session, whatever lists it.
///
/// A sidebar row, a delegated child row and a session-group tab are the same
/// lane at three widths, so they resolve their marks from one projection: a
/// light pulse while the Agent works, the attention glyph while it is parked on
/// the user, a dot for the states a dot can carry. `id` scopes the pulse — the
/// one mark with motion — so several listed sessions animate independently.
pub(in crate::app) fn session_status_mark_for(
    id: impl Into<ElementId>,
    state: AgentSessionState,
    auto_continue_enabled: bool,
    cx: &App,
) -> AnyElement {
    match state {
        AgentSessionState::Running | AgentSessionState::Initializing => {
            ActivityIndicator::sidebar(id)
                .color(if auto_continue_enabled {
                    cx.theme().success
                } else {
                    cx.theme().primary
                })
                .into_any_element()
        }
        AgentSessionState::NeedsInput => sidebar_attention_glyph(cx).into_any_element(),
        AgentSessionState::Error => sidebar_status_dot(cx.theme().danger),
        AgentSessionState::Archived | AgentSessionState::Closed => {
            sidebar_status_dot(cx.theme().sidebar_foreground.opacity(0.35))
        }
        AgentSessionState::Idle => sidebar_status_dot(cx.theme().success.opacity(0.78)),
    }
}

/// Whether a session's state earns a mark at all, and which one.
///
/// [`session_status_mark_for`] answers *every* state with a mark, an idle one
/// included. That is the wrong question for a lane: a session that simply
/// finished is not reporting a state, it is reporting its hour, and a green dot
/// beside it reads as news the row never meant to announce. The row has always
/// applied that gate; the session-group tab used to skip it and wear the idle
/// dot the drawer never draws.
///
/// Both lanes now resolve through this one function: the attention glyph while
/// the Agent is parked on the user, the row's mark for a state that has one,
/// and nothing once the session has settled. `None` also covers an unread
/// completion and a failure, because those own their own marks in the column
/// rather than sharing the activity lane.
pub(in crate::app) fn sidebar_session_state_mark(
    prefix: &'static str,
    session_id: &str,
    display_state: AgentSessionState,
    auto_continue_enabled: bool,
    has_unread_completion: bool,
    needs_input_tooltip: &'static str,
    cx: &App,
) -> Option<AnyElement> {
    if display_state == AgentSessionState::NeedsInput {
        return Some(sidebar_attention_icon(
            format!("{prefix}-attention-{session_id}"),
            needs_input_tooltip,
            cx,
        ));
    }
    let has_error = display_state == AgentSessionState::Error;
    if has_unread_completion || has_error || display_state == AgentSessionState::Idle {
        return None;
    }
    Some(session_status_mark_for(
        format!("{prefix}-activity-{session_id}"),
        display_state,
        auto_continue_enabled,
        cx,
    ))
}

/// Projects the state a sidebar row shows.
///
/// A locally dispatched turn is optimistic, so the row may show progress before
/// the authority reports `Running`. That optimism must not hide a session the
/// authority already parked on the user: the Agent is not working, it is
/// waiting for an answer.
///
/// A stale `Error` snapshot is a different case. A session that failed and was
/// then asked to work again keeps the failed state until the authority admits
/// the new turn, and the submission can spend a long time preparing its runtime
/// first. The rest of the surface (the Composer's generation status and the
/// live timeline turn) already treats the local dispatch as running, so the row
/// must not contradict them with a failure dot that no longer applies.
pub(in crate::app) fn sidebar_session_display_state(
    persisted_state: AgentSessionState,
    locally_pending: bool,
) -> AgentSessionState {
    if locally_pending && persisted_state != AgentSessionState::NeedsInput {
        AgentSessionState::Running
    } else {
        persisted_state
    }
}

pub(in crate::app) fn format_sidebar_session_time(
    timestamp_ms: i64,
    locale: locale::ResolvedLocale,
    strings: &'static Strings,
) -> String {
    let Some(local_time) = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(timestamp_ms)
        .map(|timestamp| timestamp.with_timezone(&chrono::Local).naive_local())
    else {
        return String::new();
    };
    format_sidebar_session_time_at(
        local_time,
        chrono::Local::now().naive_local(),
        locale,
        strings,
    )
}

pub(in crate::app) fn format_sidebar_session_time_at(
    local_time: chrono::NaiveDateTime,
    now: chrono::NaiveDateTime,
    locale: locale::ResolvedLocale,
    strings: &'static Strings,
) -> String {
    let days = now
        .date()
        .signed_duration_since(local_time.date())
        .num_days();
    if days <= 0 {
        return local_time.format("%H:%M").to_string();
    }
    if days == 1 {
        return strings.sidebar_yesterday.to_string();
    }
    if days < 7 {
        return match locale {
            locale::ResolvedLocale::En => format!("{days} days ago"),
            locale::ResolvedLocale::ZhCn => format!("{days} 天前"),
            locale::ResolvedLocale::ZhTw => format!("{days} 天前"),
            _ => format!("{days} days ago"),
        };
    }
    if days < 30 {
        let weeks = days / 7;
        return match locale {
            locale::ResolvedLocale::En => format!("{weeks} weeks ago"),
            locale::ResolvedLocale::ZhCn => format!("{weeks} 周前"),
            locale::ResolvedLocale::ZhTw => format!("{weeks} 週前"),
            _ => format!("{weeks} weeks ago"),
        };
    }
    local_time.format("%m/%d").to_string()
}

#[cfg(test)]
pub(in crate::app) fn project_workspace_matches_search(
    project: &ProjectRecord,
    workspace: &WorkspaceRecord,
    normalized_query: &str,
) -> bool {
    normalized_query.is_empty()
        || [&project.name, &project.root_path, &workspace.root_path]
            .into_iter()
            .any(|value| value.to_lowercase().contains(normalized_query))
}

/// The project a root belongs to, when the project row itself is not loaded
/// yet and only the session's root can name it.
pub(in crate::app) fn project_name_from_root(
    locale: locale::ResolvedLocale,
    workspace_root: &str,
) -> String {
    if vibex_core::workspace::is_temporary_session_root(std::path::Path::new(workspace_root)) {
        temporary_project_display_name(locale)
    } else {
        workspace_display_name(workspace_root)
    }
}

pub(in crate::app) fn workspace_display_name(workspace_root: &str) -> String {
    std::path::Path::new(workspace_root)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(workspace_root)
        .to_string()
}

/// What the temporary session project is called in the reader's language.
///
/// The authority names that project after its root directory, which is
/// `sessions` — a filesystem detail, not a name the reader chose. Every surface
/// that names the project says this instead, and it is deliberately the same
/// wording the new-session page's own temporary row uses, so the picker and the
/// sidebar agree on what the row is.
pub(in crate::app) fn temporary_project_display_name(locale: locale::ResolvedLocale) -> String {
    locale::text_for(locale, "Temporary session", "临时会话", "臨時會話").to_string()
}

/// The name a project is shown under.
///
/// Everything except the temporary session project is named by the reader's own
/// directory and is shown exactly as the authority recorded it.
pub(in crate::app) fn project_display_name(
    locale: locale::ResolvedLocale,
    project: &ProjectRecord,
) -> String {
    if project.is_temporary() && project.name == "sessions" {
        temporary_project_display_name(locale)
    } else {
        project.name.clone()
    }
}

/// The appearance a project draws with until the reader chooses one.
///
/// The rule itself lives beside the appearance type so the phone applies the
/// same one; the desktop only has to resolve which project the row is.
pub(in crate::app) fn sidebar_project_default_appearance(
    project: &ProjectRecord,
) -> SidebarProjectAppearance {
    SidebarProjectAppearance::default_for(project)
}

/// A caption button a client-side-decorated window can draw in its title bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowControl {
    Minimize,
    Maximize,
    Close,
}

impl WindowControl {
    pub(in crate::app) const fn element_id(self) -> &'static str {
        match self {
            Self::Minimize => "window-minimize",
            Self::Maximize => "window-maximize",
            Self::Close => "window-close",
        }
    }

    /// The system hit area Windows uses to run the caption command itself.
    pub(in crate::app) const fn area(self) -> WindowControlArea {
        match self {
            Self::Minimize => WindowControlArea::Min,
            Self::Maximize => WindowControlArea::Max,
            Self::Close => WindowControlArea::Close,
        }
    }
}

/// Which edge of the title bar a caption cluster sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowControlSide {
    Left,
    Right,
}

/// The platform whose caption conventions the window follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum WindowControlPlatform {
    Linux,
    Windows,
    Macos,
    Web,
}

/// The caption buttons Vibex draws, split by title-bar edge.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowControlLayout {
    pub(crate) left: Vec<WindowControl>,
    pub(crate) right: Vec<WindowControl>,
}

impl WindowControlLayout {
    /// The GNOME default order, used when the desktop expresses no preference.
    pub(in crate::app) fn right_trio() -> Self {
        Self {
            left: Vec::new(),
            right: vec![
                WindowControl::Minimize,
                WindowControl::Maximize,
                WindowControl::Close,
            ],
        }
    }

    /// Drops buttons the window cannot perform. Closing always survives: a
    /// window can be removed even when the platform advertises nothing else.
    pub(in crate::app) fn retain_supported(&mut self, capabilities: WindowControls) {
        let supported = |control: &WindowControl| match control {
            WindowControl::Minimize => capabilities.minimize,
            WindowControl::Maximize => capabilities.maximize,
            WindowControl::Close => true,
        };
        self.left.retain(supported);
        self.right.retain(supported);
    }
}

pub(in crate::app) fn current_window_control_platform() -> WindowControlPlatform {
    if cfg!(target_os = "macos") {
        WindowControlPlatform::Macos
    } else if cfg!(target_os = "windows") {
        WindowControlPlatform::Windows
    } else if cfg!(target_family = "wasm") {
        WindowControlPlatform::Web
    } else {
        WindowControlPlatform::Linux
    }
}

/// Parses a desktop caption layout such as `appmenu:close` or
/// `:minimize,maximize,close` (GTK's `gtk-decoration-layout`).
///
/// The value is `left:right`, where each side is a comma-separated list of
/// button names. `None` means the value is not a layout Vibex can honor and the
/// caller keeps the platform default. Slots Vibex has no equivalent for
/// (`icon`, `appmenu`, `menu`, `spacer*`) are skipped, because desktops append
/// their own slots to the layout.
pub(in crate::app) fn parse_window_control_layout(value: &str) -> Option<WindowControlLayout> {
    let (left, right) = value.split_once(':')?;
    Some(WindowControlLayout {
        left: parse_window_control_side(left),
        right: parse_window_control_side(right),
    })
}

pub(in crate::app) fn parse_window_control_side(value: &str) -> Vec<WindowControl> {
    value
        .split(',')
        .filter_map(|entry| match entry.trim() {
            "minimize" => Some(WindowControl::Minimize),
            "maximize" => Some(WindowControl::Maximize),
            "close" => Some(WindowControl::Close),
            _ => None,
        })
        .collect()
}

/// Decides which caption buttons the workbench draws, following whoever owns the
/// caption on this platform.
///
/// Vibex never duplicates decoration the platform already draws. macOS keeps its
/// AppKit traffic lights, and a Linux compositor that answered the
/// `xdg-decoration` negotiation with server-side decorations paints its own, so
/// both get nothing. Linux draws the buttons the desktop asked for only when the
/// compositor negotiated client-side decorations; Windows keeps the right-hand
/// trio because GPUI turns those into system hit areas (`WindowControlArea`)
/// rather than negotiating decoration ownership.
pub(in crate::app) fn resolve_window_controls(
    platform: WindowControlPlatform,
    client_decorated: bool,
    desktop_layout: Option<&str>,
    capabilities: WindowControls,
) -> WindowControlLayout {
    let mut layout = match platform {
        WindowControlPlatform::Macos | WindowControlPlatform::Web => WindowControlLayout::default(),
        WindowControlPlatform::Windows => WindowControlLayout::right_trio(),
        WindowControlPlatform::Linux => {
            if !client_decorated {
                WindowControlLayout::default()
            } else {
                desktop_layout
                    .and_then(parse_window_control_layout)
                    .unwrap_or_else(WindowControlLayout::right_trio)
            }
        }
    };
    layout.retain_supported(capabilities);
    layout
}

/// The caption layout for this window: the platform's ownership of the caption
/// plus, on Linux, the desktop's own button layout.
pub(in crate::app) fn window_control_layout(window: &Window) -> WindowControlLayout {
    #[cfg(target_os = "linux")]
    let desktop_layout = linux_window_control_layout();
    #[cfg(not(target_os = "linux"))]
    let desktop_layout: Option<String> = None;

    resolve_window_controls(
        current_window_control_platform(),
        matches!(window.window_decorations(), Decorations::Client { .. }),
        desktop_layout.as_deref(),
        window.window_controls(),
    )
}

/// Reads the desktop's caption layout from GTK, where GNOME, KDE, XFCE, and
/// `~/.config/gtk-3.0/settings.ini` publish it.
///
/// GTK settings may only be read on the thread that initialized GTK, so an
/// uninitialized or foreign thread falls back to the default order.
#[cfg(target_os = "linux")]
pub(in crate::app) fn linux_window_control_layout() -> Option<String> {
    use gtk::prelude::GtkSettingsExt as _;

    if !gtk::is_initialized() || !gtk::is_initialized_main_thread() {
        return None;
    }
    let layout = gtk::Settings::default()?.gtk_decoration_layout()?;
    let layout = layout.to_string();
    (!layout.trim().is_empty()).then_some(layout)
}

pub(in crate::app) fn window_control_icon(control: WindowControl, maximized: bool) -> IconName {
    match control {
        WindowControl::Minimize => IconName::Minus,
        WindowControl::Maximize if maximized => IconName::WindowRestore,
        WindowControl::Maximize => IconName::WindowMaximize,
        WindowControl::Close => IconName::Close,
    }
}

/// One caption cluster. Its border faces the window content, so the cluster
/// reads as attached to the edge it sits on.
pub(in crate::app) fn workbench_window_controls(
    side: WindowControlSide,
    controls: &[WindowControl],
    wide: bool,
    maximized: bool,
    transparent_bg: bool,
    window_radii: gpui::Corners<Pixels>,
    cx: &App,
) -> AnyElement {
    let control_width = if wide {
        TITLE_BAR_WIDE_WINDOW_CONTROL_WIDTH
    } else {
        TITLE_BAR_NARROW_WINDOW_CONTROL_WIDTH
    };
    let element_id = match side {
        WindowControlSide::Left => "window-controls-left",
        WindowControlSide::Right => "window-controls-right",
    };

    h_flex()
        .id(element_id)
        .h_full()
        .flex_none()
        .items_stretch()
        .when(side == WindowControlSide::Left, |this| {
            this.border_r_1().rounded_tl(window_radii.top_left)
        })
        .when(side == WindowControlSide::Right, |this| {
            this.border_l_1().rounded_tr(window_radii.top_right)
        })
        .border_color(cx.theme().border)
        .when(!transparent_bg, |this| this.bg(cx.theme().background))
        .children(controls.iter().map(|control| {
            window_control_button(*control, control_width, maximized, transparent_bg, cx)
        }))
        .into_any_element()
}

pub(crate) fn window_control_layout_for_onboarding(window: &Window) -> WindowControlLayout {
    window_control_layout(window)
}

pub(crate) fn render_onboarding_window_controls(
    side: WindowControlSide,
    controls: &[WindowControl],
    wide: bool,
    maximized: bool,
    cx: &App,
) -> AnyElement {
    let control_width = if wide {
        TITLE_BAR_WIDE_WINDOW_CONTROL_WIDTH
    } else {
        TITLE_BAR_NARROW_WINDOW_CONTROL_WIDTH
    };
    let element_id = match side {
        WindowControlSide::Left => "onboarding-window-controls-left",
        WindowControlSide::Right => "onboarding-window-controls-right",
    };

    h_flex()
        .id(element_id)
        .h_full()
        .flex_none()
        .items_stretch()
        .children(
            controls.iter().map(|control| {
                window_control_button(*control, control_width, maximized, false, cx)
            }),
        )
        .into_any_element()
}

pub(in crate::app) fn window_control_button(
    control: WindowControl,
    width: f32,
    maximized: bool,
    frosted_surface: bool,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let is_dark = theme.is_dark();
    let label = match control {
        WindowControl::Minimize => locale::text("Minimize", "最小化", "最小化"),
        WindowControl::Maximize if maximized => locale::text("Restore", "还原", "還原"),
        WindowControl::Maximize => locale::text("Maximize", "最大化", "最大化"),
        WindowControl::Close => locale::text("Close window", "关闭窗口", "關閉視窗"),
    };
    let closes_window = control == WindowControl::Close;
    let foreground = theme.foreground.opacity(0.7);
    let hover_background = if closes_window {
        theme.danger
    } else if frosted_surface {
        theme::sidebar_frosted_control_hover(is_dark)
    } else {
        theme.sidebar_accent
    };
    let hover_foreground = if closes_window {
        theme.danger_foreground
    } else {
        theme.sidebar_accent_foreground
    };
    let active_background = if closes_window {
        theme.danger
    } else if frosted_surface {
        theme::sidebar_frosted_control_surface(is_dark)
    } else {
        theme.sidebar_accent.opacity(0.8)
    };

    div()
        .id(control.element_id())
        .flex()
        .h_full()
        .w(px(width))
        .flex_none()
        .items_center()
        .justify_center()
        .text_color(foreground)
        .role(Role::Button)
        .aria_label(label)
        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
        .hover(move |style| style.bg(hover_background).text_color(hover_foreground))
        .active(move |style| style.bg(active_background).text_color(hover_foreground))
        .when(cfg!(target_os = "windows"), |this| {
            this.window_control_area(control.area())
        })
        .when(!cfg!(target_os = "windows"), |this| {
            this.on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                match control {
                    WindowControl::Minimize => window.minimize_window(),
                    WindowControl::Maximize => window.zoom_window(),
                    WindowControl::Close => window.remove_window(),
                }
            })
        })
        .child(Icon::new(window_control_icon(control, maximized)).size(px(16.0)))
        .into_any_element()
}

pub(in crate::app) fn context_window_usage_fraction(usage: &AgentTokenUsage) -> Option<f32> {
    let used = usage.context_window_used_tokens?;
    let size = usage.context_window_size_tokens?;
    if size == 0 {
        return None;
    }
    Some(((used as f64 / size as f64).clamp(0.0, 1.0)) as f32)
}

pub(in crate::app) fn cache_hit_fraction(usage: &AgentTokenUsage) -> Option<f32> {
    let raw_input = usage.input_tokens?;
    let cached = usage.cached_read_tokens?;
    let uncached_input = crate::usage::uncached_input_tokens_without_cache_double_count(
        raw_input,
        cached,
        usage.cached_write_tokens.unwrap_or(0),
        usage.output_tokens.unwrap_or(0),
        usage.total_tokens,
    );
    let total = uncached_input.saturating_add(cached);
    if total == 0 {
        return Some(0.0);
    }
    Some((cached as f64 / total as f64) as f32)
}

pub(in crate::app) fn token_usage_percent(fraction: f32) -> u32 {
    (fraction.clamp(0.0, 1.0) * 100.0).round() as u32
}

pub(in crate::app) fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}m", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

/// The width the status bar always reserves for the live generation rate.
///
/// The rate is redrawn every second, and a value crossing from two digits to
/// three used to widen the field, shoving every element after it left and
/// right. The widest rate the spelling below produces is `999.9 t/s`, so the
/// cell is sized once for five figures plus the unit and never resizes. It is
/// measured in rems because the text is: both scale with the reader's font
/// size, so the reservation stays right at every zoom.
pub(in crate::app) const AGENT_GENERATION_SPEED_WIDTH: gpui::Rems = gpui::rems(4.0);

/// The live generation rate, in the one spelling whose width never grows.
///
/// Three rules keep the field a fixed size: a rate of four digits or more
/// switches to the compact `1.2k` form instead of widening the bar, the cell
/// under it is right-aligned so a shorter rate grows leftwards, and the
/// figures are tabular so every digit shares one advance and the number does
/// not shimmy as it changes.
pub(in crate::app) fn format_generation_speed(speed: f32) -> String {
    let speed = speed.max(0.0);
    // `999.95` is where one decimal rounds up to four figures, so it is the
    // first rate that has to leave the wide form.
    if speed >= 999.95 {
        format!("{:.1}k t/s", speed / 1_000.0)
    } else {
        format!("{speed:.1} t/s")
    }
}

/// Tabular figures (`tnum`), so a changing number keeps one advance per digit.
pub(in crate::app) fn tabular_numerals() -> FontFeatures {
    crate::typography::tabular_numerals()
}

pub(in crate::app) const LONG_RESPONSE_TOC_MIN_BYTES: usize = 1_200;
pub(in crate::app) const LONG_RESPONSE_TOC_MIN_HEADINGS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct MarkdownTocHeading {
    pub(in crate::app) level: u8,
    pub(in crate::app) title: String,
    pub(in crate::app) byte_offset: usize,
}

/// Extracts ATX headings (`# `, `## `, `### `) from `markdown` while skipping
/// fenced code blocks (`` ``` `` / `~~~`) so code comments inside snippets
/// never pollute the outline.
pub(in crate::app) fn extract_markdown_toc_headings(markdown: &str) -> Vec<MarkdownTocHeading> {
    let mut headings = Vec::new();
    let mut in_fence: Option<char> = None;
    let mut byte_offset = 0usize;

    for line in markdown.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if let Some(fence_ch) = in_fence {
            if trimmed.starts_with(&fence_ch.to_string().repeat(3)) {
                in_fence = None;
            }
            byte_offset += line.len();
            continue;
        }
        if trimmed.starts_with("```") {
            in_fence = Some('`');
            byte_offset += line.len();
            continue;
        }
        if trimmed.starts_with("~~~") {
            in_fence = Some('~');
            byte_offset += line.len();
            continue;
        }
        let hash_count = trimmed.bytes().take_while(|b| *b == b'#').count();
        if (1..=3).contains(&hash_count) {
            let rest = &trimmed[hash_count..];
            if rest.starts_with(' ') || rest.starts_with('\t') {
                let title = rest.trim().trim_end_matches('#').trim();
                if !title.is_empty() {
                    headings.push(MarkdownTocHeading {
                        level: hash_count as u8,
                        title: title.to_string(),
                        byte_offset,
                    });
                }
            }
        }
        byte_offset += line.len();
    }

    headings
}

pub(in crate::app) fn render_assistant_markdown_toc_popover(
    row: &TimelineRow,
    cx: &mut Context<VibexWorkbench>,
) -> Option<AnyElement> {
    if row.body.len() < LONG_RESPONSE_TOC_MIN_BYTES {
        return None;
    }
    let headings = extract_markdown_toc_headings(&row.body);
    if headings.len() < LONG_RESPONSE_TOC_MIN_HEADINGS {
        return None;
    }
    let turn_id = row.turn_id.clone()?;
    let body_len = row.body.len().max(1) as f32;
    let count = headings.len();
    let trigger_label = match locale::current_locale() {
        locale::ResolvedLocale::ZhCn => format!("目录 ({count})"),
        locale::ResolvedLocale::ZhTw => format!("目錄 ({count})"),
        _ => format!("Outline ({count})"),
    };
    let entity = cx.weak_entity();
    let row_id = row.id.clone();

    let trigger = Button::new(SharedString::from(format!("markdown-toc-trigger:{row_id}")))
        .xsmall()
        .ghost()
        .compact()
        .h(px(22.0))
        .px_2()
        .icon(IconName::BookOpen)
        .label(trigger_label);

    Some(
        div()
            .flex_none()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Popover::new(SharedString::from(format!("markdown-toc-popover:{row_id}")))
                    .anchor(Anchor::TopRight)
                    .trigger(trigger)
                    .content(move |_, _window, cx| {
                        let mut list = v_flex()
                            .id(SharedString::from(format!("markdown-toc-list:{row_id}")))
                            .w(px(280.0))
                            .max_h(px(320.0))
                            .overflow_y_scrollbar()
                            .gap_0p5()
                            .p_1()
                            .scroll_gutter();
                        for (index, heading) in headings.iter().enumerate() {
                            let indent = match heading.level {
                                1 => px(6.0),
                                2 => px(16.0),
                                _ => px(26.0),
                            };
                            let fraction = (heading.byte_offset as f32 / body_len).clamp(0.0, 0.96);
                            let jump_turn_id = turn_id.clone();
                            let jump_entity = entity.clone();
                            list = list.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "markdown-toc-item:{row_id}:{index}"
                                    )))
                                    .w_full()
                                    .min_w_0()
                                    .pl(indent)
                                    .pr_2()
                                    .py_1()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .text_xs()
                                    .truncate()
                                    .when(heading.level == 1, |this| this.font_semibold())
                                    .text_color(if heading.level == 1 {
                                        cx.theme().foreground
                                    } else {
                                        cx.theme().muted_foreground
                                    })
                                    .hover(|style| {
                                        style
                                            .bg(theme::hover_wash(cx.theme().is_dark()))
                                            .text_color(cx.theme().foreground)
                                    })
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        cx.stop_propagation();
                                        let _ = jump_entity.update(cx, |this, cx| {
                                            this.scroll_to_timeline_turn_fraction(
                                                &jump_turn_id,
                                                fraction,
                                                cx,
                                            );
                                        });
                                    })
                                    .child(heading.title.clone()),
                            );
                        }
                        list
                    }),
            )
            .into_any_element(),
    )
}

/// The usage ring on the footer.
///
/// The ring is a readout, not a control: it draws at three quarters of the
/// button that carries it, in muted ink, so the footer's three instruments
/// read as one quiet group rather than three buttons of the same weight. The
/// centre is left empty — the percentage lives in the tooltip and the panel —
/// because a number inside a 22px ring at this size is unreadable and the ring
/// itself already says the fraction.
pub(in crate::app) fn render_cache_token_ring(
    usage: Option<&AgentTokenUsage>,
    size: f32,
    cx: &mut App,
) -> AnyElement {
    let is_dark = cx.theme().is_dark();
    let context_fraction = usage.and_then(context_window_usage_fraction);
    // `ProgressCircle` paints its track from the progress color at reduced
    // opacity, so the unreported state keeps the full muted-foreground tone to
    // leave a visible empty ring.
    let progress_color = match context_fraction {
        Some(fraction) if fraction > 0.9 => theme::semantic_color("destructive", is_dark),
        Some(fraction) if fraction >= 0.7 => theme::semantic_color("warning", is_dark),
        _ => theme::semantic_color("muted-foreground", is_dark),
    };
    let context_percent = context_fraction.unwrap_or(0.0).clamp(0.0, 1.0) * 100.0;
    div()
        .id("composer-cache-token-ring")
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .child(
            // The ring is asked for the square that paints
            // `COMPOSER_FOOTER_RING_SIZE`, not for the control's own square:
            // `ProgressCircle` draws at three quarters of the size it is given,
            // so the raw 22px seat used to land a 16.5px disc — the loudest mark
            // on a row of 14px glyphs instead of a peer of them.
            ProgressCircle::new("composer-cache-token-ring-progress")
                .size(px(COMPOSER_FOOTER_RING_SIZE / PROGRESS_CIRCLE_DRAWN_SCALE))
                .value(context_percent)
                .color(progress_color),
        )
        .into_any_element()
}

// Tauri parity: `MobilePairIcon` gradient stops oklch(0.7 0.24 25) / (0.84 0.22 90) /
// (0.76 0.22 150) / (0.72 0.22 220) converted to sRGB.
pub(in crate::app) const MOBILE_PAIR_GRADIENT: [u32; 4] = [0xff464a, 0xffc000, 0x00d55e, 0x00beff];
pub(in crate::app) const MOBILE_PAIR_GRADIENT_DURATION: Duration = Duration::from_millis(2400);

pub(in crate::app) fn mobile_pair_gradient_color(position: f32) -> Hsla {
    let wrapped = position.rem_euclid(MOBILE_PAIR_GRADIENT.len() as f32);
    let index = wrapped.floor() as usize % MOBILE_PAIR_GRADIENT.len();
    let next = (index + 1) % MOBILE_PAIR_GRADIENT.len();
    let fraction = wrapped.fract();
    let from = rgb(MOBILE_PAIR_GRADIENT[index]);
    let to = rgb(MOBILE_PAIR_GRADIENT[next]);
    Hsla::from(Rgba {
        r: from.r + (to.r - from.r) * fraction,
        g: from.g + (to.g - from.g) * fraction,
        b: from.b + (to.b - from.b) * fraction,
        a: 1.0,
    })
}

pub(in crate::app) fn composite_over(source: Hsla, destination: Hsla) -> Hsla {
    let source = Rgba::from(source);
    let destination = Rgba::from(destination);
    let alpha = source.a;
    Hsla::from(Rgba {
        r: source.r * alpha + destination.r * (1.0 - alpha),
        g: source.g * alpha + destination.g * (1.0 - alpha),
        b: source.b * alpha + destination.b * (1.0 - alpha),
        a: 1.0,
    })
}

pub(in crate::app) fn mobile_pair_icon(hovered: bool, cx: &App) -> AnyElement {
    // Tauri parity: 24-unit viewBox phone at 20px display size — outer bounds
    // 13.33 x 18.33, stroke 1.67, corner radius 2.5, dot centered near the bottom.
    let width = px(13.33);
    let height = px(18.33);
    let border = px(1.67);
    let radius = px(2.5);
    let dot_size = px(1.8);
    let dot_left = px((13.33 - 1.8) / 2.0);
    let dot_bottom = px(2.4);
    let foreground = cx.theme().foreground;
    if !hovered {
        return div()
            .relative()
            .w(width)
            .h(height)
            .rounded(radius)
            .border(border)
            .border_color(foreground.opacity(0.75))
            .child(
                div()
                    .absolute()
                    .bottom(px(2.4 - 1.67))
                    .left(px((13.33 - 1.8) / 2.0 - 1.67))
                    .size(dot_size)
                    .rounded_full()
                    .bg(foreground.opacity(0.75)),
            )
            .into_any_element();
    }
    // Hover: the border fades into a moving four-stop gradient (Tauri animates the
    // gradient transform over 2.4s). Simulated with a gradient-filled outer layer
    // and an interior filled with the ghost-hover background composited over the
    // title bar, leaving a 1.67px gradient ring.
    let hover_background = if cx.theme().is_dark() {
        cx.theme().secondary.lighten(0.1).opacity(0.8)
    } else {
        cx.theme().secondary.darken(0.1).opacity(0.8)
    };
    let interior = composite_over(hover_background, cx.theme().sidebar);
    div()
        .relative()
        .w(width)
        .h(height)
        .child(div().absolute().inset_0().rounded(radius).with_animation(
            "mobile-pair-gradient",
            motion::synced_repeating_animation(
                MOBILE_PAIR_GRADIENT_DURATION,
                REPEATING_ANIMATION_MAX_FPS,
            ),
            move |this, delta| {
                let position = delta * MOBILE_PAIR_GRADIENT.len() as f32;
                this.bg(linear_gradient(
                    135.0,
                    linear_color_stop(mobile_pair_gradient_color(position), 0.0),
                    linear_color_stop(mobile_pair_gradient_color(position + 1.0), 1.0),
                ))
            },
        ))
        .child(
            div()
                .absolute()
                .top(border)
                .left(border)
                .right(border)
                .bottom(border)
                .rounded(px(1.2))
                .bg(interior),
        )
        .child(
            div()
                .absolute()
                .bottom(dot_bottom)
                .left(dot_left)
                .size(dot_size)
                .rounded_full()
                .bg(foreground.opacity(0.9)),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
pub(in crate::app) trait SettingsSectionScopeExt {
    /// Exhaustive three-tier scope classification for every Settings section.
    ///
    /// - 7 Client-Local sections govern desktop-shell preferences and never
    ///   display an in-page instance picker.
    /// - 10 Instance-Scoped sections govern runtime authority state and show
    ///   the in-page `InstanceScopePicker` whenever remote instances exist.
    #[allow(dead_code)]
    fn scope_tier(self) -> ConfigScopeTier;
}

impl SettingsSectionScopeExt for SettingsSection {
    fn scope_tier(self) -> ConfigScopeTier {
        match self {
            Self::General
            | Self::Appearance
            | Self::Workbench
            | Self::Bot
            | Self::RepoHub
            | Self::Connections
            | Self::Speech
            | Self::Shortcuts
            | Self::Developer
            | Self::About => ConfigScopeTier::ClientLocal,
            Self::OperatorAccess
            | Self::Channels
            | Self::Session
            | Self::Archived
            | Self::HelperAi
            | Self::Terminal
            | Self::Browser
            | Self::Computer
            | Self::Phone
            | Self::ComputeWorkers
            | Self::Data => ConfigScopeTier::InstanceScoped,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct InstanceScopeOption {
    pub(in crate::app) runtime_id: String,
    pub(in crate::app) label: String,
    pub(in crate::app) is_local: bool,
    pub(in crate::app) is_online: bool,
    pub(in crate::app) os_kind: vibex_topbar_ui::RuntimeOsKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct InstanceScopePickerSnapshot {
    pub(in crate::app) visible: bool,
    pub(in crate::app) target_runtime_id: String,
    pub(in crate::app) target_label: String,
    pub(in crate::app) target_is_local: bool,
    pub(in crate::app) target_is_online: bool,
    pub(in crate::app) target_os_kind: vibex_topbar_ui::RuntimeOsKind,
    pub(in crate::app) options: Vec<InstanceScopeOption>,
}

impl Default for InstanceScopePickerSnapshot {
    fn default() -> Self {
        Self {
            visible: false,
            target_runtime_id: LOCAL_RUNTIME_ID.to_string(),
            target_label: String::new(),
            target_is_local: true,
            target_is_online: true,
            target_os_kind: vibex_topbar_ui::RuntimeOsKind::Unknown,
            options: Vec::new(),
        }
    }
}

pub(in crate::app) fn render_runtime_scope_icon(
    os_kind: vibex_topbar_ui::RuntimeOsKind,
    is_local: bool,
    is_online: bool,
    color: gpui::Hsla,
) -> AnyElement {
    let resolved_color = if is_online || is_local {
        color
    } else {
        color.opacity(0.6)
    };
    Icon::default()
        .path(runtime_os_icon_path(os_kind, is_local))
        .size(px(12.5))
        .text_color(resolved_color)
        .into_any_element()
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) enum ConnectionsProbeState {
    Idle,
    Probing(String),
    Added(String),
}

#[derive(Debug, Clone)]
pub(in crate::app) struct SshLogView {
    pub(in crate::app) profile_id: String,
    pub(in crate::app) text: String,
    pub(in crate::app) error: Option<String>,
    pub(in crate::app) loading: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum SettingsStorageUsageState {
    Unloaded,
    Loading,
    Ready(StorageUsage),
    Unavailable,
}

/// Where the host's Chromium-family profiles stand for the import dialog.
///
/// The scan reads the user's own browser directory, so it runs as its own task
/// and the dialog renders each phase: a request that silently showed an empty
/// list would read as "this machine has no browser profiles".
#[derive(Clone)]
pub(in crate::app) enum SettingsBrowserProfileSources {
    Unloaded,
    Loading,
    Ready(Vec<BrowserProfileSource>),
    /// The host cannot be asked -- a paired remote runtime, or a read failure.
    Unavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum NotificationKind {
    Completed,
    NeedsInput,
    Failed,
}

pub(in crate::app) fn timeline_notification_tone(kind: NotificationKind) -> NotificationType {
    match kind {
        NotificationKind::Completed => NotificationType::Success,
        NotificationKind::NeedsInput => NotificationType::Info,
        NotificationKind::Failed => NotificationType::Error,
    }
}

pub(in crate::app) fn agent_failure_body(agent_label: &str) -> String {
    match locale::current_locale() {
        locale::ResolvedLocale::En => format!("{agent_label} encountered an error"),
        locale::ResolvedLocale::ZhCn => format!("{agent_label} 出现错误"),
        locale::ResolvedLocale::ZhTw => format!("{agent_label} 出現錯誤"),
        _ => format!("{agent_label} encountered an error"),
    }
}

/// One session's Agent failure on the hint layer.
///
/// The card only says that the Agent failed. The diagnostics a reader would
/// paste somewhere else ride the copy button instead of a longer card or a
/// second one.
pub(in crate::app) fn agent_failure_hint(
    session_id: &str,
    agent_label: &str,
    detail: String,
) -> hint_layer::Hint {
    hint_notification(NotificationType::Error, agent_failure_body(agent_label))
        .id_for::<AgentFailureNotification>(session_id.to_string())
        .copy_text(detail)
}

/// What a batch's error items say: the stable code and the provider's own words,
/// one line per distinct error. `None` when the batch holds no error.
pub(in crate::app) fn timeline_failure_detail(events: &[&TimelineLiveEvent]) -> Option<String> {
    let mut lines = Vec::new();
    for event in events {
        if let TimelinePayload::Error(error) = &event.item.payload {
            let line = format!("{}: {}", error.code, error.message);
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

pub(in crate::app) fn timeline_notification_body(
    kind: Option<NotificationKind>,
    agent_label: &str,
) -> Option<String> {
    let locale = locale::current_locale();
    match kind {
        Some(NotificationKind::Failed) => Some(agent_failure_body(agent_label)),
        Some(NotificationKind::NeedsInput) => Some(match locale {
            locale::ResolvedLocale::En => format!("{agent_label} needs your confirmation"),
            locale::ResolvedLocale::ZhCn => format!("{agent_label} 需要你确认内容"),
            locale::ResolvedLocale::ZhTw => format!("{agent_label} 需要你確認內容"),
            _ => format!("{agent_label} needs your confirmation"),
        }),
        Some(NotificationKind::Completed) => Some(match locale {
            locale::ResolvedLocale::En => format!("{agent_label} completed work"),
            locale::ResolvedLocale::ZhCn | locale::ResolvedLocale::ZhTw => {
                format!("{agent_label} 工作完成")
            }
            _ => format!("{agent_label} completed work"),
        }),
        None => None,
    }
}

/// Splits a batch into the events past `previous` (the session's last announced
/// sequence) and the watermark that batch advances to. The live event stream
/// and the polling fallback both deliver the same committed item, so only the
/// first delivery is past the mark.
pub(in crate::app) fn new_timeline_notification_events(
    events: &[TimelineLiveEvent],
    previous: Option<i64>,
) -> (Vec<&TimelineLiveEvent>, Option<i64>) {
    let max_sequence = events.iter().map(|event| event.sequence).max();
    let fresh = events
        .iter()
        .filter(|event| previous.is_none_or(|previous| event.sequence > previous))
        .collect();
    let watermark = match (previous, max_sequence) {
        (Some(previous), Some(max_sequence)) => Some(previous.max(max_sequence)),
        (None, max_sequence) => max_sequence,
        (previous, None) => previous,
    };
    (fresh, watermark)
}

pub(in crate::app) fn timeline_notification_kind(
    events: &[&TimelineLiveEvent],
    preferences: &DesktopBehaviorUiState,
) -> Option<NotificationKind> {
    if preferences.notify_agent_failed
        && events
            .iter()
            .any(|event| matches!(event.item.payload, TimelinePayload::Error(_)))
    {
        return Some(NotificationKind::Failed);
    }
    if preferences.notify_agent_needs_input
        && events.iter().any(|event| {
            matches!(
                &event.item.payload,
                TimelinePayload::PermissionRequest(_)
                    | TimelinePayload::ElicitationRequest(_)
                    | TimelinePayload::UiSurface(vibex_core::UiSurfacePayload {
                        status: vibex_core::UiSurfaceStatus::Waiting,
                        ..
                    })
            )
        })
    {
        return Some(NotificationKind::NeedsInput);
    }
    (preferences.notify_agent_completed
        && events.iter().any(|event| {
            matches!(
                &event.item.payload,
                TimelinePayload::AgentMessage(message) if message.is_final
            )
        }))
    .then_some(NotificationKind::Completed)
}

pub(in crate::app) const FOUNDATION_SHORTCUTS: &[(&str, &str)] = &[
    ("new_session", "cmd-n"),
    ("toggle_sidebar", "cmd-b"),
    ("toggle_preview", "cmd-shift-e"),
    ("toggle_right_rail", "cmd-shift-r"),
    ("toggle_composer_mode", "cmd-shift-t"),
    ("rephrase_composer_draft", "cmd-shift-i"),
    ("open_settings", "cmd-,"),
    ("open_runtime_manager", "cmd-shift-o"),
    ("open_conversation_find", "cmd-f"),
    ("open_command_palette", "cmd-k"),
    ("retry_runtime", "cmd-r"),
    ("save_active_file", "cmd-s"),
    ("goto_line_in_editor", "ctrl-g"),
    ("navigate_back", "alt-left"),
    ("navigate_forward", "alt-right"),
    ("undo_image_edit", UNDO_IMAGE_EDIT_SHORTCUT),
    ("redo_image_edit", REDO_IMAGE_EDIT_SHORTCUT),
    ("open_quick_open", "cmd-p"),
    ("focus_workspace_search", "cmd-shift-f"),
    ("open_document_outline", "cmd-shift-."),
    ("toggle_line_comment", "cmd-/"),
    ("format_active_file", "alt-shift-f"),
    ("zoom_editor_in", "cmd-="),
    ("zoom_editor_out", "cmd--"),
    ("zoom_editor_reset", "cmd-0"),
    ("send_selection_to_chat", "cmd-l"),
    ("split_session_right", "cmd-\\"),
    ("split_session_down", "cmd-shift-\\"),
    ("focus_next_session_pane", "cmd-alt-right"),
    ("focus_prev_session_pane", "cmd-alt-left"),
    ("close_session_pane", CLOSE_SESSION_PANE_SHORTCUT),
    ("toggle_bot_live_copilot", "cmd-shift-l"),
    ("toggle_bot_live_mute", "cmd-shift-m"),
];

// Closing a pane of an ad-hoc split: Ctrl+Alt+W, and Cmd+Ctrl+W on macOS, where an
// Option-letter chord types a character instead.
#[cfg(target_os = "macos")]
pub(in crate::app) const CLOSE_SESSION_PANE_SHORTCUT: &str = "cmd-ctrl-w";
#[cfg(not(target_os = "macos"))]
pub(in crate::app) const CLOSE_SESSION_PANE_SHORTCUT: &str = "ctrl-alt-w";

// The image editor mirrors the text-input undo/redo chords so muscle memory carries over, and the
// text input itself binds `cmd-z` on macOS while every other platform binds `ctrl-z`.
#[cfg(target_os = "macos")]
pub(in crate::app) const UNDO_IMAGE_EDIT_SHORTCUT: &str = "cmd-z";
#[cfg(not(target_os = "macos"))]
pub(in crate::app) const UNDO_IMAGE_EDIT_SHORTCUT: &str = "ctrl-z";
#[cfg(target_os = "macos")]
pub(in crate::app) const REDO_IMAGE_EDIT_SHORTCUT: &str = "cmd-shift-z";
#[cfg(not(target_os = "macos"))]
pub(in crate::app) const REDO_IMAGE_EDIT_SHORTCUT: &str = "ctrl-shift-z";

/// The user-facing name of a foundation action.
///
/// One label serves the shortcuts settings page, the settings search results,
/// and the command palette's quick actions, so the same command cannot be named
/// two different things in two places. Every entry is localized — an English
/// label here would surface as mixed-language copy on an otherwise translated
/// page.
pub(in crate::app) fn shortcut_action_label(
    action: &str,
    strings: &'static Strings,
) -> &'static str {
    let locale = strings.locale;
    match action {
        "new_session" => locale::text_for(locale, "New session", "新建会话", "新增工作階段"),
        "toggle_sidebar" => locale::text_for(locale, "Toggle sidebar", "切换侧栏", "切換側邊欄"),
        "toggle_preview" => locale::text_for(locale, "Toggle editor", "切换编辑器", "切換編輯器"),
        "toggle_right_rail" => {
            locale::text_for(locale, "Toggle right rail", "切换右侧栏", "切換右側欄")
        }
        "toggle_composer_mode" => locale::text_for(
            locale,
            "Toggle conversation / terminal",
            "切换对话/终端模式",
            "切換對話/終端機模式",
        ),
        "rephrase_composer_draft" => locale::text_for(
            locale,
            "Rephrase draft with Helper AI",
            // The shortcuts page keeps its Chinese labels free of Latin
            // letters, so these name the action without the "AI" acronym.
            "改写输入框草稿",
            "改寫輸入框草稿",
        ),
        "open_settings" => locale::text_for(locale, "Open settings", "打开设置", "開啟設定"),
        "open_runtime_manager" => {
            locale::text_for(locale, "Open runtimes", "打开运行时", "開啟執行階段")
        }
        "open_conversation_find" => locale::text_for(
            locale,
            "Find in conversation",
            "在当前会话中查找",
            "在目前會話中尋找",
        ),
        "open_command_palette" => locale::text_for(locale, "Global search", "全局搜索", "全域搜尋"),
        "retry_runtime" => locale::text_for(locale, "Retry runtime", "重试运行时", "重試執行階段"),
        "save_active_file" => {
            locale::text_for(locale, "Save active file", "保存当前文件", "儲存目前檔案")
        }
        "goto_line_in_editor" => {
            locale::text_for(locale, "Go to line in editor", "跳转到行", "跳轉到行")
        }
        "navigate_back" => locale::text_for(locale, "Navigate back", "后退", "返回"),
        "navigate_forward" => locale::text_for(locale, "Navigate forward", "前进", "前進"),
        "undo_image_edit" => {
            locale::text_for(locale, "Undo image edit", "撤销图片编辑", "復原圖片編輯")
        }
        "redo_image_edit" => {
            locale::text_for(locale, "Redo image edit", "重做图片编辑", "重做圖片編輯")
        }
        "open_quick_open" => {
            locale::text_for(locale, "Quick open file", "快速打开文件", "快速開啟檔案")
        }
        "focus_workspace_search" => {
            locale::text_for(locale, "Search in files", "在文件中搜索", "在檔案中搜尋")
        }
        "open_document_outline" => locale::text_for(
            locale,
            "Go to symbol in file",
            "跳转到文件符号",
            "跳轉到檔案符號",
        ),
        "toggle_line_comment" => {
            locale::text_for(locale, "Toggle line comment", "切换行注释", "切換行註解")
        }
        "format_active_file" => locale::text_for(
            locale,
            "Format active file",
            "格式化当前文件",
            "格式化目前檔案",
        ),
        "zoom_editor_in" => {
            locale::text_for(locale, "Zoom editor in", "放大编辑器字号", "放大編輯器字型")
        }
        "zoom_editor_out" => locale::text_for(
            locale,
            "Zoom editor out",
            "缩小编辑器字号",
            "縮小編輯器字型",
        ),
        "zoom_editor_reset" => locale::text_for(
            locale,
            "Reset editor zoom",
            "重置编辑器字号",
            "重設編輯器字型",
        ),
        "send_selection_to_chat" => locale::text_for(
            locale,
            "Send selection to chat",
            "发送选中内容到对话",
            "傳送選取內容到對話",
        ),
        "split_session_right" => {
            locale::text_for(locale, "Split pane right", "向右分屏", "向右分割")
        }
        "split_session_down" => locale::text_for(locale, "Split pane down", "向下分屏", "向下分割"),
        "focus_next_session_pane" => locale::text_for(
            locale,
            "Focus next split pane",
            "聚焦下一个分屏",
            "聚焦下一個分割",
        ),
        "focus_prev_session_pane" => locale::text_for(
            locale,
            "Focus previous split pane",
            "聚焦上一个分屏",
            "聚焦上一個分割",
        ),
        "close_session_pane" => {
            locale::text_for(locale, "Close split pane", "关闭分屏面板", "關閉分割面板")
        }
        "toggle_bot_live_copilot" => locale::text_for(
            locale,
            "Toggle Bot SayGo",
            "切换 Bot SayGo",
            "切換 Bot SayGo",
        ),
        "toggle_bot_live_mute" => locale::text_for(
            locale,
            "Toggle Bot SayGo mute",
            "切换 Bot SayGo 静音",
            "切換 Bot SayGo 靜音",
        ),
        _ => locale::text_for(locale, "Shortcut", "快捷键", "快速鍵"),
    }
}

/// The group a foundation action belongs to, shown as the row's supporting line.
///
/// "Vibex" is the fallback for an action this table has not classified; it is a
/// product name rather than a category, so it stays untranslated.
#[cfg(test)]
pub(in crate::app) fn shortcut_action_group(
    action: &str,
    strings: &'static Strings,
) -> &'static str {
    let locale = strings.locale;
    let navigation = || locale::text_for(locale, "Navigation", "导航", "導覽");
    match action {
        "toggle_sidebar"
        | "toggle_preview"
        | "toggle_right_rail"
        | "open_runtime_manager"
        | "split_session_right"
        | "split_session_down"
        | "focus_next_session_pane"
        | "focus_prev_session_pane"
        | "close_session_pane" => locale::text_for(locale, "Workbench", "工作台", "工作台"),
        "toggle_composer_mode" | "rephrase_composer_draft" => {
            locale::text_for(locale, "Composer", "输入框", "輸入框")
        }
        "new_session"
        | "open_settings"
        | "open_conversation_find"
        | "open_command_palette"
        | "open_quick_open"
        | "focus_workspace_search" => navigation(),
        "retry_runtime" => locale::text_for(locale, "Runtime", "运行时", "執行階段"),
        "save_active_file"
        | "goto_line_in_editor"
        | "open_document_outline"
        | "toggle_line_comment"
        | "format_active_file"
        | "zoom_editor_in"
        | "zoom_editor_out"
        | "zoom_editor_reset"
        | "send_selection_to_chat" => locale::text_for(locale, "Editor", "编辑器", "編輯器"),
        "navigate_back" | "navigate_forward" => navigation(),
        "undo_image_edit" | "redo_image_edit" => {
            locale::text_for(locale, "Image editor", "图片编辑器", "圖片編輯器")
        }
        "toggle_bot_live_copilot" | "toggle_bot_live_mute" => "Bot SayGo",
        _ => "Vibex",
    }
}

pub(in crate::app) fn effective_shortcut<'a>(
    overrides: &'a BTreeMap<String, String>,
    action: &str,
) -> Option<&'a str> {
    overrides.get(action).map(String::as_str).or_else(|| {
        FOUNDATION_SHORTCUTS
            .iter()
            .find(|(name, _)| *name == action)
            .map(|(_, key)| *key)
    })
}

pub(in crate::app) fn rebind_foundation_action(
    cx: &mut App,
    action: &str,
    previous: Option<&str>,
    current: Option<&str>,
) {
    if previous == current {
        return;
    }
    let mut bindings = Vec::new();
    if let Some(previous) = previous {
        push_shortcut_binding(
            &mut bindings,
            previous,
            Box::new(Unbind(action_name(action).into())),
            cx,
        );
    }
    if let Some(current) = current {
        bind_action(&mut bindings, current, action, false, cx);
    }
    cx.bind_keys(bindings);
}

pub(in crate::app) fn clear_shortcut_overrides(
    overrides: &mut BTreeMap<String, String>,
    cx: &mut App,
) {
    let previous = std::mem::take(overrides);
    for (action, default) in FOUNDATION_SHORTCUTS {
        let old_effective = effective_shortcut(&previous, action);
        rebind_foundation_action(cx, action, old_effective, Some(default));
    }
}

pub(in crate::app) fn connections_profile_id(alias: &str, now_ms: i64) -> String {
    let mut id = String::from("ssh-");
    for character in alias.chars().take(32) {
        if character.is_ascii_alphanumeric() || matches!(character, '_' | '-') {
            id.push(character);
        } else {
            id.push('_');
        }
    }
    id.push('-');
    id.push_str(&now_ms.to_string());
    id
}

/// The field set shared by the runtime detail's edit panel and the Connections
/// row's edit dialog.
///
/// Both edit the same `SshConnectionProfile`, so they read the same input
/// entities and render the same labels; only the surrounding surface differs.
/// What a detected data directory is, in the reader's language.
pub(in crate::app) fn runtime_home_kind_labels(
    kind: crate::ssh_connection::homes::RuntimeHomeKind,
) -> (&'static str, &'static str, &'static str) {
    use crate::ssh_connection::homes::RuntimeHomeKind as Kind;
    match kind {
        Kind::Managed => ("Independent data", "独立数据", "獨立資料"),
        Kind::DesktopStable => (
            "Desktop data · stable",
            "桌面端数据 · stable",
            "桌面端資料 · stable",
        ),
        Kind::DesktopRc => ("Desktop data · rc", "桌面端数据 · rc", "桌面端資料 · rc"),
        Kind::DesktopPreview => (
            "Desktop data · preview",
            "桌面端数据 · preview",
            "桌面端資料 · preview",
        ),
        Kind::DesktopLegacy => ("Desktop data · legacy", "旧版桌面端数据", "舊版桌面端資料"),
    }
}

/// Parses the runtime port typed in the WSL add dialog.
///
/// The server binds inside the distro as the logged-in user, so the useful
/// range is the unprivileged one. A value outside it fails here, with the same
/// sentence the dialog shows, rather than surfacing later as a permission or
/// launch error from inside WSL.
pub(in crate::app) fn parse_wsl_runtime_port(value: &str) -> Result<u16, String> {
    let port = value.trim().parse::<u16>().map_err(|_| {
        locale::text(
            "Enter a port number between 1024 and 65535.",
            "请输入 1024 到 65535 之间的端口号。",
            "請輸入 1024 到 65535 之間的連接埠號。",
        )
        .to_string()
    })?;
    if !(1024..=65535).contains(&port) {
        return Err(locale::text(
            "Enter a port number between 1024 and 65535.",
            "请输入 1024 到 65535 之间的端口号。",
            "請輸入 1024 到 65535 之間的連接埠號。",
        )
        .to_string());
    }
    Ok(port)
}

/// Formats byte progress for download and SSH upload status lines.
pub(in crate::app) fn format_transfer_progress(done: u64, total: u64) -> String {
    fn format_bytes(bytes: u64) -> String {
        const MB: f64 = 1024.0 * 1024.0;
        const KB: f64 = 1024.0;
        if bytes >= 1024 * 1024 {
            format!("{:.1} MB", bytes as f64 / MB)
        } else if bytes >= 1024 {
            format!("{:.0} KB", bytes as f64 / KB)
        } else {
            format!("{bytes} B")
        }
    }

    if total > 0 {
        let clamped = done.min(total);
        let pct = ((clamped as u128 * 100) / total as u128) as u64;
        format!(
            "{} / {} ({pct}%)",
            format_bytes(clamped),
            format_bytes(total)
        )
    } else {
        format_bytes(done)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app) struct ParsedManualSshTarget {
    pub(in crate::app) host: String,
    pub(in crate::app) user: Option<String>,
    pub(in crate::app) port: Option<u16>,
}

/// Parses a manually entered SSH target such as `user@host`, `user@host:2222`,
/// `host:2222`, `[::1]:2222`, or `host`.
pub(in crate::app) fn parse_manual_ssh_target(raw: &str) -> Result<ParsedManualSshTarget, String> {
    let invalid_target = || {
        locale::text(
            "Enter a valid SSH target such as user@host or host:2222.",
            "请输入有效的 SSH 目标，例如 user@host 或 host:2222。",
            "請輸入有效的 SSH 目標，例如 user@host 或 host:2222。",
        )
        .to_string()
    };
    let invalid_port = || {
        locale::text(
            "Enter a port number between 1 and 65535.",
            "请输入 1 到 65535 之间的端口号。",
            "請輸入 1 到 65535 之間的連接埠號。",
        )
        .to_string()
    };

    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(invalid_target());
    }

    let (user, host_port) = if let Some((user_part, rest)) = trimmed.split_once('@') {
        if user_part.is_empty()
            || user_part.len() > 64
            || user_part.starts_with('-')
            || rest.is_empty()
            || rest.contains('@')
            || !user_part
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | '$'))
        {
            return Err(invalid_target());
        }
        (Some(user_part.to_string()), rest)
    } else {
        (None, trimmed)
    };

    let (host, port) = if let Some(rest) = host_port.strip_prefix('[') {
        let Some((ipv6, after)) = rest.split_once(']') else {
            return Err(invalid_target());
        };
        if ipv6.is_empty() {
            return Err(invalid_target());
        }
        let port = if after.is_empty() {
            None
        } else if let Some(port_str) = after.strip_prefix(':') {
            let parsed = port_str.parse::<u16>().map_err(|_| invalid_port())?;
            if parsed == 0 {
                return Err(invalid_port());
            }
            Some(parsed)
        } else {
            return Err(invalid_target());
        };
        (format!("[{ipv6}]"), port)
    } else if let Some((host_part, port_str)) = host_port.rsplit_once(':') {
        if host_part.contains(':') {
            // Bare IPv6 literal without brackets (e.g. `::1`).
            (format!("[{host_port}]"), None)
        } else {
            let parsed = port_str.parse::<u16>().map_err(|_| invalid_port())?;
            if parsed == 0 {
                return Err(invalid_port());
            }
            (host_part.to_string(), Some(parsed))
        }
    } else {
        (host_port.to_string(), None)
    };

    if !crate::ssh_connection::command::host_is_valid(&host) {
        return Err(invalid_target());
    }

    Ok(ParsedManualSshTarget { host, user, port })
}

/// The address a paired runtime is shown under. The built-in Relay origin is
/// the same for every user, so a runtime reached only through it reads as
/// "Vibex Relay" rather than as if that endpoint were the peer's own host.
pub(in crate::app) fn runtime_address_label(credential: &DesktopRemoteCredential) -> String {
    credential.address_label().map_or_else(
        || locale::text("Vibex Relay", "Vibex 中继", "Vibex 中繼").to_string(),
        str::to_string,
    )
}

/// Recovery copy for pairing failures a reader can act on.
///
/// The raw transport sentence describes the protocol, so it stays in the
/// diagnostic path; the dialog shows what to do next instead.
pub(in crate::app) fn pairing_entry_error_copy(code: &str) -> Option<&'static str> {
    match code {
        "remote_pairing_code_invalid" | "remote_pairing_code_expired" => Some(locale::text(
            "That pairing code is wrong or has expired. Print a new one on the runtime.",
            "配对码不正确或已过期，请在运行时上重新生成。",
            "配對碼不正確或已過期，請在執行階段上重新產生。",
        )),
        "remote_pairing_link_invalid"
        | "remote_pairing_entry_invalid"
        | "remote_pairing_entry_untrusted"
        | "remote_pairing_fragment_invalid" => Some(locale::text(
            "That is not a Vibex pairing entry. Paste the whole line that starts with vibex://",
            "无法识别这段内容，请粘贴以 vibex:// 开头的完整一行。",
            "無法辨識這段內容，請貼上以 vibex:// 開頭的完整一行。",
        )),
        "remote_pairing_offer_expired" => Some(locale::text(
            "That pairing link has expired. Create a new one on the other desktop and paste it right away.",
            "配对链接已过期，请在另一台桌面端重新生成后立即粘贴。",
            "配對連結已過期，請在另一台桌面端重新產生後立即貼上。",
        )),
        "remote_pairing_relay_routing_invalid" => Some(locale::text(
            "That link's Relay route is incomplete. Create a new link on the other desktop.",
            "该链接的中继路由不完整，请在另一台桌面端重新生成链接。",
            "該連結的中繼路由不完整，請在另一台桌面端重新產生連結。",
        )),
        "remote_pairing_offer_already_claimed" => Some(locale::text(
            "That pairing link has already been used. Create a new one on the other desktop.",
            "该配对链接已被使用，请在另一台桌面端重新生成。",
            "該配對連結已被使用，請在另一台桌面端重新產生。",
        )),
        "remote_pairing_offer_canceled" => Some(locale::text(
            "That pairing link was canceled on the other desktop. Create a new one there.",
            "该配对链接已在另一台桌面端取消，请在那里重新生成。",
            "該配對連結已在另一台桌面端取消，請在那裡重新產生。",
        )),
        "remote_pairing_entry_route_mismatch" => Some(locale::text(
            "The other desktop doesn't offer that route any more. Create a new link there.",
            "另一台桌面端已不再提供该连接方式，请在那里重新生成链接。",
            "另一台桌面端已不再提供該連線方式，請在那裡重新產生連結。",
        )),
        "remote_secure_context_required" | "remote_url_invalid" => Some(locale::text(
            "The server address must be an HTTPS URL, or HTTP on this machine in a debug build.",
            "服务器地址必须是 HTTPS；调试版本中允许本机 HTTP。",
            "伺服器位址必須是 HTTPS；偵錯版本中允許本機 HTTP。",
        )),
        _ => None,
    }
}

pub(in crate::app) fn connection_diagnostic_title(
    kind: crate::ssh_connection::diagnostics::SshDiagnosticKind,
) -> &'static str {
    use crate::ssh_connection::diagnostics::SshDiagnosticKind;
    match kind {
        SshDiagnosticKind::MissingClient => locale::text(
            "SSH client not installed",
            "未安装 SSH 客户端",
            "未安裝 SSH 用戶端",
        ),
        SshDiagnosticKind::MissingSshd | SshDiagnosticKind::ConnectionRefused => {
            locale::text("SSH server unavailable", "SSH 服务不可用", "SSH 服務不可用")
        }
        SshDiagnosticKind::RemoteLoginDisabled => {
            locale::text("Remote Login is off", "远程登录未开启", "遠端登入未開啟")
        }
        SshDiagnosticKind::Authentication => {
            locale::text("SSH authentication failed", "SSH 认证失败", "SSH 驗證失敗")
        }
        SshDiagnosticKind::HostKeyUnknown => locale::text(
            "Host key is not trusted",
            "主机密钥未信任",
            "主機金鑰未信任",
        ),
        SshDiagnosticKind::HostKeyChanged => {
            locale::text("Host key changed", "主机密钥已变更", "主機金鑰已變更")
        }
        SshDiagnosticKind::Timeout => locale::text("SSH timed out", "SSH 超时", "SSH 逾時"),
        SshDiagnosticKind::Dns => locale::text("Host not found", "找不到主机", "找不到主機"),
        SshDiagnosticKind::Permission => {
            locale::text("Remote permission denied", "远端权限不足", "遠端權限不足")
        }
        SshDiagnosticKind::Disk => {
            locale::text("Not enough disk space", "磁盘空间不足", "磁碟空間不足")
        }
        SshDiagnosticKind::Glibc => locale::text(
            "Linux version is too old",
            "Linux 版本过旧",
            "Linux 版本過舊",
        ),
        SshDiagnosticKind::Port => locale::text(
            "Runtime port is busy",
            "运行时端口被占用",
            "執行階段連接埠被占用",
        ),
        SshDiagnosticKind::Start => {
            locale::text("Runtime did not start", "运行时未启动", "執行階段未啟動")
        }
        SshDiagnosticKind::Version => locale::text(
            "Runtime version is incompatible",
            "运行时版本不兼容",
            "執行階段版本不相容",
        ),
        SshDiagnosticKind::Tunnel => {
            locale::text("SSH tunnel failed", "SSH 隧道失败", "SSH 通道失敗")
        }
        SshDiagnosticKind::Pairing => locale::text("Pairing failed", "配对失败", "配對失敗"),
        SshDiagnosticKind::Upgrade => locale::text(
            "Runtime upgrade failed",
            "运行时升级失败",
            "執行階段升級失敗",
        ),
        SshDiagnosticKind::Wsl => locale::text("WSL is unavailable", "WSL 不可用", "WSL 無法使用"),
        SshDiagnosticKind::Unknown => {
            locale::text("SSH setup failed", "SSH 配置失败", "SSH 設定失敗")
        }
    }
}

pub(in crate::app) fn settings_section_label(section: SettingsSection) -> &'static str {
    match section {
        SettingsSection::General => locale::text("General", "常规", "一般"),
        SettingsSection::Appearance => locale::text("Appearance", "外观", "外觀"),
        SettingsSection::Workbench => locale::text("Workbench", "工作台", "工作台"),
        SettingsSection::Connections => {
            locale::text("Remote instances", "远程实例", "遠端執行個體")
        }
        SettingsSection::OperatorAccess => locale::text("External control", "外部控制", "外部控制"),
        SettingsSection::Channels => locale::text("IM channels", "IM 频道", "IM 頻道"),
        SettingsSection::Session => locale::text("Session", "会话", "會話"),
        SettingsSection::Archived => locale::text("Archived sessions", "已归档会话", "已封存會話"),
        SettingsSection::HelperAi => locale::text("Helper AI", "辅助 AI", "輔助 AI"),
        SettingsSection::Bot => locale::text("Bot", "Bot", "Bot"),
        SettingsSection::RepoHub => locale::text("Repo Hub", "仓库中心", "倉庫中心"),
        SettingsSection::Terminal => locale::text("Terminal", "终端", "終端機"),
        SettingsSection::Browser => locale::text("Browser", "浏览器", "瀏覽器"),
        SettingsSection::Computer => locale::text("Computer use", "电脑操作", "電腦操作"),
        SettingsSection::Phone => locale::text("Phone control", "手机控制", "手機控制"),
        SettingsSection::Speech => locale::text("Speech", "语音输入", "語音輸入"),
        SettingsSection::ComputeWorkers => locale::text("Compute workers", "计算节点", "運算節點"),
        SettingsSection::Shortcuts => locale::text("Shortcuts", "快捷键", "快速鍵"),
        SettingsSection::Data => locale::text("Data & Diagnostics", "数据与诊断", "資料與診斷"),
        SettingsSection::Developer => locale::text("Developer", "开发者", "開發者"),
        SettingsSection::About => locale::text("About", "关于", "關於"),
    }
}

pub(in crate::app) fn settings_locale_from_strings(strings: &'static Strings) -> SettingsLocale {
    SettingsLocale::from_shared(strings.locale.shared())
}

#[cfg(test)]
pub(in crate::app) fn settings_section_for_query(query: &str) -> Option<SettingsSection> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    // Keep "background" mapped to Appearance candidates rather than General close behavior.
    if query.eq_ignore_ascii_case("background") {
        return None;
    }
    vibex_settings_ui::search::section_for_query(query, SettingsLocale::En, true)
        .or_else(|| vibex_settings_ui::search::section_for_query(query, SettingsLocale::ZhCn, true))
        .or_else(|| vibex_settings_ui::search::section_for_query(query, SettingsLocale::ZhTw, true))
}

#[cfg(test)]
pub(in crate::app) fn settings_search_candidates(
    strings: &'static Strings,
) -> Vec<SettingsSearchCandidate> {
    vibex_settings_ui::search::settings_search_candidates(
        settings_locale_from_strings(strings),
        true,
    )
}

pub(in crate::app) fn settings_search_candidates_for_query(
    query: &str,
    strings: &'static Strings,
) -> Vec<SettingsSearchCandidate> {
    vibex_settings_ui::search::search_candidates_for_query(
        query,
        settings_locale_from_strings(strings),
        true,
    )
}

pub(in crate::app) fn settings_candidates_without_disabled_betas(
    candidates: Vec<SettingsSearchCandidate>,
    im_channels_beta: bool,
) -> Vec<SettingsSearchCandidate> {
    candidates
        .into_iter()
        .filter(|candidate| im_channels_beta || candidate.section != SettingsSection::Channels)
        .collect()
}

/// The palette's label for a quick action.
///
/// The foundation actions already carry localized labels in
/// [`shortcut_action_label`]; only the two the palette introduces on its own
/// need wording here.
pub(in crate::app) fn command_palette_action_label(
    action: &'static str,
    strings: &'static Strings,
) -> &'static str {
    match action {
        "pair_mobile_device" => strings.pair_mobile,
        other => shortcut_action_label(other, strings),
    }
}

/// Extra search terms for a quick action, on top of its label.
///
/// The English action name is always included, so a user typing `rail` finds
/// "Toggle right rail" even in a Chinese or Taiwanese locale where the label
/// carries no Latin words.
pub(in crate::app) fn command_palette_action_keywords(action: &'static str) -> Vec<&'static str> {
    let mut keywords = action.split('_').collect::<Vec<_>>();
    keywords.push(match action {
        "new_session" => "chat create",
        "pair_mobile_device" => "phone qr link",
        "open_settings" => "preferences",
        "open_runtime_manager" => "provider model auth",
        "open_conversation_find" => "find message",
        "toggle_sidebar" => "rail projects",
        "toggle_composer_mode" => "terminal shell",
        "toggle_preview" => "browser web editor",
        "toggle_right_rail" => "panel files git",
        "split_session_right" => "pane split horizontal column side beside",
        "split_session_down" => "pane split vertical row bottom below",
        "focus_next_session_pane" => "pane switch cycle next split",
        "focus_prev_session_pane" => "pane switch cycle previous split",
        "navigate_back" => "history previous",
        "navigate_forward" => "history next",
        "open_quick_open" => "file go to open path jump",
        "focus_workspace_search" => "grep find files replace workspace",
        "open_document_outline" => "symbol outline function struct jump",
        "format_active_file" => "prettier rustfmt format document code",
        _ => "",
    });
    keywords
}

/// The `Action` a quick action row dispatches.
///
/// `None` means the action is not registered yet, which is a programming error
/// rather than a state: the palette would then render a row that silently does
/// nothing. The row is dropped instead.
pub(in crate::app) fn command_palette_action(
    action: &'static str,
) -> Option<Box<dyn gpui::Action>> {
    Some(match action {
        "new_session" => Box::new(NewSession),
        "open_settings" => Box::new(OpenSettings),
        "open_runtime_manager" => Box::new(OpenRuntimeManager),
        "open_conversation_find" => Box::new(OpenConversationFind),
        "toggle_sidebar" => Box::new(ToggleSidebar),
        "toggle_composer_mode" => Box::new(ToggleComposerMode),
        "toggle_preview" => Box::new(TogglePreview),
        "toggle_right_rail" => Box::new(ToggleRightRail),
        "split_session_right" => Box::new(SplitSessionRight),
        "split_session_down" => Box::new(SplitSessionDown),
        "focus_next_session_pane" => Box::new(FocusNextSessionPane),
        "focus_prev_session_pane" => Box::new(FocusPrevSessionPane),
        "navigate_back" => Box::new(NavigateBack),
        "navigate_forward" => Box::new(NavigateForward),
        "pair_mobile_device" => Box::new(PairMobileDevice),
        "open_quick_open" => Box::new(OpenQuickOpen),
        "focus_workspace_search" => Box::new(FocusWorkspaceSearch),
        "open_document_outline" => Box::new(OpenDocumentOutline),
        "format_active_file" => Box::new(FormatActiveFile),
        _ => return None,
    })
}

/// Whether a quick action can run right now.
///
/// The handlers already refuse when their precondition is unmet; a disabled row
/// says so before the click instead of leaving the user with a command that
/// silently did nothing.
pub(in crate::app) fn command_palette_action_enabled(
    action: &str,
    workbench: &VibexWorkbench,
) -> bool {
    match action {
        "new_session" => !workbench.agent_action_pending && workbench.sidebar_picker_task.is_none(),
        // Find and terminal mode both act on the open conversation.
        "open_conversation_find" | "toggle_composer_mode" => {
            workbench.conversation_context_active()
        }
        "split_session_right" | "split_session_down" => {
            workbench.conversation_context_active()
                && !workbench.new_session_open
                && !workbench.bot_shell.bot_mode
                && !workbench.settings_open
                && (workbench.active_pane_host().is_some()
                    || workbench
                        .selected_session_id
                        .as_ref()
                        .is_some_and(|id| workbench.session_can_join_ad_hoc_split(id.as_str())))
        }
        "focus_next_session_pane" | "focus_prev_session_pane" => {
            workbench.conversation_context_active()
                && !workbench.new_session_open
                && !workbench.bot_shell.bot_mode
                && !workbench.settings_open
                && workbench
                    .active_pane_host()
                    .and_then(|host| workbench.pane_layout(&host))
                    .is_some_and(|layout| layout.tree.pane_ids().len() > 1)
        }
        "navigate_back" => workbench.navigation_history.can_go_back(),
        "navigate_forward" => workbench.navigation_history.can_go_forward(),
        _ => true,
    }
}

/// Semantic icon key passed to `vibex_topbar_ui::icons::action_icon` for a quick action.
pub(in crate::app) fn command_palette_action_icon_kind(action: &'static str) -> &'static str {
    match action {
        "new_session" => "plus",
        "open_settings" => "settings",
        "open_runtime_manager" => "server",
        "open_conversation_find" => "search",
        "toggle_sidebar" => "panel_left",
        "toggle_composer_mode" => "terminal",
        "toggle_preview" => "monitor",
        "toggle_right_rail" => "panel_right",
        "split_session_right" => "panel_right",
        "split_session_down" => "panel_bottom",
        "focus_next_session_pane" => "arrow_right",
        "focus_prev_session_pane" => "arrow_left",
        "navigate_back" => "arrow_left",
        "navigate_forward" => "arrow_right",
        "pair_mobile_device" => "smartphone",
        "open_quick_open" => "folder",
        "focus_workspace_search" => "search",
        "open_document_outline" => "layers",
        "format_active_file" => "sparkles",
        _ => "command",
    }
}

/// Every Agent Vibex ships with, in catalog order, as palette candidates.
///
/// The Config Center lists the same set — installed or not — because an Agent
/// that has not been added yet is exactly the one whose configuration the user
/// needs to reach. A configured Agent contributes its live label so a rename
/// is searchable, and `builtin_agent_definitions` supplies the rest.
pub(in crate::app) fn command_palette_agent_candidates(
    live_agents: &[AgentSnapshotEntry],
) -> Vec<CommandPaletteAgentCandidate> {
    vibex_core::builtin_agent_definitions()
        .into_iter()
        .filter(|definition| vibex_core::is_user_visible_agent(&definition.id))
        .map(|definition| CommandPaletteAgentCandidate {
            label: live_agents
                .iter()
                .find(|agent| agent.id == definition.id)
                .map(|agent| agent.label.clone())
                .unwrap_or(definition.label),
            agent_id: definition.id,
        })
        .collect()
}

/// Whether an Agent survives the palette's query.
///
/// Only in the direction the user types: the query has to sit inside the name
/// or the stable id, so `claude` finds Claude Code and `claudecode` finds it
/// too, while an unrelated sentence that happens to contain `pi` does not drag
/// the Pi Agent into the results.
pub(in crate::app) fn command_palette_agent_matches(
    candidate: &CommandPaletteAgentCandidate,
    query: &str,
) -> bool {
    let query = query.to_lowercase();
    if query.is_empty() {
        return false;
    }
    let compact_query = compact_agent_search_term(&query);
    let agent_id = candidate.agent_id.as_str();
    [candidate.label.as_str(), agent_id]
        .into_iter()
        .any(|term| {
            let term = term.to_lowercase();
            term.contains(&query)
                || (!compact_query.is_empty()
                    && compact_agent_search_term(&term).contains(&compact_query))
        })
}

/// Lowercases and drops separators so `open code`, `open-code`, and `opencode`
/// all collapse into the same search term.
pub(in crate::app) fn compact_agent_search_term(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect()
}

/// Whether a quick action survives the palette's query.
///
/// The same rule the settings entries use: a case-insensitive substring over
/// the label and every keyword, in either direction, so a short query still
/// finds a longer term.
pub(in crate::app) fn command_palette_action_matches(
    action: &'static str,
    query: &str,
    strings: &'static Strings,
) -> bool {
    if query.is_empty() {
        return true;
    }
    let query = query.to_lowercase();
    let mut terms = vec![command_palette_action_label(action, strings).to_lowercase()];
    terms.extend(
        command_palette_action_keywords(action)
            .into_iter()
            .filter(|keyword| !keyword.is_empty())
            .map(str::to_lowercase),
    );
    terms
        .iter()
        .any(|term| term.contains(&query) || query.contains(term.as_str()))
}

/// Formats a stored shortcut string (e.g. `cmd-shift-o`) into a compact
/// platform-aware keycap label (`⌘⇧O` on macOS, `Ctrl+Shift+O` elsewhere).
pub(in crate::app) fn format_palette_shortcut(raw: &str, cx: &App) -> String {
    let os = cx.platform_info().os;
    let is_macos = matches!(os, gpui::OperatingSystem::Mac);
    let keystroke = Keystroke::parse_with_os(raw, os).ok();
    let Some(ks) = keystroke else {
        return raw.to_uppercase();
    };
    let mut parts: Vec<String> = Vec::new();
    if ks.modifiers.control {
        parts.push(if is_macos { "⌃" } else { "Ctrl" }.to_string());
    }
    if ks.modifiers.alt {
        parts.push(if is_macos { "⌥" } else { "Alt" }.to_string());
    }
    if ks.modifiers.shift {
        parts.push(if is_macos { "⇧" } else { "Shift" }.to_string());
    }
    if ks.modifiers.platform {
        parts.push(if is_macos { "⌘" } else { "Super" }.to_string());
    }
    let key_label = match ks.key.as_str() {
        "enter" => "↵".to_string(),
        "escape" => "Esc".to_string(),
        "backspace" => "⌫".to_string(),
        "tab" => "Tab".to_string(),
        "space" => "Space".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        other => other.to_uppercase(),
    };
    parts.push(key_label);
    if is_macos {
        parts.concat()
    } else {
        parts.join("+")
    }
}

#[cfg(test)]
pub(in crate::app) fn wrap_settings_search_selection(
    index: usize,
    delta: isize,
    count: usize,
) -> usize {
    vibex_settings_ui::search::wrap_search_selection(index, delta, count)
}

pub(in crate::app) fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    /// `U+00A0`, so a size that wraps onto a second line keeps its unit: a
    /// value read as "33.4" / "MiB" is a value the reader has to reassemble.
    const NO_BREAK_SPACE: char = '\u{00A0}';
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes}{NO_BREAK_SPACE}{}", UNITS[unit])
    } else {
        format!("{value:.1}{NO_BREAK_SPACE}{}", UNITS[unit])
    }
}

/// What the import notification says: counts only.
///
/// A cookie value is a live credential, so it has no representation in
/// interface copy or anywhere else that leaves the browser stores.
pub(in crate::app) fn browser_import_success(report: &BrowserLoginImportReport) -> String {
    let mut summary = format!(
        "{} · {} {} · {} {} · {} {} · {} {}",
        locale::text("Login state imported", "登录状态已导入", "登入狀態已匯入"),
        report.cookies_imported,
        locale::text("cookies", "条 Cookie", "條 Cookie"),
        report.sites_imported,
        locale::text("sites", "个站点", "個站點"),
        report.local_storage_entries,
        locale::text("localStorage entries", "条 localStorage", "條 localStorage"),
        report.local_storage_origins,
        locale::text("origins", "个来源", "個來源"),
    );
    if report.local_storage_origins_skipped > 0 {
        summary.push_str(&format!(
            " · {} {}",
            report.local_storage_origins_skipped,
            locale::text("origins skipped", "个来源已跳过", "個來源已略過"),
        ));
    }
    summary
}

/// What the clear notification says.
pub(in crate::app) fn browser_clear_success(report: &BrowserDataClearReport) -> String {
    format!(
        "{} · {} {}",
        locale::text(
            "Browser data cleared",
            "浏览器数据已清除",
            "瀏覽器資料已清除"
        ),
        report.removed_files,
        locale::text("files", "个文件", "個檔案"),
    )
}

pub(in crate::app) fn storage_cleanup_success(
    kind: StorageCleanupKind,
    report: StorageCleanupReport,
) -> String {
    let detail = match kind {
        StorageCleanupKind::SessionsAndAttachments => format!(
            "{} {} · {} {}",
            report.removed_records,
            locale::text("sessions", "个会话", "個會話"),
            report.removed_files,
            locale::text("files", "个文件", "個檔案"),
        ),
        StorageCleanupKind::Terminals => format!(
            "{} {}",
            report.removed_records,
            locale::text("terminals", "个终端", "個終端機"),
        ),
        StorageCleanupKind::Diagnostics => format!(
            "{} {} · {} {}",
            report.removed_records,
            locale::text("records", "条记录", "筆記錄"),
            report.removed_files,
            locale::text("files", "个文件", "個檔案"),
        ),
    };
    format!(
        "{} · {detail}",
        match kind {
            StorageCleanupKind::SessionsAndAttachments => {
                locale::text(
                    "Sessions and attachments cleared",
                    "会话与附件已清理",
                    "會話與附件已清理",
                )
            }
            StorageCleanupKind::Terminals => {
                locale::text(
                    "Terminal data cleared",
                    "终端数据已清理",
                    "終端機資料已清理",
                )
            }
            StorageCleanupKind::Diagnostics => {
                locale::text(
                    "Diagnostic data cleared",
                    "诊断数据已清理",
                    "診斷資料已清理",
                )
            }
        }
    )
}

pub(in crate::app) fn shortcut_action_category(action: &str) -> ShortcutCategory {
    match action {
        "toggle_sidebar"
        | "toggle_preview"
        | "toggle_right_rail"
        | "open_runtime_manager"
        | "split_session_right"
        | "split_session_down"
        | "focus_next_session_pane"
        | "focus_prev_session_pane"
        | "close_session_pane" => ShortcutCategory::Workbench,
        "toggle_composer_mode" | "rephrase_composer_draft" => ShortcutCategory::Composer,
        "retry_runtime" => ShortcutCategory::Runtime,
        "save_active_file"
        | "goto_line_in_editor"
        | "open_document_outline"
        | "toggle_line_comment"
        | "format_active_file"
        | "zoom_editor_in"
        | "zoom_editor_out"
        | "zoom_editor_reset"
        | "send_selection_to_chat" => ShortcutCategory::Editor,
        "undo_image_edit" | "redo_image_edit" => ShortcutCategory::ImageEditor,
        _ => ShortcutCategory::Navigation,
    }
}

pub(in crate::app) fn provisioning_status_to_phase(
    status: ProvisioningStatus,
) -> ProvisioningPhase {
    match status {
        ProvisioningStatus::Pending => ProvisioningPhase::Pending,
        ProvisioningStatus::Running => ProvisioningPhase::Running,
        ProvisioningStatus::Cancelling => ProvisioningPhase::Cancelling,
        ProvisioningStatus::Ready => ProvisioningPhase::Ready,
        ProvisioningStatus::Failed => ProvisioningPhase::Failed,
        ProvisioningStatus::Cancelled => ProvisioningPhase::Cancelled,
    }
}

pub(in crate::app) struct SettingsNshHostState {
    pub(in crate::app) nsh_view: Entity<nsh_platform_gpui::AppView>,
    pub(in crate::app) bridge: Arc<SettingsBridge>,
    pub(in crate::app) _command_task: Task<()>,
    pub(in crate::app) last_dark: bool,
    pub(in crate::app) last_theme_overrides: Option<String>,
    pub(in crate::app) last_ui_scale: f32,
    pub(in crate::app) last_font_scale: f32,
    pub(in crate::app) last_nsh_locale: Option<nsh_core::platform::Locale>,
    pub(in crate::app) text_system_font_count: usize,
    pub(in crate::app) last_pushed_normalized: Option<SettingsSnapshot>,
    pub(in crate::app) snapshot_revision: u64,
}
